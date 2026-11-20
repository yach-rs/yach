//! Flow terminal observation and reconciliation for Workshop trials.

use aves::bus::BusRpcContext;
use aves::flow::{
    FlowBroadcast, FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, GetExecutionDetailInput,
    ListActiveExecutionsInput, ListTerminalExecutionsInput, dispatch_get_execution_detail,
    dispatch_list_active_executions, dispatch_list_terminal_executions,
};
use tokio::sync::{broadcast, mpsc};

use crate::application_ui::labels::workshop as labels;
use crate::utils::events::YachBroadcast;

use super::types::{TrialStatus, WorkshopError};

#[derive(Clone, Debug)]
pub(super) enum ObserverEvent {
    Terminal(FlowExecutionSnapshot),
    Reconcile,
}

/// Forward Flow lifecycle notifications; lag is repaired by an actor-owned read.
pub(super) async fn listen(mut events: broadcast::Receiver<YachBroadcast>, sender: mpsc::Sender<ObserverEvent>) {
    loop {
        match events.recv().await {
            Ok(YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged { snapshot, .. })) => {
                if snapshot.status.is_terminal()
                    && sender
                        .send(ObserverEvent::Terminal(snapshot))
                        .await
                        .is_err()
                {
                    break;
                }
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(_)) => {
                if sender.send(ObserverEvent::Reconcile).await.is_err() {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

/// Projects a terminal execution snapshot into durable trial status and evidence.
pub(super) fn terminal_evidence(snapshot: &FlowExecutionSnapshot) -> (TrialStatus, serde_json::Value) {
    let status = match &snapshot.status {
        FlowExecutionStatus::Succeeded => TrialStatus::Succeeded,
        FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted => TrialStatus::Failed,
        _ => TrialStatus::Inconclusive,
    };
    let started_at = serde_json::to_value(&snapshot.started_at).ok();
    let finished_at = snapshot
        .completed_at
        .as_ref()
        .and_then(|value| serde_json::to_value(value).ok());
    let duration_ms = snapshot.completed_at.as_ref().map(|finished| {
        let start: String = serde_json::from_value(started_at.clone().unwrap_or_default()).unwrap_or_default();
        let end: String =
            serde_json::from_value(serde_json::to_value(finished).unwrap_or_default()).unwrap_or_default();
        duration_millis(&start, &end)
    });
    (
        status,
        serde_json::json!({
            "status": match &snapshot.status {
                FlowExecutionStatus::Succeeded => "succeeded",
                FlowExecutionStatus::Failed => "failed",
                FlowExecutionStatus::Aborted => "aborted",
                _ => "inconclusive",
            },
            "startedAt": started_at,
            "finishedAt": finished_at,
            "durationMs": duration_ms,
        }),
    )
}

fn duration_millis(start: &str, end: &str) -> Option<i64> {
    let start = chrono::DateTime::parse_from_rfc3339(start).ok()?;
    let end = chrono::DateTime::parse_from_rfc3339(end).ok()?;
    Some((end - start).num_milliseconds().max(0))
}

#[async_trait::async_trait]
pub(super) trait FlowCalls: Send + Sync {
    async fn active(&self) -> Result<Vec<FlowExecutionSnapshot>, WorkshopError>;
    async fn terminal(&self) -> Result<Vec<FlowExecutionSnapshot>, WorkshopError>;
    async fn detail(&self, id: FlowExecutionId) -> Result<FlowExecutionSnapshot, WorkshopError>;
}

pub(super) struct DispatchFlowCalls<'a>(pub(super) &'a BusRpcContext);

#[async_trait::async_trait]
impl FlowCalls for DispatchFlowCalls<'_> {
    async fn active(&self) -> Result<Vec<FlowExecutionSnapshot>, WorkshopError> {
        dispatch_list_active_executions(self.0, ListActiveExecutionsInput {})
            .await
            .map(|response| response.executions)
            .map_err(|source| WorkshopError::FlowResponse {
                expected: labels::FLOW_ACTIVE_RESPONSE,
                source,
            })
    }

    async fn terminal(&self) -> Result<Vec<FlowExecutionSnapshot>, WorkshopError> {
        dispatch_list_terminal_executions(self.0, ListTerminalExecutionsInput {})
            .await
            .map(|response| response.executions)
            .map_err(|source| WorkshopError::FlowResponse {
                expected: labels::FLOW_TERMINAL_RESPONSE,
                source,
            })
    }

    async fn detail(&self, id: FlowExecutionId) -> Result<FlowExecutionSnapshot, WorkshopError> {
        dispatch_get_execution_detail(self.0, GetExecutionDetailInput { execution_id: id })
            .await
            .map(|response| response.detail.execution)
            .map_err(|source| WorkshopError::FlowResponse {
                expected: labels::FLOW_DETAIL_RESPONSE,
                source,
            })
    }
}
