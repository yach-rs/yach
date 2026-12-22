//! Project call handlers: `list_repository_folder`, `read_repository_file`, and
//! `list_linked_phase_sets`. The host dispatch passes the project and path identifiers.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use hades::project::{
    GetProjectVaultInput, ProjectError, RepositoryEntryKind, RepositoryPathUnavailable, RepositoryTextError,
    TEXT_LIMIT, bounded_repository_directory, dispatch_get_project_vault, eligible_repository_file,
    read_repository_text,
};
use hades::workshop::{ListLinkedStageDefinitionsInput, dispatch_list_linked_stage_definitions};

use super::host_calls::PipeHost;
use super::payloads::{HostFeatures, RepositoryEntry, RepositoryUnavailable};
use super::types::{CallReply, CallResult, CallSuccess, CodecError, MAX_CALL_BODY, encode};

fn unavailable(reason: RepositoryPathUnavailable) -> CallSuccess {
    let reason = match reason {
        RepositoryPathUnavailable::NotFound => RepositoryUnavailable::NotFound,
        RepositoryPathUnavailable::NotEligible => RepositoryUnavailable::NotEligible,
        RepositoryPathUnavailable::NotADirectory => RepositoryUnavailable::NotADirectory,
        RepositoryPathUnavailable::Excluded => RepositoryUnavailable::Excluded,
    };
    CallSuccess::RepositoryUnavailable { reason }
}

fn repository_text_result(result: Result<Vec<u8>, RepositoryTextError>) -> Result<CallSuccess, ProjectError> {
    match result {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(content) => Ok(CallSuccess::RepositoryFile { content }),
            Err(_) => Ok(unavailable(RepositoryPathUnavailable::NotEligible)),
        },
        Err(RepositoryTextError::Oversized) => Ok(CallSuccess::RepositoryFileTooLarge { limit: TEXT_LIMIT }),
        Err(RepositoryTextError::Project(ProjectError::RootUnavailable(error)))
            if error.kind() == ErrorKind::NotFound =>
        {
            Ok(unavailable(RepositoryPathUnavailable::NotFound))
        }
        Err(RepositoryTextError::Project(error)) => {
            if let ProjectError::RootUnavailable(cause) = &error {
                tracing::warn!(%cause, "Repository file read failed");
            }
            Err(error)
        }
    }
}

fn read_eligible_file(
    eligibility: Result<Result<(), RepositoryPathUnavailable>, ProjectError>,
    read: impl FnOnce() -> Result<Vec<u8>, RepositoryTextError>,
) -> Result<CallSuccess, ProjectError> {
    match eligibility? {
        Err(reason) => Ok(unavailable(reason)),
        Ok(()) => repository_text_result(read()),
    }
}

fn bounded(success: CallSuccess) -> Result<CallSuccess, ProjectError> {
    let reply = CallReply {
        correlation_id: uuid::Uuid::nil(),
        generation: u64::MAX,
        result: CallResult::Success(Box::new(success)),
        features: Some(HostFeatures {
            project: false,
            scope_sessions: false,
            builds: false,
            machine_names: false,
        }),
    };
    match encode(&reply) {
        Ok(_) => match reply.result {
            CallResult::Success(success) => Ok(*success),
            _ => unreachable!(),
        },
        Err(CodecError::Oversized) => Ok(CallSuccess::RepositoryFileTooLarge {
            limit: MAX_CALL_BODY as u64,
        }),
        Err(error) => {
            tracing::warn!(?error, "Repository reply encoding failed");
            Err(ProjectError::ContextUnavailable)
        }
    }
}

async fn root_and_vault(host: &PipeHost, project_id: &str) -> Result<(PathBuf, Option<PathBuf>), ProjectError> {
    let root = host
        .store
        .project(project_id)
        .await
        .map_err(|_| ProjectError::ContextUnavailable)?
        .local_binding
        .as_ref()
        .and_then(|binding| binding.root.clone())
        .ok_or_else(|| {
            tracing::warn!(project_id, "Project has no local binding");
            ProjectError::ContextUnavailable
        })?;
    let vault = match dispatch_get_project_vault(
        &host.requests,
        GetProjectVaultInput {
            project_id: project_id.to_owned(),
        },
    )
    .await
    {
        Ok(vault) => Some(vault.root),
        Err(ProjectError::AgentProjectHasNoVault) => None,
        Err(error) => return Err(error),
    };
    Ok((root, vault))
}

