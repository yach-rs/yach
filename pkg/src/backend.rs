use std::io::{Error as IoError, ErrorKind};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use aves::auth::AuthSudoService;
use aves::bus::{
    BusControlError, BusRpcContext, BusSudoService, DomainPublication, EventBus, McpRouteMetadata,
    RemoteOperationInstaller, RequestOperationDescriptor, TransportBindings,
};
use aves::config::{
    ConfigDirectory, ConfigDomain, ConfigRegistrationSudoService, config_operation_descriptors_with_root_error,
};
use aves::coordination::CoordinationDomain;
use aves::flow::{
    FlowAppWorkspaceHook, FlowBootOptions, FlowDomain, FlowWorkspaceHookFactory, NodeRegistrationSupply,
    flow_operation_descriptors_with_root_error,
};
use aves::machine::MachineDomain;
use aves::machine::messages::machine_operation_descriptors_with_root_error;
use aves::runtime::{ConstructionInputs, DomainDescriptor, Runtime, RuntimeOptions};
use aves::tasks::{TasksDomain as ScriptsDomain, generated_guest_rpc_factory};
use aves_utils::{SubscriptionDomain, subscription_operation_descriptors_with_root_error};
use corv::{
    DiscussBootOptions, DiscussDomain, DiscussStreamEvent, DiscussStreamingService, discuss_mcp_domains,
    discuss_operation_descriptors_with_root_error, run_mcp,
};
use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
use jj_lib::settings::UserSettings;
use kea::{KnowledgeDomain, knowledge_operation_descriptors_with_root_error};
use tokio::sync::{broadcast, mpsc};
use tyto::{
    MessagingDomain, MessagingRuntimeService, messaging_operation_descriptors_with_root_error,
    messaging_trigger_registry,
};

use crate::application_ui::labels::{
    credentials as credentials_labels, diagnostics as labels, errors as error_labels, gate as gate_labels,
    identity as identity_labels, publishing as publishing_labels,
};
use crate::enclave::{EnclaveCredentialService, EnclaveDomain, EnclaveManagementService, LoadRootInput};
use crate::gate::{GateDomain, GateSudoService, gate_operation_descriptors_with_root_error};
use crate::project::workspace::YachWorkspaceHook;
use crate::project::{
    ProjectDomain, ProjectSudoService, ensure_sonya_project, project_operation_descriptors_with_root_error,
};
use crate::publishing::{PublishingDomain, PublishingSudoService, publishing_operation_descriptors_with_root_error};
use crate::ticket::{ProjectId, TicketDomain, TicketSudoService, ticket_operation_descriptors_with_root_error};
use crate::user::{LocalSonyaProjectId, UserDomain, UserSudoService, user_operation_descriptors_with_root_error};
use crate::utils::agents as content_registry;
use crate::utils::database::maintain_database;
use crate::utils::error::{YachError, client_error_details};
use crate::utils::events::YachBroadcast;
use crate::utils::migrations::apply_all_migrations;
use crate::workshop::{WorkshopDomain, WorkshopSudoService, workshop_operation_descriptors_with_root_error};

const APPLICATION_NAME: &str = "yach";

/// Inputs supplied by the native Yach application.
#[derive(Clone)]
pub struct YachStartOptions {
    /// Directory resolved by the embedding application.
    pub config_dir: PathBuf,
    /// Channel senders supplied by the embedding harness.
    pub harness: YachHarnessPlug,
}

/// Sender-side channels supplied by the native application.
#[derive(Clone)]
pub struct YachHarnessPlug {
    /// Stream sender for Discuss session events.
    pub discuss_stream_tx: mpsc::Sender<DiscussStreamEvent>,
}

/// Bus-only connection handed back to the native harness.
pub struct YachHarnessConnection {
    /// Authenticated in-process bus request context.
    pub bus_requests: BusRpcContext,
    /// Yach broadcast receiver.
    pub bus_broadcasts: broadcast::Receiver<YachBroadcast>,
}

