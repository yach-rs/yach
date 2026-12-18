use aves::flow::{FlowExecutionId, FlowId, NodeExecutionId};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use turso::{Connection, Row, transaction::TransactionBehavior};
use uuid::Uuid;

use super::actor::Actor;
use super::messages::GateBroadcast;
use super::policy::GatePolicySelection;
use super::types::{FrozenRoster, GateError, GateEvaluation, encode_stage};
use crate::utils::database::open_local_db;

pub(super) const INSTANCE: &str = include_str!("queries/load_instance.sql");
const RESERVE: &str = include_str!("queries/reserve_debate_binding.sql");
const BIND: &str = include_str!("queries/complete_debate_binding.sql");
const OUTCOME: &str = include_str!("queries/record_debate_outcome.sql");
const STATE: &str = include_str!("queries/set_debate_binding_state.sql");
const READ: &str = include_str!("queries/read_debate_binding.sql");
const READ_FLOW: &str = include_str!("queries/read_debate_binding_by_flow.sql");

/// Durable lifecycle of a gate debate binding.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DebateBindingState {
    Reserved,
    LaunchUnknown,
    Started,
    Bound,
    Terminal,
    Blocked,
    Closed,
}
impl DebateBindingState {
    fn parse(value: &str) -> Result<Self, GateError> {
        match value {
            "reserved" => Ok(Self::Reserved),
            "launch_unknown" => Ok(Self::LaunchUnknown),
            "started" => Ok(Self::Started),
            "bound" => Ok(Self::Bound),
            "terminal" => Ok(Self::Terminal),
            "blocked" => Ok(Self::Blocked),
            "closed" => Ok(Self::Closed),
            _ => Err(GateError::StoredDecisionInvalid),
        }
    }
}

/// Kind of terminal evidence persisted for a debate.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DebateOutcomeKind {
    Consensus,
    NoConsensus,
    Cancelled,
    Failed,
}
impl DebateOutcomeKind {
    fn parse(value: &str) -> Result<Self, GateError> {
        match value {
            "consensus" => Ok(Self::Consensus),
            "no_consensus" => Ok(Self::NoConsensus),
            "cancelled" => Ok(Self::Cancelled),
            "failed" => Ok(Self::Failed),
            _ => Err(GateError::StoredDecisionInvalid),
        }
    }
}

/// Child node identity, supplied by the lifecycle adapter.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DebateChildCorrelation {
    #[schemars(with = "String")]
    pub flow_id: FlowId,
    pub flow_execution_id: FlowExecutionId,
    #[schemars(with = "String")]
    pub node_execution_id: NodeExecutionId,
    pub node_id: String,
}

/// A non-evidence reason to hold a debate.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DebateBlockReason {
    NoFocusingQuestion,
    RosterUnsatisfiable,
    RoomMissing,
    MappingMismatch,
    FlowFailedWithoutEvidence,
}
impl DebateBlockReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::NoFocusingQuestion => "no_focusing_question",
            Self::RosterUnsatisfiable => "roster_unsatisfiable",
            Self::RoomMissing => "room_missing",
            Self::MappingMismatch => "mapping_mismatch",
            Self::FlowFailedWithoutEvidence => "flow_failed_without_evidence",
        }
    }
    fn parse(s: &str) -> Result<Self, GateError> {
        match s {
            "no_focusing_question" => Ok(Self::NoFocusingQuestion),
            "roster_unsatisfiable" => Ok(Self::RosterUnsatisfiable),
            "room_missing" => Ok(Self::RoomMissing),
            "mapping_mismatch" => Ok(Self::MappingMismatch),
            "flow_failed_without_evidence" => Ok(Self::FlowFailedWithoutEvidence),
            _ => Err(GateError::StoredDecisionInvalid),
        }
    }
}

/// Launch progress reported by Ticket.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DebateLaunchState {
    LaunchUnknown,
    Started,
    Closed,
}
impl DebateLaunchState {
    fn as_str(self) -> &'static str {
        match self {
            Self::LaunchUnknown => "launch_unknown",
            Self::Started => "started",
            Self::Closed => "closed",
        }
    }
}

