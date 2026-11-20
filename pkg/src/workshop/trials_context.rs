//! Launch a Context trial as a researcher team session.

use std::path::PathBuf;

use serde_json::json;
use tokio::sync::mpsc;
use turso::Connection;
use uuid::Uuid;

use super::messages::WorkshopResponse;
use super::trials::{TrialRuntime, TrialRuntimeError};
use super::types::{ContextPayload, LaunchType, TrialStatus, WorkshopError};

const CLAIM: &str = include_str!("queries/claim_publication_trial.sql");
const FINISH: &str = include_str!("queries/finish_publication_trial.sql");
const INSERT_USE: &str = include_str!("queries/insert_context_trial_use.sql");
const UPDATE_USE: &str = include_str!("queries/update_context_trial_use.sql");
const UPDATE_OBSERVED: &str = include_str!("queries/update_context_trial_observed.sql");

// --- context trial (subtask 06) ---
pub(super) struct ContextLaunch {
    pub(super) project_id: String,
    pub(super) root: PathBuf,
    pub(super) provider: String,
    pub(super) leader: String,
}

pub(super) fn session_input(
    launch: &ContextLaunch,
    root: PathBuf,
    id: corv::DiscussSessionId,
) -> corv::NewSessionInput {
    corv::NewSessionInput {
        launch_config: None,
        discuss_session_id: id,
        agent_key: launch.provider.clone(),
        session_name: None,
        setup: Some(corv::DiscussSessionSetup::TeamAtRoot {
            leader_id: launch.leader.clone(),
        }),
        session_cwd: Some(root),
        application_mcp_enabled: None,
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum ContextFailure {
    Unavailable,
    MaterializationFailed,
    RootFailed,
    StartFailed,
}

impl ContextFailure {
    fn reason(self) -> &'static str {
        match self {
            Self::Unavailable => "context_unavailable",
            Self::MaterializationFailed => "context_materialization_failed",
            Self::RootFailed => "trial_root_failed",
            Self::StartFailed => "session_start_failed",
        }
    }
}

pub(super) async fn run(
    connection: &Connection,
    runtime: &dyn TrialRuntime,
    broadcasts: &mpsc::Sender<WorkshopResponse>,
    trial: Uuid,
    intent: &str,
    payload: &ContextPayload,
) -> Result<(), WorkshopError> {
    if connection.execute(CLAIM, (trial.to_string(),)).await? != 1 {
        return Err(WorkshopError::InvalidTransition);
    }
    let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
    let launch = match runtime.context_prepare(trial, payload).await {
        Ok(launch) => launch,
        Err(error) => return fail(connection, broadcasts, trial, error).await,
    };
    let root = launch.root.join("trials").join(trial.to_string());
    if let Err(source) = tokio::fs::create_dir_all(&root).await {
        return fail(
            connection,
            broadcasts,
            trial,
            TrialRuntimeError::context(ContextFailure::RootFailed, source),
        )
        .await;
    }
    connection
        .execute(
            INSERT_USE,
            (
                trial.to_string(),
                launch.project_id.as_str(),
                json!({"intent_id": intent}).to_string(),
                LaunchType::Session.as_str(),
            ),
        )
        .await?;
    let session = match runtime.context_start(&launch, root).await {
        Ok(session) => session,
        Err(error) => return fail(connection, broadcasts, trial, error).await,
    };
    if connection
        .execute(UPDATE_USE, (trial.to_string(), session.to_string()))
        .await?
        != 1
    {
        return Err(WorkshopError::InvalidTransition);
    }
    let observed = json!({"session_id": session.to_string(), "provider": launch.provider});
    if connection
        .execute(UPDATE_OBSERVED, (trial.to_string(), observed.to_string()))
        .await?
        != 1
    {
        return Err(WorkshopError::InvalidTransition);
    }
    let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
    Ok(())
}

async fn fail(
    connection: &Connection,
    broadcasts: &mpsc::Sender<WorkshopResponse>,
    trial: Uuid,
    error: TrialRuntimeError,
) -> Result<(), WorkshopError> {
    let failure = match &error {
        TrialRuntimeError::Context { failure, .. } => *failure,
        TrialRuntimeError::ContextMaterialization(source) => {
            let _ = source.0;
            ContextFailure::MaterializationFailed
        }
        _ => ContextFailure::Unavailable,
    };
    if connection
        .execute(
            FINISH,
            (
                trial.to_string(),
                TrialStatus::Failed.as_str(),
                json!({"reason": failure.reason()}).to_string(),
                json!({}).to_string(),
            ),
        )
        .await?
        != 1
    {
        return Err(WorkshopError::InvalidTransition);
    }
    let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
    Ok(())
}

// --- context trial (subtask 06) ---
#[cfg(test)]
mod tests {
    use super::{ContextFailure, ContextLaunch};
    use crate::project::workspace::HandedOverProjectRoot;
    use crate::workshop::trials::{TrialIntent, TrialRuntime, TrialRuntimeError};
    use crate::workshop::types::{ContextPayload, RoomPayload, TrialStatus};
    use async_trait::async_trait;
    use aves::flow::{FlowDefinition, FlowExecutionId, FlowId};
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use std::sync::Mutex;
    use uuid::Uuid;

    struct Fake {
        root: PathBuf,
        fail: bool,
        seen: Mutex<bool>,
    }
    #[test]
    fn session_uses_the_materialized_team_at_trial_root() {
        let launch = ContextLaunch {
            project_id: "researcher".into(),
            root: "/root".into(),
            provider: "provider".into(),
            leader: "trial-team".into(),
        };
        let input = super::session_input(&launch, "/root/trials/id".into(), corv::DiscussSessionId::new());
        assert!(
            matches!(input.setup, Some(corv::DiscussSessionSetup::TeamAtRoot { leader_id }) if leader_id == "trial-team")
        );
        assert_eq!(input.session_cwd, Some(PathBuf::from("/root/trials/id")));
    }
    #[async_trait]
    impl TrialRuntime for Fake {
        async fn context_prepare(&self, trial: Uuid, _: &ContextPayload) -> Result<ContextLaunch, TrialRuntimeError> {
            Ok(ContextLaunch {
                project_id: "researcher".into(),
                root: self.root.clone(),
                provider: "provider".into(),
                leader: ["workshop-trial-", &trial.to_string()].concat(),
            })
        }
        async fn context_start(
            &self,
            launch: &ContextLaunch,
            root: PathBuf,
        ) -> Result<corv::DiscussSessionId, TrialRuntimeError> {
            let database = crate::utils::database::open_local_db(&self.root)
                .await
                .unwrap();
            let connection = aves::utils::database::connect_database(&database)
                .await
                .unwrap();
            let mut rows = connection
                .query(
                    "SELECT target_json, session_id FROM workshop_launch_uses WHERE adoption_id = ?1",
                    (root.file_name().unwrap().to_str().unwrap(),),
                )
                .await
                .unwrap();
            let row = rows.next().await.unwrap().unwrap();
            assert_eq!(row.get::<String>(0).unwrap(), json!({"intent_id":"intent"}).to_string());
            assert_eq!(row.get::<Option<String>>(1).unwrap(), None);
            assert_eq!(
                launch.leader,
                ["workshop-trial-", root.file_name().unwrap().to_str().unwrap()].concat()
            );
            assert!(root.is_dir());
            *self.seen.lock().unwrap() = true;
            if self.fail {
                Err(TrialRuntimeError::Context {
                    failure: ContextFailure::StartFailed,
                    source: None,
                })
            } else {
                Ok(corv::DiscussSessionId::new())
            }
        }
        async fn create_flow(&self, _: FlowDefinition) -> Result<(), TrialRuntimeError> {
            panic!("unexpected flow")
        }
        async fn save_intent(&self, _: TrialIntent) -> Result<(), TrialRuntimeError> {
            panic!("unexpected intent")
        }
        async fn start(&self, _: FlowId, _: Value) -> Result<FlowExecutionId, TrialRuntimeError> {
            panic!("unexpected flow")
        }
        async fn list_active(&self, _: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError> {
            panic!("unexpected flow")
        }
        async fn list_terminal(&self, _: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError> {
            panic!("unexpected flow")
        }
        async fn project_root(&self, _: &str) -> Result<Option<HandedOverProjectRoot>, TrialRuntimeError> {
            panic!("unexpected root")
        }
    }

    #[tokio::test]
    async fn session_launch_is_recorded_before_start_and_failure_is_terminal() {
        for fail in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            crate::utils::migrations::apply_all_migrations(dir.path())
                .await
                .unwrap();
            let db = crate::utils::database::open_local_db(dir.path())
                .await
                .unwrap();
            let connection = aves::utils::database::connect_database(&db).await.unwrap();
            let id = Uuid::new_v4();
            connection.execute("INSERT INTO workshop_intents (id, room, objective, state, created_at, updated_at) VALUES ('intent', 'context', 'trial', 'trial', 1, 1)", ()).await.unwrap();
            let payload = RoomPayload::Context(ContextPayload {
                payload_version: 1,
                instructions: "test".into(),
                guidance: vec![],
                knowledge_ids: vec![],
            });
            connection.execute("INSERT INTO workshop_trials (id, intent_id, payload_json, payload_version, status, created_at, updated_at) VALUES (?1, 'intent', ?2, 1, 'pending', 1, 1)", (id.to_string(), serde_json::to_string(&payload).unwrap())).await.unwrap();
            let fake = Fake {
                root: dir.path().into(),
                fail,
                seen: Mutex::new(false),
            };
            let (sender, _receiver) = tokio::sync::mpsc::channel(4);
            let trial = crate::workshop::trials::run_trial(dir.path(), &fake, &sender, id)
                .await
                .unwrap();
            assert!(*fake.seen.lock().unwrap());
            assert_eq!(
                trial.status,
                if fail {
                    TrialStatus::Failed
                } else {
                    TrialStatus::Running
                }
            );
            let mut rows = connection
                .query(
                    "SELECT session_id FROM workshop_launch_uses WHERE adoption_id = ?1",
                    (id.to_string(),),
                )
                .await
                .unwrap();
            let session: Option<String> = rows.next().await.unwrap().unwrap().get(0).unwrap();
            assert_eq!(session.is_some(), !fail);
            if fail {
                assert_eq!(trial.result.unwrap()["reason"], "session_start_failed");
            } else {
                let observed = trial.observed.unwrap();
                assert_eq!(observed["provider"], "provider");
                assert_eq!(observed["session_id"], session.unwrap());
            }
        }
    }
}
