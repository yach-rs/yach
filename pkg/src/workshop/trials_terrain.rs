//! Disposable delegated Terrain trials.

use aves::flow::{FlowExecutionStatus, FlowId};
use serde_json::{Value, json};
use tokio::sync::mpsc::Sender;
use turso::Connection;
use uuid::Uuid;

use super::messages::WorkshopResponse;
use super::trials::{TrialRuntime, TrialRuntimeError};
use super::types::{RoomPayload, TerrainPayload, TrialRow, TrialSource, WorkshopError};
use crate::project::LaunchDelegatedTrialInput;

const CLAIM: &str = include_str!("queries/claim_terrain_trial.sql");
const FAIL_PENDING: &str = include_str!("queries/fail_missing_terrain_baseline.sql");
const FAIL_RUNNING: &str = include_str!("queries/fail_trial.sql");
const LIST: &str = include_str!("queries/delegated_trials.sql");
const RECORD: &str = include_str!("queries/record_delegated_trial.sql");
const ACK: &str = include_str!("queries/acknowledge_delegated_trial.sql");

pub(super) async fn run(
    connection: &Connection,
    runtime: &dyn TrialRuntime,
    broadcasts: &Sender<WorkshopResponse>,
    id: Uuid,
    row: &TrialRow,
    payload: &TerrainPayload,
) -> Result<(), WorkshopError> {
    let baseline = row.baseline.as_ref().ok_or(WorkshopError::InvalidInput)?;
    let project = match row.source.as_ref().ok_or(WorkshopError::InvalidInput)? {
        TrialSource::RecordedLanding { project_id, .. }
        | TrialSource::GitCommit { project_id, .. }
        | TrialSource::ProjectRoot { project_id } => project_id.clone(),
    };
    let definition = runtime.terrain_definition(baseline).await;
    let base = runtime.terrain_base(&project).await;
    let (mut definition, base_commit) = match (definition, base) {
        (Ok(definition), Ok(base)) => (definition, base),
        (definition, base) => {
            let _errors = (definition.err(), base.err());
            connection
                .execute(
                    FAIL_PENDING,
                    (
                        id.to_string(),
                        json!({"reason":"terrain_prerequisite_unavailable"}).to_string(),
                    ),
                )
                .await?;
            let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
            return Ok(());
        }
    };
    let flow_id = FlowId(Uuid::new_v4());
    let delegation_id = Uuid::new_v4();
    definition.flow_id = flow_id;
    definition.revision = 1;
    definition.automatic_enabled = false;
    if connection
        .execute(CLAIM, (id.to_string(), flow_id.to_string(), delegation_id.to_string()))
        .await?
        != 1
    {
        return Err(WorkshopError::InvalidTransition);
    }
    let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
    if let Err(_error @ TrialRuntimeError::Terrain { rejected: true, .. }) = runtime
        .terrain_launch(LaunchDelegatedTrialInput {
            project_id: project,
            trial_id: id,
            executor: payload.machine.clone(),
            flow_id,
            definition,
            base_commit,
            delegation_id,
        })
        .await
    {
        connection
            .execute(
                FAIL_RUNNING,
                (
                    id.to_string(),
                    "failed",
                    json!({"reason":"delegated_launch_rejected"}).to_string(),
                    flow_id.to_string(),
                ),
            )
            .await?;
        let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use aves::flow::{FlowDefinition, FlowExecutionId, FlowId};
    use serde_json::{Value, json};
    use std::sync::Mutex;
    use uuid::Uuid;

    use super::*;
    use crate::project::delegation::{
        DelegationManifest, DelegationPhase, DelegationPurpose, DelegationRecord, DelegationTerminalEvidence,
    };
    use crate::project::workspace::HandedOverProjectRoot;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use crate::workshop::trials::{TrialIntent, run_trial};
    use crate::workshop::types::TrialBaseline;

    struct Fake {
        directory: std::path::PathBuf,
        launches: Mutex<usize>,
        record: Mutex<Option<DelegationRecord>>,
        available: Mutex<bool>,
        acknowledgements: Mutex<usize>,
    }

    #[async_trait]
    impl TrialRuntime for Fake {
        async fn terrain_definition(&self, _: &TrialBaseline) -> Result<FlowDefinition, TrialRuntimeError> {
            Ok(FlowDefinition {
                flow_id: FlowId(Uuid::new_v4()), name: "baseline".into(), revision: 2,
                graph: serde_json::from_value(json!({"version":1,"root":{"type":"Leaf","node":{"node_kind":"EchoNode","id":Uuid::new_v4(),"label":"echo","constraints":{"runtime":{},"capabilities":[]},"data_space":{"code_paths":[],"state_paths":[]},"configuration":{},"inputs":[],"outputs":[]}}})).unwrap(),
                blackboard_defaults: json!({}), editor_metadata: json!({}), automatic_enabled: true, workspace_mappings: Vec::new(),
            })
        }
        async fn terrain_base(&self, _: &str) -> Result<String, TrialRuntimeError> {
            Ok("base".into())
        }
        async fn terrain_launch(
            &self,
            input: LaunchDelegatedTrialInput,
        ) -> Result<DelegationRecord, TrialRuntimeError> {
            let db = open_local_db(&self.directory).await.unwrap();
            let connection = aves::utils::database::connect_database(&db).await.unwrap();
            let mut rows = connection
                .query(
                    "SELECT flow_id, delegation_id, status FROM workshop_trials WHERE id = ?1",
                    (input.trial_id.to_string(),),
                )
                .await
                .unwrap();
            let row = rows.next().await.unwrap().unwrap();
            assert_eq!(row.get::<String>(0).unwrap(), input.flow_id.to_string());
            assert_eq!(row.get::<String>(1).unwrap(), input.delegation_id.to_string());
            assert_eq!(row.get::<String>(2).unwrap(), "running");
            assert_eq!(input.definition.revision, 1);
            assert!(!input.definition.automatic_enabled);
            let execution = FlowExecutionId(Uuid::new_v4());
            *self.record.lock().unwrap() = Some(DelegationRecord {
                manifest: DelegationManifest {
                    purpose: DelegationPurpose::WorkshopTrial {
                        trial_id: input.trial_id,
                    },
                    project_id: input.project_id,
                    controller: input.executor.clone(),
                    executor: input.executor,
                    flow_id: input.flow_id,
                    base_commit: input.base_commit,
                    definition: input.definition,
                    interactive_launch: None,
                    interactive_subject: None,
                    context: None,
                    session_name: None,
                    transfer_grants: vec![],
                },
                phase: DelegationPhase::Finished,
                execution_id: Some(execution),
                record_read_revoked: false,
                result: None,
                trial_terminal: Some(DelegationTerminalEvidence {
                    flow_id: input.flow_id,
                    execution_id: execution,
                    status: FlowExecutionStatus::Succeeded,
                    correlations: vec![],
                }),
            });
            *self.launches.lock().unwrap() += 1;
            Err(TrialRuntimeError::Terrain {
                rejected: false,
                source: None,
            })
        }
        async fn terrain_read(
            &self,
            _: Uuid,
            _: aves::auth::MachineIssuerId,
        ) -> Result<DelegationRecord, TrialRuntimeError> {
            if !*self.available.lock().unwrap() {
                return Err(TrialRuntimeError::Terrain {
                    rejected: false,
                    source: None,
                });
            }
            Ok(self.record.lock().unwrap().as_ref().unwrap().clone())
        }
        async fn terrain_acknowledge(&self, _: Uuid, _: aves::auth::MachineIssuerId) -> Result<(), TrialRuntimeError> {
            let db = open_local_db(&self.directory).await.unwrap();
            let connection = aves::utils::database::connect_database(&db).await.unwrap();
            let mut rows = connection
                .query("SELECT status, observed_json FROM workshop_trials", ())
                .await
                .unwrap();
            let row = rows.next().await.unwrap().unwrap();
            assert_eq!(row.get::<String>(0).unwrap(), "succeeded");
            assert_eq!(
                serde_json::from_str::<Value>(&row.get::<String>(1).unwrap()).unwrap()["acknowledged"],
                false
            );
            *self.acknowledgements.lock().unwrap() += 1;
            Ok(())
        }
        async fn create_flow(&self, _: FlowDefinition) -> Result<(), TrialRuntimeError> {
            unreachable!()
        }
        async fn save_intent(&self, _: TrialIntent) -> Result<(), TrialRuntimeError> {
            unreachable!()
        }
        async fn start(&self, _: FlowId, _: Value) -> Result<FlowExecutionId, TrialRuntimeError> {
            unreachable!()
        }
        async fn list_active(&self, _: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError> {
            unreachable!()
        }
        async fn list_terminal(&self, _: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError> {
            unreachable!()
        }
        async fn project_root(&self, _: &str) -> Result<Option<HandedOverProjectRoot>, TrialRuntimeError> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn claim_precedes_ambiguous_launch_and_retry_never_relaunches() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let db = open_local_db(directory.path()).await.unwrap();
        let connection = aves::utils::database::connect_database(&db).await.unwrap();
        let id = Uuid::new_v4();
        let machine = aves::auth::MachineIssuerId::from(iroh::SecretKey::generate().public());
        let payload = json!({"room":"terrain","payloadVersion":1,"machine":machine,"scope":"stages"});
        let baseline = serde_json::to_value(TrialBaseline {
            flow_id: FlowId(Uuid::new_v4()),
            execution_id: Uuid::new_v4().to_string(),
        })
        .unwrap();
        let source = serde_json::to_value(TrialSource::ProjectRoot { project_id: "p".into() }).unwrap();
        connection.execute("INSERT INTO workshop_intents (id, room, objective, state, created_at, updated_at) VALUES ('i', 'terrain', 'trial', 'trial', 1, 1)", ()).await.unwrap();
        connection.execute("INSERT INTO workshop_trials (id,intent_id,payload_json,payload_version,source_json,baseline_json,status,created_at,updated_at) VALUES (?1,'i',?2,1,?3,?4,'pending',1,1)", (id.to_string(), payload.to_string(), source.to_string(), baseline.to_string())).await.unwrap();
        let fake = Fake {
            directory: directory.path().to_path_buf(),
            launches: Mutex::new(0),
            record: Mutex::new(None),
            available: Mutex::new(false),
            acknowledgements: Mutex::new(0),
        };
        let (sender, _receiver) = tokio::sync::mpsc::channel(16);
        let trial = run_trial(directory.path(), &fake, &sender, id)
            .await
            .unwrap();
        assert_eq!(trial.status, crate::workshop::types::TrialStatus::Running);
        assert!(
            run_trial(directory.path(), &fake, &sender, id)
                .await
                .is_err()
        );
        assert_eq!(*fake.launches.lock().unwrap(), 1);
        reconcile(&connection, &fake, &sender).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT status, result_json FROM workshop_trials WHERE id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), "uncertain");
        assert_eq!(
            serde_json::from_str::<Value>(&row.get::<String>(1).unwrap()).unwrap()["reason"],
            "delegated_evidence_unavailable"
        );
        drop(rows);
        *fake.available.lock().unwrap() = true;
        reconcile(&connection, &fake, &sender).await.unwrap();
        reconcile(&connection, &fake, &sender).await.unwrap();
        assert_eq!(*fake.acknowledgements.lock().unwrap(), 1);
        let mut rows = connection
            .query(
                "SELECT status, observed_json FROM workshop_trials WHERE id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), "succeeded");
        assert_eq!(
            serde_json::from_str::<Value>(&row.get::<String>(1).unwrap()).unwrap()["acknowledged"],
            true
        );
    }
}

pub(super) async fn reconcile(
    connection: &Connection,
    runtime: &dyn TrialRuntime,
    broadcasts: &Sender<WorkshopResponse>,
) -> Result<(), WorkshopError> {
    let mut rows = connection.query(LIST, ()).await?;
    let mut trials = Vec::new();
    while let Some(row) = rows.next().await? {
        trials.push((
            row.get::<String>(0)?,
            row.get::<String>(1)?,
            row.get::<String>(2)?,
            row.get::<String>(3)?,
            row.get::<String>(4)?,
            row.get::<Option<String>>(5)?,
        ));
    }
    drop(rows);
    for (id, payload, flow, delegation, status, observed) in trials {
        let RoomPayload::Terrain(payload) = RoomPayload::decode(&payload)? else {
            continue;
        };
        let delegation_id = Uuid::parse_str(&delegation).map_err(|_| WorkshopError::InvalidInput)?;
        if observed.is_some() && status != "running" && status != "uncertain" {
            if runtime
                .terrain_acknowledge(delegation_id, payload.machine)
                .await
                .is_ok()
            {
                connection.execute(ACK, (id, delegation)).await?;
                let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
            }
            continue;
        }
        let record = match runtime
            .terrain_read(delegation_id, payload.machine.clone())
            .await
        {
            Ok(record) => record,
            Err(_error) => {
                connection
                    .execute(
                        RECORD,
                        (
                            id,
                            "uncertain",
                            Option::<String>::None,
                            Option::<String>::None,
                            Option::<String>::None,
                            Some(json!({"reason":"delegated_evidence_unavailable"}).to_string()),
                            delegation,
                        ),
                    )
                    .await?;
                let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
                continue;
            }
        };
        let Some(evidence) = record.trial_terminal else {
            if matches!(
                record.phase,
                crate::project::delegation::DelegationPhase::Finished
                    | crate::project::delegation::DelegationPhase::Landed
                    | crate::project::delegation::DelegationPhase::Failed
            ) {
                connection
                    .execute(
                        RECORD,
                        (
                            id,
                            "uncertain",
                            Option::<String>::None,
                            Option::<String>::None,
                            Option::<String>::None,
                            Some(json!({"reason":"delegated_evidence_unavailable"}).to_string()),
                            delegation,
                        ),
                    )
                    .await?;
                let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
            }
            continue;
        };
        if evidence.flow_id.to_string() != flow
            || record.execution_id != Some(evidence.execution_id)
            || evidence
                .correlations
                .iter()
                .any(|c| c.flow_id != evidence.flow_id || c.flow_execution_id != evidence.execution_id)
        {
            connection
                .execute(
                    RECORD,
                    (
                        id,
                        "uncertain",
                        Option::<String>::None,
                        Option::<String>::None,
                        Option::<String>::None,
                        Some(json!({"reason":"delegated_evidence_unavailable"}).to_string()),
                        delegation,
                    ),
                )
                .await?;
            let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
            continue;
        }
        let (status, outcome) = match evidence.status {
            FlowExecutionStatus::Succeeded => ("succeeded", "succeeded"),
            FlowExecutionStatus::Failed => ("failed", "failed"),
            FlowExecutionStatus::Aborted => ("failed", "aborted"),
            _ => {
                connection
                    .execute(
                        RECORD,
                        (
                            id,
                            "uncertain",
                            Option::<String>::None,
                            Option::<String>::None,
                            Option::<String>::None,
                            Some(json!({"reason":"delegated_evidence_unavailable"}).to_string()),
                            delegation,
                        ),
                    )
                    .await?;
                let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
                continue;
            }
        };
        let observed: Value = json!({"flowId": evidence.flow_id, "executionId": evidence.execution_id, "status": outcome, "nodeCorrelations": evidence.correlations, "executorMachine": payload.machine.clone(), "acknowledged": false});
        connection
            .execute(
                RECORD,
                (
                    id.clone(),
                    status,
                    Some(json!(outcome).to_string()),
                    Some(evidence.execution_id.to_string()),
                    Some(observed.to_string()),
                    Option::<String>::None,
                    delegation.clone(),
                ),
            )
            .await?;
        let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
        if runtime
            .terrain_acknowledge(delegation_id, payload.machine)
            .await
            .is_ok()
        {
            connection.execute(ACK, (id, delegation)).await?;
            let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
        }
    }
    Ok(())
}
