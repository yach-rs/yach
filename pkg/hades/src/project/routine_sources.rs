use aves::auth::MachineIssuerId;
use aves::flow::{FlowExecutionId, FlowId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, MutexGuard};
use turso::{Connection, Row};
use tyto::{
    HookReceipt, HooksError, HooksManagementService, HooksTakeReceiptsInput, MessagingError, MessagingRoutineService,
    RoutineReceipt, TakeRoutineReceiptsInput,
};
use uuid::Uuid;

use super::types::ProjectError;

pub(super) const PROJECTION_LOAD: &str = include_str!("queries/routine_source_projection_load.sql");
pub(super) const PROJECTION_LIST: &str = include_str!("queries/routine_source_projection_list.sql");
pub(super) const PROJECTION_SAVE: &str = include_str!("queries/routine_source_projection_save.sql");
pub(super) const PROJECTION_TOMBSTONE: &str = include_str!("queries/routine_source_projection_tombstone.sql");
pub(super) const CLAIM_INSERT: &str = include_str!("queries/routine_source_claim_insert.sql");
pub(super) const CLAIM_PENDING: &str = include_str!("queries/routine_source_claim_pending.sql");
pub(super) const CLAIM_UPDATE: &str = include_str!("queries/routine_source_claim_update.sql");

static ROUTINE_SOURCE_LOCK: Mutex<()> = Mutex::const_new(());

/// Covers local read-check-write and in-process Tyto calls; drop before a peer call, Flow call or announce.
pub(super) struct RoutineSourceGuard {
    _guard: MutexGuard<'static, ()>,
}

/// Acquire the local source projection and claim lock.
pub(super) async fn lock_routine_sources() -> RoutineSourceGuard {
    RoutineSourceGuard {
        _guard: ROUTINE_SOURCE_LOCK.lock().await,
    }
}

/// The immutable version Tyto captured when it accepted a receipt.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RoutineSourceVersion {
    Webhook(u32),
    MessageSnapshot(Uuid),
}

/// Identity is scoped to the source and, for messages, the provider channel.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum RoutineSourceEventId {
    Webhook(String),
    Message {
        connection: Uuid,
        channel: Option<String>,
        provider_id: String,
    },
    MessageWithoutProviderId(Uuid),
}

/// A taken receipt remains in memory only; its content must never be logged.
pub(super) struct RoutineSourceIntake {
    pub(super) version: RoutineSourceVersion,
    pub(super) event_id: RoutineSourceEventId,
    pub(super) receipt: RoutineSourceReceipt,
}

pub(super) enum RoutineSourceReceipt {
    Webhook(HookReceipt),
    Message(RoutineReceipt),
}

impl From<HookReceipt> for RoutineSourceIntake {
    fn from(receipt: HookReceipt) -> Self {
        Self {
            version: RoutineSourceVersion::Webhook(receipt.source_version),
            event_id: RoutineSourceEventId::Webhook(receipt.delivery_id.clone()),
            receipt: RoutineSourceReceipt::Webhook(receipt),
        }
    }
}

impl From<RoutineReceipt> for RoutineSourceIntake {
    fn from(receipt: RoutineReceipt) -> Self {
        let event_id = match &receipt.provider_message_id {
            Some(id) => RoutineSourceEventId::Message {
                connection: receipt.connection_id.0,
                channel: receipt.channel.clone(),
                provider_id: id.clone(),
            },
            None => RoutineSourceEventId::MessageWithoutProviderId(Uuid::new_v4()),
        };
        Self {
            version: RoutineSourceVersion::MessageSnapshot(receipt.snapshot_id.0),
            event_id,
            receipt: RoutineSourceReceipt::Message(receipt),
        }
    }
}

/// Each service's result is independent so a failure cannot discard the other batch.
pub(super) async fn take_routine_source_batch(
    hooks: &dyn HooksManagementService,
    messaging: &dyn MessagingRoutineService,
    count: u32,
) -> (
    Result<Vec<RoutineSourceIntake>, HooksError>,
    Result<Vec<RoutineSourceIntake>, MessagingError>,
) {
    let (hooks, messages) = tokio::join!(
        hooks.take_receipts(HooksTakeReceiptsInput { count }),
        messaging.take_routine_receipts(TakeRoutineReceiptsInput { count }),
    );
    (
        hooks.map(|batch| batch.receipts.into_iter().map(Into::into).collect()),
        messages.map(|batch| batch.receipts.into_iter().map(Into::into).collect()),
    )
}

