use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;
use uuid::Uuid;

use super::actor::{Actor, OperationCompletion};
use super::messages::{TicketRequest, TicketRequestPayload, TicketResponse};
use super::storage_error::TicketStorageError;
use super::types::{BuildFailure, BuildRunState, TicketError};
use crate::project::{ListBuildTargetsInput, dispatch_list_build_targets};
use crate::utils::database::open_local_db;

const DEFAULT_SET: &str = include_str!("queries/build_default_set.sql");
const DEFAULT_CLEAR: &str = include_str!("queries/build_default_clear.sql");
const DEFAULT_LIST: &str = include_str!("queries/build_default_list.sql");
const DEFAULT_GLOBAL: &str = include_str!("queries/build_default_global_get.sql");
const ALLOWED_SET: &str = include_str!("queries/build_allowed_set.sql");
const ALLOWED_CLEAR: &str = include_str!("queries/build_allowed_clear.sql");
const ALLOWED_LIST: &str = include_str!("queries/build_allowed_list.sql");

/// A concrete build execution target.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BuildTarget {
    Local,
    Machine { machine_id: String },
}

/// The target selection for one run.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BuildChoice {
    Default,
    Legacy,
    Local,
    Machine { machine_id: String },
}

/// Whether this machine owns or mirrors a dispatch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BuildDispatchRole {
    Owner,
    Mirror,
}

/// Progress of a remote dispatch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RemoteBuildPhase {
    Staging,
    Executing,
    Uncertain,
}

/// A path omitted from a staged workspace and its reason.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildOmission {
    pub path: String,
    pub reason: String,
}

/// A build-wide or project-specific target default.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildDefault {
    pub build_id: Uuid,
    pub project_id: Option<String>,
    pub target: BuildTarget,
}

/// Saved target defaults and authorized machines.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildTargeting {
    pub build_defaults: Vec<BuildDefault>,
    pub project_defaults: Vec<BuildDefault>,
    pub allowed_machines: Vec<String>,
}

/// A live policy answer, distinguishing refusal from unavailable facts.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AdmissionVerdict {
    Holds,
    Refused,
    Unavailable,
}

/// The stream carrying a build output frame.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BuildOutputChannel {
    Stdout,
    Stderr,
}

/// Output bytes at a stream-relative offset.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildOutputFrame {
    pub channel: BuildOutputChannel,
    pub offset: u64,
    pub bytes: Vec<u8>,
}

/// Recorded output lengths for both streams.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildOutputLengths {
    pub stdout: u64,
    pub stderr: u64,
}

/// Terminal result received from a remote build.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteBuildFinish {
    pub state: BuildRunState,
    pub exit_code: Option<i32>,
    pub failure: Option<BuildFailure>,
    pub output_complete: bool,
    pub log_destination: Option<String>,
}

/// Paths of the recorded stdout and stderr for a run.
pub fn recorded_log_paths(destination: &str, run_id: Uuid) -> (PathBuf, PathBuf) {
    let id = run_id.to_string();
    (
        PathBuf::from(destination).join([id.as_str(), ".stdout"].concat()),
        PathBuf::from(destination).join([id.as_str(), ".stderr"].concat()),
    )
}

/// User-owned folders cannot be staged on another machine.
pub(super) fn gate_workspace(user_workspace: bool, choice: &BuildChoice) -> Result<BuildChoice, TicketError> {
    if !user_workspace {
        return Ok(choice.clone());
    }
    match choice {
        BuildChoice::Machine { .. } => Err(TicketError::BuildRemoteUserWorkspace),
        _ => Ok(BuildChoice::Local),
    }
}

