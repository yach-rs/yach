use std::path::Path;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::bus::BusRpcContext;
use aves::flow::{
    FlowBroadcast, FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId, GetExecutionDetailInput,
    ListTerminalExecutionsInput, dispatch_get_execution_detail, dispatch_list_terminal_executions,
};
use aves::utils::database::connect_database;
use corv::{DiscussBroadcast, DiscussSessionId};
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use super::storage_error::TicketStorageError;
use crate::utils::database::open_local_db;
use crate::utils::events::YachBroadcast;

use super::types::TicketError;

const COMPLETION_FOR_EXECUTION: &str = include_str!("queries/completion_for_execution.sql");
const RECORD_COMPLETION: &str = include_str!("queries/record_completion.sql");

/// Events delivered from independent listeners into the Ticket mailbox.
#[derive(Clone)]
pub(super) enum SequenceEvent {
    Terminal {
        snapshot: FlowExecutionSnapshot,
        reconcile: bool,
    },
    Decision {
        ticket_id: String,
        stage_number: u32,
    },
    /// Retries a landing handoff left pending for the current stage's finished execution.
    LandingRetry {
        ticket_id: String,
        stage_number: u32,
    },
    SessionReady(DiscussSessionId),
    SessionsUnknown,
    Reconcile,
}

/// Durable terminal evidence, keyed by the exact child execution.
pub(super) struct FlowCompletion {
    pub(super) flow_id: FlowId,
    pub(super) status: FlowExecutionStatus,
}

pub(super) async fn flow_completion(
    config_dir: &Path,
    execution_id: FlowExecutionId,
) -> Result<Option<FlowCompletion>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(COMPLETION_FOR_EXECUTION, (execution_id.to_string(),))
        .await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let flow_id = Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TicketStorageError::InvalidFlowCompletion)?;
    let status = match row.get::<String>(1)?.as_str() {
        "Succeeded" => FlowExecutionStatus::Succeeded,
        "Failed" => FlowExecutionStatus::Failed,
        "Aborted" => FlowExecutionStatus::Aborted,
        _ => return Err(TicketStorageError::InvalidFlowCompletion.into()),
    };
    Ok(Some(FlowCompletion {
        flow_id: FlowId(flow_id),
        status,
    }))
}

/// Persist only terminal snapshots before informing the actor.
pub(super) async fn record_snapshot(
    config_dir: &Path,
    sender: &mpsc::Sender<SequenceEvent>,
    snapshot: FlowExecutionSnapshot,
    reconcile: bool,
) -> Result<(), TicketError> {
    if !matches!(
        snapshot.status,
        FlowExecutionStatus::Succeeded | FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted
    ) {
        return Ok(());
    }
    record_terminal_completion(config_dir, snapshot.flow_id, snapshot.execution_id, &snapshot.status).await?;
    let _ = sender
        .send(SequenceEvent::Terminal { snapshot, reconcile })
        .await;
    Ok(())
}

/// Persist real terminal evidence for an exact child execution.
pub(super) async fn record_terminal_completion(
    config_dir: &Path,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    status: &FlowExecutionStatus,
) -> Result<(), TicketError> {
    let status = match status {
        FlowExecutionStatus::Succeeded => "Succeeded",
        FlowExecutionStatus::Failed => "Failed",
        FlowExecutionStatus::Aborted => "Aborted",
        _ => return Err(TicketStorageError::InvalidFlowCompletion.into()),
    };
    insert_completion(config_dir, flow_id, execution_id, status).await
}

async fn insert_completion(
    config_dir: &Path,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    status: &str,
) -> Result<(), TicketError> {
    let completed_at = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| TicketStorageError::Clock)?
            .as_secs(),
    )
    .map_err(|_| TicketStorageError::Clock)?;
    let database = open_local_db(config_dir).await?;
    connect_database(&database)
        .await?
        .execute(
            RECORD_COMPLETION,
            (execution_id.to_string(), flow_id.to_string(), status, completed_at),
        )
        .await?;
    Ok(())
}

/// Recover missed terminal broadcasts from Flow's durable execution list.
pub(super) async fn reconcile_terminals(
    config_dir: &Path,
    context: &BusRpcContext,
    sender: &mpsc::Sender<SequenceEvent>,
) -> Result<(), TicketError> {
    let terminal = dispatch_list_terminal_executions(context, ListTerminalExecutionsInput {})
        .await
        .map_err(TicketStorageError::from)?;
    for execution in terminal.executions {
        let detail = dispatch_get_execution_detail(
            context,
            GetExecutionDetailInput {
                execution_id: execution.execution_id,
            },
        )
        .await
        .map_err(TicketStorageError::from)?;
        record_snapshot(config_dir, sender, detail.detail.execution, true).await?;
    }
    Ok(())
}

