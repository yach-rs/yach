use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use aves::bus::BusRpcContext;
use corv::{
    MemberPolicy, PolicyResolutionError, PolicyResolutionErrorKind, PolicyResolutionPort, PolicyResolutionRequest,
    PolicySnapshot, ProjectPolicyTarget,
};

use crate::labels::user as labels;
use crate::project::{GetProjectInput, dispatch_get_project};

use super::permission_sets::resolve_member_permissions;
use super::types::WorkshopError;

/// Resolves Workshop assignments without calling the Discuss mailbox.
pub(super) struct WorkshopPolicyPort {
    data_dir: PathBuf,
    context: BusRpcContext,
}

impl WorkshopPolicyPort {
    pub(super) fn new(data_dir: PathBuf, context: BusRpcContext) -> Self {
        Self { data_dir, context }
    }
}

impl PolicyResolutionPort for WorkshopPolicyPort {
    fn resolve(
        &self,
        request: PolicyResolutionRequest,
    ) -> Pin<Box<dyn Future<Output = Result<PolicySnapshot, PolicyResolutionError>> + Send + '_>> {
        Box::pin(async move {
            let mut members = Vec::with_capacity(request.members.len());
            for member in request.members {
                let resolved = resolve_member_permissions(
                    &self.data_dir,
                    &request.provider,
                    &request.team_id,
                    &member.agent_id,
                    request.project_id.as_deref(),
                )
                .await
                .map_err(|error| PolicyResolutionError {
                    kind: if matches!(error, WorkshopError::PermissionMissingApprovedRevision) {
                        PolicyResolutionErrorKind::MissingApprovedRevision
                    } else {
                        PolicyResolutionErrorKind::Other
                    },
                    message: error.to_string(),
                })?;
                if request.project_id.is_some() {
                    members.push(MemberPolicy {
                        agent_id: member.agent_id,
                        agent_name: member.agent_name,
                        workspace_entries: resolved
                            .project_targets
                            .into_iter()
                            .next()
                            .map_or(resolved.workspace_entries, |target| target.entries),
                        project_targets: Vec::new(),
                        report_entries: resolved.report_entries,
                    });
                    continue;
                }
                let mut project_targets = Vec::with_capacity(resolved.project_targets.len());
                for target in resolved.project_targets {
                    let project = dispatch_get_project(
                        &self.context,
                        GetProjectInput {
                            project_id: target.project_id.clone(),
                        },
                    )
                    .await;
                    let root = project
                        .ok()
                        .and_then(|output| output.project.local_binding)
                        .and_then(|binding| binding.root);
                    let project_root = root.ok_or_else(|| PolicyResolutionError {
                        kind: PolicyResolutionErrorKind::ProjectRootUnresolvable,
                        message: labels::permission_project_root_unavailable(&member.agent_id, &target.project_id),
                    })?;
                    project_targets.push(ProjectPolicyTarget {
                        project_id: target.project_id,
                        project_root,
                        entries: target.entries,
                    });
                }
                members.push(MemberPolicy {
                    agent_id: member.agent_id,
                    agent_name: member.agent_name,
                    workspace_entries: resolved.workspace_entries,
                    project_targets,
                    report_entries: resolved.report_entries,
                });
            }
            Ok(PolicySnapshot {
                team_id: request.team_id,
                provider: request.provider,
                members,
            })
        })
    }
}
