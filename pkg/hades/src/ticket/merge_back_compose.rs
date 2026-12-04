//! Composition of the optional merge-back flow.

use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::{
    BlackboardBinding, CreateFlowInput, FlowDefinition, FlowError, FlowExecutionId, FlowId, GetFlowInput, GraphNode,
    RuntimeConstraints, dispatch_create_flow, dispatch_get_flow,
};
use aves::utils::database::connect_database;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::project::workspace::{
    HandedOverProjectRoot, WorkspaceAgentIdentity, WorkspaceCancelMode, WorkspaceIntentSource,
};
use crate::project::{
    PrepareMergeBackWorktreeInput, ProjectError, ProjectSudoService, ProjectWorkspaceIntent, SaveWorkspaceIntentInput,
    WorkspaceError,
};
use crate::utils::database::open_local_db;

use super::compose::single_node;
use super::queries::{self, MergeBackPreparation};
use super::storage_error::TicketStorageError;
use super::types::CapabilitySubject;
use super::types::{
    ChildSource, InteractiveConfig, MergeBackConfig, MergeBackRefusal, MergeBackState, SequenceDefinition,
    StageIdentity, Ticket, TicketError, TicketState,
};

/// Reserve the next attempt, retaining its worktree and any pinned destination.
pub(super) async fn restart_merge_back(
    data_dir: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    stage: &StageIdentity,
    config: &MergeBackConfig,
    replacement: Option<String>,
) -> Result<FlowExecutionId, TicketError> {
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
) -> Result<FlowExecutionId, TicketError> {
    let _launch = MERGE_BACK_LAUNCH.lock().await;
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
    if record.state == MergeBackState::Pending {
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
    Ok(execution)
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
