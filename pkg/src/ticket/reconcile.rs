use std::path::Path;
use std::sync::Arc;

use aves::bus::BusRpcContext;
use aves::flow::FlowError;
use tokio::sync::mpsc;

use crate::gate::{GateError, GateSudoService};
use crate::project::{ProjectError, ProjectSudoService};

use super::completion::{SequenceEvent, record_snapshot};
use super::domain::TicketSudoService;
use super::launch::{LaunchRecovery, adopt_child, recover_child};
use super::messages::TicketBroadcast;
use super::messages::{
    GetTicketInput, LaunchCurrentStageInput, RecoverMissingStageInput, dispatch_get_ticket,
    dispatch_launch_current_stage,
};
use super::storage_error::TicketStorageError;
use super::types::{EntryStatus, StageIdentity, Ticket, TicketError, TicketState};

/// Services used to reconcile child execution and gate state.
pub(super) struct Services {
    pub(super) service: Arc<dyn TicketSudoService>,
    pub(super) gate: Arc<dyn GateSudoService>,
    pub(super) project: Arc<dyn ProjectSudoService>,
}

/// Recover each claimed child by its unique flow before any possible redispatch.
pub(super) async fn reconcile(
    config_dir: &Path,
    context: &BusRpcContext,
    services: Services,
    sender: &mpsc::Sender<SequenceEvent>,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
    tickets: Vec<Ticket>,
    startup: bool,
) -> Result<(), TicketError> {
    let Services { service, gate, project } = services;
    for effect in super::opening_effects::pending(config_dir).await? {
        let result: Result<(), TicketError> = async {
            let ticket = tickets
                .iter()
                .find(|ticket| ticket.id == effect.ticket_id)
                .ok_or(TicketError::NotFound)?;
            if super::opening_effect::process(config_dir, project.as_ref(), &ticket.project_id.0, &effect).await? {
                let _ = broadcasts
                    .send(TicketBroadcast::TicketChanged {
                        ticket_id: ticket.id.clone(),
                    })
                    .await;
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            if global_failure(&error) {
                return Err(error);
            }
            tracing::warn!(ticket_id = %effect.ticket_id.0, ?error, "ticket opening effect reconciliation failed");
            let _ = broadcasts
                .send(TicketBroadcast::TicketChanged {
                    ticket_id: effect.ticket_id.clone(),
                })
                .await;
        }
    }
    for ticket in tickets {
        let result: Result<(), TicketError> = async {
            if ticket.state != TicketState::Active {
                return Ok(());
            }
            let Some(entry) = ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == ticket.current_stage)
            else {
                return Ok(());
            };
            let Some(flow_id) = entry.child_flow_id else {
                if super::settle::decline_unstarted(config_dir, gate.as_ref(), &ticket, false).await? {
                    let _ = broadcasts
                        .send(TicketBroadcast::TicketChanged {
                            ticket_id: ticket.id.clone(),
                        })
                        .await;
                }
                if entry.stage_number > 1 && entry.status == EntryStatus::Upcoming {
                    let current = dispatch_get_ticket(
                        context,
                        GetTicketInput {
                            ticket_id: ticket.id.clone(),
                        },
                    )
                    .await?
                    .ticket;
                    if current.state == TicketState::Active {
                        dispatch_launch_current_stage(
                            context,
                            LaunchCurrentStageInput {
                                ticket_id: ticket.id.clone(),
                            },
                        )
                        .await?;
                    }
                }
                return Ok(());
            };
            let stage = StageIdentity {
                ticket_id: ticket.id.clone(),
                stage_number: entry.stage_number,
            };
            let settle_claim = if let Some(execution_id) = entry.execution_id {
                super::settle::claim(config_dir, &ticket, entry, flow_id, execution_id).await?
            } else {
                None
            };
            match recover_child(context, flow_id).await? {
                LaunchRecovery::Active(detail) => {
                    if let Some((decision_id, state)) = &settle_claim {
                        let execution_id = entry.execution_id.ok_or(TicketError::LaunchAmbiguous)?;
                        if detail.execution.execution_id != execution_id {
                            return Err(TicketError::LaunchAmbiguous);
                        }
                        if startup {
                            super::settle::recover(
                                config_dir,
                                super::settle::RunFacts {
                                    ticket: &ticket,
                                    entry,
                                    run: super::engine::StageRun {
                                        stage_number: entry.stage_number,
                                        flow_id,
                                        execution_id,
                                    },
                                },
                                (decision_id, state),
                                false,
                                broadcasts,
                            )
                            .await?;
                        }
                    }
                    if entry.execution_id.is_none() {
                        adopt_child(config_dir, &stage, flow_id, detail.execution.execution_id).await?;
                        let _ = broadcasts
                            .send(TicketBroadcast::TicketChanged {
                                ticket_id: ticket.id.clone(),
                            })
                            .await;
                    }
                }
                LaunchRecovery::Terminal(detail) => {
                    if entry
                        .execution_id
                        .is_some_and(|execution_id| execution_id != detail.execution.execution_id)
                    {
                        return Err(TicketError::LaunchAmbiguous);
                    }
                    if entry.execution_id.is_none() {
                        adopt_child(config_dir, &stage, flow_id, detail.execution.execution_id).await?;
                        let _ = broadcasts
                            .send(TicketBroadcast::TicketChanged {
                                ticket_id: ticket.id.clone(),
                            })
                            .await;
                    }
                    record_snapshot(config_dir, sender, detail.execution, true).await?;
                }
                LaunchRecovery::Absent if settle_claim.is_some() => {
                    let execution_id = entry.execution_id.ok_or(TicketError::LaunchAmbiguous)?;
                    if let Some((decision_id, state)) = &settle_claim {
                        super::settle::recover(
                            config_dir,
                            super::settle::RunFacts {
                                ticket: &ticket,
                                entry,
                                run: super::engine::StageRun {
                                    stage_number: entry.stage_number,
                                    flow_id,
                                    execution_id,
                                },
                            },
                            (decision_id, state),
                            true,
                            broadcasts,
                        )
                        .await?;
                    }
                    return Ok(());
                }
                LaunchRecovery::Absent if entry.status == EntryStatus::Upcoming => {
                    if startup && super::settle::decline_unstarted(config_dir, gate.as_ref(), &ticket, true).await? {
                        let _ = broadcasts
                            .send(TicketBroadcast::TicketChanged {
                                ticket_id: ticket.id.clone(),
                            })
                            .await;
                    }
                    let current = dispatch_get_ticket(
                        context,
                        GetTicketInput {
                            ticket_id: ticket.id.clone(),
                        },
                    )
                    .await?
                    .ticket;
                    if current.state == TicketState::Active {
                        dispatch_launch_current_stage(
                            context,
                            LaunchCurrentStageInput {
                                ticket_id: ticket.id.clone(),
                            },
                        )
                        .await?;
                    }
                }
                LaunchRecovery::Absent if entry.status == EntryStatus::Running => {
                    let execution_id = entry.execution_id.ok_or(TicketError::LaunchAmbiguous)?;
                    if super::settle::claim_missing_decision(
                        config_dir,
                        gate.as_ref(),
                        &ticket,
                        entry,
                        flow_id,
                        execution_id,
                        broadcasts,
                    )
                    .await?
                    {
                        return Ok(());
                    }
                    service
                        .recover_missing_stage(RecoverMissingStageInput {
                            ticket_id: ticket.id.clone(),
                            stage_number: entry.stage_number,
                            flow_id,
                            execution_id,
                        })
                        .await?;
                }
                LaunchRecovery::Absent if entry.status == EntryStatus::LaunchFailed && entry.execution_id.is_none() => {
                    return Ok(());
                }
                LaunchRecovery::Absent => return Err(TicketError::LaunchAmbiguous),
            }
            let _ = sender
                .send(SequenceEvent::Decision {
                    ticket_id: ticket.id.0.clone(),
                    stage_number: entry.stage_number,
                })
                .await;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            if global_failure(&error) {
                return Err(error);
            }
            tracing::warn!(ticket_id = %ticket.id.0, ?error, "ticket reconciliation failed");
            let _ = broadcasts
                .send(TicketBroadcast::TicketChanged {
                    ticket_id: ticket.id.clone(),
                })
                .await;
        }
    }
    Ok(())
}

