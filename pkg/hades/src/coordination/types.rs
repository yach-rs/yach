use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::coordination::CoordinationError;
use aves::runtime::GeneratedCallError;
use aves::utils::errors::SharedInfraError;
use serde_json::Error as JsonError;
use thiserror::Error;

/// Failures crossing the Yach coordination domain boundary.
#[derive(Debug, Error, specta::Type)]
pub enum YachCoordinationError {
    /// The underlying coordination service failed.
    #[error(transparent)]
    #[specta(skip)]
    Coordination(#[from] CoordinationError),
}

impl YachCoordinationError {
    /// Returns the original coordination failure, when present.
    pub fn as_coordination(&self) -> Option<&CoordinationError> {
        match self {
            Self::Coordination(error) => Some(error),
        }
    }
}

impl From<GeneratedCallError<YachCoordinationError>> for YachCoordinationError {
    fn from(error: GeneratedCallError<YachCoordinationError>) -> Self {
        match error {
            GeneratedCallError::DomainError(error) => error,
            GeneratedCallError::Authentication(error) => CoordinationError::from(error).into(),
            GeneratedCallError::InputClosed => {
                CoordinationError::from(GeneratedCallError::<CoordinationError>::InputClosed).into()
            }
            GeneratedCallError::ReplyDropped => {
                CoordinationError::from(GeneratedCallError::<CoordinationError>::ReplyDropped).into()
            }
            GeneratedCallError::UnexpectedResponse { expected, actual } => {
                CoordinationError::from(GeneratedCallError::<CoordinationError>::UnexpectedResponse {
                    expected,
                    actual,
                })
                .into()
            }
        }
    }
}

impl From<DispatchContextError> for YachCoordinationError {
    fn from(error: DispatchContextError) -> Self {
        CoordinationError::from(error).into()
    }
}

impl From<AvesAuthError> for YachCoordinationError {
    fn from(error: AvesAuthError) -> Self {
        CoordinationError::from(error).into()
    }
}

impl From<JsonError> for YachCoordinationError {
    fn from(error: JsonError) -> Self {
        CoordinationError::from(error).into()
    }
}

impl From<SharedInfraError> for YachCoordinationError {
    fn from(error: SharedInfraError) -> Self {
        CoordinationError::from(error).into()
    }
}
