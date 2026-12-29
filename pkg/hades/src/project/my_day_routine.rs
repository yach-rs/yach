// TODO: Remove this upgrade cleanup for profiles retaining My Day in an upcoming version,
// together with its app.rs call, project/mod.rs declaration and re-export, and cleanup SQL.
use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::{
    AbortInput, DeleteFlowInput, FlowError, FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId,
    ListActiveExecutionsInput, dispatch_abort, dispatch_delete_flow, dispatch_list_active_executions,
};
use aves::utils::database::connect_database;
use turso::Connection;
use uuid::Uuid;

use super::ProjectError;
use crate::utils::database::open_local_db;
use crate::utils::error::YachError;

const LIST: &str = include_str!("queries/list_system_routines_by_purpose.sql");
const CAPTURE: &str = include_str!("queries/capture_my_day_record_projects.sql");
const DELETE_INTENT: &str = include_str!("queries/delete_my_day_workspace_intent.sql");
const DELETE_ROUTINE: &str = include_str!("queries/delete_my_day_routine.sql");
const PURPOSE: &str = "my_day_briefing";

#[async_trait::async_trait]
trait RetirementFlow: Send + Sync {
    async fn list_active_executions(&self) -> Result<Vec<FlowExecutionSnapshot>, FlowError>;
    async fn abort(&self, execution_id: FlowExecutionId) -> Result<(), FlowError>;
    async fn delete(&self, flow_id: FlowId) -> Result<(), FlowError>;
}

struct BusRetirementFlow<'a>(&'a BusRpcContext);

#[async_trait::async_trait]
impl RetirementFlow for BusRetirementFlow<'_> {
    async fn list_active_executions(&self) -> Result<Vec<FlowExecutionSnapshot>, FlowError> {
        Ok(dispatch_list_active_executions(self.0, ListActiveExecutionsInput {})
            .await?
            .executions)
    }

    async fn abort(&self, execution_id: FlowExecutionId) -> Result<(), FlowError> {
        dispatch_abort(self.0, AbortInput { execution_id }).await?;
        Ok(())
    }

    async fn delete(&self, flow_id: FlowId) -> Result<(), FlowError> {
        dispatch_delete_flow(self.0, DeleteFlowInput { flow_id }).await?;
        Ok(())
    }
}

/// Retires the former built-in routine before Flow starts scheduling or recovery.
pub(crate) async fn retire_my_day_routines(data_dir: &Path, context: &BusRpcContext) -> Result<(), YachError> {
    let database = open_local_db(data_dir).await?;
    let mut connection = connect_database(&database).await?;
    sweep(data_dir, &mut connection, &BusRetirementFlow(context)).await
}

