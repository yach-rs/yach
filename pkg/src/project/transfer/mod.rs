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

use crate::application_ui::labels::transfer as labels;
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
    #[error("{}", labels::io_failed(.path))]
    Io {
        /// The path being accessed.
        path: std::path::PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A gix operation failed.
    #[error("{}", labels::GIT_FAILED)]
    Git(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A wanted object or a member of its closure is missing.
    #[error("{}", labels::object_missing(.0))]
    ObjectMissing(gix::ObjectId),
    /// An object referenced as a blob is present but is not a blob.
    #[error("{}", labels::object_kind(.0))]
    ObjectKind(gix::ObjectId),
    /// The requested target is not one of the wanted commits.
    #[error("{}", labels::target_not_wanted(.0))]
    TargetNotWanted(gix::ObjectId),
    /// The store's object hash kind is not supported by the transfer contract.
    #[error("{}", labels::unsupported_hash_kind(.0))]
    UnsupportedHashKind(gix::hash::Kind),
    /// A ref name violates the Yach transfer ref contract.
    #[error("{}", labels::ref_invalid(.0))]
    RefInvalid(String),
    /// The ref already points at a different target.
    #[error("{}", labels::ref_occupied(.0))]
    RefOccupied(String),
    /// Remote fetch has no transport yet.
    #[error("{}", labels::REMOTE_UNAVAILABLE)]
    RemoteUnavailable,
    /// A pack request named no wanted commits.
    #[error("{}", labels::EMPTY_WANTS)]
    EmptyWants,
    /// The repository layout is linked, borrowed or indirected and is not served.
    #[error("{}", labels::SERVE_LINKED_LAYOUT)]
    ServeLinkedLayout,
    /// The repository configures a filter driver, which is not served.
    #[error("{}", labels::SERVE_FILTER_DRIVER)]
    ServeFilterDriver,
    /// The pack writer finished without a trailer digest.
    #[error("{}", labels::SERVE_NO_TRAILER)]
    ServeNoTrailer,
    /// The generated pack has more objects than the header can carry.
    #[error("{}", labels::SERVE_PACK_TOO_LARGE)]
    ServePackTooLarge,
    /// A blocking transfer worker failed to complete.
    #[error("{}", labels::WORKER_FAILED)]
    Worker(#[from] tokio::task::JoinError),
    /// The persisted prepared transfer or its identity is invalid.
    #[error("{}", labels::FETCH_DESCRIPTOR_INVALID)]
    PreparedInvalid,
    /// Machine could not encrypt or import the pack.
    #[error("{}", labels::FETCH_MACHINE_FAILED)]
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
