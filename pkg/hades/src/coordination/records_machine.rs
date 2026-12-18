use aves::coordination::{EncKey, MachineId, PublicKey, RegisteredTransaction, UserId};
use serde::{Deserialize, Serialize};
use specta::Type;

/// Current committed projection of one machine identity on a coordination chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MachineRecord {
    /// Machine identity.
    pub machine: MachineId,
    /// Registration events in chain order.
    pub registrations: Vec<MachineRegistered>,
    /// Binding events in chain order.
    pub bindings: Vec<MachineBound>,
    /// Unbinding events in chain order.
    pub unbindings: Vec<MachineUnbound>,
}

/// Machine registration, signed by its own key to prove possession.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MachineRegistered {
    pub machine: MachineId,
    pub name: String,
    pub machine_key: PublicKey,
    pub sonya_key: PublicKey,
    pub enc_key: EncKey,
}

impl RegisteredTransaction for MachineRegistered {
    const PURPOSE: &'static str = "aves/coordination/record/machine-registered/v1";
}

/// Root certification of a registered machine's keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MachineBound {
    pub user: UserId,
    pub machine: MachineId,
    pub machine_key: PublicKey,
    pub sonya_key: PublicKey,
    pub enc_key: EncKey,
    pub enc_epoch: u32,
}

impl RegisteredTransaction for MachineBound {
    const PURPOSE: &'static str = "aves/coordination/record/machine-bound/v1";
}

/// Root removal of a machine's certificates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MachineUnbound {
    pub user: UserId,
    pub machine: MachineId,
    pub effective_at: u64,
    pub compromised_from: Option<u64>,
}

impl RegisteredTransaction for MachineUnbound {
    const PURPOSE: &'static str = "aves/coordination/record/machine-unbound/v1";
}