#[derive(Clone)]
pub(super) struct RoutineSourceProjection {
    pub(super) kind: RoutineSourceKind,
    pub(super) receiving_machine: String,
    pub(super) source_id: String,
    pub(super) routine_id: FlowId,
    pub(super) filter: RoutineSourceSelector,
    pub(super) owner: MachineIssuerId,
    pub(super) definition_revision: i64,
    pub(super) high_water: RoutineSourcePair,
    pub(super) live: bool,
    pub(super) cutover_pending_owner: Option<MachineIssuerId>,
    pub(super) cutover_origin_owner: Option<MachineIssuerId>,
}

pub(super) struct RoutineSourceClaim {
    pub(super) kind: RoutineSourceKind,
    pub(super) receiving_machine: String,
    pub(super) source_id: String,
    pub(super) event_id: RoutineSourceEventId,
    pub(super) routine_id: FlowId,
}

pub(super) enum RoutineSourceClaimState {
    #[cfg(test)]
    Pending,
    Started(FlowExecutionId),
    NotAdmitted(RoutineSourceAdmissionReason),
    NotDelivered,
    Unknown,
}

fn source_kind(kind: RoutineSourceKind) -> &'static str {
    match kind {
        RoutineSourceKind::Webhook => "webhook",
        RoutineSourceKind::TytoMessage => "tyto_message",
    }
}

fn read_kind(value: &str) -> Result<RoutineSourceKind, ProjectError> {
    match value {
        "webhook" => Ok(RoutineSourceKind::Webhook),
        "tyto_message" => Ok(RoutineSourceKind::TytoMessage),
        _ => Err(ProjectError::TaskDataInvalid),
    }
}

fn read_flow(value: &str) -> Result<FlowId, ProjectError> {
    Uuid::parse_str(value)
        .map(FlowId)
        .map_err(|_| ProjectError::TaskDataInvalid)
}

fn read_machine(value: &str) -> Result<MachineIssuerId, ProjectError> {
    value.parse().map_err(|_| ProjectError::TaskDataInvalid)
}

fn decode_projection(row: &Row) -> Result<RoutineSourceProjection, ProjectError> {
    let kind = read_kind(&row.get::<String>(0)?)?;
    let filter = serde_json::from_str(&row.get::<String>(4)?).map_err(|_| ProjectError::TaskDataInvalid)?;
    let state: String = row.get(9)?;
    Ok(RoutineSourceProjection {
        kind,
        receiving_machine: row.get(1)?,
        source_id: row.get(2)?,
        routine_id: read_flow(&row.get::<String>(3)?)?,
        filter,
        owner: read_machine(&row.get::<String>(5)?)?,
        definition_revision: row.get(6)?,
        high_water: RoutineSourcePair {
            generation: u64::try_from(row.get::<i64>(7)?).map_err(|_| ProjectError::TaskDataInvalid)?,
            revision: row.get(8)?,
        },
        live: match state.as_str() {
            "live" => true,
            "released" => false,
            _ => return Err(ProjectError::TaskDataInvalid),
        },
        cutover_pending_owner: row
            .get::<Option<String>>(10)?
            .map(|s| read_machine(&s))
            .transpose()?,
        cutover_origin_owner: row
            .get::<Option<String>>(11)?
            .map(|s| read_machine(&s))
            .transpose()?,
    })
}

/// Load the current or released projection, retaining its high-water mark.
pub(super) async fn load_source_projection(
    _guard: &RoutineSourceGuard,
    connection: &Connection,
    kind: RoutineSourceKind,
    machine: &str,
    source: &str,
    routine: FlowId,
) -> Result<Option<RoutineSourceProjection>, ProjectError> {
    let mut rows = connection
        .query(
            PROJECTION_LOAD,
            (source_kind(kind), machine, source, routine.to_string()),
        )
        .await?;
    rows.next()
        .await?
        .as_ref()
        .map(decode_projection)
        .transpose()
}

/// List live projections matching the supplied optional identity filters.
pub(super) async fn list_source_projections(
    _guard: &RoutineSourceGuard,
    connection: &Connection,
    kind: Option<RoutineSourceKind>,
    machine: Option<&str>,
    source: Option<&str>,
    routine: Option<FlowId>,
) -> Result<Vec<RoutineSourceProjection>, ProjectError> {
    let mut rows = connection
        .query(
            PROJECTION_LIST,
            (kind.map(source_kind), machine, source, routine.map(|id| id.to_string())),
        )
        .await?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await? {
        result.push(decode_projection(&row)?);
    }
    Ok(result)
}

