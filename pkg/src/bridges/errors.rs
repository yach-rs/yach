use std::sync::PoisonError;

use thiserror::Error;
use tokio::time::error::Elapsed;

use crate::application_ui::labels::errors as labels;
use corv::DiscussError;

#[derive(Debug, Error)]
pub enum BridgeError {
    #[error("{}", labels::DISCUSS_SERVICE_UNAVAILABLE)]
    ServiceUnavailable,
    #[error("{}", labels::DISCUSS_STATE_UNAVAILABLE)]
    StateUnavailable,
    #[error("{}", labels::DISCUSS_SESSION_CAPACITY)]
    // TODO: REMOVE THE ALLOWANCE
    #[allow(dead_code)]
    SessionCapacity,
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