/// Resolve precedence and normalize a target naming this machine before compatibility checks.
pub(super) fn resolve_build_target(
    choice: BuildChoice,
    project_default: Option<BuildTarget>,
    build_default: Option<BuildTarget>,
    source_machine: &str,
) -> Result<BuildTarget, TicketError> {
    let legacy = matches!(choice, BuildChoice::Legacy);
    let target = match choice {
        BuildChoice::Local => BuildTarget::Local,
        BuildChoice::Machine { machine_id } => BuildTarget::Machine { machine_id },
        BuildChoice::Default | BuildChoice::Legacy => project_default
            .or(build_default)
            .unwrap_or(BuildTarget::Local),
    };
    let target = match target {
        BuildTarget::Machine { ref machine_id } if machine_id == source_machine => BuildTarget::Local,
        target => target,
    };
    if legacy && matches!(target, BuildTarget::Machine { .. }) {
        return Err(TicketError::BuildClientUnsupported);
    }
    Ok(target)
}

/// Refuse a selected machine rather than falling through to another default.
pub(super) fn authorize_build_target(
    target: &BuildTarget,
    requester_is_agent: bool,
    authorized_machines: &[String],
    allowlist: &[String],
) -> Result<(), TicketError> {
    if let BuildTarget::Machine { machine_id } = target
        && (!authorized_machines.contains(machine_id) || (requester_is_agent && !allowlist.contains(machine_id)))
    {
        return Err(TicketError::BuildTargetNotAuthorized);
    }
    Ok(())
}

fn target_from_columns(kind: String, machine: Option<String>) -> Result<BuildTarget, TicketStorageError> {
    match (kind.as_str(), machine) {
        ("local", None) => Ok(BuildTarget::Local),
        ("machine", Some(machine_id)) => Ok(BuildTarget::Machine { machine_id }),
        _ => Err(TicketStorageError::InvalidBuildRecord),
    }
}

async fn global_default(config: &Path, build_id: Uuid) -> Result<Option<BuildTarget>, TicketStorageError> {
    let db = open_local_db(config).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(DEFAULT_GLOBAL, (build_id.to_string(),))
        .await?;
    rows.next()
        .await?
        .map(|row| target_from_columns(row.get(0)?, row.get(1)?))
        .transpose()
}

async fn targeting(config: &Path, project: &str) -> Result<BuildTargeting, TicketStorageError> {
    let db = open_local_db(config).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection.query(DEFAULT_LIST, (project,)).await?;
    let mut result = BuildTargeting {
        build_defaults: Vec::new(),
        project_defaults: Vec::new(),
        allowed_machines: Vec::new(),
    };
    while let Some(row) = rows.next().await? {
        let id: String = row.get(0)?;
        let entry = BuildDefault {
            build_id: Uuid::parse_str(&id).map_err(|_| TicketStorageError::InvalidBuildRecord)?,
            project_id: row.get(1)?,
            target: target_from_columns(row.get(2)?, row.get(3)?)?,
        };
        if entry.project_id.is_some() {
            result.project_defaults.push(entry);
        } else {
            result.build_defaults.push(entry);
        }
    }
    drop(rows);
    let mut rows = connection.query(ALLOWED_LIST, (project,)).await?;
    while let Some(row) = rows.next().await? {
        result.allowed_machines.push(row.get(0)?);
    }
    Ok(result)
}

/// Read both scopes and the project allowlist without entering the actor mailbox.
pub(super) async fn read_policy(
    config_dir: &Path,
    project_id: &str,
    build_id: Uuid,
) -> Result<(Option<BuildTarget>, Option<BuildTarget>, Vec<String>), TicketStorageError> {
    let policy = targeting(config_dir, project_id).await?;
    Ok((
        policy
            .project_defaults
            .into_iter()
            .find(|d| d.build_id == build_id)
            .map(|d| d.target),
        policy
            .build_defaults
            .into_iter()
            .find(|d| d.build_id == build_id)
            .map(|d| d.target),
        policy.allowed_machines,
    ))
}

