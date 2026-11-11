use std::sync::PoisonError;

use thiserror::Error;
use tokio::time::error::Elapsed;

use crate::application_ui::labels::errors as labels;
use crate::application_ui::labels::ticket as ticket_labels;
use crate::ticket::TicketError;
use corv::DiscussError;

#[derive(Debug, Error)]
pub enum BridgeError {
    #[error("{}", labels::DISCUSS_SERVICE_UNAVAILABLE)]
    ServiceUnavailable,
    #[error("{}", labels::DISCUSS_STATE_UNAVAILABLE)]
    StateUnavailable,
    #[error("{}", labels::DISCUSS_SESSION_CAPACITY)]
    SessionCapacity,
    /// Yach declined to route a turn to a session tracked as harness-driven.
    #[error("{}", ticket_labels::HARNESS_DRIVEN_SEND_SKIPPED)]
    HarnessDrivenSession,
    #[error(transparent)]
    Ticket(#[from] TicketError),
    #[error(transparent)]
    Discuss(#[from] DiscussError),
    #[error("{}", labels::discuss_timeout(.0))]
    Timeout(#[from] Elapsed),
}

impl<T> From<PoisonError<T>> for BridgeError {
    fn from(_: PoisonError<T>) -> Self {
        Self::StateUnavailable
    }
}
