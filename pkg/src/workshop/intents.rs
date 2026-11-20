//! Durable Workshop intent lifecycle.

use aves::utils::database::connect_database;
use chrono::Utc;
use turso::Connection;
use uuid::Uuid;

use super::actor::Actor;
use super::messages::WorkshopResponse;
use super::types::{IntentRow, IntentState, WorkshopError, WorkshopRoom};
use crate::utils::database::open_local_db;

const INSERT_INTENT: &str = include_str!("queries/insert_intent.sql");
const READ_INTENT_STATE: &str = include_str!("queries/read_intent_state.sql");
const ADVANCE_INTENT: &str = include_str!("queries/advance_intent.sql");
const ADVANCE_READINESS: &str = include_str!("queries/write_readiness.sql");

pub(super) const fn valid_transition(from: IntentState, to: IntentState) -> bool {
    matches!(
        (from, to),
        (IntentState::Evidence, IntentState::Readiness)
            | (IntentState::Readiness, IntentState::Readiness | IntentState::Trial)
            | (
                IntentState::Trial,
                IntentState::Readiness | IntentState::Trial | IntentState::Rule
            )
            | (IntentState::Rule, IntentState::Accepted)
            | (IntentState::Accepted, IntentState::Won)
    )
}

impl Actor {
    pub(super) async fn start_intent(&self, room: WorkshopRoom, objective: String) -> Result<IntentRow, WorkshopError> {
        if objective.trim().is_empty() {
            return Err(WorkshopError::InvalidInput);
        }
        let now = Utc::now().timestamp();
        let intent = IntentRow {
            id: Uuid::new_v4().to_string(),
            room,
            objective,
            state: IntentState::Evidence,
            created_at: now,
            updated_at: now,
        };
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(
                INSERT_INTENT,
                (intent.id.as_str(), room.as_str(), intent.objective.as_str(), now),
            )
            .await?;
        let _ = self.broadcasts.send(WorkshopResponse::IntentsChanged).await;
        Ok(intent)
    }

    pub(super) async fn advance_intent_with_readiness(&self, id: &str, report: &str) -> Result<(), WorkshopError> {
        self.advance_intent_inner(id, IntentState::Readiness, Some(report))
            .await
    }

    async fn advance_intent_inner(&self, id: &str, to: IntentState, report: Option<&str>) -> Result<(), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        advance_intent_on(&connection, id, to, report).await?;
        let _ = self.broadcasts.send(WorkshopResponse::IntentsChanged).await;
        Ok(())
    }
}

// --- acceptance (subtask 07) ---
pub(super) async fn advance_intent_on(
    connection: &Connection,
    id: &str,
    to: IntentState,
    report: Option<&str>,
) -> Result<(), WorkshopError> {
    let mut rows = connection.query(READ_INTENT_STATE, (id,)).await?;
    let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
    let from = IntentState::from_db(&row.get::<String>(0)?)?;
    drop(rows);
    if !valid_transition(from, to) {
        return Err(WorkshopError::InvalidTransition);
    }
    let now = Utc::now().timestamp();
    let changed = if let Some(report) = report {
        connection
            .execute(ADVANCE_READINESS, (id, to.as_str(), now, from.as_str(), report))
            .await?
    } else {
        connection
            .execute(ADVANCE_INTENT, (id, to.as_str(), now, from.as_str()))
            .await?
    };
    if changed != 1 {
        return Err(WorkshopError::InvalidTransition);
    }
    Ok(())
}
