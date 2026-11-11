use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::flow::{
    FlowBroadcast, FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId, GetExecutionDetailInput,
    ListTerminalExecutionsInput, dispatch_get_execution_detail, dispatch_list_terminal_executions,
};
use aves::utils::database::connect_database;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::utils::database::open_local_db;
use crate::utils::events::YachBroadcast;

use super::{ReadinessError, ReadinessService};

const RECORD_FLOW_COMPLETION_SQL: &str = include_str!("queries/flow_completion_record.sql");
const QUERY_FLOW_COMPLETION_SQL: &str = include_str!("queries/flow_completion_query.sql");

/// Durable completion evidence available to gate evaluation.
#[derive(Clone, Debug, Eq, PartialEq)]
struct FlowCompletion {
    execution_id: FlowExecutionId,
    flow_id: FlowId,
    status: FlowExecutionStatus,
    completed_at: i64,
}

/// Owns the listener task and signals it to stop when dropped or explicitly stopped.
struct FlowCompletionListener {
    shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl FlowCompletionListener {
    async fn stop(mut self) {
        self.shutdown.send_replace(true);
        let _ = (&mut self.task).await;
    }
}

impl Drop for FlowCompletionListener {
    fn drop(&mut self) {
        self.shutdown.send_replace(true);
        self.task.abort();
    }
}

impl ReadinessService {
    /// Start the single owned Flow completion consumer and reconcile persisted terminal runs.
    fn start_flow_completion_listener(&self) -> FlowCompletionListener {
        let service = self.clone();
        let broadcasts = self.broadcasts.resubscribe();
        let (shutdown, stopped) = watch::channel(false);
        let task = tokio::spawn(async move {
            if let Err(error) = service.reconcile_flow_completions().await {
                tracing::error!(%error, "Flow completion startup reconciliation failed");
            }
            service
                .listen_for_flow_completions(broadcasts, stopped)
                .await;
        });
        FlowCompletionListener { shutdown, task }
    }

    /// Return the durable terminal outcome, or `None` when the execution is not complete.
    async fn flow_completion(&self, execution_id: FlowExecutionId) -> Result<Option<FlowCompletion>, ReadinessError> {
        let database = open_local_db(Path::new(self.config_dir.as_ref())).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(QUERY_FLOW_COMPLETION_SQL, (execution_id.to_string(),))
            .await?;
        let Some(row) = rows.next().await? else {
            return Ok(None);
        };
        let flow_id: String = row.get(0)?;
        let stored_status: String = row.get(1)?;
        let status = match stored_status.as_str() {
            "Succeeded" => FlowExecutionStatus::Succeeded,
            "Failed" => FlowExecutionStatus::Failed,
            "Aborted" => FlowExecutionStatus::Aborted,
            _ => return Err(ReadinessError::InvalidFlowCompletion),
        };
        let flow_id = Uuid::parse_str(&flow_id).map_err(|_| ReadinessError::InvalidFlowCompletion)?;
        Ok(Some(FlowCompletion {
            execution_id,
            flow_id: FlowId(flow_id),
            status,
            completed_at: row.get(2)?,
        }))
    }