/// Listen independently of the actor; lag triggers an authoritative terminal-list read.
pub(super) async fn listen(
    config_dir: PathBuf,
    context: BusRpcContext,
    mut broadcasts: broadcast::Receiver<YachBroadcast>,
    sender: mpsc::Sender<SequenceEvent>,
) {
    loop {
        match broadcasts.recv().await {
            Ok(YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged { snapshot, .. })) => {
                if let Err(error) = record_snapshot(&config_dir, &sender, snapshot, false).await {
                    tracing::error!(%error, "Ticket completion persistence failed");
                }
            }
            Ok(YachBroadcast::Discuss(DiscussBroadcast::SessionReady { discuss_session_id })) => {
                if sender
                    .send(SequenceEvent::SessionReady(discuss_session_id))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                tracing::warn!(skipped, "Ticket completion listener lagged");
                if sender.send(SequenceEvent::SessionsUnknown).await.is_err() {
                    break;
                }
                if let Err(error) = reconcile_terminals(&config_dir, &context, &sender).await {
                    tracing::error!(%error, "Ticket completion reconciliation failed");
                }
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use aves::bus::BusRpcContext;
    use aves::flow::{
        FlowBroadcast, FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId, FlowInvocationKind,
        FlowTimestamp,
    };
    use tempfile::tempdir;
    use tokio::sync::{broadcast, mpsc};
    use uuid::Uuid;

    use crate::utils::events::YachBroadcast;
    use crate::utils::migrations::apply_all_migrations;

    use super::{SequenceEvent, flow_completion, listen, record_snapshot};

    fn snapshot(status: FlowExecutionStatus) -> FlowExecutionSnapshot {
        FlowExecutionSnapshot {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            revision: 1,
            invocation_kind: FlowInvocationKind::Manual,
            status,
            started_at: serde_json::from_str::<FlowTimestamp>("\"2026-11-09T12:00:00Z\"").unwrap(),
            completed_at: None,
            error: None,
        }
    }

    #[tokio::test]
    async fn terminal_snapshots_persist_and_notify_while_active_is_ignored() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (sender, mut receiver) = mpsc::channel(8);
        for status in [
            FlowExecutionStatus::Succeeded,
            FlowExecutionStatus::Failed,
            FlowExecutionStatus::Aborted,
        ] {
            let finished = snapshot(status.clone());
            let (execution_id, flow_id) = (finished.execution_id, finished.flow_id);
            record_snapshot(directory.path(), &sender, finished, false)
                .await
                .unwrap();
            let completion = flow_completion(directory.path(), execution_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(completion.flow_id, flow_id);
            assert_eq!(completion.status, status);
            assert!(matches!(
                receiver.recv().await,
                Some(SequenceEvent::Terminal { reconcile: false, .. })
            ));
        }

        for status in [FlowExecutionStatus::Active, FlowExecutionStatus::Aborting] {
            let pending = snapshot(status);
            let pending_id = pending.execution_id;
            record_snapshot(directory.path(), &sender, pending, false)
                .await
                .unwrap();
            assert!(
                flow_completion(directory.path(), pending_id)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(receiver.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn duplicate_terminal_evidence_keeps_the_first_outcome() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (sender, mut receiver) = mpsc::channel(8);
        let first = snapshot(FlowExecutionStatus::Succeeded);
        let execution_id = first.execution_id;
        let mut second = first.clone();
        second.status = FlowExecutionStatus::Failed;
        record_snapshot(directory.path(), &sender, first, false)
            .await
            .unwrap();
        record_snapshot(directory.path(), &sender, second, false)
            .await
            .unwrap();
        let completion = flow_completion(directory.path(), execution_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(completion.status, FlowExecutionStatus::Succeeded);
        assert!(matches!(receiver.recv().await, Some(SequenceEvent::Terminal { .. })));
        assert!(matches!(receiver.recv().await, Some(SequenceEvent::Terminal { .. })));
    }

    #[tokio::test]
    async fn listener_persists_terminal_broadcasts_and_ignores_active_ones() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (broadcast_sender, broadcast_receiver) = broadcast::channel::<YachBroadcast>(16);
        let (sender, mut receiver) = mpsc::channel(8);
        let task = tokio::spawn(listen(
            directory.path().to_path_buf(),
            BusRpcContext::unavailable(),
            broadcast_receiver,
            sender,
        ));

        let finished = snapshot(FlowExecutionStatus::Failed);
        let execution_id = finished.execution_id;
        broadcast_sender
            .send(YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged {
                flow_name: "test-flow".to_owned(),
                snapshot: finished,
            }))
            .unwrap();
        assert!(matches!(
            receiver.recv().await,
            Some(SequenceEvent::Terminal { reconcile: false, .. })
        ));
        assert_eq!(
            flow_completion(directory.path(), execution_id)
                .await
                .unwrap()
                .unwrap()
                .status,
            FlowExecutionStatus::Failed
        );

        let active = snapshot(FlowExecutionStatus::Active);
        let active_id = active.execution_id;
        broadcast_sender
            .send(YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged {
                flow_name: "test-flow".to_owned(),
                snapshot: active,
            }))
            .unwrap();
        drop(broadcast_sender);
        task.await.unwrap();

        assert!(receiver.recv().await.is_none());
        assert!(
            flow_completion(directory.path(), active_id)
                .await
                .unwrap()
                .is_none()
        );
    }
}
