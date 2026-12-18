use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::{
    CreateFlowInput, FlowError, FlowId, FlowNodeId, GetFlowInput, GraphNode, RuntimeConstraints, dispatch_create_flow,
    dispatch_get_flow,
};
use corv::{
    DebateNodeConfig, DebateParticipantSelection, DebateParticipantSession, DebatePolicyCombinator, DebateRole,
    DebateRolePolicy, DebateRoleRule, DebateRoomConfig, DiscussSessionSetup,
};
use uuid::Uuid;

use crate::gate::{
    CombinationMode, DebateBindingLookup, DebateBindingState, DebateBindingView, DebateBindingWrite, DebateBlockReason,
    DebateLaunchState, FrozenMember, FrozenRole, FrozenRoster, GateIdentity, GatePolicySelection, GateSudoService,
    ListRolesInput, QuorumPolicy, ReadDebateBindingInput, ReadGateProgressInput, RecordDebateBindingInput, RoleScope,
    dispatch_list_roles, dispatch_read_gate_progress,
};
use crate::project::workspace::{
    ReviewParent, WorkspaceCancelMode, WorkspaceIntentSource, WorkspaceOwner, WorkspaceOwnerKind,
};
use crate::project::{
    PrepareStageReviewWorkspaceInput, ProjectSudoService, ProjectWorkspaceIntent, SaveWorkspaceIntentInput,
    StageReviewWorkspace,
};

use super::compose::single_node;
use super::debate_node::{GateDebateNodeConfig, KIND};
use super::engine::StageRun;
use super::interactive_node::prepare_review_workspace;
use super::launch::{LaunchRecovery, recover_child, start_child};
use super::storage_error::TicketStorageError;
use super::types::{Ticket, TicketError, TicketState};

pub(super) async fn binding(
    gate: &dyn GateSudoService,
    ticket: &Ticket,
    run: StageRun,
) -> Result<Option<DebateBindingView>, TicketError> {
    Ok(gate
        .read_debate_binding(ReadDebateBindingInput {
            by: DebateBindingLookup::Correlation {
                ticket_id: ticket.id.0.clone(),
                stage_number: run.stage_number,
                execution_id: run.execution_id,
            },
        })
        .await?
        .binding)
}

async fn write(
    gate: &dyn GateSudoService,
    ticket: &Ticket,
    run: StageRun,
    write: DebateBindingWrite,
) -> Result<DebateBindingView, TicketError> {
    Ok(gate
        .record_debate_binding(RecordDebateBindingInput {
            ticket_id: ticket.id.0.clone(),
            stage_number: run.stage_number,
            execution_id: run.execution_id,
            write,
        })
        .await?
        .binding)
}

async fn freeze(
    context: &BusRpcContext,
    ticket: &Ticket,
    run: StageRun,
    policy: &QuorumPolicy,
    project_name: &str,
) -> Result<FrozenRoster, TicketError> {
    let ids: BTreeSet<_> = policy.rules.iter().map(|r| r.role_id.as_str()).collect();
    let mut members = BTreeMap::<GateIdentity, Vec<String>>::new();
    let mut roles = Vec::new();
    for scope in [
        RoleScope::Global,
        RoleScope::Project {
            project_id: ticket.project_id.0.clone(),
        },
    ] {
        for role in dispatch_list_roles(context, ListRolesInput { scope })
            .await
            .map_err(TicketError::Gate)?
            .roles
        {
            if ids.contains(role.id.as_str()) && role.scope == policy.scope {
                roles.push(FrozenRole {
                    role_id: role.id.clone(),
                    scope: role.scope,
                });
                for member in role.members {
                    members.entry(member).or_default().push(role.id.clone());
                }
            }
        }
    }
    let human = policy.scope.human_role_id();
    if ids.contains(human.as_str()) {
        if !roles.iter().any(|r| r.role_id == human) {
            roles.push(FrozenRole {
                role_id: human.clone(),
                scope: policy.scope.clone(),
            });
        }
        let entry = members.entry(GateIdentity::User).or_default();
        if !entry.contains(&human) {
            entry.push(human);
        }
    }
    Ok(FrozenRoster {
        roles,
        members: members
            .into_iter()
            .map(|(identity, role_ids)| {
                let label = match &identity {
                    GateIdentity::User => "user".to_owned(),
                    GateIdentity::Agent { name, .. } => [
                        name.as_str(),
                        project_name,
                        ticket.title.as_str(),
                        &ticket.step_name(run.stage_number),
                        &identity.member_key(),
                    ]
                    .join(" | "),
                };
                FrozenMember {
                    identity,
                    role_ids,
                    label,
                }
            })
            .collect(),
    })
}