/// Save a projection while preserving its explicit live or released state.
pub(super) async fn save_source_projection(
    _guard: &RoutineSourceGuard,
    connection: &Connection,
    projection: &RoutineSourceProjection,
) -> Result<(), ProjectError> {
    let filter = serde_json::to_string(&projection.filter).map_err(|_| ProjectError::TaskDataInvalid)?;
    let generation = i64::try_from(projection.high_water.generation).map_err(|_| ProjectError::TaskDataInvalid)?;
    connection
        .execute(
            PROJECTION_SAVE,
            turso::params![
                source_kind(projection.kind),
                projection.receiving_machine.as_str(),
                projection.source_id.as_str(),
                projection.routine_id.to_string(),
                filter,
                projection.owner.to_string(),
                projection.definition_revision,
                generation,
                projection.high_water.revision,
                if projection.live { "live" } else { "released" },
                projection
                    .cutover_pending_owner
                    .as_ref()
                    .map(ToString::to_string),
                projection
                    .cutover_origin_owner
                    .as_ref()
                    .map(ToString::to_string)
            ],
        )
        .await?;
    Ok(())
}

/// Release a projection without removing its high-water mark.
pub(super) async fn tombstone_source_projection(
    _guard: &RoutineSourceGuard,
    connection: &Connection,
    kind: RoutineSourceKind,
    machine: &str,
    source: &str,
    routine: FlowId,
) -> Result<bool, ProjectError> {
    Ok(connection
        .execute(
            PROJECTION_TOMBSTONE,
            (source_kind(kind), machine, source, routine.to_string()),
        )
        .await?
        == 1)
}

fn encode_event(event: &RoutineSourceEventId) -> Result<String, ProjectError> {
    serde_json::to_string(event).map_err(|_| ProjectError::TaskDataInvalid)
}

fn decode_claim(row: &Row) -> Result<RoutineSourceClaim, ProjectError> {
    Ok(RoutineSourceClaim {
        kind: read_kind(&row.get::<String>(0)?)?,
        receiving_machine: row.get(1)?,
        source_id: row.get(2)?,
        event_id: serde_json::from_str(&row.get::<String>(3)?).map_err(|_| ProjectError::TaskDataInvalid)?,
        routine_id: read_flow(&row.get::<String>(4)?)?,
    })
}

/// Insert a delivery or re-arm a definitive non-start; false means the claim was not won.
pub(super) async fn insert_source_claim(
    _guard: &RoutineSourceGuard,
    connection: &Connection,
    claim: &RoutineSourceClaim,
    now: i64,
) -> Result<bool, ProjectError> {
    let event = encode_event(&claim.event_id)?;
    Ok(connection
        .execute(
            CLAIM_INSERT,
            (
                source_kind(claim.kind),
                claim.receiving_machine.as_str(),
                claim.source_id.as_str(),
                event,
                claim.routine_id.to_string(),
                now,
            ),
        )
        .await?
        == 1)
}

/// Read pending claim identities for recovery.
pub(super) async fn pending_source_claims(
    _guard: &RoutineSourceGuard,
    connection: &Connection,
) -> Result<Vec<RoutineSourceClaim>, ProjectError> {
    let mut rows = connection.query(CLAIM_PENDING, ()).await?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await? {
        result.push(decode_claim(&row)?);
    }
    Ok(result)
}

/// Settle a pending claim; false means another transition already won.
pub(super) async fn update_source_claim(
    _guard: &RoutineSourceGuard,
    connection: &Connection,
    claim: &RoutineSourceClaim,
    state: &RoutineSourceClaimState,
    now: i64,
) -> Result<bool, ProjectError> {
    let (status, execution, reason) = match state {
        #[cfg(test)]
        RoutineSourceClaimState::Pending => return Err(ProjectError::TaskDataInvalid),
        RoutineSourceClaimState::Started(id) => ("started", Some(id.to_string()), None),
        RoutineSourceClaimState::NotAdmitted(reason) => (
            "not_admitted",
            None,
            Some(serde_json::to_string(reason).map_err(|_| ProjectError::TaskDataInvalid)?),
        ),
        RoutineSourceClaimState::NotDelivered => ("not_delivered", None, None),
        RoutineSourceClaimState::Unknown => ("unknown", None, None),
    };
    let event = encode_event(&claim.event_id)?;
    Ok(connection
        .execute(
            CLAIM_UPDATE,
            turso::params![
                source_kind(claim.kind),
                claim.receiving_machine.as_str(),
                claim.source_id.as_str(),
                event,
                claim.routine_id.to_string(),
                status,
                execution,
                reason,
                now
            ],
        )
        .await?
        == 1)
}

#[cfg(test)]
pub(super) mod test_support {
    use turso::{Connection, Row};
    use uuid::Uuid;

    use aves::flow::FlowExecutionId;

    use super::{
        ProjectError, RoutineSourceClaim, RoutineSourceClaimState, RoutineSourceGuard, decode_claim, encode_event,
        source_kind,
    };

    const CLAIM_LOAD: &str = include_str!("queries/routine_source_claim_load.sql");

