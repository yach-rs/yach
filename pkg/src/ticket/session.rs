use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::utils::database::connect_database;
use corv::SluiceSessionId;

use crate::utils::database::open_local_db;

#[cfg(test)]
use super::ReadinessService;
use super::storage_error::TicketStorageError as ReadinessError;
use serde::{Deserialize, Serialize};

const MARK_SESSION_DRIVER_SQL: &str = include_str!("queries/session_tracker_mark.sql");
const GET_SESSION_DRIVER_SQL: &str = include_str!("queries/session_tracker_get.sql");
const RECORD_HANDOFF_ATTEMPT_SQL: &str = include_str!("queries/record_handoff_attempt.sql");

pub(super) struct SessionStore {
    pub(super) config_dir: PathBuf,
}

/// Best-effort routing preference for a provider-owned session; this is not exclusive control.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum SessionDriver {
    /// Yach is the intended client for the session.
    Yach,
    /// The user's harness app is the intended client for the session.
    Harness,
}

#[cfg(test)]
mod tests {
    use aves::bus::BusRpcContext;
    use corv::SluiceSessionId;
    use tempfile::tempdir;
    use tokio::sync::broadcast;

    use crate::utils::database::apply_all_migrations;
    use crate::utils::events::YachBroadcast;

    use super::{ReadinessService, SessionDriver};

    fn service(config_dir: std::path::PathBuf) -> ReadinessService {
        let (_, receiver) = broadcast::channel::<YachBroadcast>(8);
        ReadinessService::new(config_dir, BusRpcContext::unavailable(), receiver)
    }

    #[tokio::test]
    async fn driver_defaults_hands_over_and_takes_back() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let service = service(directory.path().to_path_buf());
        let session_id = SluiceSessionId::new();
        assert_eq!(
            service.session_driver(session_id.clone()).await.unwrap(),
            SessionDriver::Yach
        );
        service.mark_handed_over(session_id.clone()).await.unwrap();
        assert_eq!(
            service.session_driver(session_id.clone()).await.unwrap(),
            SessionDriver::Harness
        );
        service.mark_taken_back(session_id.clone()).await.unwrap();
        assert_eq!(service.session_driver(session_id).await.unwrap(), SessionDriver::Yach);
    }

    #[tokio::test]
    async fn driver_state_survives_reopening_database() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let session_id = SluiceSessionId::new();
        service(directory.path().to_path_buf())
            .mark_handed_over(session_id.clone())
            .await
            .unwrap();
        let reopened = service(directory.path().to_path_buf());
        assert_eq!(
            reopened.session_driver(session_id).await.unwrap(),
            SessionDriver::Harness
        );
    }
}

impl SessionDriver {
    const fn as_database_value(self) -> &'static str {
        match self {
            Self::Yach => "yach",
            Self::Harness => "harness",
        }
    }

    fn from_database_value(value: &str) -> Result<Self, ReadinessError> {
        match value {
            "yach" => Ok(Self::Yach),
            "harness" => Ok(Self::Harness),
            _ => Err(ReadinessError::InvalidSessionDriver),
        }
    }
}

impl SessionStore {
    /// Marks the session as intended for the harness app; no relinquishment or exclusivity is implied.
    pub(crate) async fn mark_handed_over(&self, session_id: SluiceSessionId) -> Result<(), ReadinessError> {
        self.mark_session_driver(session_id, SessionDriver::Harness)
            .await
    }

    /// Marks the session as intended for Yach; this does not prove the harness app stopped using it.
    pub(crate) async fn mark_taken_back(&self, session_id: SluiceSessionId) -> Result<(), ReadinessError> {
        self.mark_session_driver(session_id, SessionDriver::Yach)
            .await
    }

    /// Returns the best-effort tracked driver, defaulting sessions without a row to Yach.
    pub(super) async fn session_driver(&self, session_id: SluiceSessionId) -> Result<SessionDriver, ReadinessError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(GET_SESSION_DRIVER_SQL, (session_id.to_string(),))
            .await?;
        let Some(row) = rows.next().await? else {
            return Ok(SessionDriver::Yach);
        };
        SessionDriver::from_database_value(&row.get::<String>(0)?)
    }

    async fn mark_session_driver(
        &self,
        session_id: SluiceSessionId,
        driver: SessionDriver,
    ) -> Result<(), ReadinessError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let updated_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        transaction
            .execute(
                MARK_SESSION_DRIVER_SQL,
                (session_id.to_string(), driver.as_database_value(), updated_at),
            )
            .await?;
        if driver == SessionDriver::Harness {
            transaction
                .execute(RECORD_HANDOFF_ATTEMPT_SQL, (session_id.to_string(), updated_at))
                .await?;
        }
        transaction.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
impl ReadinessService {
    pub(super) async fn session_driver(&self, session_id: SluiceSessionId) -> Result<SessionDriver, ReadinessError> {
        SessionStore {
            config_dir: self.config_dir().to_path_buf(),
        }
        .session_driver(session_id)
        .await
    }

    #[cfg(test)]
    pub(super) async fn mark_handed_over(&self, session_id: SluiceSessionId) -> Result<(), ReadinessError> {
        SessionStore {
            config_dir: self.config_dir().to_path_buf(),
        }
        .mark_handed_over(session_id)
        .await
    }

    #[cfg(test)]
    pub(super) async fn mark_taken_back(&self, session_id: SluiceSessionId) -> Result<(), ReadinessError> {
        SessionStore {
            config_dir: self.config_dir().to_path_buf(),
        }
        .mark_taken_back(session_id)
        .await
    }
}
