//! Typed evidence submitted for a Workshop room Bill.

use async_trait::async_trait;
use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::actor::Actor;
use super::bill_verify::{BillVerifier, BusEvidenceReads, RoomEvidenceVerifier, VerificationContext};
use super::messages::WorkshopResponse;
use super::types::{Attribution, WorkshopError};
use crate::ticket::TicketId;
use crate::user::{AwardRoomBillInput, GetUserStateInput, WorkshopRoom, dispatch_get_user_state};
use crate::utils::database::open_local_db;

const INSERT: &str = include_str!("queries/insert_bill_evidence.sql");
const UPDATE: &str = include_str!("queries/update_bill_evidence.sql");

// --- bill evidence (subtask 14) ---
/// Identifies the durable record Sonya asks Workshop to verify.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(tag = "room", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RoomBillEvidence {
    Stages {
        project_id: String,
        ticket_id: TicketId,
        stage: u32,
    },
    Tasks {
        project_id: String,
        #[schemars(with = "String")]
        task_flow_id: FlowId,
        #[schemars(with = "String")]
        execution_id: FlowExecutionId,
    },
    Publication {
        ticket_id: TicketId,
        operation_id: Uuid,
    },
    Context {
        session_id: String,
    },
    Terrain {
        project_id: String,
        ticket_id: TicketId,
        stage: u32,
    },
}

impl RoomBillEvidence {
    /// Returns the room whose evidence this variant represents.
    pub fn room(&self) -> WorkshopRoom {
        match self {
            Self::Stages { .. } => WorkshopRoom::Stages,
            Self::Tasks { .. } => WorkshopRoom::Tasks,
            Self::Publication { .. } => WorkshopRoom::Publication,
            Self::Context { .. } => WorkshopRoom::Context,
            Self::Terrain { .. } => WorkshopRoom::Terrain,
        }
    }
}

#[async_trait]
pub(super) trait BillAwards: Sync {
    async fn unlocked(&self, room: WorkshopRoom) -> Result<bool, WorkshopError>;
    async fn award(&self, room: WorkshopRoom, reason: &str) -> Result<(), WorkshopError>;
}

#[async_trait]
impl BillAwards for Actor {
    async fn unlocked(&self, room: WorkshopRoom) -> Result<bool, WorkshopError> {
        let state = dispatch_get_user_state(&self.bus_context, GetUserStateInput {})
            .await
            .map_err(|_| WorkshopError::EvidenceUnavailable)?
            .state;
        Ok(state.room_unlocked(room))
    }

    async fn award(&self, room: WorkshopRoom, reason: &str) -> Result<(), WorkshopError> {
        self._user
            .get()
            .ok_or(WorkshopError::EvidenceUnavailable)?
            .award_room_bill(AwardRoomBillInput {
                room,
                reason: reason.to_owned(),
            })
            .await
            .map_err(|_| WorkshopError::EvidenceUnavailable)?;
        Ok(())
    }
}

pub(super) async fn award_if_needed(
    awards: &dyn BillAwards,
    room: WorkshopRoom,
    reason: &str,
) -> Result<(), WorkshopError> {
    if !awards.unlocked(room).await? {
        awards.award(room, reason).await?;
    }
    Ok(())
}

impl Actor {
    pub(super) async fn submit_room_bill_evidence(
        &self,
        room: WorkshopRoom,
        reason: String,
        evidence: RoomBillEvidence,
        attribution: Attribution,
    ) -> Result<WorkshopResponse, WorkshopError> {
        if reason.trim().is_empty() || evidence.room() != room {
            return Err(WorkshopError::InvalidInput);
        }
        let id = Uuid::new_v4();
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        connection
            .execute(
                INSERT,
                (
                    id.to_string(),
                    room.as_str(),
                    reason.as_str(),
                    serde_json::to_string(&evidence)?,
                    serde_json::to_string(&attribution)?,
                    Utc::now().timestamp(),
                ),
            )
            .await?;
        let reads = BusEvidenceReads {
            config_dir: &self.config_dir,
            bus: &self.bus_context,
        };
        let ctx = VerificationContext {
            config_dir: &self.config_dir,
            reads: &reads,
        };
        let result = match BillVerifier.verify(&ctx, &evidence).await {
            Ok(()) => award_if_needed(self, room, &reason).await,
            Err(error) => Err(error),
        };
        let (verdict, failure) = match &result {
            Ok(()) => ("accepted", None),
            Err(error) => ("rejected", Some(error.rpc_code())),
        };
        connection
            .execute(UPDATE, (id.to_string(), verdict, failure))
            .await?;
        result?;
        Ok(WorkshopResponse::RoomBillEvidenceSubmitted { evidence_id: id })
    }
}
