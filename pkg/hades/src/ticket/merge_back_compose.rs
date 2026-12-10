//! Composition of the optional merge-back flow.

use std::path::Path;
use std::time::{Instant};

use aves::bus::BusRpcContext;
use aves::flow::{
    BlackboardBinding, CreateFlowInput, FlowDefinition, FlowError, FlowId, GetFlowInput, GraphNode, RuntimeConstraints,
    dispatch_create_flow, dispatch_get_flow,
};
use aves::utils::database::connect_database;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::project::workspace::{
    HandedOverProjectRoot, WorkspaceAgentIdentity, WorkspaceCancelMode, WorkspaceIntentSource,
};
use crate::project::{
    ApplyDirectMergeInput, DirectMergeLocation, DirectMergeRefusal, DirectMergeResult, LandedReleaseRefusal,
    LandedReleaseStatus, PrepareDirectMergeLocationInput, PrepareMergeBackWorktreeInput, ProjectError,
    ProjectSudoService, ProjectWorkspaceIntent, ReadMergeBackEligibilityInput, ReleaseLandedExecutionInput,
    RollbackUnpinnedMergeLocationInput, SaveWorkspaceIntentInput, WorkspaceError,
};
use crate::utils::database::open_local_db;

use super::actor::Actor;
use super::compose::single_node;
use super::queries::{self, MergeBackPreparation};
use super::storage_error::TicketStorageError;
use super::types::CapabilitySubject;
use super::types::{
    ChildSource, InteractiveConfig, MergeBackConfig, MergeBackRecord, MergeBackRefusal, MergeBackState,
    SequenceDefinition, StageIdentity, Ticket, TicketError, TicketState,
};

/// Outcome of starting or recovering a merge-back attempt.
pub(super) enum MergeBackStart {
    Flow,
    Verified,
    Waiting,
}

/// Reserve the next attempt, retaining its worktree and any pinned destination.
pub(super) async fn restart_merge_back(
    data_dir: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    stage: &StageIdentity,
    config: &MergeBackConfig,
    replacement: Option<String>,
) -> Result<MergeBackStart, TicketError> {
    let current = super::shape::read_ticket(data_dir, &ticket.id, &Default::default()).await?;
    if current.state != TicketState::Active {
        return Err(TicketError::StageFrozen);
    }
    let db = open_local_db(data_dir).await?;
    let mut conn = connect_database(&db).await?;
    let previous = queries::get_merge_back(&conn, &ticket.id, stage.stage_number)
        .await?
        .ok_or(TicketError::NotFound)?;
    if previous.state != MergeBackState::FailedPreserved {
        return Err(TicketError::LaunchBusy);
    }
    if previous.destination_pinned && replacement.is_some() {
        return Err(TicketError::ProjectValidation(Box::new(ProjectError::Workspace(
            Box::new(WorkspaceError::MergeBackDestinationPinned),
        ))));
    }
    super::merge_back_terminal::cleanup_attempt(project, &current, &previous, None).await?;
    queries::reserve_merge_back_with_override(
        &mut conn,
        &ticket.id,
        stage.stage_number,
        Some(previous.attempt_id),
        replacement.as_deref(),
    )
    .await?
    .ok_or(TicketError::LaunchAmbiguous)?;
    recover_merge_back(data_dir, context, project, &current, stage, config).await
}

