//! Authenticated agent submissions and suggestion dismissal.

use aves::utils::database::connect_database;
use chrono::Utc;
use serde_json::{Map, Value};
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use super::actor::Actor;
use super::messages::{WorkshopRequestPayload, WorkshopResponse};
use super::trials::load_trial;
use super::types::{
    Attribution, ComparisonOutcome, EvidenceReference, ROOM_PAYLOAD_VERSION, RoomPayload, SuggestionKind,
    SuggestionState, TrialBaseline, TrialSource, TrialStatus, WorkshopError, WorkshopRoom,
};
use crate::utils::database::open_local_db;

const INSERT_SUGGESTION: &str = include_str!("queries/insert_suggestion.sql");
const LOAD_SUGGESTION: &str = include_str!("queries/load_suggestion_start.sql");
const DISMISS_SUGGESTION: &str = include_str!("queries/dismiss_suggestion.sql");
const INSERT_TRIAL: &str = include_str!("queries/insert_proposed_trial.sql");
const RECORD_COMPARISON: &str = include_str!("queries/record_trial_comparison.sql");
// --- context trial (subtask 06) ---
const FINISH_CONTEXT_COMPARISON: &str = include_str!("queries/finish_context_trial_comparison.sql");

impl Actor {
    pub(super) async fn handle_submission(
        &self,
        payload: WorkshopRequestPayload,
        attribution: Attribution,
    ) -> Result<WorkshopResponse, WorkshopError> {
        match payload {
            // --- bill evidence (subtask 14) ---
            WorkshopRequestPayload::SubmitRoomBillEvidence { room, reason, evidence } => {
                self.submit_room_bill_evidence(room, reason, evidence, attribution)
                    .await
            }
            // --- project patch (subtask 13) ---
            WorkshopRequestPayload::ProposeProjectPatch { room, patch, rationale } => {
                Ok(WorkshopResponse::ProjectPatchProposed {
                    patch_id: self
                        .propose_project_patch(room, patch, rationale, attribution)
                        .await?,
                })
            }
            WorkshopRequestPayload::SubmitWorkshopSuggestion {
                room,
                kind,
                objective,
                evidence,
                payload,
            } => {
                self.submit_suggestion(room, kind, objective, evidence, payload, attribution)
                    .await
            }
            WorkshopRequestPayload::ProposeWorkshopTrial {
                payload,
                source,
                baseline,
            } => {
                self.propose_trial(payload, source, baseline, attribution)
                    .await
            }
            WorkshopRequestPayload::RecordWorkshopTrialComparison {
                trial_id,
                outcome,
                observed,
                projected,
            } => {
                self.record_comparison(trial_id, outcome, observed, projected, attribution)
                    .await
            }
            WorkshopRequestPayload::ProposeStageDraft {
                draft_id,
                request,
                shapes,
                ready,
                work_item_id,
            } => Ok(WorkshopResponse::StageDraftProposed {
                draft: self
                    .propose_stage_draft(draft_id, request, shapes, ready, work_item_id, attribution)
                    .await?,
            }),
            _ => Err(WorkshopError::InvalidInput),
        }
    }

    async fn submit_suggestion(
        &self,
        room: WorkshopRoom,
        kind: SuggestionKind,
        objective: String,
        evidence: Vec<EvidenceReference>,
        payload: Option<RoomPayload>,
        attribution: Attribution,
    ) -> Result<WorkshopResponse, WorkshopError> {
        if objective.trim().is_empty()
            || evidence.is_empty()
            || payload.as_ref().is_some_and(|value| value.room() != room)
        {
            return Err(WorkshopError::InvalidInput);
        }
        let id = Uuid::new_v4().to_string();
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let payload = payload
            .map(|value| serde_json::to_string(&value))
            .transpose()?;
        connection
            .execute(
                INSERT_SUGGESTION,
                (
                    id.as_str(),
                    room.as_str(),
                    kind.as_str(),
                    objective.as_str(),
                    serde_json::to_string(&evidence)?,
                    payload,
                    serde_json::to_string(&attribution)?,
                    SuggestionState::Open.as_str(),
                    Utc::now().timestamp(),
                ),
            )
            .await?;
        let suggestion = self
            .list_suggestions()
            .await?
            .into_iter()
            .find(|row| row.id == id)
            .ok_or(WorkshopError::NotFound)?;
        let _ = self
            .broadcasts
            .send(WorkshopResponse::SuggestionsChanged)
            .await;
        Ok(WorkshopResponse::SuggestionSubmitted { suggestion })
    }