static CONFIG_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(config_operation_descriptors_with_root_error::<YachError>);
static FLOW_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(flow_operation_descriptors_with_root_error::<YachError>);
static DISCUSS_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(discuss_operation_descriptors_with_root_error::<YachError>);
static KNOWLEDGE_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(knowledge_operation_descriptors_with_root_error::<YachError>);

pub(crate) fn knowledge_list_operation() -> Option<&'static RequestOperationDescriptor<BusRpcContext, YachError>> {
    KNOWLEDGE_OPERATIONS
        .iter()
        .find(|operation| operation.operation == "listKnowledge")
}
// --- context delivery (subtask 11) ---
pub(crate) fn discuss_context_operation(
    name: &str,
) -> Option<&'static RequestOperationDescriptor<BusRpcContext, YachError>> {
    DISCUSS_OPERATIONS
        .iter()
        .find(|operation| operation.operation == name)
}
static MACHINE_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(machine_operation_descriptors_with_root_error::<YachError>);
static MESSAGING_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(messaging_operation_descriptors_with_root_error::<YachError>);
static SUBSCRIPTION_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(subscription_operation_descriptors_with_root_error::<YachError>);
static PROJECT_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(project_operation_descriptors_with_root_error::<YachError>);
static REMOTE_PROJECT_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(|| {
        project_operation_descriptors_with_root_error::<YachError>()
            .into_iter()
            .filter(|operation| {
                !matches!(
                    operation.operation,
                    "createProject"
                        | "bindProjectRoot"
                        | "unbindProject"
                        | "listProjectCaches"
                        | "addProjectCache"
                        | "removeProjectCache"
                        | "listExecutionRecords"
                        | "openExecutionRecord"
                )
            })
            .collect()
    });
static GATE_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(gate_operation_descriptors_with_root_error::<YachError>);
static PUBLISHING_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(publishing_operation_descriptors_with_root_error::<YachError>);
static TICKET_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(ticket_operation_descriptors_with_root_error::<YachError>);
static USER_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(user_operation_descriptors_with_root_error::<YachError>);
static WORKSHOP_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(workshop_operation_descriptors_with_root_error::<YachError>);
fn domains() -> Vec<DomainDescriptor<EventBus<YachBroadcast>>> {
    vec![
        // aves core domains
        DomainDescriptor::for_domain::<ConfigDomain>("config"),
        DomainDescriptor::for_domain::<MachineDomain>("machine"),
        DomainDescriptor::for_domain::<CoordinationDomain>("coordination"),
        DomainDescriptor::for_domain::<ScriptsDomain>("scripts"),
        // aves supplemental domains
        DomainDescriptor::for_domain::<DiscussDomain>("discuss"),
        DomainDescriptor::for_domain::<KnowledgeDomain>("knowledge"),
        DomainDescriptor::for_domain::<MessagingDomain>("messaging"),
        DomainDescriptor::for_domain::<SubscriptionDomain>("subscription"),
        // Yach's bus domains are constructed before Flow, which drains registrations.
        DomainDescriptor::for_domain::<ProjectDomain>("project"),
        DomainDescriptor::for_domain::<TicketDomain>("ticket"),
        DomainDescriptor::for_domain::<GateDomain>("gate"),
        DomainDescriptor::for_domain::<UserDomain>("user"),
        DomainDescriptor::for_domain::<EnclaveDomain>("enclave"),
        DomainDescriptor::for_domain::<PublishingDomain>("publishing"),
        DomainDescriptor::for_domain::<WorkshopDomain>("workshop"),
        // aves flow domain (must be last)
        DomainDescriptor::for_domain::<FlowDomain>("flow"),
    ]
}

