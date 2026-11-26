use aves::flow::FlowError;
use aves::utils::database::DatabaseError;
use thiserror::Error;
use turso::Error as QueryError;

use crate::project::ProjectError;

/// Typed failures from Ticket's session, capability and completion storage.
#[derive(Debug, Error)]
pub enum TicketStorageError {
    #[error(transparent)]
    Database(#[from] DatabaseError),
    #[error("The session tracker record was not found")]
    SessionNotFound,
    #[error("The session tracker contains an invalid driver")]
    InvalidSessionDriver,
    #[error("The Flow was not found")]
    FlowNotFound,
    #[error("The permission set was not found")]
    PermissionSetNotFound,
    /// A permission set references itself through a cycle.
    #[error("Permission set references contain a cycle.")]
    PermissionSetCycle,
    #[error("The system clock is unavailable")]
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
    #[error("The permission set already exists")]
    PermissionSetExists,
    #[error("The stored Flow permission grant contains an invalid Flow identity")]
    InvalidFlowPermissionGrant,
    #[error("The stored Flow completion record is invalid")]
    InvalidFlowCompletion,
    #[error("The session directory cannot be represented as UTF-8")]
    SessionDirectoryEncoding,
    /// A persisted build record has an invalid identity or value.
    #[error("The stored build record is invalid")]
    InvalidBuildRecord,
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
            Self::InvalidBuildRecord => "invalid_build_record",
        }
    }
}
