//! Read-only comparison against retained publication outcomes.

use serde_json::{Value, json};
use tokio::sync::mpsc;
use turso::Connection;
use uuid::Uuid;

use super::messages::WorkshopResponse;
use super::trials::{TrialRuntime, TrialRuntimeError};
use super::types::{PublicationPayload, TrialSource, TrialStatus, WorkshopError};
use crate::application_ui::labels::workshop as labels;
use crate::publishing::OperationStatus;

const CLAIM: &str = include_str!("queries/claim_publication_trial.sql");
const FINISH: &str = include_str!("queries/finish_publication_trial.sql");

pub(super) async fn run(
    connection: &Connection,
    runtime: &dyn TrialRuntime,
    broadcasts: &mpsc::Sender<WorkshopResponse>,
    trial_id: Uuid,
    source: Option<&TrialSource>,
    payload: PublicationPayload,
) -> Result<(), WorkshopError> {
    if connection.execute(CLAIM, (trial_id.to_string(),)).await? != 1 {
        return Err(WorkshopError::InvalidTransition);
    }
    let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
    let (status, result, observed, _error) = replay(runtime, source, &payload).await;
    let changed = connection
        .execute(
            FINISH,
            (
                trial_id.to_string(),
                status.as_str(),
                serde_json::to_string(&result)?,
                serde_json::to_string(&observed)?,
            ),
        )
        .await?;
    if changed != 1 {
        return Err(WorkshopError::InvalidTransition);
    }
    let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
    Ok(())
}

async fn replay(
    runtime: &dyn TrialRuntime,
    source: Option<&TrialSource>,
    payload: &PublicationPayload,
) -> (TrialStatus, Value, Value, Option<TrialRuntimeError>) {
    let project_id = match source {
        Some(
            TrialSource::RecordedLanding { project_id, .. }
            | TrialSource::GitCommit { project_id, .. }
            | TrialSource::ProjectRoot { project_id },
        ) if !project_id.trim().is_empty() => project_id,
        _ => return failure("missing_project", None),
    };
    let mut operations = match runtime.publication_operations(project_id).await {
        Ok(operations) => operations,
        Err(error) => return failure("publishing_unavailable", Some(error)),
    };
    let configuration = match runtime
        .publication_settings(&payload.provider, payload.settings.clone())
        .await
    {
        Ok(Some(configuration)) => configuration,
        Ok(None) => return failure("invalid_provider_settings", None),
        Err(error) => return failure("publishing_unavailable", Some(error)),
    };
    operations.retain(|operation| {
        operation
            .project_id
            .as_ref()
            .is_some_and(|id| id.0 == *project_id)
            && operation.provider == payload.provider
            && operation.status != OperationStatus::Running
    });
    operations.sort_by_key(|operation| operation.id);
    let mut replayed = Vec::with_capacity(operations.len());
    for operation in operations {
        let execution = match runtime.publication_execution(project_id, &operation).await {
            Ok(execution) => execution,
            Err(error) => return failure("execution_record_unavailable", Some(error)),
        };
        let changed = execution
            .node_configuration
            .as_ref()
            .map_or_else(|| json!("unrecoverable"), |original| json!(original != &configuration));
        replayed.push(json!({
            "operation_id": operation.id,
            "original_destination": operation.destination,
            "candidate_destination": payload.destination,
            "original_items": operation.result.map(|result| result.items),
            "candidate_node_configuration": configuration,
            "configuration_changed": changed,
            "execution_record": execution.record,
        }));
    }
    let count = replayed.len();
    let result = json!({"replayed": replayed, "eligible_count": count, "intentionally_no_publish": true,
        "reason": if count == 0 { Some("no retained publications") } else { None },
        "baseline_missing": if count == 0 { Some(labels::PUBLICATION_BASELINE_MISSING) } else { None },
        "baseline_note": if count == 0 { Some(labels::PUBLICATION_FRESH_BASELINE) } else { None }});
    let observed = json!({"eligible_count": count, "replayed_count": count});
    (
        if count == 0 {
            TrialStatus::Inconclusive
        } else {
            TrialStatus::Succeeded
        },
        result,
        observed,
        None,
    )
}

