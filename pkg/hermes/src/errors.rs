use std::sync::PoisonError;

use aves::config::ConfigError;
use corv::DiscussError;
use thiserror::Error;
use tokio::time::error::Elapsed;

use hades::project::ProjectError;
use hades::ticket::TicketError;
use hades::utils::error::YachError;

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
