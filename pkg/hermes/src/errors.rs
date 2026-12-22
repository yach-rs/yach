use std::sync::PoisonError;

use aves::bus::RemoteOperationError;
use aves::config::ConfigError;
use corv::DiscussError;
use thiserror::Error;
use tokio::time::error::Elapsed;

use hades::project::ProjectError;
use hades::ticket::TicketError;
use hades::utils::error::YachError;

/// Failures at the authenticated remote bus boundary.
#[derive(Debug, Error)]
pub enum BusError {
    /// The remote transport is unavailable.
    #[error("remote transport is unavailable")]
    TransportUnavailable,
    /// A request or response could not be encoded or decoded.
    #[error("invalid remote message")]
    Wire(#[source] serde_json::Error),
    /// The remote transport failed.
    #[error("remote transport failed")]
    Transport(#[source] RemoteOperationError),
    /// The remote operation was rejected.
    #[error("remote operation was rejected")]
    Rejected(#[source] RemoteOperationError),
    /// The remote domain operation failed.
    #[error("remote domain operation failed")]
    Domain(#[source] RemoteOperationError),
    /// The response belongs to an earlier connection.
    #[error("stale connection generation")]
    StaleGeneration,
    /// The operation may have completed, but its outcome is unknown.
    #[error("remote operation outcome is unknown")]
    OutcomeUnknown,
    /// The request is not valid for the current state.
    #[error("invalid remote request")]
    InvalidRequest,
}

impl From<RemoteOperationError> for BusError {
    fn from(error: RemoteOperationError) -> Self {
        match error {
            RemoteOperationError::ConnectivityDisabled => Self::TransportUnavailable,
            RemoteOperationError::Rejected(_) => Self::Rejected(error),
            RemoteOperationError::Domain(_) => Self::Domain(error),
            _ => Self::Transport(error),
        }
    }
}

/// Failures at the client-side pipe boundary.
#[derive(Debug, Error)]
pub enum CallError {
    /// The connection is not ready.
    #[error("peer pipe is not ready")]
    NotReady,
    /// The bounded request capacity is exhausted.
    #[error("peer pipe request capacity is exhausted")]
    Capacity,
    /// The peer is not authorized for the operation.
    #[error("peer pipe operation is not authorized")]
    NotAuthorized,
    /// The host failed the operation; the cause is logged on the host.
    #[error("host operation failed")]
    Host,
    /// The operation may have completed, but its outcome is unknown.
    #[error("peer pipe operation outcome is unknown")]
    OutcomeUnknown,
    /// The transport is unavailable.
    #[error("peer pipe transport is unavailable")]
    TransportUnavailable,
    /// The response belongs to an earlier connection.
    #[error("stale connection generation")]
    StaleGeneration,
    /// The host does not support this feature.
    #[error("")]
    Unsupported,
    /// The host's feature support could not be determined.
    #[error("")]
    SupportUnknown,
}

/// Retryable peer-pipe and protocol failures.
#[derive(Debug, Error)]
pub enum PipeError {
    /// The peer's pipe was lost or is not available.
    #[error("peer pipe is not ready")]
    NotReady,
    /// The bounded operation did not complete in time.
    #[error("peer pipe operation timed out")]
    Timeout,
    /// The peer sent an invalid frame.
    #[error("invalid peer pipe frame")]
    InvalidFrame,
}

#[derive(Debug, Error)]
pub enum BridgeError {
    #[error("Discuss streaming service is unavailable")]
    ServiceUnavailable,
    #[error("Discuss view state is unavailable")]
    StateUnavailable,
    #[error("Discuss view capacity is exhausted")]
    SessionCapacity,
    /// Yach declined to route a turn to a session tracked as harness-driven.
    #[error(
        "Yach skipped sending because this session is tracked as harness-driven. This is best-effort routing, not exclusive control."
    )]
    HarnessDrivenSession,
    /// The session is still busy in its previous working directory.
    #[error("Sonya is finishing work before moving to the project directory")]
    SonyaMovePending,
    /// A Project-domain failure while ensuring or looking up Sonya's session scope.
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Ticket(#[from] TicketError),
    #[error(transparent)]
    Discuss(#[from] DiscussError),
    /// An application failure while moving a conversation to another provider.
    #[error(transparent)]
    Application(#[from] YachError),
    /// A configuration write associated with a session action failed.
    #[error("Conversation removed, but its saved settings could not be cleaned up: {source}")]
    SessionSettingsCleanup {
        #[source]
        source: ConfigError,
    },
    #[error("Discuss command timed out: {0}")]
    Timeout(#[from] Elapsed),
}

impl<T> From<PoisonError<T>> for BridgeError {
    fn from(_: PoisonError<T>) -> Self {
        Self::StateUnavailable
    }
}

/// Why a closed ticket could not be reopened.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum ReopenError {
    /// The built-in Just do it phase could not be read; it has no provider.
    #[error("the Just do it phase is unavailable")]
    NoProvider,
    /// The ticket could not be read or the new phase could not be saved.
    #[error("the ticket could not be reopened")]
    Failed,
}
