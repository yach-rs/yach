use aves::coordination::{DomainId, EncKey, PublicKey, RegisteredTransaction, UserId};
use serde::{Deserialize, Serialize};
use specta::Type;

/// Current committed projection of one user identity on a coordination chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct UserRecord {
    /// Stable identity selected when the user registered.
    pub user: UserId,
    /// Initial registration event.
    pub registered: UserRegistered,
    /// Committed encryption-key rotations in chain order.
    pub encryption_rotations: Vec<UserEncRotated>,
    /// Committed root rotations in chain order.
    pub root_rotations: Vec<UserRootRotated>,
    /// Successor identities linked from this user, in chain order.
    pub successors: Vec<UserSuccessorLinked>,
    /// Revocation event, if the identity was revoked.
    pub revoked: Option<UserRevoked>,
}

/// The collective owner's root-signed registration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct OwnerRegistration {
    pub domain: DomainId,
    pub owner: UserId,
    pub root: PublicKey,
    pub revision: u64,
}

impl RegisteredTransaction for OwnerRegistration {
    const PURPOSE: &'static str = "aves/coordination/record/owner-registration/v1";
}

/// Root key registration, signed by the root key it registers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct UserRegistered {
    pub user: UserId,
    pub root_key: PublicKey,
    pub enc_key: EncKey,
    pub enc_epoch: u32,
}

impl RegisteredTransaction for UserRegistered {
    const PURPOSE: &'static str = "aves/coordination/record/user-registered/v1";
}

/// Encryption-key rotation signed by the user's root key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct UserEncRotated {
    pub user: UserId,
    pub enc_key: EncKey,
    pub enc_epoch: u32,
    pub previous_epoch: u32,
}

impl RegisteredTransaction for UserEncRotated {
    const PURPOSE: &'static str = "aves/coordination/record/user-enc-rotated/v1";
}

/// Same-user root rotation signed by the previous root key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct UserRootRotated {
    pub user: UserId,
    pub previous_root: PublicKey,
    pub new_root: PublicKey,
    pub effective_at: u64,
}

impl RegisteredTransaction for UserRootRotated {
    const PURPOSE: &'static str = "aves/coordination/record/user-root-rotated/v1";
}

/// Successor user linkage signed by the predecessor's root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct UserSuccessorLinked {
    pub predecessor: UserId,
    pub successor: UserId,
    pub predecessor_root: PublicKey,
    pub successor_root: PublicKey,
    pub epoch: u32,
}

impl RegisteredTransaction for UserSuccessorLinked {
    const PURPOSE: &'static str = "aves/coordination/record/user-successor-linked/v1";
}

/// User revocation signed by the root key being revoked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct UserRevoked {
    pub user: UserId,
    pub root_key: PublicKey,
    pub effective_at: u64,
}

impl RegisteredTransaction for UserRevoked {
    const PURPOSE: &'static str = "aves/coordination/record/user-revoked/v1";
}