fn projection(
    policy: &QuorumPolicy,
    roster: &FrozenRoster,
) -> Option<(DebateRolePolicy, Vec<DebateParticipantSelection>)> {
    let mut roles = Vec::new();
    let mut rules = Vec::new();
    for rule in &policy.rules {
        let includes_user = roster
            .members
            .iter()
            .any(|m| m.identity == GateIdentity::User && m.role_ids.contains(&rule.role_id));
        let eligible = roster
            .members
            .iter()
            .filter(|m| matches!(m.identity, GateIdentity::Agent { .. }) && m.role_ids.contains(&rule.role_id))
            .count()
            + usize::from(includes_user);
        let feasible = rule.required_approvals > 0
            && rule.required_approvals as usize <= eligible
            && roster.roles.iter().any(|r| r.role_id == rule.role_id);
        if !roles.iter().any(|r: &DebateRole| r.name == rule.role_id) {
            roles.push(DebateRole {
                name: rule.role_id.clone(),
                includes_user,
            });
        }
        if !feasible {
            if matches!(policy.mode, CombinationMode::And) {
                return None;
            }
            continue;
        }
        rules.push(DebateRoleRule {
            role: rule.role_id.clone(),
            required: rule.required_approvals,
        });
    }
    let participants: Vec<_> = roster
        .members
        .iter()
        .filter_map(|m| {
            let GateIdentity::Agent { provider, name } = &m.identity else {
                return None;
            };
            let assigned: Vec<_> = m
                .role_ids
                .iter()
                .filter(|id| roles.iter().any(|r| &r.name == *id))
                .cloned()
                .collect();
            (!assigned.is_empty()).then(|| DebateParticipantSelection {
                label: m.label.clone(),
                roles: assigned,
                session: DebateParticipantSession::New {
                    agent_key: provider.clone(),
                    setup: DiscussSessionSetup::Agent { agent_id: name.clone() },
                },
            })
        })
        .collect();
    if participants.is_empty() || rules.is_empty() {
        return None;
    }
    Some((
        DebateRolePolicy {
            roles,
            rules,
            combinator: match policy.mode {
                CombinationMode::And => DebatePolicyCombinator::All,
                CombinationMode::Or => DebatePolicyCombinator::Any,
            },
        },
        participants,
    ))
}