    pub(in crate::project) struct StoredClaim {
        pub(in crate::project) claim: RoutineSourceClaim,
        pub(in crate::project) state: RoutineSourceClaimState,
        pub(in crate::project) created_at: i64,
        pub(in crate::project) updated_at: i64,
    }

    fn decode_stored_claim(row: &Row) -> Result<StoredClaim, ProjectError> {
        let state: String = row.get(5)?;
        let execution: Option<String> = row.get(6)?;
        let reason: Option<String> = row.get(7)?;
        let state = match (state.as_str(), execution, reason) {
            ("pending", None, None) => RoutineSourceClaimState::Pending,
            ("started", Some(id), None) => RoutineSourceClaimState::Started(FlowExecutionId(
                Uuid::parse_str(&id).map_err(|_| ProjectError::TaskDataInvalid)?,
            )),
            ("not_admitted", None, Some(reason)) => RoutineSourceClaimState::NotAdmitted(
                serde_json::from_str(&reason).map_err(|_| ProjectError::TaskDataInvalid)?,
            ),
            ("not_delivered", None, None) => RoutineSourceClaimState::NotDelivered,
            ("unknown", None, None) => RoutineSourceClaimState::Unknown,
            _ => return Err(ProjectError::TaskDataInvalid),
        };
        Ok(StoredClaim {
            claim: decode_claim(row)?,
            state,
            created_at: row.get(8)?,
            updated_at: row.get(9)?,
        })
    }

    pub(in crate::project) async fn load_source_claim(
        _guard: &RoutineSourceGuard,
        connection: &Connection,
        claim: &RoutineSourceClaim,
    ) -> Result<Option<StoredClaim>, ProjectError> {
        let event = encode_event(&claim.event_id)?;
        let mut rows = connection
            .query(
                CLAIM_LOAD,
                (
                    source_kind(claim.kind),
                    claim.receiving_machine.as_str(),
                    claim.source_id.as_str(),
                    event,
                    claim.routine_id.to_string(),
                ),
            )
            .await?;
        rows.next()
            .await?
            .as_ref()
            .map(decode_stored_claim)
            .transpose()
    }
}

/// An external source binding, independent of its implementation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RoutineSourceSelector {
    Webhook {
        receiving_machine: String,
        source_id: String,
    },
    TytoMessage {
        receiving_machine: String,
        connection_id: String,
        allowed_senders: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channels: Option<Vec<String>>,
    },
}

impl RoutineSourceSelector {
    /// Returns the canonical persisted source identity, rejecting alternate UUID spellings.
    pub(super) fn identity(&self) -> Option<(RoutineSourceKind, &'static str, &str, String)> {
        let (kind, machine, id) = match self {
            Self::Webhook {
                receiving_machine,
                source_id,
            } => (RoutineSourceKind::Webhook, receiving_machine.as_str(), source_id),
            Self::TytoMessage {
                receiving_machine,
                connection_id,
                ..
            } => (
                RoutineSourceKind::TytoMessage,
                receiving_machine.as_str(),
                connection_id,
            ),
        };
        let uuid = Uuid::parse_str(id).ok()?;
        let canonical = uuid.to_string();
        if uuid.is_nil() || canonical != *id {
            return None;
        }
        Some((kind, source_kind(kind), machine, canonical))
    }
    /// Returns the persisted selector configuration.
    pub fn to_config(&self) -> Value {
        serde_json::to_value(self).expect("routine source selector is serializable")
    }

    /// Decodes and validates a selector configuration.
    pub fn from_config(config: &Value) -> Option<Self> {
        let selector: Self = serde_json::from_value(config.clone()).ok()?;
        let valid = match &selector {
            Self::Webhook {
                receiving_machine,
                source_id,
            } => !receiving_machine.is_empty() && !source_id.is_empty(),
            Self::TytoMessage {
                receiving_machine,
                connection_id,
                allowed_senders,
                channels,
            } => {
                !receiving_machine.is_empty()
                    && !connection_id.is_empty()
                    && !allowed_senders.is_empty()
                    && allowed_senders.iter().all(|sender| !sender.is_empty())
                    && channels
                        .as_ref()
                        .is_none_or(|items| !items.is_empty() && items.iter().all(|item| !item.is_empty()))
            }
        };
        valid.then_some(selector)
    }

    /// The machine that receives source events.
    pub fn receiving_machine(&self) -> &str {
        match self {
            Self::Webhook { receiving_machine, .. } | Self::TytoMessage { receiving_machine, .. } => receiving_machine,
        }
    }
}

/// Source category shared by discovery, views and receipts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RoutineSourceKind {
    Webhook,
    TytoMessage,
}

/// Display-only source details for a routine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RoutineSourceSummary {
    pub kind: RoutineSourceKind,
    pub receiving_machine: String,
    pub source_display: String,
}

