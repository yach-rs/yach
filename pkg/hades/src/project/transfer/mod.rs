//! Repository pack transfer into the Yach-owned Git store with create-only ref publication.

mod fetch;
mod serve;
mod store;

pub use fetch::FetchError;
pub(super) use fetch::import_commit;
pub(crate) use fetch::{FetchPackRequest, TransferOutcome, fetch_from_peer};
pub(super) use serve::{PackIdentity, PackSource, publish_pack};
pub(crate) use store::store_path;
pub(crate) use store::{pin_delegation_result, unpin_delegation_result};

use aves::machine::{ContentEnvelope, ContentRoot};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Public descriptor of an encrypted repository pack; ciphertext stays in Machine content storage.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PublishedRepositoryPack {
    /// Delegation authorizing this transfer.
    pub delegation_id: Uuid,
    /// Frozen identity of this transfer.
    pub transfer_id: Uuid,
    /// Root of the encrypted pack in Machine content storage.
    pub root: ContentRoot,
    /// Repository pack encryption format version.
    pub format_version: u32,
    /// Signed recipient wraps, including the producer and authorized requester.
    pub envelopes: Vec<ContentEnvelope>,
}

/// A typed failure from repository transfer.
#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    /// A filesystem operation in the transfer store failed.
    #[error("The transfer store could not access {}", .path.display())]
    Io {
        /// The path being accessed.
        path: std::path::PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A gix operation failed.
    #[error("A Git store operation failed")]
    Git(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A wanted object or a member of its closure is missing.
    #[error("Object {0} is missing from the received closure")]
    ObjectMissing(gix::ObjectId),
    /// An object referenced as a blob is present but is not a blob.
    #[error("Object {0} is present but has the wrong kind for its tree reference")]
    ObjectKind(gix::ObjectId),
    /// The requested target is not one of the wanted commits.
    #[error("Target {0} is not among the wanted commits")]
    TargetNotWanted(gix::ObjectId),
    /// The store's object hash kind is not supported by the transfer contract.
    #[error("The object hash kind {0:?} is not supported by transfer")]
    UnsupportedHashKind(gix::hash::Kind),
    /// A ref name violates the Yach transfer ref contract.
    #[error("Ref name {0} is not a valid transfer ref")]
    RefInvalid(String),
    /// The ref already points at a different target.
    #[error("Ref {0} already points at a different target")]
    RefOccupied(String),
    /// Remote fetch has no transport yet.
    #[error("Remote repository fetch is unavailable until the transport is planned")]
    RemoteUnavailable,
    /// A pack request named no wanted commits.
    #[error("A pack request needs at least one wanted commit")]
    EmptyWants,
    /// The repository layout is linked, borrowed or indirected and is not served.
    #[error("This repository layout is not served: linked worktrees, alternates and git-file layouts are refused")]
    ServeLinkedLayout,
    /// The repository configures a filter driver, which is not served.
    #[error("Repositories with configured filter drivers are not served")]
    ServeFilterDriver,
    /// The pack writer finished without a trailer digest.
    #[error("The pack writer finished without a trailer digest")]
    ServeNoTrailer,
    /// The generated pack has more objects than the header can carry.
    #[error("The generated pack has more objects than the pack header can carry")]
    ServePackTooLarge,
    /// A blocking transfer worker failed to complete.
    #[error("The transfer worker did not complete")]
    Worker(#[from] tokio::task::JoinError),
    /// The persisted prepared transfer or its identity is invalid.
    #[error("The repository transfer descriptor is invalid or does not match the request")]
    PreparedInvalid,
    /// Machine could not encrypt or import the pack.
    #[error("The machine could not fetch or decrypt the repository transfer")]
    Machine(#[source] aves::machine::MachineError),
}

/// Wraps a gix error as a transfer error.
pub(super) fn git_error<E>(error: E) -> TransferError
where
    E: std::error::Error + Send + Sync + 'static,
{
    TransferError::Git(Box::new(error))
}

/// Maps an I/O error to a transfer error that names the failing path.
pub(super) fn io_at(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> TransferError + '_ {
    move |source| TransferError::Io {
        path: path.to_owned(),
        source,
    }
}