    /// Marks an open suggestion as dismissed.
    pub(super) async fn dismiss_suggestion(&self, suggestion_id: &str) -> Result<(), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut rows = tx.query(LOAD_SUGGESTION, (suggestion_id,)).await?;
        let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
        SuggestionKind::from_db(&row.get::<String>(1)?)?;
        let state = SuggestionState::from_db(&row.get::<String>(3)?)?;
        drop(rows);
        if state != SuggestionState::Open {
            return Err(WorkshopError::InvalidTransition);
        }
        if tx
            .execute(
                DISMISS_SUGGESTION,
                (
                    suggestion_id,
                    SuggestionState::Dismissed.as_str(),
                    SuggestionState::Open.as_str(),
                ),
            )
            .await?
            != 1
        {
            return Err(WorkshopError::InvalidTransition);
        }
        tx.commit().await?;
        let _ = self
            .broadcasts
            .send(WorkshopResponse::SuggestionsChanged)
            .await;
        Ok(())
    }

    async fn propose_trial(
        &self,
        payload: RoomPayload,
        source: TrialSource,
        baseline: Option<TrialBaseline>,
        attribution: Attribution,
    ) -> Result<WorkshopResponse, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        RoomPayload::decode(&serde_json::to_string(&payload)?)?;
        let id = Uuid::new_v4();
        let baseline = baseline
            .map(|value| serde_json::to_string(&value))
            .transpose()?;
        tx.execute(
            INSERT_TRIAL,
            (
                id.to_string(),
                serde_json::to_string(&payload)?,
                i64::from(ROOM_PAYLOAD_VERSION),
                serde_json::to_string(&source)?,
                baseline,
                serde_json::to_string(&attribution)?,
                Utc::now().timestamp(),
            ),
        )
        .await?;
        tx.commit().await?;
        let trial = load_trial(&connection, id)
            .await?
            .ok_or(WorkshopError::NotFound)?;
        let _ = self.broadcasts.send(WorkshopResponse::TrialsChanged).await;
        Ok(WorkshopResponse::TrialProposed { trial })
    }

    async fn record_comparison(
        &self,
        trial_id: Uuid,
        outcome: ComparisonOutcome,
        observed: Value,
        projected: Option<Value>,
        attribution: Attribution,
    ) -> Result<WorkshopResponse, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut trial = load_trial(&tx, trial_id)
            .await?
            .ok_or(WorkshopError::NotFound)?;
        // --- context trial (subtask 06) ---
        let room = trial.payload.room();
        let context_running = room == WorkshopRoom::Context
            && trial.status == TrialStatus::Running
            && trial
                .observed
                .as_ref()
                .and_then(|facts| facts.get("session_id"))
                .and_then(Value::as_str)
                .is_some();
        if !context_running
            && (!matches!(
                trial.status,
                TrialStatus::Succeeded | TrialStatus::Failed | TrialStatus::Inconclusive
            ) || (trial.baseline.is_none() && room != WorkshopRoom::Publication))
        {
            return Err(WorkshopError::InvalidTransition);
        }
        if context_running
            && tx
                .execute(FINISH_CONTEXT_COMPARISON, (trial_id.to_string(),))
                .await?
                != 1
        {
            return Err(WorkshopError::InvalidTransition);
        }
        let mut facts = match trial.observed.take() {
            Some(Value::Object(map)) => map,
            Some(other) => {
                let mut map = Map::new();
                map.insert("execution".into(), other);
                map
            }
            None => Map::new(),
        };
        facts.insert("researcher".into(), observed);
        let outcome_json = serde_json::to_string(&outcome)?;
        let projected_json = projected
            .map(|value| serde_json::to_string(&value))
            .transpose()?;
        tx.execute(
            RECORD_COMPARISON,
            (
                trial_id.to_string(),
                outcome_json.as_str(),
                serde_json::to_string(&facts)?,
                projected_json,
                serde_json::to_string(&attribution)?,
                Utc::now().timestamp(),
            ),
        )
        .await?;
        tx.commit().await?;
        let trial = load_trial(&connection, trial_id)
            .await?
            .ok_or(WorkshopError::NotFound)?;
        let _ = self.broadcasts.send(WorkshopResponse::TrialsChanged).await;
        Ok(WorkshopResponse::TrialComparisonRecorded { trial })
    }
}