async fn sweep(data_dir: &Path, connection: &mut Connection, flow: &dyn RetirementFlow) -> Result<(), YachError> {
    let mut rows = connection
        .query(LIST, (PURPOSE,))
        .await
        .map_err(ProjectError::from)?;
    let mut routines = Vec::new();
    while let Some(row) = rows.next().await.map_err(ProjectError::from)? {
        let id = row.get::<String>(0).map_err(ProjectError::from)?;
        let flow_id = FlowId(Uuid::parse_str(&id).map_err(ProjectError::InvalidStoredTaskId)?);
        routines.push((flow_id, id));
    }
    drop(rows);
    for (flow_id, id) in routines {
        let transaction = connection.transaction().await.map_err(ProjectError::from)?;
        transaction
            .execute(CAPTURE, (id.as_str(),))
            .await
            .map_err(ProjectError::from)?;
        transaction
            .execute(DELETE_INTENT, (id.as_str(),))
            .await
            .map_err(ProjectError::from)?;
        transaction.commit().await.map_err(ProjectError::from)?;
        for execution in flow.list_active_executions().await? {
            if execution.flow_id == flow_id && execution.status == FlowExecutionStatus::Active {
                flow.abort(execution.execution_id).await?;
            }
        }
        match flow.delete(flow_id).await {
            Ok(()) | Err(FlowError::DefinitionNotFound) => {}
            Err(FlowError::InactiveReplica { flow_id: inactive }) if inactive == flow_id => {}
            Err(error) => return Err(error.into()),
        }
        if let Err(error) = super::workspace::cleanup_my_day_workspaces(data_dir, flow_id).await {
            if error.database_failed {
                return Err(ProjectError::from(error.first).into());
            }
            tracing::warn!(%flow_id, %error, "My Day workspace cleanup deferred");
            continue;
        }
        connection
            .execute(DELETE_ROUTINE, (id.as_str(), PURPOSE))
            .await
            .map_err(ProjectError::from)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use aves::flow::FlowExecutionStatus;
    use serde_json::json;
    use tempfile::TempDir;

    use super::*;
    use crate::utils::migrations::apply_all_migrations;

    #[derive(Debug, PartialEq)]
    enum Call {
        List,
        Abort(FlowExecutionId),
        Delete(FlowId),
    }

    struct RecordingFlow {
        calls: Mutex<Vec<Call>>,
        active: Vec<FlowExecutionSnapshot>,
        missing: Option<FlowId>,
    }

    #[async_trait::async_trait]
    impl RetirementFlow for RecordingFlow {
        async fn list_active_executions(&self) -> Result<Vec<FlowExecutionSnapshot>, FlowError> {
            self.calls.lock().unwrap().push(Call::List);
            Ok(self.active.clone())
        }

        async fn abort(&self, id: FlowExecutionId) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push(Call::Abort(id));
            Ok(())
        }

        async fn delete(&self, id: FlowId) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push(Call::Delete(id));
            if self.missing == Some(id) {
                Err(FlowError::DefinitionNotFound)
            } else {
                Ok(())
            }
        }
    }

    struct FailingFlow {
        phase: &'static str,
        id: FlowId,
        execution: FlowExecutionId,
        calls: Mutex<Vec<Call>>,
    }

    struct ObservingFlow {
        data_dir: std::path::PathBuf,
        id: FlowId,
        execution: FlowExecutionId,
    }

    struct PartiallyAbortingFlow {
        active: Mutex<Vec<FlowExecutionSnapshot>>,
        calls: Mutex<Vec<Call>>,
        fail: FlowExecutionId,
    }

    #[async_trait::async_trait]
    impl RetirementFlow for PartiallyAbortingFlow {
        async fn list_active_executions(&self) -> Result<Vec<FlowExecutionSnapshot>, FlowError> {
            self.calls.lock().unwrap().push(Call::List);
            Ok(self.active.lock().unwrap().clone())
        }
        async fn abort(&self, id: FlowExecutionId) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push(Call::Abort(id));
            if id == self.fail {
                return Err(FlowError::DefinitionNotFound);
            }
            self.active
                .lock()
                .unwrap()
                .retain(|snapshot| snapshot.execution_id != id);
            Ok(())
        }
        async fn delete(&self, id: FlowId) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push(Call::Delete(id));
            Ok(())
        }
    }

    #[async_trait::async_trait]
    impl RetirementFlow for ObservingFlow {
        async fn list_active_executions(&self) -> Result<Vec<FlowExecutionSnapshot>, FlowError> {
            Ok(vec![snapshot(self.id, self.execution)])
        }
        async fn abort(&self, _id: FlowExecutionId) -> Result<(), FlowError> {
            let db = open_local_db(&self.data_dir).await.unwrap();
            let connection = connect_database(&db).await.unwrap();
            let mut rows = connection
                .query(
                    "SELECT 1 FROM workspace_intents WHERE flow_id = ?1",
                    (self.id.to_string(),),
                )
                .await
                .unwrap();
            assert!(rows.next().await.unwrap().is_none());
            Ok(())
        }
        async fn delete(&self, _id: FlowId) -> Result<(), FlowError> {
            Ok(())
        }
    }

    #[async_trait::async_trait]
    impl RetirementFlow for FailingFlow {
        async fn list_active_executions(&self) -> Result<Vec<FlowExecutionSnapshot>, FlowError> {
            self.calls.lock().unwrap().push(Call::List);
            if self.phase == "list" {
                return Err(FlowError::DefinitionNotFound);
            }
            Ok(vec![snapshot(self.id, self.execution)])
        }
        async fn abort(&self, id: FlowExecutionId) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push(Call::Abort(id));
            if self.phase == "abort" {
                Err(FlowError::DefinitionNotFound)
            } else {
                Ok(())
            }
        }
        async fn delete(&self, id: FlowId) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push(Call::Delete(id));
            Err(FlowError::InactiveReplica {
                flow_id: if self.phase == "same" {
                    id
                } else {
                    FlowId(Uuid::new_v4())
                },
            })
        }
    }

    async fn fixture() -> (TempDir, Connection) {
        let dir = TempDir::new().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('p', 'project', 1)",
                (),
            )
            .await
            .unwrap();
        connection
            .execute("CREATE TABLE retirement_writes (id TEXT)", ())
            .await
            .unwrap();
        connection.execute("CREATE TRIGGER retirement_write AFTER DELETE ON project_tasks BEGIN INSERT INTO retirement_writes VALUES (OLD.flow_id); END", ()).await.unwrap();
        (dir, connection)
    }

    async fn insert(connection: &Connection, id: FlowId, purpose: Option<&str>, state: &str) {
        connection.execute(
            "INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, owner_machine, purpose, provision_state) VALUES (?1, 'p', 'task', '', ?2, 'owner', ?3, ?4)",
            (id.to_string(), Uuid::new_v4().to_string(), purpose, state),
        ).await.unwrap();
    }

    fn snapshot(flow_id: FlowId, execution_id: FlowExecutionId) -> FlowExecutionSnapshot {
        FlowExecutionSnapshot {
            execution_id,
            flow_id,
            revision: 1,
            invocation_kind: Default::default(),
            status: FlowExecutionStatus::Active,
            started_at: serde_json::from_value(json!("2026-01-01T00:00:00Z")).unwrap(),
            completed_at: None,
            error: None,
        }
    }

    async fn writes(connection: &Connection) -> i64 {
        connection
            .query("SELECT COUNT(*) FROM retirement_writes", ())
            .await
            .unwrap()
            .next()
            .await
            .unwrap()
            .unwrap()
            .get(0)
            .unwrap()
    }

    async fn state(connection: &Connection, id: FlowId) -> Option<String> {
        let mut rows = connection
            .query(
                "SELECT provision_state FROM project_tasks WHERE flow_id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        rows.next().await.unwrap().map(|row| row.get(0).unwrap())
    }

    #[tokio::test]
    async fn aborts_only_matching_execution_and_retires_definition() {
        let (dir, mut db) = fixture().await;
        let id = FlowId(Uuid::new_v4());
        let other = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        insert(&db, id, Some("my_day_briefing"), "provisioned").await;
        insert(&db, other, None, "provisioned").await;
        let flow = RecordingFlow {
            calls: Mutex::new(vec![]),
            active: vec![
                snapshot(id, execution),
                snapshot(other, FlowExecutionId(Uuid::new_v4())),
            ],
            missing: None,
        };
        sweep(dir.path(), &mut db, &flow).await.unwrap();
        assert_eq!(
            *flow.calls.lock().unwrap(),
            vec![Call::List, Call::Abort(execution), Call::Delete(id)]
        );
        assert_eq!(state(&db, id).await, None);
        assert_eq!(state(&db, other).await.as_deref(), Some("provisioned"));
        assert_eq!(writes(&db).await, 1);
    }

    #[tokio::test]
    async fn retired_row_is_removed_and_second_pass_is_a_noop() {
        let (dir, mut db) = fixture().await;
        let id = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        insert(&db, id, Some("my_day_briefing"), "retired").await;
        let flow = RecordingFlow {
            calls: Mutex::new(vec![]),
            active: vec![snapshot(id, execution)],
            missing: Some(id),
        };
        sweep(dir.path(), &mut db, &flow).await.unwrap();
        assert_eq!(
            *flow.calls.lock().unwrap(),
            vec![Call::List, Call::Abort(execution), Call::Delete(id)]
        );
        assert_eq!(state(&db, id).await, None);
        assert_eq!(writes(&db).await, 1);
        sweep(dir.path(), &mut db, &flow).await.unwrap();
        assert_eq!(writes(&db).await, 1);
        assert_eq!(flow.calls.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn missing_definition_still_removes_routine_rows() {
        let (dir, mut db) = fixture().await;
        let id = FlowId(Uuid::new_v4());
        let next = FlowId(Uuid::new_v4());
        insert(&db, id, Some("my_day_briefing"), "reserved").await;
        db.execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('q', 'project', 1)",
            (),
        )
        .await
        .unwrap();
        db.execute(
            "INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, owner_machine, purpose, provision_state) VALUES (?1, 'q', 'task', '', ?2, 'owner', ?3, 'reserved')",
            (next.to_string(), Uuid::new_v4().to_string(), "my_day_briefing"),
        ).await.unwrap();
        let flow = RecordingFlow {
            calls: Mutex::new(vec![]),
            active: vec![],
            missing: Some(id),
        };
        sweep(dir.path(), &mut db, &flow).await.unwrap();
        let calls = flow.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert!(calls.contains(&Call::Delete(id)));
        assert!(calls.contains(&Call::Delete(next)));
        drop(calls);
        assert_eq!(state(&db, id).await, None);
        assert_eq!(state(&db, next).await, None);
        assert_eq!(writes(&db).await, 2);
    }

    #[tokio::test]
    async fn no_matching_rows_cause_no_calls_or_writes() {
        let (dir, mut db) = fixture().await;
        insert(&db, FlowId(Uuid::new_v4()), None, "provisioned").await;
        insert(&db, FlowId(Uuid::new_v4()), Some("other"), "provisioned").await;
        let flow = RecordingFlow {
            calls: Mutex::new(vec![]),
            active: vec![],
            missing: None,
        };
        sweep(dir.path(), &mut db, &flow).await.unwrap();
        assert!(flow.calls.lock().unwrap().is_empty());
        assert_eq!(writes(&db).await, 0);
    }

    #[tokio::test]
    async fn already_aborting_execution_is_not_dispatched_again() {
        let (dir, mut db) = fixture().await;
        let id = FlowId(Uuid::new_v4());
        insert(&db, id, Some("my_day_briefing"), "reserved").await;
        let mut cancelling = snapshot(id, FlowExecutionId(Uuid::new_v4()));
        cancelling.status = FlowExecutionStatus::Aborting;
        let flow = RecordingFlow {
            calls: Mutex::new(vec![]),
            active: vec![cancelling],
            missing: None,
        };
        sweep(dir.path(), &mut db, &flow).await.unwrap();
        assert_eq!(*flow.calls.lock().unwrap(), vec![Call::List, Call::Delete(id)]);
    }

    #[tokio::test]
    async fn malformed_identifier_is_rejected_before_any_flow_call() {
        let (dir, mut db) = fixture().await;
        db.execute("INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, owner_machine, purpose, provision_state) VALUES ('bad-id', 'p', 'task', '', 'trigger', 'owner', 'my_day_briefing', 'reserved')", ()).await.unwrap();
        let flow = RecordingFlow {
            calls: Mutex::new(vec![]),
            active: vec![],
            missing: None,
        };
        let error = sweep(dir.path(), &mut db, &flow).await.unwrap_err();
        assert!(!error.to_string().contains("bad-id"));
        assert!(matches!(
            error,
            YachError::Project(ProjectError::InvalidStoredTaskId(_))
        ));
        assert!(flow.calls.lock().unwrap().is_empty());
        assert_eq!(writes(&db).await, 0);
    }

    #[tokio::test]
    async fn history_keeps_its_project_after_intent_removal() {
        let (dir, mut db) = fixture().await;
        let id = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        insert(&db, id, Some("my_day_briefing"), "reserved").await;
        db.execute(
            "INSERT INTO workspace_intents (flow_id, project_root, project_id) VALUES (?1, '/fixture', 'p')",
            (id.to_string(),),
        )
        .await
        .unwrap();
        db.execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location) VALUES (?1, ?2, 'fixture')",
            (execution.to_string(), id.to_string()),
        )
        .await
        .unwrap();
        let captured = FlowExecutionId(Uuid::new_v4());
        db.execute("INSERT INTO job_records (execution_id, flow_id, record_location, captured_project_id) VALUES (?1, ?2, 'fixture', 'other-project')", (captured.to_string(), id.to_string())).await.unwrap();
        let flow = ObservingFlow {
            data_dir: dir.path().to_path_buf(),
            id,
            execution,
        };
        sweep(dir.path(), &mut db, &flow).await.unwrap();
        let mut list = db
            .query(include_str!("queries/list_execution_records.sql"), ("p",))
            .await
            .unwrap();
        assert!(list.next().await.unwrap().is_some());
        let mut belongs = db
            .query(
                include_str!("queries/execution_record_belongs.sql"),
                ("p", id.to_string(), execution.to_string()),
            )
            .await
            .unwrap();
        assert!(belongs.next().await.unwrap().is_some());
        let mut preserved = db
            .query(
                "SELECT captured_project_id FROM job_records WHERE execution_id = ?1",
                (captured.to_string(),),
            )
            .await
            .unwrap();
        assert_eq!(
            preserved
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "other-project"
        );
    }

    #[tokio::test]
    async fn failed_intent_delete_rolls_back_project_capture() {
        let (dir, mut db) = fixture().await;
        let id = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        insert(&db, id, Some("my_day_briefing"), "reserved").await;
        db.execute(
            "INSERT INTO workspace_intents (flow_id, project_root, project_id) VALUES (?1, '/fixture', 'p')",
            (id.to_string(),),
        )
        .await
        .unwrap();
        db.execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location) VALUES (?1, ?2, 'fixture')",
            (execution.to_string(), id.to_string()),
        )
        .await
        .unwrap();
        db.execute("CREATE TRIGGER reject_intent_delete BEFORE DELETE ON workspace_intents BEGIN SELECT RAISE(ABORT, 'fixture'); END", ()).await.unwrap();
        let flow = RecordingFlow {
            calls: Mutex::new(vec![]),
            active: vec![],
            missing: None,
        };
        assert!(sweep(dir.path(), &mut db, &flow).await.is_err());
        assert!(flow.calls.lock().unwrap().is_empty());
        let mut rows = db
            .query(
                "SELECT captured_project_id FROM job_records WHERE execution_id = ?1",
                (execution.to_string(),),
            )
            .await
            .unwrap();
        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<Option<String>>(0)
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn failed_flow_steps_leave_the_routine_retryable() {
        for phase in ["list", "abort", "delete"] {
            let (dir, mut db) = fixture().await;
            let id = FlowId(Uuid::new_v4());
            let execution = FlowExecutionId(Uuid::new_v4());
            insert(&db, id, Some("my_day_briefing"), "reserved").await;
            let flow = FailingFlow {
                phase,
                id,
                execution,
                calls: Mutex::new(vec![]),
            };
            assert!(sweep(dir.path(), &mut db, &flow).await.is_err());
            assert_eq!(state(&db, id).await.as_deref(), Some("reserved"));
            let expected = match phase {
                "list" => vec![Call::List],
                "abort" => vec![Call::List, Call::Abort(execution)],
                _ => vec![Call::List, Call::Abort(execution), Call::Delete(id)],
            };
            assert_eq!(*flow.calls.lock().unwrap(), expected);
            let retry = RecordingFlow {
                calls: Mutex::new(vec![]),
                active: vec![],
                missing: Some(id),
            };
            sweep(dir.path(), &mut db, &retry).await.unwrap();
            assert_eq!(state(&db, id).await, None);
        }
    }

    #[tokio::test]
    async fn final_delete_failure_keeps_the_retry_key() {
        let (dir, mut db) = fixture().await;
        let id = FlowId(Uuid::new_v4());
        insert(&db, id, Some("my_day_briefing"), "reserved").await;
        db.execute("CREATE TRIGGER reject_task_delete BEFORE DELETE ON project_tasks BEGIN SELECT RAISE(ABORT, 'fixture'); END", ()).await.unwrap();
        let flow = RecordingFlow {
            calls: Mutex::new(vec![]),
            active: vec![],
            missing: Some(id),
        };
        assert!(sweep(dir.path(), &mut db, &flow).await.is_err());
        assert_eq!(state(&db, id).await.as_deref(), Some("reserved"));
        db.execute("DROP TRIGGER reject_task_delete", ())
            .await
            .unwrap();
        sweep(dir.path(), &mut db, &flow).await.unwrap();
        assert_eq!(state(&db, id).await, None);
    }

    #[tokio::test]
    async fn retry_does_not_abort_an_execution_already_finished() {
        let (dir, mut db) = fixture().await;
        let id = FlowId(Uuid::new_v4());
        let first = FlowExecutionId(Uuid::new_v4());
        let second = FlowExecutionId(Uuid::new_v4());
        insert(&db, id, Some("my_day_briefing"), "reserved").await;
        let flow = PartiallyAbortingFlow {
            active: Mutex::new(vec![snapshot(id, first), snapshot(id, second)]),
            calls: Mutex::new(vec![]),
            fail: second,
        };
        assert!(sweep(dir.path(), &mut db, &flow).await.is_err());
        let retry = RecordingFlow {
            calls: Mutex::new(vec![]),
            active: flow.active.lock().unwrap().clone(),
            missing: None,
        };
        sweep(dir.path(), &mut db, &retry).await.unwrap();
        assert_eq!(
            *retry.calls.lock().unwrap(),
            vec![Call::List, Call::Abort(second), Call::Delete(id)]
        );
        assert_eq!(state(&db, id).await, None);
    }

    #[tokio::test]
    async fn own_inactive_replica_allows_completion() {
        let (dir, mut db) = fixture().await;
        let id = FlowId(Uuid::new_v4());
        insert(&db, id, Some("my_day_briefing"), "retired").await;
        let flow = FailingFlow {
            phase: "same",
            id,
            execution: FlowExecutionId(Uuid::new_v4()),
            calls: Mutex::new(vec![]),
        };
        sweep(dir.path(), &mut db, &flow).await.unwrap();
        assert_eq!(state(&db, id).await, None);
    }

    #[tokio::test]
    async fn unsafe_workspace_is_deferred_without_hiding_other_cleanup() {
        let (dir, mut db) = fixture().await;
        let unsafe_flow = FlowId(Uuid::new_v4());
        let other_flow = FlowId(Uuid::new_v4());
        let ordinary = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        let root_id = Uuid::new_v4().to_string();
        insert(&db, unsafe_flow, Some("my_day_briefing"), "provisioned").await;
        insert(&db, ordinary, None, "provisioned").await;
        db.execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('q', 'other', 1)",
            (),
        )
        .await
        .unwrap();
        db.execute(
            "INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, owner_machine, purpose, provision_state) VALUES (?1, 'q', 'task', '', ?2, 'owner', 'my_day_briefing', 'reserved')",
            (other_flow.to_string(), Uuid::new_v4().to_string()),
        ).await.unwrap();
        let root = json!({
            "root_id": root_id.clone(), "execution_id": execution, "flow_id": unsafe_flow,
            "kind": "FreshCheckout", "project_root": "/fixture/project",
            "mount_point": "/fixture/execution", "managed_parent": null,
            "commit_id": "fixture", "scope": [], "phase_branch": null
        });
        db.execute(
            "INSERT INTO workspace_roots (root_id, execution_id, record_json, created_at) VALUES (?1, ?2, ?3, 1)",
            (root_id.as_str(), execution.to_string(), root.to_string()),
        )
        .await
        .unwrap();
        let flow = RecordingFlow {
            calls: Mutex::new(vec![]),
            active: vec![],
            missing: None,
        };
        sweep(dir.path(), &mut db, &flow).await.unwrap();
        assert_eq!(state(&db, unsafe_flow).await.as_deref(), Some("provisioned"));
        assert_eq!(state(&db, other_flow).await, None);
        let mut roots = db
            .query("SELECT 1 FROM workspace_roots WHERE root_id = ?1", (root_id.as_str(),))
            .await
            .unwrap();
        assert!(roots.next().await.unwrap().is_some());
        let mut listed = db
            .query(include_str!("queries/list_project_routines.sql"), ("p",))
            .await
            .unwrap();
        assert_eq!(
            listed
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            ordinary.to_string()
        );
        assert!(listed.next().await.unwrap().is_none());
    }
}
