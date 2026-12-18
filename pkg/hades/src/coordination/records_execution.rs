use aves::coordination::{
    BlobHash, CoordinationExecutionId, CoordinationFlowId, DomainId, Height, MachineId, RecordHash,
    RegisteredTransaction, UserId, ValidatorSet,
};
use serde::{Deserialize, Serialize};
use specta::Type;

/// One execution's creation and optional terminal event, all from committed records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct ExecutionRecord {
    /// Execution attempt identity.
    pub execution_id: CoordinationExecutionId,
    /// Flow that was executed.
    pub flow_id: CoordinationFlowId,
    /// Machine that performed the execution.
    pub machine: MachineId,
    /// Landing event, when the execution landed.
    pub landed: Option<ExecutionLanded>,
    /// Cancellation event, when the execution was cancelled.
    pub cancelled: Option<ExecutionCancelled>,
}

/// An opaque envelope reference for one target machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct EnvelopeRef {
    pub target_machine: MachineId,
    pub certificate_revision: u64,
    pub envelope_reference: String,
    pub envelope_digest: RecordHash,
}

/// A machine-published opaque change and its recipient envelopes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct ChangeRegistered {
    pub domain: DomainId,
    pub owner: UserId,
    pub publisher: MachineId,
    pub change_id: [u8; 16],
    pub blob: BlobHash,
    pub format_version: u32,
    pub envelopes: Vec<EnvelopeRef>,
}

impl RegisteredTransaction for ChangeRegistered {
    const PURPOSE: &'static str = "aves/coordination/record/change-registered/v1";
}

/// A committed change and the height at which it was first registered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct ChangeRecord {
    pub change: ChangeRegistered,
    pub height: Height,
}

/// Creation of one Flow execution record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct ExecutionCreated {
    pub execution_id: CoordinationExecutionId,
    pub flow_id: CoordinationFlowId,
    pub machine: MachineId,
}

impl RegisteredTransaction for ExecutionCreated {
    const PURPOSE: &'static str = "aves/coordination/record/execution-created/v1";
}

/// Acceptance of an execution's immutable encrypted record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct ExecutionLanded {
    pub execution_id: CoordinationExecutionId,
    pub blob_uri: String,
    pub blob_hash: BlobHash,
    pub decoding_schema_version: u32,
}

impl RegisteredTransaction for ExecutionLanded {
    const PURPOSE: &'static str = "aves/coordination/record/execution-landed/v1";
}

/// Cancellation referencing the retained execution record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct ExecutionCancelled {
    pub execution_id: CoordinationExecutionId,
    pub record_hash: RecordHash,
    pub discarded_at: u64,
    pub expires_at: u64,
}

impl RegisteredTransaction for ExecutionCancelled {
    const PURPOSE: &'static str = "aves/coordination/record/execution-cancelled/v1";
}

/// Successor chain created by a host snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct Regenesis {
    pub predecessor: DomainId,
    pub successor: DomainId,
    pub predecessor_height: Height,
    pub snapshot_hash: RecordHash,
    pub validators: ValidatorSet,
}

impl RegisteredTransaction for Regenesis {
    const PURPOSE: &'static str = "aves/coordination/record/regenesis/v1";
}

/// Project schema activation on the chain timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct SchemaActivated {
    pub machine: MachineId,
    pub schema_version: u32,
    pub platform_minimum: u32,
    pub active_from: Height,
    pub schema: String,
}

impl RegisteredTransaction for SchemaActivated {
    const PURPOSE: &'static str = "aves/coordination/record/schema-activated/v1";
}