fn agent_publications() -> Vec<DomainPublication<BusRpcContext, YachError>> {
    [
        ("yach config", "config", CONFIG_OPERATIONS.as_slice()),
        ("yach discuss", "discuss", DISCUSS_OPERATIONS.as_slice()),
        ("yach flow", "flow", FLOW_OPERATIONS.as_slice()),
        ("yach knowledge", "knowledge", KNOWLEDGE_OPERATIONS.as_slice()),
        ("yach machine", "machine", MACHINE_OPERATIONS.as_slice()),
        ("yach messaging", "messaging", MESSAGING_OPERATIONS.as_slice()),
        ("yach subscription", "subscription", SUBSCRIPTION_OPERATIONS.as_slice()),
        ("yach project", "project", PROJECT_OPERATIONS.as_slice()),
        ("yach ticket", "ticket", TICKET_OPERATIONS.as_slice()),
        ("yach gate", "gate", GATE_OPERATIONS.as_slice()),
        ("yach publishing", "publishing", PUBLISHING_OPERATIONS.as_slice()),
        ("yach workshop", "workshop", WORKSHOP_OPERATIONS.as_slice()),
        ("yach user", "user", USER_OPERATIONS.as_slice()),
        ("yach scripts", "scripts", &[]),
    ]
    .into_iter()
    .map(|(server_name, route_slug, operations)| DomainPublication {
        server_name,
        route_slug,
        operations,
    })
    .collect()
}

fn remote_operations() -> Vec<&'static [RequestOperationDescriptor<BusRpcContext, YachError>]> {
    agent_publications()
        .into_iter()
        .map(|domain| {
            if domain.route_slug == "project" {
                REMOTE_PROJECT_OPERATIONS.as_slice()
            } else if domain.route_slug == "workshop" {
                &[]
            } else {
                domain.operations
            }
        })
        .collect()
}

/// Composes Yach's backend domains and runtime.
pub struct YachBackend {
    config_dir: PathBuf,
    runtime: Runtime<YachBroadcast>,
}

impl YachBackend {
    /// Opens Yach storage and constructs its native application domains.
    pub async fn new(options: YachStartOptions) -> Result<Self, YachError> {
        let YachStartOptions {
            config_dir: config_path,
            harness,
        } = options;
        maintain_database(&config_path).await;
        apply_all_migrations(&config_path).await?;
        let sonya_project = ensure_sonya_project(&config_path).await?;
        let mut jj_user_config = ConfigLayer::empty(ConfigSource::User);
        jj_user_config
            .set_value("user.name", "Yach")
            .expect(labels::DEFAULT_JJ_AUTHOR_NAME_VALID);
        jj_user_config
            .set_value("user.email", "yach@localhost")
            .expect(labels::DEFAULT_JJ_AUTHOR_EMAIL_VALID);
        let mut jj_config = StackedConfig::with_defaults();
        jj_config.add_layer(jj_user_config);
        let jj_settings =
            UserSettings::from_config_and_home_dir(jj_config, None).expect(labels::DEFAULT_JJ_SETTINGS_VALID);
        let workspace_hook = Arc::new(YachWorkspaceHook::new(config_path.clone(), jj_settings.clone()));
        let flow_workspace_hook = workspace_hook.clone();
        let workspace_hook_factory: FlowWorkspaceHookFactory = Arc::new(move |_| {
            let hook: Arc<dyn FlowAppWorkspaceHook> = flow_workspace_hook.clone();
            Box::pin(async move { hook })
        });
        let node_registration_supply = NodeRegistrationSupply::default();
        let flow_options = FlowBootOptions {
            node_registration_supply: node_registration_supply.clone(),
            ..FlowBootOptions::open(config_path.clone(), workspace_hook_factory).await?
        };

        let operations = agent_publications()
            .into_iter()
            .map(|domain| domain.operations)
            .collect();

        let construction_inputs = ConstructionInputs::new()
            .with(ConfigDirectory(config_path.clone()))
            .with(LocalSonyaProjectId(ProjectId(sonya_project.id)))
            .with(jj_settings.clone())
            .with(workspace_hook)
            .with(YachStartOptions {
                config_dir: config_path.clone(),
                harness: harness.clone(),
            })
            .with(flow_options)
            .with(node_registration_supply)
            .with(messaging_trigger_registry())
            .with(generated_guest_rpc_factory(operations))
            .with(DiscussBootOptions {
                library: content_registry::library(),
                config_dir: config_path.clone(),
                mcp_domains: || discuss_mcp_domains(&agent_publications(), client_error_details, APPLICATION_NAME),
                stream_tx: harness.discuss_stream_tx.clone(),
            });

        let runtime = Runtime::new(
            RuntimeOptions {
                keyring_service_namespace: APPLICATION_NAME.to_owned(),
                construction_inputs: Box::new(construction_inputs),
                transport_bindings: TransportBindings::new(
                    |_, _, _| Box::pin(disabled_listener("RPC")),
                    |listener, bus, shutdown| {
                        Box::pin(run_mcp(
                            listener,
                            bus,
                            shutdown,
                            agent_publications,
                            client_error_details,
                            APPLICATION_NAME,
                        ))
                    },
                    agent_publications()
                        .iter()
                        .map(|domain| McpRouteMetadata {
                            server_name: domain.server_name.to_owned(),
                            domain: domain.route_slug.to_owned(),
                        })
                        .collect(),
                ),
                data_root: config_path.clone(),
                remote_operation_installer: Some(RemoteOperationInstaller::for_operations(remote_operations())),
            },
            domains(),
        )
        .await?;
        Ok(Self {
            runtime,
            config_dir: config_path.clone(),
        })
    }

