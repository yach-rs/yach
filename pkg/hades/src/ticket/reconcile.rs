use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use aves::bus::BusRpcContext;
use aves::flow::{FlowError, FlowExecutionStatus, FlowId};
use aves::utils::database::connect_database;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::gate::{GateError, GateSudoService};
use crate::project::delegation::{DelegationPhase, DelegationRecord, read as read_delegation};
use crate::project::{PrepareStageReviewWorkspaceInput, ProjectError, ProjectSudoService, StageReviewWorkspace};
use crate::utils::database::open_local_db;

use super::completion::{SequenceEvent, record_snapshot, record_terminal_completion};
use super::domain::TicketSudoService;
use super::launch::{LaunchRecovery, adopt_child, ensure_remote_workspace_intent, recover_child};
use super::messages::TicketBroadcast;
use super::messages::{
    GetTicketInput, LaunchCurrentStageInput, RecoverMissingStageInput, dispatch_get_ticket,
    dispatch_launch_current_stage,
};
use super::storage_error::TicketStorageError;
use super::types::{EntryStatus, StageIdentity, Ticket, TicketEntry, TicketError, TicketState};

const GET_STAGE_DELEGATION: &str = include_str!("queries/get_stage_delegation.sql");

pub(super) async fn stage_delegation(
    config_dir: &Path,
    ticket: &Ticket,
    stage: u32,
) -> Result<Option<Uuid>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(GET_STAGE_DELEGATION, (ticket.id.0.as_str(), i64::from(stage)))
        .await?;
    let row = rows.next().await?.ok_or(TicketError::StageNumberInvalid)?;
    row.get::<Option<String>>(0)?
        .map(|id| Uuid::parse_str(&id).map_err(|_| TicketError::LaunchAmbiguous))
        .transpose()
}

/// Services used to reconcile child execution and gate state.
pub(super) struct Services {
    pub(super) service: Arc<dyn TicketSudoService>,
    pub(super) gate: Arc<dyn GateSudoService>,
    pub(super) project: Arc<dyn ProjectSudoService>,
}

struct EventSenders<'a> {
    sequence: &'a mpsc::Sender<SequenceEvent>,
    broadcasts: &'a mpsc::Sender<TicketBroadcast>,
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
    reconcile_with_recovery(
        config_dir,
        context,
        services,
        EventSenders {
            sequence: sender,
            broadcasts,
        },
        tickets,
        startup,
        |flow_id| recover_child(context, flow_id),
    )
    .await
}

