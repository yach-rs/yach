use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::FlowId;
use thiserror::Error;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::labels::builds as labels;
use crate::workshop::{
    ListLinkedStageDefinitionsInput, ListProjectBuildsInput, dispatch_list_linked_stage_definitions,
    dispatch_list_project_builds,
};

use super::actor::{Actor, OperationCompletion};
use super::build_store;
use super::messages::{TicketRequest, TicketRequestPayload, TicketResponse};
use super::types::{BuildGrant, BuildNameMatch, ChildSource, ProjectId, TicketError};

/// The current facts that prevent a phase from using a build.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum BuildGrantDeny {
    /// The phase has no linked-set provenance.
    #[error("{}", labels::GRANT_NOT_PINNED)]
    NotPinned,
    /// The phase set is not currently linked.
    #[error("{}", labels::GRANT_SET_NOT_LINKED)]
    SetNotLinked,
    /// The phase identity appears more than once.
    #[error("{}", labels::GRANT_AMBIGUOUS_PHASE)]
    AmbiguousPhase,
    /// The linked revision does not contain the phase.
    #[error("{}", labels::GRANT_PHASE_NOT_IN_SET)]
    PhaseNotInSet,
    /// The build is not available to the project.
    #[error("{}", labels::GRANT_BUILD_UNAVAILABLE)]
    BuildUnavailable,
    /// The user has not granted this exact combination.
    #[error("{}", labels::GRANT_MISSING)]
    NoGrant,
}

async fn validate_phase(
    context: &BusRpcContext,
    project: &ProjectId,
    set_id: Uuid,
    flow_id: FlowId,
) -> Result<(), TicketError> {
    let sets = dispatch_list_linked_stage_definitions(
        context,
        ListLinkedStageDefinitionsInput {
            project_id: project.0.clone(),
        },
    )
    .await
    .map_err(|error| TicketError::BuildGrantLookup(Box::new(error)))?
    .sets;
    let mut matching_sets = sets
        .iter()
        .filter(|set| set.work_item_id == set_id.to_string());
    let set = matching_sets.next().ok_or(BuildGrantDeny::SetNotLinked)?;
    if matching_sets.next().is_some() {
        return Err(BuildGrantDeny::AmbiguousPhase.into());
    }
    let count = set
        .stages
        .iter()
        .filter(|stage| {
            matches!(
                &stage.child, ChildSource::Pinned { definition, .. } if definition.flow_id == flow_id
            )
        })
        .count();
    match count {
        0 => return Err(BuildGrantDeny::PhaseNotInSet.into()),
        1 => {}
        _ => return Err(BuildGrantDeny::AmbiguousPhase.into()),
    }
    Ok(())
}

async fn validate_available(
    context: &BusRpcContext,
    project: &ProjectId,
    set_id: Uuid,
    flow_id: FlowId,
    build_id: Uuid,
) -> Result<(), TicketError> {
    validate_phase(context, project, set_id, flow_id).await?;
    let builds = dispatch_list_project_builds(
        context,
        ListProjectBuildsInput {
            project_id: project.0.clone(),
        },
    )
    .await
    .map_err(|error| TicketError::BuildGrantLookup(Box::new(error)))?
    .builds;
    if !builds
        .iter()
        .any(|build| build.work_item_id == build_id.to_string())
    {
        return Err(BuildGrantDeny::BuildUnavailable.into());
    }
    Ok(())
}