async fn permitted(context: &BusRpcContext, machine_id: &str) -> Result<(), TicketError> {
    let machines = dispatch_list_build_targets(context, ListBuildTargetsInput {})
        .await
        .map_err(|_| TicketError::PlacementMachineUnavailable)?
        .machines;
    if machines
        .iter()
        .any(|machine| machine.machine_id == machine_id)
    {
        Ok(())
    } else {
        Err(TicketError::BuildDefaultNotPermitted)
    }
}

impl Actor {
    fn targeting_operation(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        operations.spawn(async move {
            let result: Result<TicketResponse, TicketError> = async {
                match request.payload {
                    TicketRequestPayload::SetBuildDefault {
                        project_id,
                        build_id,
                        target,
                    } => {
                        if let BuildTarget::Machine { machine_id } = &target {
                            permitted(&context, machine_id).await?;
                        }
                        let (kind, machine) = match &target {
                            BuildTarget::Local => ("local", None),
                            BuildTarget::Machine { machine_id } => ("machine", Some(machine_id.as_str())),
                        };
                        let db = open_local_db(&config).await?;
                        let connection = connect_database(&db).await?;
                        connection
                            .execute(
                                DEFAULT_SET,
                                turso::params![build_id.to_string(), project_id, kind, machine],
                            )
                            .await?;
                        Ok(TicketResponse::BuildDefaultSet)
                    }
                    TicketRequestPayload::ClearBuildDefault { project_id, build_id } => {
                        let db = open_local_db(&config).await?;
                        let connection = connect_database(&db).await?;
                        connection
                            .execute(DEFAULT_CLEAR, (build_id.to_string(), project_id))
                            .await?;
                        Ok(TicketResponse::BuildDefaultCleared)
                    }
                    TicketRequestPayload::SetBuildAllowedMachine { project_id, machine_id } => {
                        permitted(&context, &machine_id).await?;
                        let db = open_local_db(&config).await?;
                        let connection = connect_database(&db).await?;
                        connection
                            .execute(ALLOWED_SET, (project_id, machine_id))
                            .await?;
                        Ok(TicketResponse::BuildAllowedMachineSet)
                    }
                    TicketRequestPayload::ClearBuildAllowedMachine { project_id, machine_id } => {
                        let db = open_local_db(&config).await?;
                        let connection = connect_database(&db).await?;
                        connection
                            .execute(ALLOWED_CLEAR, (project_id, machine_id))
                            .await?;
                        Ok(TicketResponse::BuildAllowedMachineCleared)
                    }
                    TicketRequestPayload::ListBuildTargeting { project_id } => {
                        Ok(TicketResponse::BuildTargetingListed {
                            targeting: targeting(&config, &project_id).await?,
                        })
                    }
                    TicketRequestPayload::ReadBuildDefault { build_id } => Ok(TicketResponse::BuildDefaultRead {
                        target: global_default(&config, build_id).await?,
                    }),
                    _ => unreachable!(),
                }
            }
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    pub(super) fn set_build_default(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        self.targeting_operation(request, operations);
    }
    pub(super) fn clear_build_default(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        self.targeting_operation(request, operations);
    }
    pub(super) fn set_build_allowed_machine(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        self.targeting_operation(request, operations);
    }
    pub(super) fn clear_build_allowed_machine(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        self.targeting_operation(request, operations);
    }
    pub(super) fn list_build_targeting(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        self.targeting_operation(request, operations);
    }
    pub(super) fn read_build_default(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        self.targeting_operation(request, operations);
    }
}

#[cfg(test)]
mod tests {
    use super::{BuildChoice, BuildTarget, authorize_build_target, gate_workspace, resolve_build_target};
    use crate::ticket::types::TicketError;

    fn machine(id: &str) -> BuildTarget {
        BuildTarget::Machine {
            machine_id: id.to_owned(),
        }
    }

    #[test]
    fn user_workspace_rejects_explicit_machine_and_suppresses_defaults() {
        assert!(matches!(
            gate_workspace(
                true,
                &BuildChoice::Machine {
                    machine_id: "remote".into()
                }
            ),
            Err(TicketError::BuildRemoteUserWorkspace)
        ));
        for choice in [BuildChoice::Default, BuildChoice::Legacy] {
            let gated = gate_workspace(true, &choice).unwrap();
            assert_eq!(
                resolve_build_target(gated, Some(machine("remote")), None, "self").unwrap(),
                BuildTarget::Local
            );
        }
    }

    #[test]
    fn target_precedence_and_normalization() {
        assert_eq!(
            resolve_build_target(
                BuildChoice::Machine {
                    machine_id: "one".into()
                },
                Some(machine("project")),
                Some(machine("build")),
                "self"
            )
            .unwrap(),
            machine("one")
        );
        assert_eq!(
            resolve_build_target(BuildChoice::Local, Some(machine("project")), None, "self").unwrap(),
            BuildTarget::Local
        );
        assert_eq!(
            resolve_build_target(
                BuildChoice::Default,
                Some(machine("project")),
                Some(machine("build")),
                "self"
            )
            .unwrap(),
            machine("project")
        );
        assert_eq!(
            resolve_build_target(BuildChoice::Default, None, Some(machine("build")), "self").unwrap(),
            machine("build")
        );
        assert_eq!(
            resolve_build_target(BuildChoice::Default, None, None, "self").unwrap(),
            BuildTarget::Local
        );
        assert_eq!(
            resolve_build_target(BuildChoice::Default, Some(machine("self")), None, "self").unwrap(),
            BuildTarget::Local
        );
        assert_eq!(
            resolve_build_target(BuildChoice::Legacy, Some(machine("self")), None, "self").unwrap(),
            BuildTarget::Local
        );
        assert!(matches!(
            resolve_build_target(BuildChoice::Legacy, None, Some(machine("remote")), "self"),
            Err(TicketError::BuildClientUnsupported)
        ));
    }

    #[test]
    fn authorization_never_skips_refused_target() {
        let selected = resolve_build_target(
            BuildChoice::Default,
            Some(machine("refused")),
            Some(machine("allowed")),
            "self",
        )
        .unwrap();
        assert!(matches!(
            authorize_build_target(&selected, false, &["allowed".into()], &[]),
            Err(TicketError::BuildTargetNotAuthorized)
        ));
        assert!(authorize_build_target(&machine("allowed"), false, &["allowed".into()], &[]).is_ok());
        assert!(matches!(
            authorize_build_target(&machine("allowed"), true, &["allowed".into()], &[]),
            Err(TicketError::BuildTargetNotAuthorized)
        ));
        assert!(authorize_build_target(&machine("allowed"), true, &["allowed".into()], &["allowed".into()]).is_ok());
        assert!(authorize_build_target(&BuildTarget::Local, true, &[], &[]).is_ok());
    }

    #[tokio::test]
    async fn build_wide_default_replaces_and_reads_without_project_link() {
        let dir = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(dir.path())
            .await
            .unwrap();
        let db = crate::utils::database::open_local_db(dir.path())
            .await
            .unwrap();
        let connection = aves::utils::database::connect_database(&db).await.unwrap();
        let id = uuid::Uuid::new_v4();
        connection
            .execute(
                super::DEFAULT_SET,
                turso::params![id.to_string(), None::<String>, "machine", Some("first")],
            )
            .await
            .unwrap();
        connection
            .execute(
                super::DEFAULT_SET,
                turso::params![id.to_string(), None::<String>, "local", None::<String>],
            )
            .await
            .unwrap();
        connection
            .execute(
                super::DEFAULT_SET,
                turso::params![id.to_string(), None::<String>, "machine", Some("last")],
            )
            .await
            .unwrap();
        assert_eq!(
            super::global_default(dir.path(), id).await.unwrap(),
            Some(machine("last"))
        );
        let policy = super::targeting(dir.path(), "unlinked").await.unwrap();
        assert_eq!(policy.build_defaults.len(), 1);
    }
}