/// The ordered placement and source revision fence.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, specta::Type, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct RoutineSourcePair {
    pub generation: u64,
    pub revision: i64,
}

/// Receiver acknowledgement bound to the complete ownership fence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RoutineSourceAcknowledgement {
    #[schemars(with = "String")]
    pub routine_id: FlowId,
    pub pair: RoutineSourcePair,
    pub owner: MachineIssuerId,
    pub receiver: MachineIssuerId,
}

/// Source activation progress on the routine owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RoutineTaskActivationState {
    AwaitingAcknowledgement {
        action: AnnounceRoutineSourceAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refusal: Option<RoutineSourceAnnounceRefusal>,
    },
    Activating {
        proof: RoutineSourceAcknowledgement,
    },
    Active,
}

/// Binding operation requested of the receiving machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AnnounceRoutineSourceAction {
    Create,
    Change,
    Release,
    OwnerChange {
        new_owner: MachineIssuerId,
        prepared: RoutineSourcePair,
    },
    Confirm,
}

/// Receiver's response to a binding announcement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RoutineSourceAnnounceOutcome {
    Acknowledged {
        proof: RoutineSourceAcknowledgement,
    },
    CutoverPending {
        new_owner: MachineIssuerId,
        prepared: RoutineSourcePair,
    },
    Released {
        pair: RoutineSourcePair,
    },
    Refused {
        reason: RoutineSourceAnnounceRefusal,
    },
}

/// Definitive refusal of a source announcement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RoutineSourceAnnounceRefusal {
    StalePair,
    PairConflict,
    NotOwner,
    NotAuthorized,
    WrongReceiver,
    SourceUnavailable,
    InvalidConfiguration,
    AlreadyBound,
    NotBound,
}

/// Definitive result of source-event admission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RoutineSourceFireOutcome {
    Started {
        #[schemars(with = "String")]
        execution_id: FlowExecutionId,
    },
    Busy,
    NotBound,
    NotOwner,
    StalePair,
    Invalid,
    NotAdmitted {
        reason: RoutineSourceAdmissionReason,
    },
}

/// A definitive Flow non-start, never an ambiguous failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RoutineSourceAdmissionReason {
    TriggerMissing,
    TriggerDisabled,
    FlowInactive,
    Unauthorized,
    Busy,
    NotBound,
    NotOwner,
    StalePair,
    Invalid,
}

/// A source discovered on the selected receiver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DiscoveredRoutineSource {
    Webhook {
        id: String,
        provider: String,
        repository_identity: String,
        display_name: String,
        available: bool,
    },
    Connection {
        id: String,
        display_name: String,
        provider_type: String,
        available: bool,
    },
}

/// Discovery failure is distinct from a successful empty inventory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RoutineSourceDiscovery {
    Available { sources: Vec<DiscoveredRoutineSource> },
    Unavailable,
}

/// Maximum pull request title length in characters.
pub(super) const ROUTINE_SOURCE_TITLE_MAX_CHARS: usize = 512;
/// Maximum pull request URL length in characters.
pub(super) const ROUTINE_SOURCE_URL_MAX_CHARS: usize = 2048;
/// Maximum message body length in bytes.
pub(super) const ROUTINE_SOURCE_MESSAGE_BODY_MAX_BYTES: usize = 16 * 1024;
/// Maximum identity length in characters.
pub(super) const ROUTINE_SOURCE_IDENTITY_MAX_CHARS: usize = 512;
/// Maximum serialized pulse length in bytes.
pub(super) const ROUTINE_SOURCE_PULSE_MAX_BYTES: usize = 32 * 1024;

/// The bounded data carried from an event receipt to a Flow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoutineSourcePulse {
    pub kind: RoutineSourceKind,
    pub source_id: String,
    pub event_id: String,
    pub repository_identity: Option<String>,
    pub pull_request: Option<RoutinePullRequestSummary>,
    pub message: Option<RoutineMessageSummary>,
}

/// Pull request facts from a receipt; producers enforce the published limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoutinePullRequestSummary {
    pub number: u64,
    pub title: String,
    pub url: String,
}

/// Named message facts from a receipt; producers enforce the published limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoutineMessageSummary {
    pub channel: Option<String>,
    pub sender: String,
    pub message_id: Option<String>,
    pub body: String,
}

#[cfg(test)]
mod routine_source_contract_tests {
    use super::{AnnounceRoutineSourceAction, RoutineSourceSelector, RoutineTaskActivationState};
    use crate::project::types::ProjectTaskView;
    use serde_json::json;

