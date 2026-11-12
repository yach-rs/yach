use aves::flow::FlowError;
use aves::utils::database::DatabaseError;
use thiserror::Error;
use turso::Error as QueryError;

use crate::application_ui::labels::ticket as labels;
use crate::project::ProjectError;

/// Typed failures from Ticket's session, capability and completion storage.
#[derive(Debug, Error)]
pub enum TicketStorageError {
    #[error(transparent)]
    Database(#[from] DatabaseError),
    #[error("{}", labels::SESSION_NOT_FOUND)]
    SessionNotFound,
    #[error("{}", labels::INVALID_SESSION_DRIVER)]
    InvalidSessionDriver,
    #[error("{}", labels::FLOW_NOT_FOUND)]
    FlowNotFound,
    #[error("{}", labels::PERMISSION_SET_NOT_FOUND)]
    PermissionSetNotFound,
    /// A permission set references itself through a cycle.
    #[error("{}", labels::PERMISSION_SET_CYCLE)]
    PermissionSetCycle,
    #[error("{}", labels::CLOCK_UNAVAILABLE)]
    Clock,
    #[error(transparent)]
    Flow(#[from] FlowError),
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Query(#[from] QueryError),
    #[error(transparent)]
    Config(#[from] aves::config::ConfigError),
    #[error(transparent)]
    CapabilityData(#[from] serde_json::Error),
    #[error("{}", labels::PERMISSION_SET_EXISTS)]
    PermissionSetExists,
    #[error("{}", labels::INVALID_FLOW_PERMISSION_GRANT)]
    InvalidFlowPermissionGrant,
    #[error("{}", labels::INVALID_FLOW_COMPLETION)]
    InvalidFlowCompletion,
    #[error("{}", labels::SESSION_DIRECTORY_ENCODING)]
    SessionDirectoryEncoding,
}

impl TicketStorageError {
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::Database(_) | Self::Query(_) => "database",
            Self::SessionNotFound => "session_not_found",
            Self::InvalidSessionDriver => "invalid_session_driver",
            Self::FlowNotFound => "flow_not_found",
            Self::PermissionSetNotFound => "permission_set_not_found",
            Self::PermissionSetCycle => "permission_set_cycle",
            Self::Clock => "clock_unavailable",
            Self::Flow(_) => "flow_operation_failed",
            Self::Project(error) => error.rpc_code(),
            Self::Config(_) => "capability_config_failed",
            Self::CapabilityData(_) => "capability_data_invalid",
            Self::PermissionSetExists => "permission_set_exists",
            Self::InvalidFlowPermissionGrant => "invalid_flow_permission_grant",
            Self::InvalidFlowCompletion => "invalid_flow_completion",
            Self::SessionDirectoryEncoding => "session_directory_encoding",
        }
    }
}
