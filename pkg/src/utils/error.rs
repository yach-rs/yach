use std::io::Error as IoError;

use anyhow::Error as WindowError;
use image::ImageError;
use serde::{Serialize, Serializer};
use serde_json::{Value, json};
use thiserror::Error;
use tracing_subscriber::util::TryInitError;
use tray_icon::menu::Error as MenuError;
use tray_icon::{BadIcon, Error as TrayError};

#[cfg(target_os = "macos")]
use tokio::time::error::Elapsed;
#[cfg(target_os = "linux")]
use zbus::Error as InstanceBusError;

use aves::auth::AvesAuthError;
use aves::bus::BusControlError;
use aves::config::ConfigError;
use aves::coordination::CoordinationError;
use aves::flow::FlowError;
use aves::machine::MachineError;
use aves::tasks::TasksError;
use aves::utils::database::DatabaseError;
use aves_utils::SubscriptionError;
use corv::DiscussError;
use kea::KnowledgeError;
use tyto::MessagingError;

use crate::application_runtime::MessagingCredentialsError;
use crate::application_ui::labels::errors as labels;
use crate::enclave::EnclaveError;
use crate::gate::GateError;
use crate::project::ProjectError;
use crate::publishing::PublishingError;
#[cfg(feature = "qa")]
use crate::qa::QaError;
use crate::ticket::{TicketError, TicketStorageError};
use crate::user::UserError;
use crate::workshop::WorkshopError;