/// Serializes merge-back startup against a manual override.
pub(super) static MERGE_BACK_LAUNCH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Prepare or recover a reserved attempt and adopt its unique execution.
pub(super) async fn recover_merge_back(
    data_dir: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    stage: &StageIdentity,
    config: &MergeBackConfig,
) -> Result<MergeBackStart, TicketError> {
    let waiting = Instant::now();
    tracing::debug!(ticket_id = %ticket.id.0, stage_number = stage.stage_number, "Waiting for merge-back launch lock");
    let _launch = MERGE_BACK_LAUNCH.lock().await;
    tracing::debug!(ticket_id = %ticket.id.0, stage_number = stage.stage_number, wait_ms = waiting.elapsed().as_millis(), "Acquired merge-back launch lock");
    let current = super::shape::read_ticket(data_dir, &ticket.id, &Default::default()).await?;
    if current.state != TicketState::Active {
        return Err(TicketError::StageFrozen);
    }
    let db = open_local_db(data_dir).await?;
    let mut conn = connect_database(&db).await?;
    let mut record = queries::get_merge_back(&conn, &ticket.id, stage.stage_number).await?;
    if record.is_none() {
        queries::reserve_merge_back(&mut conn, &ticket.id, stage.stage_number, None)
            .await?
            .ok_or(TicketError::LaunchAmbiguous)?;
        record = queries::get_merge_back(&conn, &ticket.id, stage.stage_number).await?;
    }
    let mut record = record.ok_or(TicketError::LaunchAmbiguous)?;
    if record.state == MergeBackState::Verified {
        super::merge_back_terminal::finish_verified(&mut conn, context, project, &current, record).await?;
        return Ok(MergeBackStart::Verified);
    }
    if record.state == MergeBackState::Pending {
        let mut direct_location = None;
        let eligibility = project
            .read_merge_back_eligibility(ReadMergeBackEligibilityInput {
                ticket_id: ticket.id.clone(),
                stage_number: stage.stage_number,
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        if eligibility.eligible {
            let execution_id = eligibility
                .execution_id
                .ok_or(TicketError::LaunchAmbiguous)?;
            let flow_id = current
                .entries
                .iter()
                .find(|entry| entry.stage_number == stage.stage_number)
                .and_then(|entry| entry.child_flow_id)
                .ok_or(TicketError::LaunchAmbiguous)?;
            let started = Instant::now();
            tracing::debug!(ticket_id = %ticket.id.0, attempt_id = %record.attempt_id, %execution_id, "Requesting landed workspace release before merge-back");
            let release = project
                .release_landed_execution(ReleaseLandedExecutionInput { flow_id, execution_id })
                .await;
            tracing::debug!(ticket_id = %ticket.id.0, attempt_id = %record.attempt_id, %execution_id, elapsed_ms = started.elapsed().as_millis(), status = ?release.as_ref().ok().map(|reply| &reply.status), "Landed workspace release returned to merge-back");
            let release = release.map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
            match release.status {
                LandedReleaseStatus::NotYetReleased => return Ok(MergeBackStart::Waiting),
                LandedReleaseStatus::Refused { reason } => {
                    let (refusal, error) = release_refusal(reason);
                    if !queries::transition_merge_back(
                        &mut conn,
                        &ticket.id,
                        stage.stage_number,
                        record.attempt_id,
                        MergeBackState::Pending,
                        MergeBackState::FailedPreserved,
                        queries::TransitionEvidence {
                            evidence: None,
                            refusal: Some(refusal),
                        },
                    )
                    .await?
                    {
                        return Err(TicketError::LaunchAmbiguous);
                    }
                    return Err(error);
                }
                LandedReleaseStatus::Released => {
                    match direct_merge_eligible(&mut conn, context, project, &current, &mut record).await? {
                        Some(location) => direct_location = Some(location),
                        None => return Ok(MergeBackStart::Verified),
                    }
                }
            }
        }
        let approval = queries::get_approval(&conn, &ticket.id, stage.stage_number).await?;
        let takeoff = queries::get_takeoff(&conn, &ticket.id, stage.stage_number).await?;
        let prepared = project
            .prepare_merge_back_worktree(PrepareMergeBackWorktreeInput {
                project_id: ticket.project_id.0.clone(),
                ticket_id: ticket.id.0.clone(),
                stage_number: stage.stage_number,
                attempt_id: record.attempt_id,
                worktree_id: record.worktree_id.ok_or(TicketError::LaunchAmbiguous)?,
                managed_parent: record.managed_parent.clone(),
                destination_override: if record.destination_pinned {
                    record.destination.clone()
                } else {
                    approval.and_then(|a| a.destination_override)
                },
                recorded_takeoff_branch: takeoff.and_then(|r| r.branch),
                location: direct_location.clone(),
                pinned_destination_tip: direct_location.as_ref().and(record.destination_tip.clone()),
                pinned_phase_tip: direct_location.as_ref().and(record.phase_ref_oid.clone()),
            })
            .await;
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                let refusal = match &error {
                    ProjectError::BranchDirty => Some(MergeBackRefusal::CheckoutDirty),
                    ProjectError::Workspace(source)
                        if matches!(source.as_ref(), WorkspaceError::MergeBackOverrideMissing) =>
                    {
                        Some(MergeBackRefusal::OverrideMissing)
                    }
                    _ => None,
                };
                if let Some(refusal) = refusal {
                    super::merge_back_terminal::cleanup_attempt(project, &current, &record, None).await?;
                    if !queries::transition_merge_back(
                        &mut conn,
                        &ticket.id,
                        stage.stage_number,
                        record.attempt_id,
                        MergeBackState::Pending,
                        MergeBackState::FailedPreserved,
                        queries::TransitionEvidence {
                            evidence: None,
                            refusal: Some(refusal),
                        },
                    )
                    .await?
                    {
                        return Err(TicketError::LaunchAmbiguous);
                    }
                }
                return Err(TicketError::ProjectValidation(Box::new(error)));
            }
        };
        let path = prepared
            .worktree_path
            .to_str()
            .ok_or(TicketError::LaunchAmbiguous)?;
        let parent = prepared
            .managed_parent
            .to_str()
            .ok_or(TicketError::LaunchAmbiguous)?;
        if !queries::persist_prepare_result(
            &mut conn,
            &ticket.id,
            stage.stage_number,
            record.attempt_id,
            &MergeBackPreparation {
                worktree_path: path,
                managed_parent: parent,
                destination: &prepared.destination,
                destination_tip: &prepared.destination_tip,
                phase_ref_oid: &prepared.phase_ref_oid,
            },
        )
        .await?
        {
            return Err(TicketError::LaunchAmbiguous);
        }
        record = queries::get_merge_back(&conn, &ticket.id, stage.stage_number)
            .await?
            .ok_or(TicketError::LaunchAmbiguous)?;
    }
    let flow_id = if record.state == MergeBackState::Pending {
        let flow = FlowId(Uuid::new_v4());
        if !queries::claim_merge_back_flow(&mut conn, &ticket.id, stage.stage_number, record.attempt_id, flow).await? {
            return Err(TicketError::LaunchAmbiguous);
        }
        flow
    } else if record.state == MergeBackState::Running {
        record.flow_id.ok_or(TicketError::LaunchAmbiguous)?
    } else {
        return Err(TicketError::LaunchBusy);
    };
    let path = record
        .worktree_path
        .as_ref()
        .ok_or(TicketError::LaunchAmbiguous)?;
    match dispatch_get_flow(context, GetFlowInput { flow_id }).await {
        Ok(_) => {}
        Err(FlowError::DefinitionNotFound) => {
            let mut config = config.clone();
            if config.provider.is_empty() {
                let preferred = current.entries.iter().find_map(|entry| {
                    if entry.stage_number != stage.stage_number {
                        return None;
                    }
                    let SequenceDefinition::Stage { stage } = &entry.definition else {
                        return None;
                    };
                    match &stage.child {
                        ChildSource::Agent { config } => Some(config.provider.clone()),
                        ChildSource::Interactive { config } => Some(config.provider.clone()),
                        _ => None,
                    }
                });
                config.provider =
                    super::interactive_node::resolve_sonya_provider(context, &ticket.project_id, preferred)
                        .await
                        .map_err(|_| TicketError::LaunchAmbiguous)?
                        .ok_or(TicketError::LaunchAmbiguous)?;
            }
            let values = json!({"stage_identity": stage, "attempt_id": record.attempt_id,
            "phase_ref": (["yach/", ticket.id.0.as_str(), "/", &stage.stage_number.to_string()].concat()),
            "destination_branch": record.destination, "destination_tip": record.destination_tip, "worktree_path": path});
            let project_name = super::interactive_node::project_name(context, &ticket.project_id.0).await?;
            let phase_subject = current
                .entries
                .iter()
                .find_map(|entry| match &entry.definition {
                    SequenceDefinition::Stage { stage: definition } if entry.stage_number == stage.stage_number => {
                        match &definition.child {
                            ChildSource::Interactive { config: phase } if phase.provider == config.provider => {
                                phase.subject.clone()
                            }
                            ChildSource::Agent { config: phase }
                                if phase.provider == config.provider && !phase.agent.is_empty() =>
                            {
                                Some(CapabilitySubject::Agent(phase.agent.clone()))
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                });
            let mut flow = compose_merge_back(flow_id, &config, path, values, phase_subject)?;
            flow.name = ticket.session_name(&project_name, crate::labels::ticket::MERGE_BACK_RECOVERY_SESSION);
            let root =
                HandedOverProjectRoot::new(path).map_err(|e| TicketError::ProjectValidation(Box::new(e.into())))?;
            project
                .save_workspace_intent(SaveWorkspaceIntentInput {
                    intent: ProjectWorkspaceIntent {
                        flow_id,
                        project_id: Some(ticket.project_id.clone()),
                        source: WorkspaceIntentSource::UserFolder { root },
                        scope: None,
                        agent_identity: Some(WorkspaceAgentIdentity {
                            provider: config.provider.clone(),
                            agent: config.agent.clone(),
                        }),
                        team: None,
                        cancel_mode: WorkspaceCancelMode::Discard,
                        owner: None,
                        controller: None,
                        review_parent: None,
                        phase_branch: None,
                    },
                    if_absent: false,
                })
                .await
                .map_err(|e| TicketError::ProjectValidation(Box::new(e)))?;
            dispatch_create_flow(context, CreateFlowInput { flow })
                .await
                .map_err(TicketStorageError::from)?;
        }
        Err(error) => return Err(TicketStorageError::from(error).into()),
    }
    let execution = super::launch::start_child(context, flow_id).await?;
    if !queries::record_execution(
        &mut conn,
        &ticket.id,
        stage.stage_number,
        record.attempt_id,
        flow_id,
        execution,
    )
    .await?
    {
        return Err(TicketError::LaunchAmbiguous);
    }
    Ok(MergeBackStart::Flow)
}

/// Preserve the release refusal in attempt evidence and the caller's typed error.
pub(super) fn release_refusal(reason: LandedReleaseRefusal) -> (MergeBackRefusal, TicketError) {
    match reason {
        LandedReleaseRefusal::IdentityMismatch => (
            MergeBackRefusal::ReleaseIdentityMismatch,
            TicketError::ProjectValidation(Box::new(WorkspaceError::CommitBackIdentityMismatch.into())),
        ),
        LandedReleaseRefusal::IntentMissing => (
            MergeBackRefusal::ReleaseIntentMissing,
            TicketError::ProjectValidation(Box::new(WorkspaceError::IntentNotFound.into())),
        ),
        LandedReleaseRefusal::PhaseTipMoved => {
            (MergeBackRefusal::ReleasePhaseTipMoved, TicketError::PhaseRefOidMismatch)
        }
    }
}

/// Pin the merge location before applying, then return a conflict location for recovery.
async fn direct_merge_eligible(
    conn: &mut turso::Connection,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    record: &mut MergeBackRecord,
) -> Result<Option<DirectMergeLocation>, TicketError> {
    let worktree_id = record.worktree_id.ok_or(TicketError::LaunchAmbiguous)?;
    let location = if let Some(path) = &record.worktree_path {
        DirectMergeLocation {
            worktree_id,
            managed_parent: record
                .managed_parent
                .clone()
                .ok_or(TicketError::LaunchAmbiguous)?,
            worktree_path: path.clone(),
        }
    } else {
        let approval = queries::get_approval(conn, &ticket.id, record.stage_number).await?;
        let takeoff = queries::get_takeoff(conn, &ticket.id, record.stage_number).await?;
        let prepared = project
            .prepare_direct_merge_location(PrepareDirectMergeLocationInput {
                project_id: ticket.project_id.0.clone(),
                ticket_id: ticket.id.0.clone(),
                stage_number: record.stage_number,
                worktree_id,
                destination: record.destination.clone().unwrap_or_default(),
                destination_override: approval.and_then(|value| value.destination_override),
                recorded_takeoff_branch: takeoff.and_then(|value| value.branch),
            })
            .await;
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                let refusal = match &error {
                    ProjectError::BranchDirty => Some(MergeBackRefusal::CheckoutDirty),
                    ProjectError::Workspace(source)
                        if matches!(source.as_ref(), WorkspaceError::MergeBackOverrideMissing) =>
                    {
                        Some(MergeBackRefusal::OverrideMissing)
                    }
                    _ => None,
                };
                if let Some(refusal) = refusal
                    && !queries::transition_merge_back(
                        conn,
                        &ticket.id,
                        record.stage_number,
                        record.attempt_id,
                        MergeBackState::Pending,
                        MergeBackState::FailedPreserved,
                        queries::TransitionEvidence {
                            evidence: None,
                            refusal: Some(refusal),
                        },
                    )
                    .await?
                {
                    return Err(TicketError::LaunchAmbiguous);
                }
                return Err(TicketError::ProjectValidation(Box::new(error)));
            }
        };
        let persistence = async {
            let path = prepared
                .location
                .worktree_path
                .to_str()
                .ok_or(TicketError::LaunchAmbiguous)?;
            let parent = prepared
                .location
                .managed_parent
                .to_str()
                .ok_or(TicketError::LaunchAmbiguous)?;
            if !queries::persist_prepare_result(
                conn,
                &ticket.id,
                record.stage_number,
                record.attempt_id,
                &MergeBackPreparation {
                    worktree_path: path,
                    managed_parent: parent,
                    destination: &prepared.destination,
                    destination_tip: &prepared.destination_tip,
                    phase_ref_oid: &prepared.phase_ref_oid,
                },
            )
            .await?
            {
                return Err(TicketError::LaunchAmbiguous);
            }
            Ok(())
        }
        .await;
        if let Err(error) = persistence {
            if prepared.created {
                project
                    .rollback_unpinned_merge_location(RollbackUnpinnedMergeLocationInput {
                        project_id: ticket.project_id.0.clone(),
                        location: prepared.location.clone(),
                    })
                    .await
                    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
            }
            return Err(error);
        }
        *record = queries::get_merge_back(conn, &ticket.id, record.stage_number)
            .await?
            .ok_or(TicketError::LaunchAmbiguous)?;
        prepared.location
    };
    let destination = record
        .destination
        .clone()
        .ok_or(TicketError::LaunchAmbiguous)?;
    let phase = ["yach/", ticket.id.0.as_str(), "/", &record.stage_number.to_string()].concat();
    let message = match Actor::marked_workbook_message(context, ticket).await {
        Ok(message) => message,
        Err(_) => {
            tracing::warn!(ticket_id = %ticket.id.0, "Could not resolve workbook message for direct merge");
            None
        }
    };
    let started = Instant::now();
    tracing::debug!(ticket_id = %ticket.id.0, attempt_id = %record.attempt_id, "Starting direct merge-back");
    let result = project
        .apply_direct_merge(ApplyDirectMergeInput {
            project_id: ticket.project_id.0.clone(),
            location: location.clone(),
            destination,
            phase,
            destination_tip: record
                .destination_tip
                .clone()
                .ok_or(TicketError::LaunchAmbiguous)?,
            phase_tip: record
                .phase_ref_oid
                .clone()
                .ok_or(TicketError::LaunchAmbiguous)?,
            message,
        })
        .await;
    tracing::debug!(ticket_id = %ticket.id.0, attempt_id = %record.attempt_id, elapsed_ms = started.elapsed().as_millis(), request_ok = result.is_ok(), "Direct merge-back returned");
    let result = result.map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
    match result.result {
        DirectMergeResult::Merged { tip, .. } | DirectMergeResult::UpToDate { tip, .. } => {
            if !queries::record_verified_result(
                conn,
                &ticket.id,
                record.stage_number,
                record.attempt_id,
                MergeBackState::Pending,
                &tip,
                None,
            )
            .await?
            {
                return Err(TicketError::LaunchAmbiguous);
            }
            let verified = queries::get_merge_back(conn, &ticket.id, record.stage_number)
                .await?
                .ok_or(TicketError::LaunchAmbiguous)?;
            super::merge_back_terminal::finish_verified(conn, context, project, ticket, verified).await?;
            Ok(None)
        }
        DirectMergeResult::Conflict {
            location,
            destination_tip,
            phase_tip,
        } => {
            if record.destination_tip.as_deref() != Some(destination_tip.as_str())
                || record.phase_ref_oid.as_deref() != Some(phase_tip.as_str())
            {
                return Err(TicketError::LaunchAmbiguous);
            }
            Ok(Some(location))
        }
        DirectMergeResult::Refused { refusal, .. } => {
            let refusal = match refusal {
                DirectMergeRefusal::CheckoutDirty => MergeBackRefusal::CheckoutDirty,
                DirectMergeRefusal::Unsafe => MergeBackRefusal::DirectMergeUnsafe,
                DirectMergeRefusal::RefMoved => MergeBackRefusal::DirectMergeRefMoved,
                DirectMergeRefusal::StateUnknown => MergeBackRefusal::DirectMergeStateUnknown,
            };
            if !queries::transition_merge_back(
                conn,
                &ticket.id,
                record.stage_number,
                record.attempt_id,
                MergeBackState::Pending,
                MergeBackState::FailedPreserved,
                queries::TransitionEvidence {
                    evidence: None,
                    refusal: Some(refusal),
                },
            )
            .await?
            {
                return Err(TicketError::LaunchAmbiguous);
            }
            Err(TicketError::LaunchBusy)
        }
    }
}

/// Compose the recovery tree with one shared, already prepared worktree.
pub(super) fn compose_merge_back(
    flow_id: FlowId,
    config: &MergeBackConfig,
    worktree: &Path,
    context: Value,
    phase_subject: Option<CapabilitySubject>,
) -> Result<FlowDefinition, TicketError> {
    let cwd = worktree.to_str().ok_or(TicketError::LaunchAmbiguous)?;
    let shell = json!({
        "interpreter": config.interpreter,
        "commands": config.commands,
        "cwd": cwd,
    });
    let leaf = |kind, configuration| {
        single_node(flow_id, kind, configuration, RuntimeConstraints::default(), false)
            .graph
            .root
    };
    let mut flow = single_node(
        flow_id,
        "ShellNode",
        shell.clone(),
        RuntimeConstraints::default(),
        false,
    );
    let defaults = context.as_object().ok_or(TicketError::LaunchAmbiguous)?;
    let bindings: Vec<_> = defaults
        .keys()
        .map(|key| BlackboardBinding {
            name: key.clone(),
            key: key.clone(),
        })
        .collect();
    let interactive = InteractiveConfig {
        new_chat: None,
        provider: config.provider.clone(),
        subject: if config.agent.is_empty() {
            phase_subject
        } else {
            Some({
                if config.team_leader {
                    CapabilitySubject::Team(config.agent.clone())
                } else {
                    CapabilitySubject::Agent(config.agent.clone())
                }
            })
        },
        tooling: Default::default(),
        response_id: None,
    };
    let recovery = |automated| -> Result<GraphNode, TicketError> {
        let mut session = leaf(
            "YachMergeBackSession",
            serde_json::to_value(super::merge_back_node::RecoverySessionConfig {
                interactive: interactive.clone(),
                config_overrides: config.config_overrides.clone(),
                automated,
            })?,
        );
        if let GraphNode::Leaf { node } = &mut session {
            node.inputs = bindings.clone();
        }
        Ok(session)
    };
    flow.graph.root = GraphNode::Selector {
        children: vec![
            leaf("ShellNode", shell.clone()),
            GraphNode::Sequence {
                children: vec![
                    GraphNode::AlwaysSucceed {
                        child: Box::new(recovery(true)?),
                    },
                    GraphNode::Selector {
                        children: vec![leaf("ShellNode", shell), recovery(false)?],
                    },
                ],
            },
        ],
    };
    flow.blackboard_defaults = context;
    Ok(flow)
}