fn failure(reason: &str, error: Option<TrialRuntimeError>) -> (TrialStatus, Value, Value, Option<TrialRuntimeError>) {
    (
        TrialStatus::Failed,
        json!({"reason": reason, "intentionally_no_publish": true}),
        json!({"eligible_count": 0, "replayed_count": 0}),
        error,
    )
}

// --- publication trial (subtask 06) ---
#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use aves::flow::{FlowDefinition, FlowExecutionId, FlowId};
    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::{TrialSource, TrialStatus, replay};
    use crate::project::workspace::HandedOverProjectRoot;
    use crate::publishing::{OperationRecord, OperationStatus};
    use crate::ticket::{ProjectId, TicketId};
    use crate::workshop::trials::{PublicationExecution, TrialIntent, TrialRuntime, TrialRuntimeError};
    use crate::workshop::types::PublicationPayload;

    struct Fake {
        operations: Vec<OperationRecord>,
        original: Option<Value>,
        unavailable: bool,
    }

    #[async_trait]
    impl TrialRuntime for Fake {
        async fn publication_operations(&self, _: &str) -> Result<Vec<OperationRecord>, TrialRuntimeError> {
            if self.unavailable {
                Err(TrialRuntimeError::Unavailable)
            } else {
                Ok(self.operations.clone())
            }
        }
        async fn publication_settings(&self, _: &str, settings: Value) -> Result<Option<Value>, TrialRuntimeError> {
            Ok(Some(settings))
        }
        async fn publication_execution(
            &self,
            _: &str,
            _: &OperationRecord,
        ) -> Result<PublicationExecution, TrialRuntimeError> {
            Ok(PublicationExecution {
                record: json!({}),
                node_configuration: self.original.clone(),
            })
        }
        async fn create_flow(&self, _: FlowDefinition) -> Result<(), TrialRuntimeError> {
            panic!("publication must not create a flow")
        }
        async fn save_intent(&self, _: TrialIntent) -> Result<(), TrialRuntimeError> {
            panic!("publication must not create an intent")
        }
        async fn start(&self, _: FlowId, _: Value) -> Result<FlowExecutionId, TrialRuntimeError> {
            panic!("publication must not start a flow")
        }
        async fn list_active(&self, _: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError> {
            panic!("unexpected flow query")
        }
        async fn list_terminal(&self, _: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError> {
            panic!("unexpected flow query")
        }
        async fn project_root(&self, _: &str) -> Result<Option<HandedOverProjectRoot>, TrialRuntimeError> {
            panic!("unexpected root query")
        }
    }

    fn operation(provider: &str) -> OperationRecord {
        OperationRecord {
            id: Uuid::from_u128(1),
            flow_id: FlowId(Uuid::from_u128(2)),
            flow_node_id: "node".into(),
            flow_execution_id: FlowExecutionId(Uuid::from_u128(3)),
            project_id: Some(ProjectId("project".into())),
            ticket_id: Some(TicketId("ticket".into())),
            provider: provider.into(),
            destination: "old".into(),
            status: OperationStatus::Succeeded,
            result: None,
            started_at: 1,
            finished_at: Some(2),
            workshop_pin_json: None,
            workshop_pin_matched: None,
        }
    }

    fn payload() -> PublicationPayload {
        PublicationPayload {
            payload_version: 1,
            provider: "provider".into(),
            destination: "new".into(),
            settings: json!({"target":"new"}),
        }
    }
    fn source() -> TrialSource {
        TrialSource::ProjectRoot {
            project_id: "project".into(),
        }
    }

    #[tokio::test]
    async fn replay_is_read_only_and_compares_recoverable_configuration() {
        let fake = Fake {
            operations: vec![operation("provider")],
            original: Some(json!({"target":"old"})),
            unavailable: false,
        };
        let (status, result, observed, _) = replay(&fake, Some(&source()), &payload()).await;
        assert_eq!(status, TrialStatus::Succeeded);
        assert_eq!(result["intentionally_no_publish"], true);
        assert_eq!(result["replayed"][0]["configuration_changed"], true);
        assert_eq!(result["replayed"][0]["candidate_destination"], "new");
        assert_eq!(observed["eligible_count"], 1);
    }

    #[tokio::test]
    async fn missing_original_configuration_is_not_guessed() {
        let fake = Fake {
            operations: vec![operation("provider")],
            original: None,
            unavailable: false,
        };
        let (_, result, _, _) = replay(&fake, Some(&source()), &payload()).await;
        assert_eq!(result["replayed"][0]["configuration_changed"], "unrecoverable");
    }

    #[tokio::test]
    async fn empty_and_different_provider_are_inconclusive() {
        for operations in [vec![], vec![operation("other")]] {
            let fake = Fake {
                operations,
                original: None,
                unavailable: false,
            };
            let (status, result, _, _) = replay(&fake, Some(&source()), &payload()).await;
            assert_eq!(status, TrialStatus::Inconclusive);
            assert_eq!(result["reason"], "no retained publications");
            assert_eq!(result["eligible_count"], 0);
        }
    }

    #[tokio::test]
    async fn missing_project_and_unavailable_publishing_fail() {
        let fake = Fake {
            operations: vec![],
            original: None,
            unavailable: true,
        };
        let (status, result, _, _) = replay(&fake, None, &payload()).await;
        assert_eq!(status, TrialStatus::Failed);
        assert_eq!(result["reason"], "missing_project");
        let (status, result, _, _) = replay(&fake, Some(&source()), &payload()).await;
        assert_eq!(status, TrialStatus::Failed);
        assert_eq!(result["reason"], "publishing_unavailable");
    }

    #[tokio::test]
    async fn replay_persists_terminal_result_without_flow_and_broadcasts() {
        let directory = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(directory.path())
            .await
            .unwrap();
        let database = crate::utils::database::open_local_db(directory.path())
            .await
            .unwrap();
        let connection = aves::utils::database::connect_database(&database)
            .await
            .unwrap();
        let id = Uuid::new_v4();
        connection.execute("INSERT INTO workshop_intents (id, room, objective, state, created_at, updated_at) VALUES ('intent', 'publication', 'trial', 'trial', 1, 1)", ()).await.unwrap();
        let encoded = serde_json::to_string(&crate::workshop::types::RoomPayload::Publication(payload())).unwrap();
        let source_json = serde_json::to_string(&source()).unwrap();
        connection.execute("INSERT INTO workshop_trials (id, intent_id, payload_json, payload_version, source_json, status, created_at, updated_at) VALUES (?1, 'intent', ?2, 1, ?3, 'pending', 1, 1)", (id.to_string(), encoded, source_json)).await.unwrap();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
        let fake = Fake {
            operations: vec![operation("provider")],
            original: None,
            unavailable: false,
        };
        crate::workshop::trials::run_trial(directory.path(), &fake, &sender, id)
            .await
            .unwrap();
        let mut rows = connection.query("SELECT status, flow_id, flow_outcome, comparison_outcome, result_json, observed_json FROM workshop_trials WHERE id = ?1", (id.to_string(),)).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), "succeeded");
        assert_eq!(row.get::<Option<String>>(1).unwrap(), None);
        assert_eq!(row.get::<Option<String>>(2).unwrap(), None);
        assert_eq!(row.get::<Option<String>>(3).unwrap(), None);
        let result: Value = serde_json::from_str(&row.get::<String>(4).unwrap()).unwrap();
        let observed: Value = serde_json::from_str(&row.get::<String>(5).unwrap()).unwrap();
        assert_eq!(result["intentionally_no_publish"], true);
        assert_eq!(observed["replayed_count"], 1);
        assert!(matches!(
            receiver.try_recv(),
            Ok(crate::workshop::messages::WorkshopResponse::TrialsChanged)
        ));
        assert!(matches!(
            receiver.try_recv(),
            Ok(crate::workshop::messages::WorkshopResponse::TrialsChanged)
        ));
    }
}