    /// Seals configuration registration and starts the installed domains.
    pub async fn start(&mut self) -> Result<(), YachError> {
        self.runtime.start().await?;
        self.enclave_management_service()
            .load_root(LoadRootInput {})
            .await?;
        self.ticket_sudo_service()
            .reconcile_sequences(crate::ticket::ReconcileSequencesInput {})
            .await?;
        crate::user::dispatch_get_user_state(&self.runtime.rpc_context(), crate::user::GetUserStateInput {}).await?;
        Ok(())
    }

    /// Subscribes to broadcasts from all installed domains.
    pub fn subscribe_broadcasts(&self) -> broadcast::Receiver<YachBroadcast> {
        self.runtime.subscribe_broadcasts()
    }

    /// Returns the bus-only connection for the native harness.
    pub fn harness_connection(&self) -> YachHarnessConnection {
        YachHarnessConnection {
            bus_requests: self.runtime.rpc_context(),
            bus_broadcasts: self.runtime.subscribe_broadcasts(),
        }
    }

    /// Returns the runtime-owned Auth sudo service.
    pub fn auth_sudo_service(&self) -> Arc<dyn AuthSudoService> {
        self.runtime
            .service_reader::<dyn AuthSudoService>()
            .get()
            .expect(labels::AUTH_SERVICE_REQUIRED)
    }

    /// Returns the runtime-owned bus transport controller.
    pub fn bus_sudo_service(&self) -> Arc<dyn BusSudoService> {
        self.runtime
            .service_reader::<dyn BusSudoService>()
            .get()
            .expect(labels::BUS_SERVICE_REQUIRED)
    }

    /// Returns the narrow Config setup authority for native owners.
    pub fn config_registration_service(&self) -> Arc<dyn ConfigRegistrationSudoService> {
        self.runtime
            .service_reader::<dyn ConfigRegistrationSudoService>()
            .get()
            .expect(labels::CONFIG_SERVICE_REQUIRED)
    }

    /// Returns Tyto's privileged in-memory messaging credential service.
    pub fn messaging_runtime_service(&self) -> Arc<dyn MessagingRuntimeService> {
        self.runtime
            .service_reader::<dyn MessagingRuntimeService>()
            .get()
            .expect(credentials_labels::MESSAGING_SERVICE_REQUIRED)
    }

    /// Returns the published typed Discuss streaming service.
    pub fn discuss_streaming_service(&self) -> Arc<dyn DiscussStreamingService> {
        self.runtime
            .service_reader::<dyn DiscussStreamingService>()
            .get()
            .expect(labels::DISCUSS_SERVICE_REQUIRED)
    }