pub(super) async fn dispatch(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    run: StageRun,
    selection: &GatePolicySelection,
) -> Result<(), TicketError> {
    if let GatePolicySelection::Quorum { question, policy, .. } = selection
        && (policy.is_none() || question.as_deref().is_none_or(|q| q.trim().is_empty()))
    {
        let view = match binding(gate, ticket, run).await? {
            Some(view) => view,
            None => {
                write(
                    gate,
                    ticket,
                    run,
                    DebateBindingWrite::Reserve {
                        flow_id: FlowId(Uuid::new_v4()),
                        node_id: Uuid::new_v4().to_string(),
                        roster: FrozenRoster {
                            roles: Vec::new(),
                            members: Vec::new(),
                        },
                    },
                )
                .await?
            }
        };
        if matches!(
            view.state,
            DebateBindingState::Reserved | DebateBindingState::LaunchUnknown
        ) {
            write(
                gate,
                ticket,
                run,
                DebateBindingWrite::Blocked {
                    reason: DebateBlockReason::NoFocusingQuestion,
                },
            )
            .await?;
        }
        return Ok(());
    }
    let GatePolicySelection::Quorum {
        question: Some(question),
        policy: Some(policy),
        ..
    } = selection
    else {
        return Err(TicketError::LaunchAmbiguous);
    };
    let existing = binding(gate, ticket, run).await?;
    let view = if let Some(view) = existing {
        view
    } else {
        let detail = super::read_model::detail(config_dir, context, gate, project, ticket.clone()).await?;
        let roster = freeze(context, ticket, run, policy, &detail.view.project_name).await?;
        let flow_id = FlowId(Uuid::new_v4());
        let node_id = Uuid::new_v4().to_string();
        let view = write(
            gate,
            ticket,
            run,
            DebateBindingWrite::Reserve {
                flow_id,
                node_id,
                roster,
            },
        )
        .await?;
        if view.flow_id != flow_id {
            return Ok(());
        }
        view
    };
    if !matches!(
        view.state,
        DebateBindingState::Reserved | DebateBindingState::LaunchUnknown
    ) {
        return Ok(());
    }
    let Some((agreement, participants)) = projection(policy, &view.roster) else {
        write(
            gate,
            ticket,
            run,
            DebateBindingWrite::Blocked {
                reason: DebateBlockReason::RosterUnsatisfiable,
            },
        )
        .await?;
        return Ok(());
    };
    if !matches!(recover_child(context, view.flow_id).await?, LaunchRecovery::Absent) {
        return Ok(());
    }
    let workspace = prepare_review_workspace(
        project,
        PrepareStageReviewWorkspaceInput {
            project_id: ticket.project_id.0.clone(),
            ticket_id: ticket.id.0.clone(),
            stage_number: run.stage_number,
            flow_id: run.flow_id,
            execution_id: run.execution_id,
        },
    )
    .await?;
    let StageReviewWorkspace::Ready { root_id, .. } = workspace else {
        return Ok(());
    };
    let room = DebateRoomConfig::new(participants.len() as u32, agreement);
    let config = GateDebateNodeConfig {
        ticket_id: ticket.id.0.clone(),
        stage_number: run.stage_number,
        execution_id: run.execution_id,
        node: DebateNodeConfig {
            question: question.clone(),
            room,
            participants,
        },
    };
    let mut flow = single_node(
        view.flow_id,
        KIND,
        serde_json::to_value(config)?,
        RuntimeConstraints::default(),
        false,
    );
    let GraphNode::Leaf { node } = &mut flow.graph.root else {
        return Err(TicketError::LaunchAmbiguous);
    };
    node.id = FlowNodeId(Uuid::parse_str(&view.node_id).map_err(|_| TicketError::LaunchAmbiguous)?);
    let intent = ProjectWorkspaceIntent {
        flow_id: view.flow_id,
        project_id: Some(ticket.project_id.clone()),
        source: WorkspaceIntentSource::RecordedRoot {
            reference: root_id.clone(),
        },
        scope: None,
        agent_identity: None,
        team: None,
        cancel_mode: WorkspaceCancelMode::Discard,
        owner: Some(WorkspaceOwner {
            kind: WorkspaceOwnerKind::GateReview,
            reference: view.flow_id.to_string(),
        }),
        controller: None,
        review_parent: Some(ReviewParent {
            project_id: ticket.project_id.0.clone(),
            flow_id: run.flow_id,
            execution_id: run.execution_id,
            root_id,
        }),
        phase_branch: None,
    };
    write(
        gate,
        ticket,
        run,
        DebateBindingWrite::State {
            state: DebateLaunchState::LaunchUnknown,
        },
    )
    .await?;
    project
        .save_workspace_intent(SaveWorkspaceIntentInput {
            intent,
            if_absent: true,
        })
        .await
        .map_err(|e| TicketError::ProjectValidation(Box::new(e)))?;
    match dispatch_get_flow(context, GetFlowInput { flow_id: view.flow_id }).await {
        Ok(_) => (),
        Err(FlowError::DefinitionNotFound) => {
            dispatch_create_flow(context, CreateFlowInput { flow })
                .await
                .map_err(TicketStorageError::from)?;
        }
        Err(e) => return Err(TicketStorageError::from(e).into()),
    }
    let progress = dispatch_read_gate_progress(
        context,
        ReadGateProgressInput {
            ticket_id: ticket.id.0.clone(),
            stage_number: run.stage_number,
        },
    )
    .await
    .map_err(TicketError::Gate)?
    .progress;
    if progress.is_none_or(|p| p.opening.is_some() || p.execution_id() != Some(run.execution_id)) {
        write(
            gate,
            ticket,
            run,
            DebateBindingWrite::State {
                state: DebateLaunchState::Closed,
            },
        )
        .await?;
        return Ok(());
    }
    if let Err(error) = start_child(context, view.flow_id).await {
        if matches!(error, TicketError::LaunchAmbiguous) {
            return Err(error);
        }
        tracing::warn!(%error, "Debate launch remains unknown");
    }
    Ok(())
}

pub(super) async fn reconcile(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
) -> Result<(), TicketError> {
    if ticket.state != TicketState::Active {
        return Ok(());
    }
    let Some(entry) = ticket
        .entries
        .iter()
        .find(|e| e.stage_number == ticket.current_stage)
    else {
        return Ok(());
    };
    let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id) else {
        return Ok(());
    };
    let run = StageRun {
        stage_number: entry.stage_number,
        flow_id,
        execution_id,
    };
    let Some(view) = binding(gate, ticket, run).await? else {
        return Ok(());
    };
    let progress = dispatch_read_gate_progress(
        context,
        ReadGateProgressInput {
            ticket_id: ticket.id.0.clone(),
            stage_number: run.stage_number,
        },
    )
    .await
    .map_err(TicketError::Gate)?
    .progress;
    if let Some(progress) = progress.filter(|p| p.opening.is_none() && p.execution_id() == Some(execution_id)) {
        if matches!(
            view.state,
            DebateBindingState::Reserved
                | DebateBindingState::LaunchUnknown
                | DebateBindingState::Started
                | DebateBindingState::Bound
                | DebateBindingState::Terminal
        ) && let LaunchRecovery::Terminal(detail) = recover_child(context, view.flow_id).await?
        {
            super::debate_outcome::handle(gate, &detail.execution).await?;
            return Ok(());
        }
        dispatch(config_dir, context, gate, project, ticket, run, &progress.selection).await?;
    }
    Ok(())
}
