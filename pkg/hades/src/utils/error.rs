use std::io::Error as IoError;

use anyhow::Error as WindowError;
use image::ImageError;
use serde::{Serialize, Serializer};
use serde_json::{Value, json};
use thiserror::Error;
use tracing_subscriber::util::TryInitError;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tray_icon::menu::Error as MenuError;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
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
use corv::{DebateError, DiscussError};
use kea::KnowledgeError;
use tyto::MessagingError;

use crate::documents::DocumentsError;
use crate::enclave::EnclaveError;
use crate::gate::GateError;
use crate::project::ProjectError;
use crate::publishing::PublishingError;
use crate::reviews::ReviewError;
use crate::tasks::TaskError;
use crate::ticket::{TicketError, TicketStorageError};
use crate::user::UserError;
use crate::utils::credentials::MessagingCredentialsError;
use crate::workshop::WorkshopError;

/// Typed failures from Yach's application and composed domains.
#[derive(Debug, Error)]
pub enum YachError {
    /// Native runtime setup or filesystem access failed.
    #[error(transparent)]
    Io(#[from] IoError),
    /// The operating system did not provide an application configuration directory.
    #[error("application configuration directory is unavailable")]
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
    /// A Debate operation failed.
    #[error(transparent)]
    Debate(#[from] DebateError),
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
    #[error("Yach is already running for this configuration; finish or quit it before running a machine command")]
    AlreadyRunning,
    /// The Config domain did not publish its registration service.
    #[error("Config registration service is unavailable")]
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
    /// A Task operation failed.
    #[error(transparent)]
    Task(#[from] TaskError),
    /// A documents operation failed.
    #[error(transparent)]
    Documents(#[from] DocumentsError),
    /// A reviews operation failed.
    #[error(transparent)]
    Reviews(#[from] ReviewError),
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
    #[error("Duplicate compiled-in command ID: {0}")]
    DuplicateCommandId(&'static str),
    /// The native tray could not be created.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[error(transparent)]
    Tray(#[from] TrayError),
    /// The native tray menu could not be created.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[error(transparent)]
    Menu(#[from] MenuError),
    /// The tray icon pixels are invalid.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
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
        YachError::Debate(error) => ("debate", error.rpc_code()),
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
        YachError::Task(error) => ("ticket_tasks", error.rpc_code()),
        YachError::Documents(error) => ("documents", error.rpc_code()),
        YachError::Reviews(error) => ("ticket_reviews", error.rpc_code()),
        YachError::User(error) => ("user", error.rpc_code()),
        YachError::Workshop(error) => ("workshop", error.rpc_code()),
        YachError::Enclave(error) => ("enclave", error.rpc_code()),
        YachError::DuplicateCommandId(_) => ("yach", "duplicate_command_id"),
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        YachError::Tray(_) => ("yach", "tray"),
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        YachError::Menu(_) => ("yach", "menu"),
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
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
    #[derive(Debug, Error)]
    #[error("{0} operation failed")]
    struct OperationFailed(&'static str);
    let mut details = json!({"domain": domain, "code": code, "message": OperationFailed(domain).to_string()});
    let build_error = match error {
        YachError::Ticket(error) => Some(error),
        YachError::Project(ProjectError::Ticket(error)) => Some(error.as_ref()),
        _ => None,
    };
    match build_error {
        Some(TicketError::BuildNameAmbiguous(matches)) => {
            details["message"] = json!(crate::labels::builds::BUILD_NAME_AMBIGUOUS);
            details["matches"] = json!(matches);
        }
        Some(TicketError::BuildSelectorInvalid) => {
            details["message"] = json!(crate::labels::builds::BUILD_SELECTOR_INVALID);
        }
        _ => {}
    }
    if let Some(issues) = task_issues::project(error) {
        details["issues"] = json!(issues);
    }
    details
}

mod task_issues {
    use serde_json::{Value, json};

    use super::YachError;
    use crate::tasks::{TaskError, TaskSetupIssue, TaskValidationCode};

    #[derive(Debug, thiserror::Error)]
    enum Guidance<'a> {
        #[error("Field '{0}' is required by this stage's schema.")]
        Missing(&'a str),
        #[error("Field '{0}' must have the type specified by this stage's schema.")]
        WrongType(&'a str),
        #[error("Remove field '{0}'; it is not allowed by this stage's schema.")]
        NotAllowed(&'a str),
        #[error("Correct field '{0}' to match this stage's schema.")]
        Invalid(&'a str),
        #[error("Choose an existing task schema; schema {0} was not found.")]
        UnknownSchema(String),
        #[error("Choose an existing task list; list {0} was not found.")]
        UnknownList(String),
        #[error("Attach task schema {0} to this project before using it.")]
        UnattachedSchema(String),
    }

    pub(super) fn project(error: &YachError) -> Option<Vec<Value>> {
        match error {
            YachError::Task(TaskError::SchemaValidation { issues }) => Some(
                issues
                    .iter()
                    .map(|issue| {
                        json!({
                            "field": issue.field,
                            "code": issue.code.as_str(),
                            "guidance": match issue.code {
                                TaskValidationCode::Missing => Guidance::Missing(&issue.field),
                                TaskValidationCode::WrongType => Guidance::WrongType(&issue.field),
                                TaskValidationCode::NotAllowed => Guidance::NotAllowed(&issue.field),
                                TaskValidationCode::Invalid => Guidance::Invalid(&issue.field),
                            }.to_string(),
                        })
                    })
                    .collect::<Vec<_>>(),
            ),
            YachError::Task(TaskError::SetupRejected { issues }) => Some(
                issues
                    .iter()
                    .map(|issue| {
                        let (reference, code) = match issue {
                            TaskSetupIssue::UnknownSchema { schema_id } => (schema_id.0, "unknown_schema"),
                            TaskSetupIssue::UnknownList { list_id } => (list_id.0, "unknown_list"),
                            TaskSetupIssue::UnattachedSchema { schema_id } => (schema_id.0, "unattached_schema"),
                        };
                        let guidance = match issue {
                            TaskSetupIssue::UnknownSchema { schema_id } => {
                                Guidance::UnknownSchema(schema_id.0.to_string())
                            }
                            TaskSetupIssue::UnknownList { list_id } => Guidance::UnknownList(list_id.0.to_string()),
                            TaskSetupIssue::UnattachedSchema { schema_id } => {
                                Guidance::UnattachedSchema(schema_id.0.to_string())
                            }
                        };
                        json!({"reference": reference, "code": code, "guidance": guidance.to_string()})
                    })
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        }
    }
}

impl From<TicketStorageError> for YachError {
    fn from(error: TicketStorageError) -> Self {
        Self::Ticket(error.into())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Error as IoError;

    use aves::utils::database::DatabaseError;
    use serde_json::json;
    use uuid::Uuid;

    use super::YachError;
    use crate::project::ProjectError;
    use crate::tasks::{TaskError, TaskListId, TaskSchemaId, TaskSetupIssue};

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

    #[test]
    fn task_validation_projects_safe_guidance() {
        let payload = json!({"summary": "secret payload value"});
        let error: YachError = TaskError::SchemaValidation {
            issues: vec![
                serde_json::from_value(json!({"field": "summary", "code": "wrongType"}))
                    .expect("deserialize validation issue"),
            ],
        }
        .into();
        let projection = serde_json::to_value(error).expect("serialize error");
        assert_eq!(projection["domain"], "ticket_tasks");
        assert_eq!(projection["code"], "schema_validation");
        assert_eq!(
            projection["issues"][0],
            json!({
                "field": "summary", "code": "wrong_type",
                "guidance": "Field 'summary' must have the type specified by this stage's schema."
            })
        );
        assert!(
            !projection
                .to_string()
                .contains(payload["summary"].as_str().unwrap())
        );
    }

    #[test]
    fn task_setup_projects_each_reference_and_guidance() {
        let schema = TaskSchemaId(Uuid::nil());
        let list = TaskListId(Uuid::nil());
        let error: YachError = TaskError::SetupRejected {
            issues: vec![
                TaskSetupIssue::UnknownSchema { schema_id: schema },
                TaskSetupIssue::UnknownList { list_id: list },
                TaskSetupIssue::UnattachedSchema { schema_id: schema },
            ],
        }
        .into();
        let projection = serde_json::to_value(error).expect("serialize error");
        assert_eq!(projection["domain"], "ticket_tasks");
        assert_eq!(projection["code"], "setup_rejected");
        for (index, code) in ["unknown_schema", "unknown_list", "unattached_schema"]
            .iter()
            .enumerate()
        {
            assert_eq!(
                projection["issues"][index]["reference"],
                "00000000-0000-0000-0000-000000000000"
            );
            assert_eq!(projection["issues"][index]["code"], *code);
            assert!(
                projection["issues"][index]["guidance"]
                    .as_str()
                    .is_some_and(|text| !text.is_empty())
            );
        }
    }

    #[test]
    fn task_storage_projection_hides_source() {
        let source = DatabaseError::CreateDirectory {
            path: "private storage path".into(),
            source: IoError::other("secret source text"),
        };
        let error: YachError = TaskError::Storage(source).into();
        let projection = serde_json::to_value(error).expect("serialize error");
        assert_eq!(
            projection,
            json!({"domain": "ticket_tasks", "code": "database", "message": "ticket_tasks operation failed"})
        );
        assert!(!projection.to_string().contains("secret source text"));
        assert!(!projection.to_string().contains("private storage path"));
    }
}

#[cfg(feature = "qa")]
mod qa_error {
    use std::path::PathBuf;

    use thiserror::Error;

    /// Failures of the QA harness.
    #[derive(Debug, Error)]
    pub enum QaError {
        /// A protocol message could not be encoded or decoded.
        #[error("QA protocol message is malformed: {0}")]
        Protocol(#[from] serde_json::Error),
        /// The session name is not a single directory name.
        #[error("QA session name must be one directory name: {0}")]
        InvalidSession(String),
        /// A session already answers on this socket.
        #[error("a QA session is already running at {0}")]
        AlreadyRunning(PathBuf),
        /// No session answers on this socket.
        #[error("no QA session is running at {0}; start one with `yach qa start`")]
        NotRunning(PathBuf),
        /// The session process exited or did not become ready.
        #[error("QA session did not become ready; see {0}")]
        StartFailed(PathBuf),
        /// The session did not finish its cleanup in time.
        #[error("QA session did not stop within 30 seconds")]
        StopTimeout,
        /// The session rejected a request.
        #[error("QA session error: {0}")]
        Session(String),
    }
}
#[cfg(feature = "qa")]
pub use qa_error::QaError;
