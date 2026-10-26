use std::io::{Error as IoError, ErrorKind};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use tokio::sync::{broadcast, mpsc};

use aves::auth::AuthSudoService;
use aves::bus::{
    BusControlError, BusRpcContext, BusSudoService, DomainPublication, EventBus, McpRouteMetadata,
    RequestOperationDescriptor, TransportBindings,
};
use aves::config::{
    ConfigDirectory, ConfigDomain, ConfigRegistrationSudoService, config_operation_descriptors_with_root_error,
};
use aves::flow::{FlowBootOptions, FlowDomain, NodeRegistrationSupply, flow_operation_descriptors_with_root_error};
use aves::runtime::{ConstructionInputs, DomainDescriptor, Runtime, RuntimeOptions};
use aves::tasks::{TasksDomain as ScriptsDomain, generated_guest_rpc_factory};
use corv::{
    AssetLibrary, DiscussBootOptions, DiscussDomain, DiscussStreamEvent, DiscussStreamingService, discuss_mcp_domains,
    discuss_operation_descriptors_with_root_error, run_mcp,
};
use kea::{KnowledgeDomain, knowledge_operation_descriptors_with_root_error};
use tyto::{
    MessagingDomain, MessagingRuntimeService, messaging_operation_descriptors_with_root_error,
    messaging_trigger_registry,
};

use crate::application_ui::labels::{credentials as credentials_labels, diagnostics, errors as error_labels};
use crate::utils::database::{apply_all_migrations, maintain_database};
use crate::utils::error::{YachError, client_error_details};
use crate::utils::events::YachBroadcast;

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
static MESSAGING_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(messaging_operation_descriptors_with_root_error::<YachError>);
fn domains() -> Vec<DomainDescriptor<EventBus<YachBroadcast>>> {
    vec![
        // aves core domains
        DomainDescriptor::for_domain::<ConfigDomain>("config"),
        DomainDescriptor::for_domain::<ScriptsDomain>("scripts"),
        // aves supplemental domains
        DomainDescriptor::for_domain::<DiscussDomain>("discuss"),
        DomainDescriptor::for_domain::<KnowledgeDomain>("knowledge"),
        DomainDescriptor::for_domain::<MessagingDomain>("messaging"),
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
        ("yach messaging", "messaging", MESSAGING_OPERATIONS.as_slice()),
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
        let node_registration_supply = NodeRegistrationSupply::default();
        let flow_options = FlowBootOptions {
            node_registration_supply: node_registration_supply.clone(),
            ..FlowBootOptions::open(config_path.clone()).await?
        };

        let operations = agent_publications()
            .into_iter()
            .map(|domain| domain.operations)
            .collect();

        let construction_inputs = ConstructionInputs::new()
            .with(ConfigDirectory(config_path.clone()))
            .with(YachStartOptions {
                config_dir: config_path.clone(),
                harness: harness.clone(),
            })
            .with(flow_options)
            .with(node_registration_supply)
            .with(messaging_trigger_registry())
            .with(generated_guest_rpc_factory(operations))
            .with(DiscussBootOptions {
                library: AssetLibrary::new(&[], &[], &[], &[]),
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
                remote_operation_installer: None,
            },
            domains(),
        )
        .await?;
        Ok(Self {
            runtime,
            config_dir: config_path,
        })
    }

    /// Seals configuration registration and starts the installed domains.
    pub async fn start(&mut self) -> Result<(), YachError> {
        self.runtime.start().await?;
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
            .expect(diagnostics::AUTH_SERVICE_REQUIRED)
    }

    /// Returns the runtime-owned bus transport controller.
    pub fn bus_sudo_service(&self) -> Arc<dyn BusSudoService> {
        self.runtime
            .service_reader::<dyn BusSudoService>()
            .get()
            .expect(diagnostics::BUS_SERVICE_REQUIRED)
    }

    /// Returns the narrow Config setup authority for native owners.
    pub fn config_registration_service(&self) -> Arc<dyn ConfigRegistrationSudoService> {
        self.runtime
            .service_reader::<dyn ConfigRegistrationSudoService>()
            .get()
            .expect(diagnostics::CONFIG_SERVICE_REQUIRED)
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
            .expect(diagnostics::DISCUSS_SERVICE_REQUIRED)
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