/// Resolve an exact name only in the live set of phase grants.
pub(super) async fn resolve_build(
    config: &Path,
    context: &BusRpcContext,
    project: &ProjectId,
    child: &ChildSource,
    build_id: Option<Uuid>,
    build_name: Option<&str>,
) -> Result<Uuid, TicketError> {
    let name = match (build_id, build_name) {
        (Some(id), None) => {
            grant_for(config, context, project, child, id).await?;
            return Ok(id);
        }
        (None, Some(name)) if !name.trim().is_empty() => name,
        _ => return Err(TicketError::BuildSelectorInvalid),
    };
    let ChildSource::Pinned {
        definition,
        provenance: Some(provenance),
    } = child
    else {
        return Err(BuildGrantDeny::NotPinned.into());
    };
    validate_phase(context, project, provenance.work_item_id, definition.flow_id).await?;
    let grants = build_store::grant_list(config, project).await?;
    let builds = dispatch_list_project_builds(
        context,
        ListProjectBuildsInput {
            project_id: project.0.clone(),
        },
    )
    .await
    .map_err(|error| TicketError::BuildGrantLookup(Box::new(error)))?
    .builds;
    let mut matches: Vec<_> = builds
        .into_iter()
        .filter_map(|build| {
            if build.name != name {
                return None;
            }
            let build_id = Uuid::parse_str(&build.work_item_id).ok()?;
            grants
                .iter()
                .any(|grant| {
                    grant.set_work_item_id == provenance.work_item_id
                        && grant.phase_flow_id == definition.flow_id
                        && grant.build_work_item_id == build_id
                })
                .then_some(BuildNameMatch {
                    build_id,
                    name: build.name,
                })
        })
        .collect();
    matches.sort_unstable_by_key(|candidate| candidate.build_id);
    matches.dedup_by_key(|candidate| candidate.build_id);
    match matches.as_slice() {
        [] => Err(BuildGrantDeny::BuildUnavailable.into()),
        [only] => Ok(only.build_id),
        _ => Err(TicketError::BuildNameAmbiguous(matches)),
    }
}

/// Check live availability and the durable grant without entering the Ticket actor.
pub(super) async fn grant_for(
    config_dir: &Path,
    context: &BusRpcContext,
    project: &ProjectId,
    child: &ChildSource,
    build_id: Uuid,
) -> Result<(), TicketError> {
    let ChildSource::Pinned {
        definition,
        provenance: Some(provenance),
    } = child
    else {
        return Err(BuildGrantDeny::NotPinned.into());
    };
    validate_available(context, project, provenance.work_item_id, definition.flow_id, build_id).await?;
    let grants = build_store::grant_list(config_dir, project).await?;
    if grants.iter().any(|grant| {
        grant.set_work_item_id == provenance.work_item_id
            && grant.phase_flow_id == definition.flow_id
            && grant.build_work_item_id == build_id
    }) {
        Ok(())
    } else {
        Err(BuildGrantDeny::NoGrant.into())
    }
}

impl Actor {
    pub(super) fn start_build_grant_operation(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        operations.spawn(async move {
            let result = async {
                match request.payload {
                    TicketRequestPayload::SetBuildGrant {
                        project_id,
                        set_work_item_id,
                        phase_flow_id,
                        build_id,
                    } => {
                        let project = ProjectId(project_id);
                        validate_available(&context, &project, set_work_item_id, phase_flow_id, build_id).await?;
                        let grant = BuildGrant {
                            project_id: project,
                            set_work_item_id,
                            phase_flow_id,
                            build_work_item_id: build_id,
                            created_at: chrono::Utc::now().timestamp(),
                        };
                        build_store::grant_set(&config_dir, &grant).await?;
                        Ok(TicketResponse::BuildGrantSet)
                    }
                    TicketRequestPayload::ClearBuildGrant {
                        project_id,
                        set_work_item_id,
                        phase_flow_id,
                        build_id,
                    } => {
                        let grant = BuildGrant {
                            project_id: ProjectId(project_id),
                            set_work_item_id,
                            phase_flow_id,
                            build_work_item_id: build_id,
                            created_at: 0,
                        };
                        build_store::grant_clear(&config_dir, &grant).await?;
                        Ok(TicketResponse::BuildGrantCleared)
                    }
                    TicketRequestPayload::ListBuildGrants { project_id } => {
                        let grants = build_store::grant_list(&config_dir, &ProjectId(project_id)).await?;
                        Ok(TicketResponse::BuildGrantsListed { grants })
                    }
                    _ => unreachable!(),
                }
            }
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }
}
