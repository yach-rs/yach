use std::path::{Path, PathBuf};

use aves::utils::database::connect_database;
use corv::SluiceSessionId;

use crate::utils::database::open_local_db;

#[cfg(test)]
use super::ReadinessService;
use super::session::SessionStore;
use super::storage_error::TicketStorageError as ReadinessError;
use serde::{Deserialize, Serialize};

const RECORD_JOIN_OUTCOME_SQL: &str = include_str!("queries/session_join_outcome_record.sql");
const QUERY_JOIN_OUTCOME_SQL: &str = include_str!("queries/session_join_outcome_query.sql");

/// Where a caller intends to continue the session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum JoinTarget {
    /// Continue in the same harness-owned session.
    Harness,
}

/// Stable Yach-side session identity and the anchor used for the join.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct SessionJoinAnchor {
    pub session_id: SluiceSessionId,
    pub acp_session_id: String,
    pub session_directory: PathBuf,
}

/// An observed join result; it records evidence, not a prediction or probe.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct JoinOutcome {
    pub anchor: SessionJoinAnchor,
    pub joined: bool,
    pub outcome_recorded_at: i64,
    pub target: JoinTarget,
}

impl JoinOutcome {
    /// Only an observed successful join of this same anchored session is continuable.
    pub const fn is_continuable(&self) -> bool {
        self.joined
    }
}

impl SessionStore {
    /// Persist the result of an actual join attempt and its exact session anchor.
    pub(crate) async fn record_join_outcome(&self, outcome: &JoinOutcome) -> Result<(), ReadinessError> {
        let session_directory = outcome
            .anchor
            .session_directory
            .to_str()
            .ok_or(ReadinessError::SessionDirectoryEncoding)?;
        let database = open_local_db(Path::new(&self.config_dir)).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                RECORD_JOIN_OUTCOME_SQL,
                (
                    outcome.anchor.session_id.to_string(),
                    outcome.anchor.acp_session_id.as_str(),
                    session_directory,
                    i64::from(outcome.joined),
                    outcome.outcome_recorded_at,
                ),
            )
            .await?;
        Ok(())
    }

    /// Return the cached observation, or `None` when no join result is known.
    pub(crate) async fn join_outcome(
        &self,
        session_id: SluiceSessionId,
    ) -> Result<Option<JoinOutcome>, ReadinessError> {
        let database = open_local_db(Path::new(&self.config_dir)).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(QUERY_JOIN_OUTCOME_SQL, (session_id.to_string(),))
            .await?;
        let Some(row) = rows.next().await? else {
            return Ok(None);
        };
        Ok(Some(JoinOutcome {
            anchor: SessionJoinAnchor {
                session_id,
                acp_session_id: row.get(0)?,
                session_directory: PathBuf::from(row.get::<String>(1)?),
            },
            joined: row.get::<i64>(2)? == 1,
            outcome_recorded_at: row.get(3)?,
            target: JoinTarget::Harness,
        }))
    }
}

#[cfg(test)]
impl ReadinessService {
    async fn record_join_outcome(&self, outcome: &JoinOutcome) -> Result<(), ReadinessError> {
        SessionStore {
            config_dir: self.config_dir().to_path_buf(),
        }
        .record_join_outcome(outcome)
        .await
    }
    async fn join_outcome(&self, session_id: SluiceSessionId) -> Result<Option<JoinOutcome>, ReadinessError> {
        SessionStore {
            config_dir: self.config_dir().to_path_buf(),
        }
        .join_outcome(session_id)
        .await
    }
}

#[cfg(test)]
mod tests {
    use aves::bus::BusRpcContext;
    use corv::SluiceSessionId;
    use tempfile::tempdir;
    use tokio::sync::broadcast;

    use crate::utils::database::apply_all_migrations;
    use crate::utils::events::YachBroadcast;

    use super::{JoinOutcome, JoinTarget, ReadinessService, SessionJoinAnchor};

    fn service(config_dir: std::path::PathBuf) -> ReadinessService {
        let (_, receiver) = broadcast::channel::<YachBroadcast>(8);
        ReadinessService::new(config_dir, BusRpcContext::unavailable(), receiver)
    }

    #[tokio::test]
    async fn uncached_and_recorded_join_outcomes_are_distinct() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let session_id = SluiceSessionId::new();
        let session_path = directory.path().join("session");
        std::fs::create_dir(&session_path).unwrap();
        let service = service(directory.path().to_path_buf());
        assert!(
            service
                .join_outcome(session_id.clone())
                .await
                .unwrap()
                .is_none()
        );
        for (joined, expected) in [(false, false), (true, true)] {
            let outcome = JoinOutcome {
                anchor: SessionJoinAnchor {
                    session_id: session_id.clone(),
                    acp_session_id: "acp-session".to_owned(),
                    session_directory: session_path.clone(),
                },
                joined,
                outcome_recorded_at: 11,
                target: JoinTarget::Harness,
            };
            service.record_join_outcome(&outcome).await.unwrap();
            let observed = service
                .join_outcome(session_id.clone())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(observed.is_continuable(), expected);
        }
    }

    #[tokio::test]
    async fn join_outcome_survives_reopening_database() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let session_id = SluiceSessionId::new();
        let session_path = directory.path().join("session-2");
        std::fs::create_dir(&session_path).unwrap();
        let outcome = JoinOutcome {
            anchor: SessionJoinAnchor {
                session_id: session_id.clone(),
                acp_session_id: "acp-reopened".to_owned(),
                session_directory: session_path,
            },
            joined: true,
            outcome_recorded_at: 23,
            target: JoinTarget::Harness,
        };
        service(directory.path().to_path_buf())
            .record_join_outcome(&outcome)
            .await
            .unwrap();
        let observed = service(directory.path().to_path_buf())
            .join_outcome(session_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(observed.anchor.acp_session_id, "acp-reopened");
        assert!(observed.is_continuable());
    }
}
