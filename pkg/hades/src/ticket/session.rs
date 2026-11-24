use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::utils::database::connect_database;
use corv::DiscussSessionId;
use serde::{Deserialize, Serialize};

use crate::documents::{StageFiling, UnresolvedSessionClass};
use crate::utils::database::open_local_db;

use super::storage_error::TicketStorageError;
use super::types::{SequenceDefinition, TicketError, TicketId};

const MARK_SESSION_DRIVER_SQL: &str = include_str!("queries/session_tracker_mark.sql");
const GET_SESSION_DRIVER_SQL: &str = include_str!("queries/session_tracker_get.sql");
const RECORD_HANDOFF_ATTEMPT_SQL: &str = include_str!("queries/record_handoff_attempt.sql");
const RESOLVE_SESSION_STAGE_SQL: &str = include_str!("queries/resolve_session_stage.sql");
const UNRESOLVED_SESSION_CLASS_SQL: &str = include_str!("queries/unresolved_session_class.sql");

/// Stage attribution established from a durable session identity.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SessionStageResolution {
    Resolved {
        ticket_id: TicketId,
        stage_number: u32,
        filing: StageFiling,
    },
    Absent {
        class: UnresolvedSessionClass,
    },
}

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

impl SessionDriver {
    const fn as_database_value(self) -> &'static str {
        match self {
            Self::Yach => "yach",
            Self::Harness => "harness",
        }
    }

    fn from_database_value(value: &str) -> Result<Self, TicketStorageError> {
        match value {
            "yach" => Ok(Self::Yach),
            "harness" => Ok(Self::Harness),
            _ => Err(TicketStorageError::InvalidSessionDriver),
        }
    }
}

impl SessionStore {
    pub(super) async fn resolve_stage(
        &self,
        session_id: DiscussSessionId,
    ) -> Result<SessionStageResolution, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let id = session_id.to_string();
        let mut rows = connection
            .query(RESOLVE_SESSION_STAGE_SQL, (id.as_str(),))
            .await?;
        if let Some(row) = rows.next().await? {
            let ticket_id = TicketId(row.get(0)?);
            let stage_number = u32::try_from(row.get::<i64>(1)?).map_err(|_| TicketError::StageNumberInvalid)?;
            let definition: SequenceDefinition = serde_json::from_str(&row.get::<String>(2)?)?;
            let kind: String = row.get(4)?;
            if let SequenceDefinition::Stage { stage } = definition
                && kind != "ticket_sonya"
            {
                return Ok(SessionStageResolution::Resolved {
                    ticket_id,
                    stage_number,
                    filing: stage.filing,
                });
            }
            return Ok(SessionStageResolution::Absent {
                class: UnresolvedSessionClass::TicketSonyaOutsideConversation,
            });
        }
        drop(rows);
        let mut rows = connection
            .query(UNRESOLVED_SESSION_CLASS_SQL, (id.as_str(),))
            .await?;
        let class = match rows.next().await? {
            Some(row) => match row.get::<String>(0)?.as_str() {
                "sonya" => UnresolvedSessionClass::ProjectOrApplicationSonya,
                "ticket_sonya" => UnresolvedSessionClass::TicketSonyaOutsideConversation,
                "researcher" => UnresolvedSessionClass::WorkshopResearcher,
                "reviewer" => UnresolvedSessionClass::ReviewerFlowAgent,
                _ => UnresolvedSessionClass::Unrecorded,
            },
            None => UnresolvedSessionClass::Unrecorded,
        };
        Ok(SessionStageResolution::Absent { class })
    }
    /// Marks the session as intended for the harness app; no relinquishment or exclusivity is implied.
    pub(crate) async fn mark_handed_over(&self, session_id: DiscussSessionId) -> Result<(), TicketStorageError> {
        self.mark_session_driver(session_id, SessionDriver::Harness)
            .await
    }

    /// Marks the session as intended for Yach; this does not prove the harness app stopped using it.
    pub(crate) async fn mark_taken_back(&self, session_id: DiscussSessionId) -> Result<(), TicketStorageError> {
        self.mark_session_driver(session_id, SessionDriver::Yach)
            .await
    }

    /// Returns the best-effort tracked driver, defaulting sessions without a row to Yach.
    pub(super) async fn session_driver(
        &self,
        session_id: DiscussSessionId,
    ) -> Result<SessionDriver, TicketStorageError> {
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
        session_id: DiscussSessionId,
        driver: SessionDriver,
    ) -> Result<(), TicketStorageError> {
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
mod tests {
    use corv::DiscussSessionId;
    use tempfile::tempdir;

    use crate::utils::migrations::apply_all_migrations;

    use super::{SessionDriver, SessionStore};

    fn service(config_dir: std::path::PathBuf) -> SessionStore {
        SessionStore { config_dir }
    }

    #[tokio::test]
    async fn driver_defaults_hands_over_and_takes_back() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let service = service(directory.path().to_path_buf());
        let session_id = DiscussSessionId::new();
        assert_eq!(service.session_driver(session_id).await.unwrap(), SessionDriver::Yach);
        service.mark_handed_over(session_id).await.unwrap();
        assert_eq!(
            service.session_driver(session_id).await.unwrap(),
            SessionDriver::Harness
        );
        service.mark_taken_back(session_id).await.unwrap();
        assert_eq!(service.session_driver(session_id).await.unwrap(), SessionDriver::Yach);
    }

    #[tokio::test]
    async fn driver_state_survives_reopening_database() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let session_id = DiscussSessionId::new();
        service(directory.path().to_path_buf())
            .mark_handed_over(session_id)
            .await
            .unwrap();
        let reopened = service(directory.path().to_path_buf());
        assert_eq!(
            reopened.session_driver(session_id).await.unwrap(),
            SessionDriver::Harness
        );
    }
}