    /// Returns the typed Gate decision and evaluation service.
    pub fn gate_sudo_service(&self) -> Arc<dyn GateSudoService> {
        self.runtime
            .service_reader::<dyn GateSudoService>()
            .get()
            .expect(gate_labels::GATE_SERVICE_REQUIRED)
    }

    /// Returns the user-only publishing grant service.
    pub(crate) fn publishing_sudo_service(&self) -> Arc<dyn PublishingSudoService> {
        self.runtime
            .service_reader::<dyn PublishingSudoService>()
            .get()
            .expect(publishing_labels::SERVICE_REQUIRED)
    }

    /// Returns the user-only enclave credential management service.
    pub(crate) fn enclave_credential_service(&self) -> Arc<dyn EnclaveCredentialService> {
        self.runtime
            .service_reader::<dyn EnclaveCredentialService>()
            .get()
            .expect(publishing_labels::CREDENTIAL_SERVICE_REQUIRED)
    }

    /// Returns the runtime-owned User bookkeeping service.
    pub fn user_sudo_service(&self) -> Arc<dyn UserSudoService> {
        self.runtime
            .service_reader::<dyn UserSudoService>()
            .get()
            .expect(crate::application_ui::labels::user::SERVICE_FAILED)
    }

    /// Returns the runtime-owned Project service.
    pub(crate) fn project_sudo_service(&self) -> Arc<dyn ProjectSudoService> {
        self.runtime
            .service_reader::<dyn ProjectSudoService>()
            .get()
            .expect(labels::PROJECT_SERVICE_REQUIRED)
    }

    /// Returns the user-only Workshop service.
    pub(crate) fn workshop_sudo_service(&self) -> Arc<dyn WorkshopSudoService> {
        self.runtime
            .service_reader::<dyn WorkshopSudoService>()
            .get()
            .expect(crate::application_ui::labels::workshop::SERVICE_PUBLISH_FAILED)
    }

    /// Returns the Ticket service for internal lifecycle events.
    pub(crate) fn ticket_sudo_service(&self) -> Arc<dyn TicketSudoService> {
        self.runtime
            .service_reader::<dyn TicketSudoService>()
            .get()
            .expect(labels::DISCUSS_SERVICE_REQUIRED)
    }

    /// Returns the runtime-owned enclave root-custody management service.
    pub(crate) fn enclave_management_service(&self) -> Arc<dyn EnclaveManagementService> {
        self.runtime
            .service_reader::<dyn EnclaveManagementService>()
            .get()
            .expect(identity_labels::ENCLAVE_SERVICE_REQUIRED)
    }

    /// Stops the runtime and its owned ingress.
    pub async fn shutdown(&self) -> Result<(), YachError> {
        self.runtime.shutdown().await?;
        maintain_database(&self.config_dir).await;
        Ok(())
    }
}

async fn disabled_listener(protocol: &'static str) -> Result<(), BusControlError> {
    Err(BusControlError::Serve {
        protocol,
        source: Box::new(IoError::new(
            ErrorKind::Unsupported,
            error_labels::FRONTEND_RPC_UNAVAILABLE,
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::{agent_publications, remote_operations};

    #[test]
    fn local_creation_is_available_but_directory_authority_is_not_remote() {
        let publications = agent_publications();
        let project = publications
            .iter()
            .find(|domain| domain.route_slug == "project")
            .unwrap();
        let create = project
            .operations
            .iter()
            .find(|operation| operation.operation == "createProject")
            .unwrap();
        assert!(create.mcp_eligible);

        let remote = remote_operations();
        let remote_names: Vec<_> = remote
            .iter()
            .flat_map(|operations| operations.iter())
            .map(|operation| operation.qualified_operation)
            .collect();
        for name in [
            "project.createProject",
            "project.bindProjectRoot",
            "project.unbindProject",
            "project.listProjectCaches",
            "project.addProjectCache",
            "project.removeProjectCache",
            "project.listExecutionRecords",
            "project.openExecutionRecord",
        ] {
            assert!(!remote_names.contains(&name), "{name} must not be remotely published");
        }
        assert!(remote_names.contains(&"project.listProjects"));
    }
}