/// Frozen mapping from a roster label to a room participant.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DebateParticipantBinding {
    pub label: String,
    pub participant_id: String,
    pub roles: Vec<String>,
}
/// A backer identity from a room outcome.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DebateBackerRecord {
    User,
    Participant { participant_id: String },
}
/// Evidence supplied by the room adapter.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DebateOutcomeRecord {
    Consensus {
        proposal_id: String,
        answer: String,
        backers: Vec<DebateBackerRecord>,
    },
    NoConsensus {
        reason: String,
        end_kind: String,
    },
    Cancelled,
    Failed {
        reason: String,
    },
}
impl DebateOutcomeRecord {
    fn kind(&self) -> &'static str {
        match self {
            Self::Consensus { .. } => "consensus",
            Self::NoConsensus { .. } => "no_consensus",
            Self::Cancelled => "cancelled",
            Self::Failed { .. } => "failed",
        }
    }
}

/// A single internal binding mutation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DebateBindingWrite {
    Reserve {
        #[schemars(with = "String")]
        flow_id: FlowId,
        node_id: String,
        roster: FrozenRoster,
    },
    Blocked {
        reason: DebateBlockReason,
    },
    State {
        state: DebateLaunchState,
    },
    Bound {
        correlation: DebateChildCorrelation,
        room_id: String,
        participants: Vec<DebateParticipantBinding>,
    },
    Outcome {
        correlation: DebateChildCorrelation,
        outcome: DebateOutcomeRecord,
    },
}
/// The two supported binding lookup keys.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DebateBindingLookup {
    Correlation {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
    },
    Flow {
        #[schemars(with = "String")]
        flow_id: FlowId,
    },
}
/// The durable, frozen binding projection.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DebateBindingView {
    pub ticket_id: String,
    pub stage_number: u32,
    pub execution_id: FlowExecutionId,
    pub state: DebateBindingState,
    pub block_reason: Option<DebateBlockReason>,
    #[schemars(with = "String")]
    pub flow_id: FlowId,
    pub node_id: String,
    pub room_id: Option<String>,
    pub participants: Vec<DebateParticipantBinding>,
    pub outcome_kind: Option<DebateOutcomeKind>,
    pub evidence_stored: bool,
    pub roster: FrozenRoster,
}

pub(super) struct StoredBinding {
    pub(super) view: DebateBindingView,
    pub(super) child_flow: Option<String>,
    pub(super) child_node: Option<String>,
    pub(super) definition: GatePolicySelection,
    pub(super) participants_present: bool,
    pub(super) outcome: Option<String>,
}
pub(super) fn decode(row: &Row) -> Result<StoredBinding, GateError> {
    let flow: String = row.get(3)?;
    let reason: Option<String> = row.get(8)?;
    let participants: Option<String> = row.get(12)?;
    let outcome: Option<String> = row.get(14)?;
    Ok(StoredBinding {
        view: DebateBindingView {
            ticket_id: row.get(0)?,
            stage_number: u32::try_from(row.get::<i64>(1)?).map_err(|_| GateError::StoredDecisionInvalid)?,
            execution_id: FlowExecutionId(
                Uuid::parse_str(&row.get::<String>(2)?).map_err(|_| GateError::StoredDecisionInvalid)?,
            ),
            flow_id: FlowId(Uuid::parse_str(&flow).map_err(|_| GateError::StoredDecisionInvalid)?),
            node_id: row.get(4)?,
            roster: serde_json::from_str(&row.get::<String>(6)?)?,
            state: DebateBindingState::parse(&row.get::<String>(7)?)?,
            block_reason: reason
                .as_deref()
                .map(DebateBlockReason::parse)
                .transpose()?,
            room_id: row.get(11)?,
            participants: participants
                .clone()
                .map(|p| serde_json::from_str(&p))
                .transpose()?
                .unwrap_or_default(),
            outcome_kind: row
                .get::<Option<String>>(13)?
                .as_deref()
                .map(DebateOutcomeKind::parse)
                .transpose()?,
            evidence_stored: outcome.is_some(),
        },
        child_flow: row.get(9)?,
        child_node: row.get(10)?,
        definition: serde_json::from_str(&row.get::<String>(5)?)?,
        participants_present: participants.is_some(),
        outcome,
    })
}
async fn read_key(
    connection: &Connection,
    ticket: &str,
    stage: i64,
    execution: &str,
) -> Result<Option<StoredBinding>, GateError> {
    let mut rows = connection.query(READ, (ticket, stage, execution)).await?;
    rows.next().await?.as_ref().map(decode).transpose()
}
fn matches_correlation(row: &StoredBinding, c: &DebateChildCorrelation, adopted: bool) -> bool {
    row.view.flow_id == c.flow_id
        && row.view.node_id == c.node_id
        && (!adopted
            || (row.child_flow.as_deref() == Some(c.flow_execution_id.to_string().as_str())
                && row.child_node.as_deref() == Some(c.node_execution_id.to_string().as_str())))
}