/// Preserve shared storage and service setup failures at the startup boundary.
fn global_failure(error: &TicketError) -> bool {
    match error {
        TicketError::Database(_)
        | TicketError::Query(_)
        | TicketError::DispatchContext(_)
        | TicketError::Auth(_)
        | TicketError::ChannelSend { .. }
        | TicketError::ChannelRecv { .. }
        | TicketError::UnexpectedResponse { .. } => true,
        TicketError::Session(error) => match error.as_ref() {
            TicketStorageError::Database(_) | TicketStorageError::Query(_) | TicketStorageError::Config(_) => true,
            TicketStorageError::Flow(error) => matches!(
                error,
                FlowError::EmptyDataRoot
                    | FlowError::RuntimeNotStarted
                    | FlowError::RequestChannelClosed
                    | FlowError::ResponseUnavailable
                    | FlowError::ChannelSend { .. }
                    | FlowError::ChannelRecv { .. }
                    | FlowError::Database(_)
                    | FlowError::Persistence(_)
                    | FlowError::DispatchContext(_)
                    | FlowError::Auth(_)
                    | FlowError::UnexpectedResponse { .. }
            ),
            TicketStorageError::Project(error) => matches!(
                error,
                ProjectError::Database(_)
                    | ProjectError::Query(_)
                    | ProjectError::DispatchContext(_)
                    | ProjectError::Auth(_)
                    | ProjectError::ChannelSend
                    | ProjectError::ChannelReceive
                    | ProjectError::UnexpectedResponse { .. }
                    | ProjectError::TicketServiceUnavailable
            ),
            _ => false,
        },
        TicketError::Gate(error) => matches!(
            error,
            GateError::Database(_)
                | GateError::Query(_)
                | GateError::DispatchContext(_)
                | GateError::Auth(_)
                | GateError::ChannelSend
                | GateError::ChannelReceive
                | GateError::UnexpectedResponse { .. }
        ),
        TicketError::ProjectValidation(error) => matches!(
            error.as_ref(),
            ProjectError::Database(_)
                | ProjectError::Query(_)
                | ProjectError::DispatchContext(_)
                | ProjectError::Auth(_)
                | ProjectError::ChannelSend
                | ProjectError::ChannelReceive
                | ProjectError::UnexpectedResponse { .. }
                | ProjectError::TicketServiceUnavailable
        ),
        _ => false,
    }
}