async fn reconcile_with_recovery<F, Fut>(
    config_dir: &Path,
    context: &BusRpcContext,
    services: Services,
    senders: EventSenders<'_>,
    tickets: Vec<Ticket>,
    startup: bool,
    recover: F,
) -> Result<(), TicketError>
where
    F: Fn(FlowId) -> Fut,
    Fut: Future<Output = Result<LaunchRecovery, TicketError>>,
{
    let Services { service, gate, project } = services;
    let EventSenders {
        sequence: sender,
        broadcasts,
    } = senders;
    for ticket in tickets {
        let result: Result<(), TicketError> = async {
            if startup
                && ticket.entries.iter().any(|entry| {
                    matches!(&entry.definition, super::types::SequenceDefinition::Stage { stage }
                        if stage.merge_back.as_ref().is_some_and(|config| config.enabled))
                })
            {
                let database = open_local_db(config_dir).await?;
                let connection = connect_database(&database).await?;
                for entry in &ticket.entries {
                    let Some(record) =
                        super::queries::get_merge_back(&connection, &ticket.id, entry.stage_number).await?
                    else {
                        continue;
                    };
                    if let (Some(flow), Some(execution)) = (record.flow_id, record.execution_id) {
                        super::merge_back_terminal::handle_terminal(
                            config_dir,
                            context,
                            project.as_ref(),
                            &ticket,
                            flow,
                            execution,
                        )
                        .await?;
                    }
                    if ticket.state == TicketState::Active
                        && record.execution_id.is_none()
                        && matches!(
                            record.state,
                            super::types::MergeBackState::Pending | super::types::MergeBackState::Running
                        )
                        && let super::types::SequenceDefinition::Stage { stage } = &entry.definition
                        && let Some(config) = stage.merge_back.as_ref().filter(|config| config.enabled)
                    {
                        let identity = StageIdentity {
                            ticket_id: ticket.id.clone(),
                            stage_number: entry.stage_number,
                        };
                        super::merge_back_compose::recover_merge_back(
                            config_dir,
                            context,
                            project.as_ref(),
                            &ticket,
                            &identity,
                            config,
                        )
                        .await?;
                    }
                }
            }
            if matches!(ticket.state, TicketState::Closed { .. }) {
                return Ok(());
            }
            // Cancelling tickets are recovered but never dispatch a new child or gate decision.
            let cancelling = matches!(ticket.state, TicketState::Cancelling { .. });
            if !cancelling {
                super::review::reconcile_started(config_dir, context, gate.as_ref(), project.as_ref(), &ticket).await?;
            }
            let Some(entry) = ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == ticket.current_stage)
            else {
                return Ok(());
            };
            if let Some(id) = stage_delegation(config_dir, &ticket, entry.stage_number).await? {
                let Some(record) = read_delegation(config_dir, id)
                    .await
                    .map_err(|_| TicketError::LaunchAmbiguous)?
                else {
                    if !cancelling {
                        dispatch_launch_current_stage(
                            context,
                            LaunchCurrentStageInput {
                                ticket_id: ticket.id.clone(),
                            },
                        )
                        .await?;
                    }
                    return Ok(());
                };
                reconcile_remote(
                    config_dir,
                    context,
                    project.as_ref(),
                    sender,
                    (&ticket, entry),
                    record,
                    cancelling,
                )
                .await?;
                return Ok(());
            }
            let Some(flow_id) = entry.child_flow_id else {
                if cancelling {
                    // Wake the sequence worker for this stage; it has no child to settle, so it is a no-launch pass.
                    let _ = sender
                        .send(SequenceEvent::Decision {
                            ticket_id: ticket.id.0.clone(),
                            stage_number: entry.stage_number,
                        })
                        .await;
                    return Ok(());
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
            match recover(flow_id).await? {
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
                    if !cancelling
                        && super::settle::claim_missing_decision(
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
                    if !cancelling {
                        service
                            .recover_missing_stage(RecoverMissingStageInput {
                                ticket_id: ticket.id.clone(),
                                stage_number: entry.stage_number,
                                flow_id,
                                execution_id,
                            })
                            .await?;
                    }
                }
                LaunchRecovery::Absent
                    if !cancelling && entry.status == EntryStatus::LaunchFailed && entry.execution_id.is_none() =>
                {
                    return Ok(());
                }
                LaunchRecovery::Absent
                    if cancelling && entry.status == EntryStatus::LaunchFailed && entry.execution_id.is_none() => {}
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

/// Recover a delegated run and wake the normal sequence only after real terminal evidence is ready.
async fn reconcile_remote(
    config_dir: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    sender: &mpsc::Sender<SequenceEvent>,
    (ticket, entry): (&Ticket, &TicketEntry),
    record: DelegationRecord,
    cancelling: bool,
) -> Result<(), TicketError> {
    let flow_id = record.manifest.flow_id;
    if record.manifest.project_id != ticket.project_id.0
        || entry.child_flow_id != Some(flow_id)
        || entry
            .execution_id
            .is_some_and(|execution| Some(execution) != record.execution_id)
    {
        return Err(TicketError::LaunchAmbiguous);
    }
    match record.phase {
        DelegationPhase::Prepared | DelegationPhase::StartAttempted if !cancelling => {
            dispatch_launch_current_stage(
                context,
                LaunchCurrentStageInput {
                    ticket_id: ticket.id.clone(),
                },
            )
            .await?;
        }
        DelegationPhase::Running | DelegationPhase::Finished | DelegationPhase::Landed => {
            let execution_id = record.execution_id.ok_or(TicketError::LaunchAmbiguous)?;
            if entry.execution_id.is_none() {
                let stage = StageIdentity {
                    ticket_id: ticket.id.clone(),
                    stage_number: entry.stage_number,
                };
                adopt_child(config_dir, &stage, flow_id, execution_id).await?;
            }
            if matches!(record.phase, DelegationPhase::Finished | DelegationPhase::Landed) {
                ensure_remote_workspace_intent(project, ticket, entry, flow_id, &record.manifest.base_commit).await?;
                let workspace = project
                    .prepare_stage_review_workspace(PrepareStageReviewWorkspaceInput {
                        project_id: ticket.project_id.0.clone(),
                        ticket_id: ticket.id.0.clone(),
                        stage_number: entry.stage_number,
                        flow_id,
                        execution_id,
                    })
                    .await
                    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
                    .workspace;
                let StageReviewWorkspace::Ready {
                    flow_id: actual_flow,
                    execution_id: actual_execution,
                    status,
                    correlations,
                    ..
                } = workspace
                else {
                    return Ok(());
                };
                if actual_flow != flow_id
                    || actual_execution != execution_id
                    || !matches!(
                        status,
                        FlowExecutionStatus::Succeeded | FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted
                    )
                    || correlations
                        .iter()
                        .any(|item| item.flow_id != flow_id || item.flow_execution_id != execution_id)
                {
                    return Err(TicketError::LaunchAmbiguous);
                }
                record_terminal_completion(config_dir, flow_id, execution_id, &status).await?;
                let _ = sender
                    .send(SequenceEvent::Decision {
                        ticket_id: ticket.id.0.clone(),
                        stage_number: entry.stage_number,
                    })
                    .await;
            }
        }
        _ => {}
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::flow::{FlowExecutionId, FlowId};
    use aves::utils::database::connect_database;
    use aves::utils::test_support::MockBus;
    use tempfile::tempdir;
    use tokio::sync::mpsc;
    use uuid::Uuid;

    use super::super::completion::SequenceEvent;
    use super::super::messages::TicketBroadcast;
    use super::super::types::{
        ChildSource, CloseReason, EntryStatus, ProjectId, SequenceDefinition, Ticket, TicketEntry, TicketId,
        TicketState,
    };
    use super::{EventSenders, LaunchRecovery, Services, reconcile, reconcile_with_recovery};
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;

    /// Services whose receivers are dropped: any Ticket or Gate call made on these paths would fail.
    fn services() -> Services {
        Services {
            service: super::super::unavailable_test_service(),
            gate: crate::gate::unavailable_test_service(),
            project: crate::project::unavailable_test_service(),
        }
    }

    /// A single-stage ticket whose current stage has no child flow yet.
    fn unstarted_ticket(state: TicketState) -> Ticket {
        let flow_id = FlowId(Uuid::new_v4());
        let entry = TicketEntry {
            stage_number: 1,
            definition: SequenceDefinition::Publication {
                child: Box::new(ChildSource::Referenced { flow_id }),
                name: None,
            },
            status: EntryStatus::Upcoming,
            child_flow_id: None,
            execution_id: None,
            session_id: None,
            session_state: None,
            launch_failure: None,
            sequence_state: None,
            reopen_reason: None,
        };
        Ticket {
            id: TicketId("ticket-1".to_owned()),
            project_id: ProjectId("project-1".to_owned()),
            title: "ticket".to_owned(),
            work_instruction: None,
            tags: Vec::new(),
            state,
            current_stage: 1,
            entries: vec![entry],
            closed_at: None,
        }
    }

    async fn seed_stage(directory: &Path, ticket: &Ticket) {
        apply_all_migrations(directory).await.unwrap();
        let database = open_local_db(directory).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let entry = &ticket.entries[0];
        connection.execute(
            "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES (?1, ?2, ?3, ?4, 1, '')",
            (ticket.id.0.as_str(), ticket.project_id.0.as_str(), ticket.title.as_str(), serde_json::to_string(&ticket.state).unwrap()),
        ).await.unwrap();
        connection.execute(
            "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id, execution_id) VALUES (?1, 1, ?2, ?3, ?4, ?5)",
            (ticket.id.0.as_str(), serde_json::to_string(&entry.definition).unwrap(), serde_json::to_string(&entry.status).unwrap(), entry.child_flow_id.map(|id| id.to_string()), entry.execution_id.map(|id| id.to_string())),
        ).await.unwrap();
    }

    /// A cancelling ticket with no child must wake the sequence worker and never decline or launch.
    #[tokio::test]
    async fn cancelling_unstarted_stage_wakes_sequence_without_launch_or_decline() {
        let directory = tempdir().unwrap();
        let (sender, mut bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
        let (sequence, mut events) = mpsc::channel(4);
        let (broadcasts, mut broadcast_events) = mpsc::channel::<TicketBroadcast>(4);
        let ticket = unstarted_ticket(TicketState::Cancelling {
            request_id: Uuid::new_v4(),
        });
        seed_stage(directory.path(), &ticket).await;

        reconcile(
            directory.path(),
            &context,
            services(),
            &sequence,
            &broadcasts,
            vec![ticket],
            true,
        )
        .await
        .unwrap();

        assert!(matches!(
            events.recv().await,
            Some(SequenceEvent::Decision { stage_number: 1, .. })
        ));
        assert!(
            broadcast_events.try_recv().is_err(),
            "no decline broadcast for a cancelling ticket"
        );
        bus.assert_no_request(Duration::from_millis(50)).await;
    }

    /// A closed ticket is terminal for recovery: no event, no broadcast, no bus traffic.
    #[tokio::test]
    async fn closed_unstarted_stage_is_left_untouched_by_recovery() {
        let directory = tempdir().unwrap();
        let (sender, mut bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
        let (sequence, mut events) = mpsc::channel(4);
        let (broadcasts, mut broadcast_events) = mpsc::channel::<TicketBroadcast>(4);
        let ticket = unstarted_ticket(TicketState::Closed {
            reason: CloseReason::Cancelled,
        });

        reconcile(
            directory.path(),
            &context,
            services(),
            &sequence,
            &broadcasts,
            vec![ticket],
            true,
        )
        .await
        .unwrap();

        assert!(events.try_recv().is_err());
        assert!(broadcast_events.try_recv().is_err());
        bus.assert_no_request(Duration::from_millis(50)).await;
    }

    /// A cancelling running stage whose Flow execution is absent wakes the worker without recovery dispatch or claims.
    #[tokio::test]
    async fn cancelling_running_stage_without_flow_record_wakes_worker_without_recovery_dispatch() {
        let directory = tempdir().unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let mut ticket = unstarted_ticket(TicketState::Cancelling {
            request_id: Uuid::new_v4(),
        });
        ticket.entries[0].status = EntryStatus::Running;
        ticket.entries[0].child_flow_id = Some(flow_id);
        ticket.entries[0].execution_id = Some(execution_id);
        seed_stage(directory.path(), &ticket).await;
        let (sender, mut bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
        let (sequence, mut events) = mpsc::channel(4);
        let (broadcasts, _broadcast_events) = mpsc::channel::<TicketBroadcast>(4);
        let recovered = std::sync::Mutex::new(Vec::new());
        reconcile_with_recovery(
            directory.path(),
            &context,
            services(),
            EventSenders {
                sequence: &sequence,
                broadcasts: &broadcasts,
            },
            vec![ticket],
            true,
            |requested| {
                recovered.lock().unwrap().push(requested);
                async { Ok(LaunchRecovery::Absent) }
            },
        )
        .await
        .unwrap();
        assert_eq!(*recovered.lock().unwrap(), vec![flow_id]);

        assert!(matches!(
            events.recv().await,
            Some(SequenceEvent::Decision { stage_number: 1, .. })
        ));
        bus.assert_no_request(Duration::from_millis(50)).await;
    }
}