/// List one bounded repository folder.
pub(super) async fn list_repository_folder(
    host: &PipeHost,
    project_id: String,
    folder: String,
) -> Result<CallSuccess, ProjectError> {
    let (root, vault) = root_and_vault(host, &project_id).await?;
    let listing =
        tokio::task::spawn_blocking(move || bounded_repository_directory(&root, Path::new(&folder), vault.as_deref()))
            .await
            .map_err(|_| ProjectError::ContextUnavailable)??;
    let (entries, truncated) = match listing {
        Ok(listing) => listing,
        Err(reason) => return Ok(unavailable(reason)),
    };
    let entries = entries
        .into_iter()
        .map(|entry| {
            let name = entry
                .path
                .rsplit('/')
                .next()
                .unwrap_or(&entry.path)
                .to_owned();
            RepositoryEntry {
                name,
                path: entry.path,
                is_directory: entry.kind == RepositoryEntryKind::Directory,
            }
        })
        .collect();
    bounded(CallSuccess::RepositoryFolder { entries, truncated })
}

/// Read a single eligible file using the confined bounded reader.
pub(super) async fn read_repository_file(
    host: &PipeHost,
    project_id: String,
    path: String,
) -> Result<CallSuccess, ProjectError> {
    let (root, vault) = root_and_vault(host, &project_id).await?;
    let result = tokio::task::spawn_blocking(move || -> Result<CallSuccess, ProjectError> {
        let path = Path::new(&path);
        read_eligible_file(eligible_repository_file(&root, path, vault.as_deref()), || {
            read_repository_text(&root, path)
        })
    })
    .await
    .map_err(|_| ProjectError::ContextUnavailable)??;
    bounded(result)
}

/// Read the project's pinned phase sets without Workshop visibility gating.
pub(super) async fn list_linked_phase_sets(host: &PipeHost, project_id: String) -> Result<CallSuccess, ProjectError> {
    host.store
        .project(&project_id)
        .await
        .map_err(|_| ProjectError::ContextUnavailable)?;
    let sets = dispatch_list_linked_stage_definitions(&host.requests, ListLinkedStageDefinitionsInput { project_id })
        .await
        .map_err(|error| {
            tracing::warn!(%error, "Linked phase sets read failed");
            ProjectError::ContextUnavailable
        })?
        .sets;
    bounded(CallSuccess::LinkedPhaseSets { sets })
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};

    use super::{
        CallSuccess, MAX_CALL_BODY, ProjectError, RepositoryTextError, RepositoryUnavailable, TEXT_LIMIT, bounded,
        read_eligible_file, repository_text_result,
    };

    #[test]
    fn metadata_error_stops_before_reading_file() {
        let error = Error::new(ErrorKind::PermissionDenied, "private diagnostic");
        let result = read_eligible_file(Err(ProjectError::RootUnavailable(error)), || {
            panic!("text reader must not run after a metadata failure")
        });
        assert!(matches!(result, Err(ProjectError::RootUnavailable(error))
            if error.kind() == ErrorKind::PermissionDenied && error.to_string() == "private diagnostic"));
    }

    #[test]
    fn escaped_reply_too_large_is_refused_before_writing() {
        let result = bounded(CallSuccess::RepositoryFile {
            content: "\0".repeat(MAX_CALL_BODY / 5),
        })
        .unwrap();
        assert!(matches!(result, CallSuccess::RepositoryFileTooLarge { .. }));
    }

    #[test]
    fn repository_text_failures_keep_their_distinct_outcomes() {
        let denied = Error::new(ErrorKind::PermissionDenied, "private diagnostic");
        let result = repository_text_result(Err(RepositoryTextError::Project(ProjectError::RootUnavailable(denied))));
        assert!(
            matches!(result, Err(ProjectError::RootUnavailable(error)) if error.kind() == ErrorKind::PermissionDenied)
        );

        let missing = Error::from(ErrorKind::NotFound);
        assert!(matches!(
            repository_text_result(Err(RepositoryTextError::Project(ProjectError::RootUnavailable(
                missing
            )))),
            Ok(CallSuccess::RepositoryUnavailable {
                reason: RepositoryUnavailable::NotFound
            })
        ));
        assert!(matches!(
            repository_text_result(Err(RepositoryTextError::Oversized)),
            Ok(CallSuccess::RepositoryFileTooLarge { limit: TEXT_LIMIT })
        ));
        assert!(matches!(
            repository_text_result(Ok(vec![0xff])),
            Ok(CallSuccess::RepositoryUnavailable {
                reason: RepositoryUnavailable::NotEligible
            })
        ));
    }
}