impl Actor {
    pub(super) async fn read_debate_binding(
        &self,
        by: DebateBindingLookup,
    ) -> Result<Option<DebateBindingView>, GateError> {
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        let row = match by {
            DebateBindingLookup::Correlation {
                ticket_id,
                stage_number,
                execution_id,
            } => {
                read_key(
                    &connection,
                    &ticket_id,
                    encode_stage(stage_number)?,
                    &execution_id.to_string(),
                )
                .await?
            }
            DebateBindingLookup::Flow { flow_id } => {
                let mut rows = connection.query(READ_FLOW, (flow_id.to_string(),)).await?;
                rows.next().await?.as_ref().map(decode).transpose()?
            }
        };
        Ok(row.map(|r| r.view))
    }

    pub(super) async fn record_debate_binding(
        &self,
        ticket: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        write: DebateBindingWrite,
    ) -> Result<DebateBindingView, GateError> {
        let stage = encode_stage(stage_number)?;
        let execution = execution_id.to_string();
        let db = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&db).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut rows = tx.query(INSTANCE, (ticket.as_str(), stage)).await?;
        let instance = rows.next().await?.ok_or(GateError::BasisMismatch)?;
        let selection: GatePolicySelection = serde_json::from_str(&instance.get::<String>(1)?)?;
        if instance.get::<Option<String>>(3)?.as_deref() != Some(execution.as_str()) {
            return Err(GateError::BasisExecutionMismatch);
        }
        if !matches!(selection, GatePolicySelection::Quorum { .. }) {
            return Err(GateError::BasisMismatch);
        }
        drop(rows);
        let existing = read_key(&tx, &ticket, stage, &execution).await?;
        let mut blocked = false;
        match write {
            DebateBindingWrite::Reserve {
                flow_id,
                node_id,
                roster,
            } => {
                if existing.is_none() {
                    let mut definition = selection.clone();
                    if let GatePolicySelection::Quorum { policy_id, policy, .. } = &mut definition
                        && policy.is_none()
                    {
                        match super::actor::load_policy(&tx, policy_id).await {
                            Ok(found) => *policy = Some(Box::new(found)),
                            Err(GateError::UnknownPolicy) => {}
                            Err(error) => return Err(error),
                        }
                    }
                    let definition = serde_json::to_string(&definition)?;
                    let roster = serde_json::to_string(&roster)?;
                    tx.execute(
                        RESERVE,
                        turso::params![
                            ticket.as_str(),
                            stage,
                            execution.as_str(),
                            flow_id.to_string(),
                            node_id,
                            definition,
                            roster
                        ],
                    )
                    .await?;
                }
            }
            other => {
                let row = existing.ok_or(GateError::BasisMismatch)?;
                match other {
                    DebateBindingWrite::Bound {
                        correlation,
                        room_id,
                        participants,
                    } => {
                        if !matches_correlation(&row, &correlation, row.view.room_id.is_some()) {
                            return Err(GateError::BasisMismatch);
                        }
                        if let Some(old) = &row.view.room_id {
                            if old != &room_id {
                                return Err(GateError::BasisMismatch);
                            }
                        } else {
                            let changed = tx
                                .execute(
                                    BIND,
                                    turso::params![
                                        ticket.as_str(),
                                        stage,
                                        execution.as_str(),
                                        correlation.flow_id.to_string(),
                                        correlation.node_id,
                                        correlation.flow_execution_id.to_string(),
                                        correlation.node_execution_id.to_string(),
                                        room_id,
                                        serde_json::to_string(&participants)?
                                    ],
                                )
                                .await?;
                            if changed != 1 {
                                return Err(GateError::BasisMismatch);
                            }
                        }
                    }
                    DebateBindingWrite::Outcome { correlation, outcome } => {
                        if row.view.room_id.is_none() || !matches_correlation(&row, &correlation, true) {
                            return Err(GateError::BasisMismatch);
                        }
                        if row.view.outcome_kind.is_none() {
                            let changed = tx
                                .execute(
                                    OUTCOME,
                                    turso::params![
                                        ticket.as_str(),
                                        stage,
                                        execution.as_str(),
                                        correlation.flow_id.to_string(),
                                        correlation.node_id,
                                        correlation.flow_execution_id.to_string(),
                                        correlation.node_execution_id.to_string(),
                                        outcome.kind(),
                                        serde_json::to_string(&outcome)?
                                    ],
                                )
                                .await?;
                            if changed != 1 {
                                return Err(GateError::BasisMismatch);
                            }
                        }
                    }
                    DebateBindingWrite::Blocked { reason } => {
                        if row.view.state != DebateBindingState::Terminal {
                            blocked = tx
                                .execute(
                                    STATE,
                                    turso::params![
                                        ticket.as_str(),
                                        stage,
                                        execution.as_str(),
                                        "blocked",
                                        reason.as_str()
                                    ],
                                )
                                .await?
                                == 1;
                        }
                    }
                    DebateBindingWrite::State { state } => {
                        if row.view.state != DebateBindingState::Terminal {
                            tx.execute(
                                STATE,
                                turso::params![
                                    ticket.as_str(),
                                    stage,
                                    execution.as_str(),
                                    state.as_str(),
                                    Option::<String>::None
                                ],
                            )
                            .await?;
                        }
                    }
                    DebateBindingWrite::Reserve { .. } => unreachable!(),
                }
            }
        }
        let result = read_key(&tx, &ticket, stage, &execution)
            .await?
            .ok_or(GateError::BasisMismatch)?
            .view;
        tx.commit().await?;
        if blocked {
            let _ = self
                .broadcasts
                .send(GateBroadcast::EvaluationChanged {
                    ticket_id: ticket,
                    stage_number,
                    execution_id,
                    evaluation: GateEvaluation::Blocked,
                })
                .await;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::{DebateBindingState, DebateOutcomeKind};
    use crate::gate::GateError;

    #[test]
    fn stored_discriminators_round_trip() {
        for (text, state) in [
            ("reserved", DebateBindingState::Reserved),
            ("launch_unknown", DebateBindingState::LaunchUnknown),
            ("started", DebateBindingState::Started),
            ("bound", DebateBindingState::Bound),
            ("terminal", DebateBindingState::Terminal),
            ("blocked", DebateBindingState::Blocked),
            ("closed", DebateBindingState::Closed),
        ] {
            assert_eq!(DebateBindingState::parse(text).unwrap(), state);
            assert_eq!(serde_json::to_value(state).unwrap(), text);
        }
        for (text, kind) in [
            ("consensus", DebateOutcomeKind::Consensus),
            ("no_consensus", DebateOutcomeKind::NoConsensus),
            ("cancelled", DebateOutcomeKind::Cancelled),
            ("failed", DebateOutcomeKind::Failed),
        ] {
            assert_eq!(DebateOutcomeKind::parse(text).unwrap(), kind);
            assert_eq!(serde_json::to_value(kind).unwrap(), text);
        }
    }

    #[test]
    fn unknown_stored_discriminators_are_rejected() {
        assert!(matches!(
            DebateBindingState::parse("unknown"),
            Err(GateError::StoredDecisionInvalid)
        ));
        assert!(matches!(
            DebateOutcomeKind::parse("unknown"),
            Err(GateError::StoredDecisionInvalid)
        ));
    }
}