/// Typed failures from Yach's application and composed domains.
#[derive(Debug, Error)]
pub enum YachError {
    /// Native runtime setup or filesystem access failed.
    #[error(transparent)]
    Io(#[from] IoError),
    /// The operating system did not provide an application configuration directory.
    #[error("{}", labels::DATA_DIRECTORY_UNAVAILABLE)]
    DataDirectoryUnavailable,
    /// Opening or using the main application database failed.
    #[error(transparent)]
    Database(#[from] DatabaseError),
    /// Aves runtime construction or shutdown failed.
    #[error(transparent)]
    Runtime(#[from] BusControlError),
    /// A configuration operation failed.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// A Flow operation failed.
    #[error(transparent)]
    Flow(#[from] FlowError),
    /// A Scripts operation failed in the Aves Tasks implementation.
    #[error(transparent)]
    Scripts(#[from] TasksError),
    /// A Discuss operation failed.
    #[error(transparent)]
    Discuss(#[from] DiscussError),
    /// A Knowledge operation failed.
    #[error(transparent)]
    Knowledge(#[from] KnowledgeError),
    /// A Messaging operation failed.
    #[error(transparent)]
    Messaging(#[from] MessagingError),
    /// A Subscription operation failed.
    #[error(transparent)]
    Subscription(#[from] SubscriptionError),
    /// A Machine operation failed.
    #[error(transparent)]
    Machine(#[from] MachineError),
    /// Machine invitation or pairing failed.
    #[error(transparent)]
    Auth(#[from] AvesAuthError),
    /// A coordination operation failed.
    #[error(transparent)]
    Coordination(#[from] CoordinationError),
    /// Diagnostic logging could not be initialized.
    #[error(transparent)]
    Logging(#[from] TryInitError),
    /// This profile already belongs to another Yach runtime.
    #[error("{}", labels::ALREADY_RUNNING)]
    AlreadyRunning,
    /// The Config domain did not publish its registration service.
    #[error("{}", labels::CONFIG_SERVICE_UNAVAILABLE)]
    ConfigServiceUnavailable,
    /// Messaging credential storage or lifecycle operation failed.
    #[error(transparent)]
    Credentials(#[from] MessagingCredentialsError),
    /// A Project operation failed.
    #[error(transparent)]
    Project(#[from] ProjectError),
    /// A Gate operation failed.
    #[error(transparent)]
    Gate(#[from] GateError),
    /// A Publishing operation failed.
    #[error(transparent)]
    Publishing(#[from] PublishingError),
    /// A Ticket operation failed.
    #[error(transparent)]
    Ticket(#[from] TicketError),
    /// A User operation failed.
    #[error(transparent)]
    User(#[from] UserError),
    /// A Workshop operation failed.
    #[error(transparent)]
    Workshop(#[from] WorkshopError),
    /// An enclave root-custody operation failed.
    #[error(transparent)]
    Enclave(#[from] EnclaveError),
    /// Two compiled-in commands declared the same stable identity.
    #[error("{}", labels::duplicate_command_id(.0))]
    DuplicateCommandId(&'static str),
    /// The native tray could not be created.
    #[error(transparent)]
    Tray(#[from] TrayError),
    /// The native tray menu could not be created.
    #[error(transparent)]
    Menu(#[from] MenuError),
    /// The tray icon pixels are invalid.
    #[error(transparent)]
    Icon(#[from] BadIcon),
    /// The embedded application image could not be decoded.
    #[error(transparent)]
    Image(#[from] ImageError),
    /// GPUI could not create or update a window.
    #[error(transparent)]
    Window(#[from] WindowError),
    /// Linux session-bus instance ownership or activation failed.
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    InstanceBus(#[from] InstanceBusError),
    /// The developer QA harness failed.
    #[cfg(feature = "qa")]
    #[error(transparent)]
    Qa(#[from] QaError),
    /// The existing macOS instance did not answer activation in time.
    #[cfg(target_os = "macos")]
    #[error(transparent)]
    ActivationTimeout(#[from] Elapsed),
}

impl Serialize for YachError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        client_error_details(self).serialize(serializer)
    }
}

pub(crate) fn client_error_details(error: &YachError) -> Value {
    let (domain, code) = match error {
        YachError::Io(_) => ("yach", "io"),
        YachError::DataDirectoryUnavailable => ("yach", "data_directory_unavailable"),
        YachError::Database(_) => ("yach", "database"),
        YachError::Runtime(_) => ("yach", "runtime"),
        YachError::Config(error) => ("config", error.rpc_code()),
        YachError::Flow(error) => ("flow", error.rpc_code()),
        YachError::Scripts(error) => ("scripts", error.rpc_code()),
        YachError::Discuss(error) => ("discuss", error.rpc_code()),
        YachError::Knowledge(_) => ("knowledge", "operation_failed"),
        YachError::Messaging(error) => ("messaging", error.rpc_code()),
        YachError::Subscription(error) => ("subscription", error.rpc_code()),
        YachError::Machine(_) => ("machine", "operation_failed"),
        YachError::Coordination(_) => ("coordination", "operation_failed"),
        YachError::Auth(_) => ("yach", "auth"),
        YachError::Logging(_) => ("yach", "logging"),
        YachError::AlreadyRunning => ("yach", "already_running"),
        YachError::ConfigServiceUnavailable => ("yach", "config_service_unavailable"),
        YachError::Credentials(_) => ("yach", "credentials"),
        YachError::Project(error) => ("project", error.rpc_code()),
        YachError::Gate(error) => ("gate", error.rpc_code()),
        YachError::Publishing(error) => ("publishing", error.rpc_code()),
        YachError::Ticket(error) => ("ticket", error.rpc_code()),
        YachError::User(error) => ("user", error.rpc_code()),
        YachError::Workshop(error) => ("workshop", error.rpc_code()),
        YachError::Enclave(error) => ("enclave", error.rpc_code()),
        YachError::DuplicateCommandId(_) => ("yach", "duplicate_command_id"),
        YachError::Tray(_) => ("yach", "tray"),
        YachError::Menu(_) => ("yach", "menu"),
        YachError::Icon(_) => ("yach", "icon"),
        YachError::Image(_) => ("yach", "image"),
        YachError::Window(_) => ("yach", "window"),
        #[cfg(feature = "qa")]
        YachError::Qa(_) => ("yach", "qa"),
        #[cfg(target_os = "linux")]
        YachError::InstanceBus(_) => ("yach", "instance_bus"),
        #[cfg(target_os = "macos")]
        YachError::ActivationTimeout(_) => ("yach", "activation_timeout"),
    };
    json!({"domain": domain, "code": code, "message": labels::operation_failed(domain)})
}

impl From<TicketStorageError> for YachError {
    fn from(error: TicketStorageError) -> Self {
        Self::Ticket(error.into())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Error as IoError;

    use serde_json::json;

    use super::YachError;
    use crate::project::ProjectError;

    #[test]
    fn serialization_uses_project_error_identity() {
        let error = YachError::Project(ProjectError::InvalidRoot);

        assert_eq!(
            serde_json::to_value(error).expect("serialize error"),
            json!({"domain": "project", "code": "invalid_project_root", "message": "project operation failed"})
        );
    }

    #[test]
    fn serialization_does_not_expose_error_sources() {
        let error = YachError::Io(IoError::other("private path or credential"));

        assert_eq!(
            serde_json::to_value(error).expect("serialize error"),
            json!({"domain": "yach", "code": "io", "message": "yach operation failed"})
        );
    }
}