    #[test]
    fn legacy_activation_state_decodes_without_refusal() {
        let value = json!({"awaitingAcknowledgement": {"action": "create"}});
        let state: RoutineTaskActivationState = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            state,
            RoutineTaskActivationState::AwaitingAcknowledgement {
                action: AnnounceRoutineSourceAction::Create,
                refusal: None,
            }
        );
        assert_eq!(serde_json::to_value(state).unwrap(), value);
    }

    #[test]
    fn selector_configuration_validates_filters_and_round_trips() {
        let unrestricted =
            json!({"kind":"tytoMessage", "receivingMachine":"m", "connectionId":"c", "allowedSenders":["s"]});
        let selector = RoutineSourceSelector::from_config(&unrestricted).unwrap();
        assert_eq!(selector.to_config(), unrestricted);
        assert_eq!(selector.receiving_machine(), "m");
        for invalid in [
            json!({"kind":"tytoMessage", "receivingMachine":"m", "connectionId":"c", "allowedSenders":["s"], "channels":[]}),
            json!({"kind":"tytoMessage", "receivingMachine":"", "connectionId":"c", "allowedSenders":["s"]}),
            json!({"kind":"tytoMessage", "receivingMachine":"m", "connectionId":"", "allowedSenders":["s"]}),
            json!({"kind":"tytoMessage", "receivingMachine":"m", "connectionId":"c", "allowedSenders":[]}),
            json!({"kind":"webhook", "receivingMachine":"m", "sourceId":""}),
            json!({"kind":"webhook", "receivingMachine":"", "sourceId":"s"}),
        ] {
            assert!(RoutineSourceSelector::from_config(&invalid).is_none());
        }
        let webhook = json!({"kind":"webhook", "receivingMachine":"m", "sourceId":"s"});
        assert_eq!(
            RoutineSourceSelector::from_config(&webhook)
                .unwrap()
                .to_config(),
            webhook
        );
    }

    #[test]
    fn old_task_view_deserializes_without_source_fields() {
        let view: ProjectTaskView = serde_json::from_value(json!({
            "flowId":"00000000-0000-4000-8000-000000000001", "name":"routine", "schedule":"",
            "nextFireAt":null, "isActive":false, "lastResult":null
        }))
        .unwrap();
        assert!(view.source.is_none());
        assert!(view.activation_state.is_none());
    }
}

#[cfg(test)]
mod storage_tests {
    use super::test_support::load_source_claim;
    use super::*;
    use crate::utils::database::open_local_db;
    use aves::utils::database::connect_database;
    use aves::utils::uuid::SpectaUuid;
    use std::future::Future;
    use std::pin::Pin;
    use tyto::HookEventKind;

    type MockFuture<'a, T, E> = Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'a>>;

