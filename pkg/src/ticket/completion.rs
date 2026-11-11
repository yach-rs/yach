use std::path::Path;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::bus::BusRpcContext;
use aves::flow::{
    FlowBroadcast, FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId, GetExecutionDetailInput,
    ListTerminalExecutionsInput, dispatch_get_execution_detail, dispatch_list_terminal_executions,
};
use aves::utils::database::connect_database;
use corv::{DiscussBroadcast, SluiceSessionId};
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use super::storage_error::TicketStorageError as ReadinessError;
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
    SessionReady(SluiceSessionId),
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
    let flow_id = Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ReadinessError::InvalidFlowCompletion)?;
    let status = match row.get::<String>(1)?.as_str() {
        "Succeeded" => FlowExecutionStatus::Succeeded,
        "Failed" => FlowExecutionStatus::Failed,
        "Aborted" => FlowExecutionStatus::Aborted,
        _ => return Err(ReadinessError::InvalidFlowCompletion.into()),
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
    let status = match &snapshot.status {
        FlowExecutionStatus::Succeeded => "Succeeded",
        FlowExecutionStatus::Failed => "Failed",
        FlowExecutionStatus::Aborted => "Aborted",
        _ => return Ok(()),
    };
    let completed_at = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ReadinessError::Clock)?
            .as_secs(),
    )
    .map_err(|_| ReadinessError::Clock)?;
    let database = open_local_db(config_dir).await?;
    connect_database(&database)
        .await?
        .execute(
            RECORD_COMPLETION,
            (
                snapshot.execution_id.to_string(),
                snapshot.flow_id.to_string(),
                status,
                completed_at,
            ),
        )
        .await?;
    let _ = sender
        .send(SequenceEvent::Terminal { snapshot, reconcile })
        .await;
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
        .map_err(ReadinessError::from)?;
    for execution in terminal.executions {
        let detail = dispatch_get_execution_detail(
            context,
            GetExecutionDetailInput {
                execution_id: execution.execution_id,
            },
        )
        .await
        .map_err(ReadinessError::from)?;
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
            Ok(YachBroadcast::Discuss(DiscussBroadcast::SessionReady { sluice_session_id })) => {
                if sender
                    .send(SequenceEvent::SessionReady(sluice_session_id))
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