    async fn listen_for_flow_completions(
        &self,
        mut broadcasts: broadcast::Receiver<YachBroadcast>,
        mut stopped: watch::Receiver<bool>,
    ) {
        loop {
            tokio::select! {
                _ = stopped.changed() => break,
                result = broadcasts.recv() => match result {
                    Ok(YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged { snapshot, .. })) => {
                        if let Err(error) = self.record_snapshot(&snapshot).await {
                            tracing::error!(%error, execution_id = %snapshot.execution_id, "Flow completion persistence failed");
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(skipped, "Flow completion listener lagged; reconciling terminal executions");
                        if let Err(error) = self.reconcile_flow_completions().await {
                            tracing::error!(%error, "Flow completion lag reconciliation failed");
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }

    async fn reconcile_flow_completions(&self) -> Result<(), ReadinessError> {
        let terminal = dispatch_list_terminal_executions(&self.bus_requests, ListTerminalExecutionsInput {}).await?;
        for execution in terminal.executions {
            let detail = dispatch_get_execution_detail(
                &self.bus_requests,
                GetExecutionDetailInput {
                    execution_id: execution.execution_id,
                },
            )
            .await?;
            self.record_snapshot(&detail.detail.execution).await?;
        }
        Ok(())
    }

    async fn record_snapshot(&self, snapshot: &FlowExecutionSnapshot) -> Result<(), ReadinessError> {
        let Some(status) = terminal_status(&snapshot.status) else {
            return Ok(());
        };
        let completed_at: i64 = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ReadinessError::Clock)?
            .as_secs()
            .try_into()
            .map_err(|_| ReadinessError::Clock)?;
        let database = open_local_db(Path::new(self.config_dir.as_ref())).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                RECORD_FLOW_COMPLETION_SQL,
                (
                    snapshot.execution_id.to_string(),
                    snapshot.flow_id.to_string(),
                    status,
                    completed_at,
                ),
            )
            .await?;
        Ok(())
    }
}

fn terminal_status(status: &FlowExecutionStatus) -> Option<&'static str> {
    match status {
        FlowExecutionStatus::Succeeded => Some("Succeeded"),
        FlowExecutionStatus::Failed => Some("Failed"),
        FlowExecutionStatus::Aborted => Some("Aborted"),
        FlowExecutionStatus::Active | FlowExecutionStatus::Aborting => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use aves::bus::BusRpcContext;
    use aves::flow::{
        FlowBroadcast, FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId, FlowInvocationKind,
        FlowTimestamp,
    };
    use aves::utils::database::connect_database;
    use tempfile::tempdir;
    use tokio::sync::broadcast;
    use uuid::Uuid;

    use crate::utils::database::{apply_all_migrations, open_local_db};
    use crate::utils::events::YachBroadcast;

    use super::{FlowCompletion, ReadinessService, terminal_status};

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

    #[test]
    fn terminal_status_maps_only_finished_outcomes() {
        assert_eq!(terminal_status(&FlowExecutionStatus::Succeeded), Some("Succeeded"));
        assert_eq!(terminal_status(&FlowExecutionStatus::Failed), Some("Failed"));
        assert_eq!(terminal_status(&FlowExecutionStatus::Aborted), Some("Aborted"));
        assert_eq!(terminal_status(&FlowExecutionStatus::Active), None);
        assert_eq!(terminal_status(&FlowExecutionStatus::Aborting), None);
    }

    #[tokio::test]
    async fn listener_records_terminal_events_once_and_ignores_nonterminal_events() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (sender, receiver) = broadcast::channel::<YachBroadcast>(16);
        let service = ReadinessService::new(PathBuf::from(directory.path()), BusRpcContext::unavailable(), receiver);
        let listener = service.start_flow_completion_listener();

        let completed = snapshot(FlowExecutionStatus::Succeeded);
        let execution_id = completed.execution_id.clone();
        let flow_id = completed.flow_id.clone();
        let event = || {
            YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged {
                flow_name: "test-flow".to_owned(),
                snapshot: completed.clone(),
            })
        };
        sender.send(event()).unwrap();
        let observed = wait_for_completion(&service, execution_id).await;
        assert_eq!(observed.status, FlowExecutionStatus::Succeeded);
        assert_eq!(observed.flow_id, flow_id);

        sender.send(event()).unwrap();
        let second = snapshot(FlowExecutionStatus::Failed);
        let second_id = second.execution_id;
        sender
            .send(YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged {
                flow_name: "test-flow".to_owned(),
                snapshot: second,
            }))
            .unwrap();
        assert_eq!(
            wait_for_completion(&service, second_id).await.status,
            FlowExecutionStatus::Failed
        );
        wait_for_row_count(directory.path(), 2).await;

        let active = snapshot(FlowExecutionStatus::Active);
        let active_id = active.execution_id;
        sender
            .send(YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged {
                flow_name: "test-flow".to_owned(),
                snapshot: active,
            }))
            .unwrap();
        wait_for_no_completion(&service, active_id).await;
        listener.stop().await;
    }

    async fn wait_for_completion(service: &ReadinessService, execution_id: FlowExecutionId) -> FlowCompletion {
        for _ in 0..100 {
            if let Some(completion) = service.flow_completion(execution_id).await.unwrap() {
                return completion;
            }
            tokio::task::yield_now().await;
        }
        panic!("listener did not persist terminal completion");
    }

    async fn wait_for_no_completion(service: &ReadinessService, execution_id: FlowExecutionId) {
        for _ in 0..100 {
            assert!(
                service
                    .flow_completion(execution_id)
                    .await
                    .unwrap()
                    .is_none()
            );
            tokio::task::yield_now().await;
        }
    }

    async fn wait_for_row_count(directory: &Path, expected: i64) {
        for _ in 0..100 {
            let database = open_local_db(directory).await.unwrap();
            let connection = connect_database(&database).await.unwrap();
            let mut rows = connection
                .query("SELECT COUNT(*) FROM flow_completions", ())
                .await
                .unwrap();
            let count = rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap();
            if count == expected {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("unexpected number of persisted terminal executions");
    }
}