    macro_rules! unused_service_method {
        ($method:ident, $input:ty, $output:ty, $error:ty) => {
            fn $method<'life0, 'async_trait>(&'life0 self, _: $input) -> MockFuture<'async_trait, $output, $error>
            where
                'life0: 'async_trait,
                Self: 'async_trait,
            {
                panic!("unexpected mock service call")
            }
        };
    }

    struct HookService(Option<Vec<HookReceipt>>);

    impl HooksManagementService for HookService {
        unused_service_method!(
            list_sources,
            tyto::HooksListSourcesInput,
            tyto::HooksSourcesOutput,
            HooksError
        );
        unused_service_method!(
            create_source,
            tyto::HooksCreateSourceInput,
            tyto::HooksSourceOutput,
            HooksError
        );
        unused_service_method!(
            edit_source,
            tyto::HooksEditSourceInput,
            tyto::HooksSourceOutput,
            HooksError
        );
        unused_service_method!(
            enable_source,
            tyto::HooksEnableSourceInput,
            tyto::HooksSuccessOutput,
            HooksError
        );
        unused_service_method!(
            disable_source,
            tyto::HooksDisableSourceInput,
            tyto::HooksSuccessOutput,
            HooksError
        );
        unused_service_method!(
            delete_source,
            tyto::HooksDeleteSourceInput,
            tyto::HooksSuccessOutput,
            HooksError
        );
        unused_service_method!(
            read_endpoint,
            tyto::HooksReadEndpointInput,
            tyto::HooksEndpointOutput,
            HooksError
        );
        unused_service_method!(
            set_endpoint,
            tyto::HooksSetEndpointInput,
            tyto::HooksSuccessOutput,
            HooksError
        );
        unused_service_method!(
            clear_endpoint,
            tyto::HooksClearEndpointInput,
            tyto::HooksSuccessOutput,
            HooksError
        );
        unused_service_method!(
            discover_sources,
            tyto::HooksDiscoverSourcesInput,
            tyto::HooksDiscoveryOutput,
            HooksError
        );
        unused_service_method!(
            lookup_source,
            tyto::HooksLookupSourceInput,
            tyto::HooksLookupOutput,
            HooksError
        );

        fn take_receipts<'life0, 'async_trait>(
            &'life0 self,
            _: HooksTakeReceiptsInput,
        ) -> MockFuture<'async_trait, tyto::HooksReceiptsOutput, HooksError>
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                self.0
                    .clone()
                    .map(|receipts| tyto::HooksReceiptsOutput { receipts })
                    .ok_or(HooksError::ServerStopped)
            })
        }
    }

    struct MessageService(Option<Vec<RoutineReceipt>>);

    impl MessagingRoutineService for MessageService {
        unused_service_method!(
            add_routine_registration,
            tyto::AddRoutineRegistrationInput,
            tyto::RoutineRegistrationAddedOutput,
            MessagingError
        );
        unused_service_method!(
            update_routine_registration,
            tyto::UpdateRoutineRegistrationInput,
            tyto::RoutineRegistrationUpdatedOutput,
            MessagingError
        );
        unused_service_method!(
            remove_routine_registration,
            tyto::RemoveRoutineRegistrationInput,
            tyto::RoutineRegistrationRemovedOutput,
            MessagingError
        );
        unused_service_method!(
            refresh_routine_registrations,
            tyto::RefreshRoutineRegistrationsInput,
            tyto::RoutineRegistrationsRefreshedOutput,
            MessagingError
        );

        fn take_routine_receipts<'life0, 'async_trait>(
            &'life0 self,
            _: TakeRoutineReceiptsInput,
        ) -> MockFuture<'async_trait, tyto::RoutineReceiptsTakenOutput, MessagingError>
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                self.0
                    .clone()
                    .map(|receipts| tyto::RoutineReceiptsTakenOutput { receipts })
                    .ok_or(MessagingError::BusDispatch {
                        message: "synthetic failure".into(),
                    })
            })
        }
    }

    #[tokio::test]
    async fn batch_retains_successful_service_items_when_other_fails() {
        let message = RoutineReceipt {
            routine_id: "routine".into(),
            snapshot_id: SpectaUuid(Uuid::new_v4()),
            connection_id: SpectaUuid(Uuid::new_v4()),
            channel: Some("channel".into()),
            sender: "sender".into(),
            provider_message_id: Some("message".into()),
            body: "body".into(),
        };
        let hook = HookReceipt {
            source_id: SpectaUuid(Uuid::new_v4()),
            source_version: 1,
            delivery_id: "delivery".into(),
            event_kind: HookEventKind::PullRequestOpened,
            repository: "repository".into(),
            pull_request_number: 1,
            pull_request_title: "title".into(),
            pull_request_url: "url".into(),
        };
        let (hooks, messages) =
            take_routine_source_batch(&HookService(None), &MessageService(Some(vec![message])), 1).await;
        assert!(hooks.is_err());
        let messages = messages.unwrap();
        assert_eq!(messages.len(), 1);
        assert!(matches!(messages[0].receipt, RoutineSourceReceipt::Message(_)));

        let (hooks, messages) =
            take_routine_source_batch(&HookService(Some(vec![hook])), &MessageService(None), 1).await;
        assert!(messages.is_err());
        let hooks = hooks.unwrap();
        assert_eq!(hooks.len(), 1);
        assert!(matches!(hooks[0].receipt, RoutineSourceReceipt::Webhook(_)));
    }

    #[test]
    fn receipts_keep_captured_versions_and_scope_message_identity() {
        let hook = HookReceipt {
            source_id: SpectaUuid(Uuid::new_v4()),
            source_version: 42,
            delivery_id: "delivery".into(),
            event_kind: HookEventKind::PullRequestOpened,
            repository: "repository".into(),
            pull_request_number: 1,
            pull_request_title: "title".into(),
            pull_request_url: "url".into(),
        };
        let intake = RoutineSourceIntake::from(hook);
        assert!(matches!(intake.version, RoutineSourceVersion::Webhook(42)));

        let snapshot = Uuid::new_v4();
        let message = RoutineReceipt {
            routine_id: "routine".into(),
            snapshot_id: SpectaUuid(snapshot),
            connection_id: SpectaUuid(Uuid::new_v4()),
            channel: Some("first".into()),
            sender: "sender".into(),
            provider_message_id: Some("same".into()),
            body: "body".into(),
        };
        let first = RoutineSourceIntake::from(message.clone());
        assert!(matches!(first.version, RoutineSourceVersion::MessageSnapshot(id) if id == snapshot));
        let mut second = message.clone();
        second.channel = Some("second".into());
        assert!(first.event_id != RoutineSourceIntake::from(second).event_id);
        let mut anonymous = message;
        anonymous.provider_message_id = None;
        assert!(RoutineSourceIntake::from(anonymous.clone()).event_id != RoutineSourceIntake::from(anonymous).event_id);
    }

    #[tokio::test]
    async fn projection_and_claims_keep_fences_and_final_outcomes() {
        let dir = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(dir.path())
            .await
            .unwrap();
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();

        let routine = FlowId(Uuid::new_v4());
        let owner = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public());
        let projection = RoutineSourceProjection {
            kind: RoutineSourceKind::Webhook,
            receiving_machine: "receiver".into(),
            source_id: "source".into(),
            routine_id: routine,
            filter: RoutineSourceSelector::Webhook {
                receiving_machine: "receiver".into(),
                source_id: "source".into(),
            },
            owner: owner.clone(),
            definition_revision: 3,
            high_water: RoutineSourcePair {
                generation: 2,
                revision: 3,
            },
            live: true,
            cutover_pending_owner: None,
            cutover_origin_owner: Some(owner.clone()),
        };
        let guard = lock_routine_sources().await;
        save_source_projection(&guard, &connection, &projection)
            .await
            .unwrap();
        let mut current = load_source_projection(&guard, &connection, projection.kind, "receiver", "source", routine)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current.cutover_origin_owner, projection.cutover_origin_owner);
        assert_eq!(current.high_water, projection.high_water);
        current.high_water.revision += 1;
        save_source_projection(&guard, &connection, &current)
            .await
            .unwrap();
        assert_eq!(
            list_source_projections(&guard, &connection, None, None, None, None)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            tombstone_source_projection(&guard, &connection, projection.kind, "receiver", "source", routine)
                .await
                .unwrap()
        );
        let released = load_source_projection(&guard, &connection, projection.kind, "receiver", "source", routine)
            .await
            .unwrap()
            .unwrap();
        assert!(!released.live);
        assert_eq!(released.high_water, current.high_water);
        assert!(
            list_source_projections(&guard, &connection, None, None, None, None)
                .await
                .unwrap()
                .is_empty()
        );

        let claim = RoutineSourceClaim {
            kind: projection.kind,
            receiving_machine: "receiver".into(),
            source_id: "source".into(),
            event_id: RoutineSourceEventId::Webhook("delivery".into()),
            routine_id: routine,
        };
        assert!(
            insert_source_claim(&guard, &connection, &claim, 1)
                .await
                .unwrap()
        );
        assert!(
            !insert_source_claim(&guard, &connection, &claim, 2)
                .await
                .unwrap()
        );
        assert_eq!(
            pending_source_claims(&guard, &connection)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            update_source_claim(
                &guard,
                &connection,
                &claim,
                &RoutineSourceClaimState::NotAdmitted(RoutineSourceAdmissionReason::FlowInactive),
                3
            )
            .await
            .unwrap()
        );
        assert!(
            !update_source_claim(&guard, &connection, &claim, &RoutineSourceClaimState::Unknown, 4)
                .await
                .unwrap()
        );
        assert!(
            insert_source_claim(&guard, &connection, &claim, 5)
                .await
                .unwrap()
        );
        let rearmed = load_source_claim(&guard, &connection, &claim)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((rearmed.created_at, rearmed.updated_at), (1, 5));
        assert!(
            update_source_claim(&guard, &connection, &claim, &RoutineSourceClaimState::NotDelivered, 6)
                .await
                .unwrap()
        );
        assert!(
            insert_source_claim(&guard, &connection, &claim, 7)
                .await
                .unwrap()
        );
        assert!(
            update_source_claim(
                &guard,
                &connection,
                &claim,
                &RoutineSourceClaimState::Started(FlowExecutionId(Uuid::new_v4())),
                8
            )
            .await
            .unwrap()
        );
        assert!(
            !insert_source_claim(&guard, &connection, &claim, 9)
                .await
                .unwrap()
        );
        assert!(matches!(
            load_source_claim(&guard, &connection, &claim)
                .await
                .unwrap()
                .unwrap()
                .state,
            RoutineSourceClaimState::Started(_)
        ));

        let other = RoutineSourceClaim {
            event_id: RoutineSourceEventId::Webhook("other".into()),
            ..claim
        };
        assert!(
            insert_source_claim(&guard, &connection, &other, 10)
                .await
                .unwrap()
        );
        assert!(
            update_source_claim(&guard, &connection, &other, &RoutineSourceClaimState::Unknown, 11)
                .await
                .unwrap()
        );
        assert!(
            !insert_source_claim(&guard, &connection, &other, 12)
                .await
                .unwrap()
        );
        assert!(matches!(
            load_source_claim(&guard, &connection, &other)
                .await
                .unwrap()
                .unwrap()
                .state,
            RoutineSourceClaimState::Unknown
        ));
    }
}
