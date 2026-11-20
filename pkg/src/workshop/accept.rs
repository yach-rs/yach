//! Acceptance of supported trials as immutable Workshop revisions.

use aves::utils::database::connect_database;
use chrono::Utc;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use super::actor::Actor;
use super::intents::advance_intent_on;
use super::messages::WorkshopResponse;
use super::trials::{load_trial, trial_supports_acceptance};
use super::types::{IntentState, WorkshopError};
use crate::utils::database::open_local_db;

const INTENT: &str = include_str!("queries/accept_intent.sql");
const ITEM: &str = include_str!("queries/accept_item.sql");
const INSERT_ITEM: &str = include_str!("queries/accept_insert_item.sql");
const UPDATE_ITEM: &str = include_str!("queries/accept_update_item.sql");
const INSERT_REVISION: &str = include_str!("queries/accept_insert_revision.sql");

impl Actor {
    // --- acceptance (subtask 07) ---
    pub(super) async fn accept_trial(
        &self,
        trial_id: Uuid,
        work_item_id: Option<Uuid>,
    ) -> Result<(Uuid, i64), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let trial = load_trial(&transaction, trial_id)
            .await?
            .ok_or(WorkshopError::NotFound)?;
        if !trial_supports_acceptance(&trial) {
            return Err(WorkshopError::TrialDoesNotSupportAcceptance);
        }
        let payload_json = serde_json::to_string(&trial.payload)?;
        let room = trial.payload.room();
        let mut rows = transaction
            .query(INTENT, (trial.intent_id.as_str(),))
            .await?;
        let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
        let state = IntentState::from_db(&row.get::<String>(0)?)?;
        if row.get::<String>(1)? != room.as_str() {
            return Err(WorkshopError::InvalidInput);
        }
        drop(rows);
        if !matches!(state, IntentState::Trial | IntentState::Rule) {
            return Err(WorkshopError::InvalidTransition);
        }
        let now = Utc::now().timestamp();
        let item_id = work_item_id.unwrap_or_else(Uuid::new_v4);
        let id = item_id.to_string();
        let revision = if work_item_id.is_some() {
            let mut rows = transaction.query(ITEM, (id.as_str(),)).await?;
            let row = rows.next().await?.ok_or(WorkshopError::InvalidInput)?;
            if row.get::<String>(0)? != room.as_str() {
                return Err(WorkshopError::InvalidInput);
            }
            let previous: i64 = row.get(1)?;
            drop(rows);
            let next = previous.checked_add(1).ok_or(WorkshopError::InvalidInput)?;
            if transaction
                .execute(UPDATE_ITEM, (id.as_str(), next, previous))
                .await?
                != 1
            {
                return Err(WorkshopError::InvalidTransition);
            }
            next
        } else {
            transaction
                .execute(INSERT_ITEM, (id.as_str(), room.as_str(), now))
                .await?;
            1
        };
        transaction
            .execute(
                INSERT_REVISION,
                (
                    Uuid::new_v4().to_string(),
                    id.as_str(),
                    revision,
                    payload_json,
                    i64::from(trial.payload_version),
                    trial_id.to_string(),
                    now,
                ),
            )
            .await?;
        if state == IntentState::Trial {
            advance_intent_on(&transaction, &trial.intent_id, IntentState::Rule, None).await?;
        }
        advance_intent_on(&transaction, &trial.intent_id, IntentState::Accepted, None).await?;
        transaction.commit().await?;
        let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        let _ = self.broadcasts.send(WorkshopResponse::IntentsChanged).await;
        if work_item_id.is_some() {
            self.mark_links_pending(item_id, revision).await;
        }
        Ok((item_id, revision))
    }
}
