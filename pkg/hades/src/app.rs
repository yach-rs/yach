use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Instant;

use aves::auth::{AuthSudoService, PairingOwner};
use aves::bus::{
    BusRpcContext, BusSudoService, DomainPublication, EventBus, McpRouteMetadata, RemoteOperationInstaller,
    RequestOperationDescriptor, TransportBindings,
};
use aves::config::{
    BootDirectories, ConfigDomain, ConfigRegistrationSudoService, config_operation_descriptors_with_root_error,
};
use aves::coordination::{CoordinationAppInput, CoordinationDomain};
use aves::flow::{
    FlowAppWorkspaceHook, FlowBootOptions, FlowDomain, FlowWorkspaceHookFactory, NodeRegistrationSupply,
    TriggerRegistrationError, flow_operation_descriptors_with_root_error,
};
use aves::machine::messages::machine_operation_descriptors_with_root_error;
use aves::machine::{MachineDomain, MachinePeerServices};
use aves::runtime::{ConstructionInputs, DomainDescriptor, Runtime, RuntimeOptions};
use aves::tasks::{TasksDomain as ScriptsDomain, generated_guest_rpc_factory};
use aves_utils::{SubscriptionDomain, SubscriptionSudoService, subscription_operation_descriptors_with_root_error};
use corv::{
    DebateBootOptions, DebateDomain, DebateOperatorService, DebateStreamEvent, DiscussBootOptions, DiscussDomain,
    DiscussProviderConfigSudoService, DiscussStreamEvent, DiscussStreamingService, McpResourceDesignation,
    debate_operation_descriptors_with_root_error, discuss_mcp_domains_with_resources,
    discuss_operation_descriptors_with_root_error, run_mcp_with_resources,
};
use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
use jj_lib::settings::UserSettings;
use kea::{KnowledgeDomain, knowledge_operation_descriptors_with_root_error};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, watch};
use tyto::{
    HooksDomain, HooksManagementService, HooksSecretService, MessagingDomain, MessagingRoutineService,
    MessagingRuntimeService, messaging_operation_descriptors_with_root_error, messaging_trigger_registry,
    register_hooks_triggers,
};

use crate::coordination::{CoordinationRegistry, YachCoordinationDomain, yach_coordination_factory};
use crate::documents::{DocumentsDomain, documents_operation_descriptors_with_root_error};
use crate::enclave::{EnclaveDomain, EnclaveManagementService, LoadRootInput};
use crate::gate::{GateDomain, GateSudoService, gate_operation_descriptors_with_root_error};
use crate::labels::project as labels;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::project::ProjectError;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::project::workspace::WorkspaceError;
use crate::project::workspace::YachWorkspaceHook;
use crate::project::{
    ProjectDomain, ProjectSudoService, ensure_sonya_project, project_operation_descriptors_with_root_error,
};
use crate::publishing::{PublishingDomain, publishing_operation_descriptors_with_root_error};
use crate::reviews::{ReviewDomain, ReviewSudoService, review_operation_descriptors_with_root_error};
use crate::tasks::{TaskDomain, TaskSudoService, task_operation_descriptors_with_root_error};
use crate::ticket::{ProjectId, TicketDomain, TicketSudoService, ticket_operation_descriptors_with_root_error};
use crate::user::{LocalSonyaProjectId, UserDomain, UserSudoService, user_operation_descriptors_with_root_error};
use crate::utils::agents as content_registry;
use crate::utils::broadcast_selector::{BroadcastSelector, ROUTINE_EVENT_ADAPTER_KIND};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::utils::config::load_execution_workspace_settings;
use crate::utils::database::maintain_database;
use crate::utils::error::{YachError, client_error_details};
use crate::utils::events::YachBroadcast;
use crate::utils::migrations::apply_all_migrations;
use crate::utils::session_enqueue::SessionEnqueueHandle;
use crate::workshop::{
    StageNodeKinds, WorkshopDomain, WorkshopSudoService, workshop_operation_descriptors_with_root_error,
};

const APPLICATION_NAME: &str = "yach";
fn stage_node_kind_allowed(kind: &str) -> bool {
    kind != "DebateNode" && kind != crate::ticket::debate_node::KIND
}

#[cfg(test)]
pub(crate) fn test_stage_node_kind_allowed(kind: &str) -> bool {
    stage_node_kind_allowed(kind)
}

#[cfg(test)]
mod stage_node_catalog_tests {
    #[test]
    fn excludes_both_debate_kinds() {
        assert!(!super::stage_node_kind_allowed("DebateNode"));
        assert!(!super::stage_node_kind_allowed("GateDebate"));
        assert!(super::stage_node_kind_allowed("AgentNode"));
    }
}

const MCP_RESOURCES: &[McpResourceDesignation] = &[McpResourceDesignation {
    route_slug: "documents",
    list_operation: "listDocsResources",
    read_operation: "readDocsResource",
}];

/// Canonical data and cache roots used to derive profile-local paths and identities.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileRoots {
    data_dir: PathBuf,
    cache_dir: PathBuf,
}

impl ProfileRoots {
    /// Holds already-resolved roots without accessing the filesystem.
    pub fn new(data_dir: PathBuf, cache_dir: PathBuf) -> Self {
        Self { data_dir, cache_dir }
    }

    /// Returns the canonical data root.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Returns the canonical cache root.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Derives a stable identity from an already-canonical data root.
    fn data_key_of(data_dir: &Path) -> String {
        blake3::hash(data_dir.as_os_str().as_encoded_bytes())
            .to_hex()
            .to_string()
    }

    /// Returns the built-in agent repositories' parent under durable profile data.
    pub fn agents_dir(&self) -> PathBuf {
        self.data_dir.join("agents")
    }

    /// Derives a keyring service name from an already-canonical data root.
    pub fn keyring_service_for(data_dir: &Path, base: &str) -> String {
        let key = Self::data_key_of(data_dir);
        let mut service = base.to_owned();
        service.push('.');
        service.push_str(&key[..16]);
        service
    }
}

/// Inputs supplied by the native Yach application.
#[derive(Clone)]
pub struct YachStartOptions {
    /// Canonical configuration root resolved by the embedding application.
    pub config_dir: PathBuf,
    /// Canonical durable data root resolved by the embedding application.
    pub data_dir: PathBuf,
    /// Canonical cache root resolved by the embedding application.
    pub cache_dir: PathBuf,
    /// Optional platform credential store for enclave custody.
    pub credential_store: Option<Arc<keyring_core::api::CredentialStore>>,
    /// Channel senders supplied by the embedding harness.
    pub harness: YachHarnessPlug,
}

/// Sender-side channels supplied by the native application.
#[derive(Clone)]
pub struct YachHarnessPlug {
    /// Stream sender for Discuss session events.
    pub discuss_stream_tx: mpsc::Sender<DiscussStreamEvent>,
    /// Stream sender for Debate room events.
    pub debate_stream_tx: mpsc::Sender<DebateStreamEvent>,
}

/// Bus-only connection handed back to the native harness.
pub struct YachHarnessConnection {
    /// Authenticated in-process bus request context.
    pub bus_requests: BusRpcContext,
    /// Yach broadcast receiver.
    pub bus_broadcasts: broadcast::Receiver<YachBroadcast>,
}

/// Captures the optional peer inputs while domain construction can see them.
#[derive(Clone, Default)]
pub(crate) struct PeerInputsSlot(pub(crate) Arc<OnceLock<(MachinePeerServices, PairingOwner)>>);

static CONFIG_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(config_operation_descriptors_with_root_error::<YachError>);
static FLOW_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(flow_operation_descriptors_with_root_error::<YachError>);
static DISCUSS_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(discuss_operation_descriptors_with_root_error::<YachError>);
const DEBATE_NAMES: &[&str] = &[
    "listen",
    "raiseHand",
    "lowerHand",
    "speak",
    "propose",
    "agree",
    "disagree",
    "getProposal",
];
static DEBATE_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> = LazyLock::new(|| {
    debate_operation_descriptors_with_root_error::<YachError>()
        .into_iter()
        .filter(|operation| DEBATE_NAMES.contains(&operation.operation))
        .collect()
});
static KNOWLEDGE_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(knowledge_operation_descriptors_with_root_error::<YachError>);
const REMOTE_KNOWLEDGE_NAMES: [&str; 16] = [
    "createKnowledge",
    "listKnowledgeTree",
    "listKnowledge",
    "getKnowledge",
    "updateKnowledge",
    "deleteKnowledge",
    "searchKnowledge",
    "upsertData",
    "listData",
    "getData",
    "deleteData",
    "createCanvasDashboard",
    "getCanvasDashboard",
    "updateCanvasDashboard",
    "deleteCanvasDashboard",
    "listCanvasDashboards",
];
static REMOTE_KNOWLEDGE_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(|| {
        knowledge_operation_descriptors_with_root_error::<YachError>()
            .into_iter()
            .filter(|operation| REMOTE_KNOWLEDGE_NAMES.contains(&operation.operation))
            .collect()
    });

pub(crate) fn knowledge_list_operation() -> Option<&'static RequestOperationDescriptor<BusRpcContext, YachError>> {
    KNOWLEDGE_OPERATIONS
        .iter()
        .find(|operation| operation.operation == "listKnowledge")
}
// --- context delivery (subtask 11) ---
pub fn discuss_context_operation(name: &str) -> Option<&'static RequestOperationDescriptor<BusRpcContext, YachError>> {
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
static PROJECT_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> = LazyLock::new(|| {
    project_operation_descriptors_with_root_error::<YachError>()
        .into_iter()
        .filter(|operation| {
            !matches!(
                operation.operation,
                "captureDelegatedTask"
                    | "readLogo"
                    | "announceProjectRoutineSource"
                    | "fireProjectRoutineSource"
                    | "discoverProjectRoutineSources"
            )
        })
        .collect()
});
pub(crate) const REMOTE_PROJECT_NAMES: &[&str] = &[
    "admitRemoteBuild",
    "confirmRemoteBuildAdmission",
    "beginRemoteBuildStaging",
    "stageRemoteBuildChunk",
    "completeRemoteBuildStaging",
    "startRemoteBuild",
    "abandonRemoteBuild",
    "readRemoteBuild",
    "cancelRemoteBuild",
    "releaseRemoteBuild",
    "reportRemoteBuild",
    "runDelegatedWorkspaceBuild",
    "listWorkspaceSetup",
    "ensureSonyaScopeSession",
    "listSonyaScopeSessions",
    "getSonyaScopeForSession",
    "enableProjectSharing",
    "readProjectSharing",
    "inviteSharingMember",
    "listSharingAcceptances",
    "decideSharingMember",
    "removeSharingMember",
    "setMemberPower",
    "setChainPolicy",
    "registerMemberMachine",
    "setMyValidatorSplit",
    "readMyCollectiveParticipation",
    "setShareGrant",
    "listSharedChanges",
    "openSharedChange",
    "readSharedChangeEnvelope",
    "listSharedStories",
    "openSharedStory",
    "readSharedRecipientEnvelope",
    "listReceivedStories",
    "listReceivedStoryNotices",
    "dismissReceivedStoryNotice",
    "openReceivedStory",
    "deleteReceivedStory",
    "listReceivedChanges",
    "openReceivedChange",
    "readReceivedChange",
    "dismissReceivedChangeNotice",
    "deleteReceivedChange",
    "readSharingIdentity",
    "deliverSharingInvitation",
    "deliverSharingDecision",
    "submitSharingAcceptance",
    "readAddressedSharingStatus",
    "respondToSharingInvitation",
    "listSharingReceipts",
    "readPairingBundle",
    "readPortableSettings",
    "listKnownProjects",
    "applyMachineUnbinding",
    "applyRotatedCertificates",
    "registerKnownProject",
    "renameProject",
    "listProjects",
    "getProject",
    "readLogo",
    "listWorkbooks",
    "fetchRepositoryPack",
    "authorizeBuildRun",
    "captureDelegatedTask",
    "delegateFlow",
    "readDelegation",
    "acknowledgeDelegationResult",
    "interruptDelegation",
    "landDelegation",
    "listProjectTickets",
    "attachProjectRoutine",
    "adoptProjectRoutine",
    "listProjectRoutines",
    "announceProjectRoutineSource",
    "fireProjectRoutineSource",
    "discoverProjectRoutineSources",
    "listProjectTicketOrder",
    "listDelegatedExecutionRecords",
    "openDelegatedExecutionRecord",
    "readProjectGitHistory",
    "getProjectCanvasContext",
    "readProjectChecks",
    "compareProjectTicketRef",
    "readProjectDirtyCount",
    "compareProjectUserCopy",
    "upsertProjectSlotDefinition",
    "listProjectSlotDefinitions",
    "upsertProjectSlotValue",
    "listProjectSlotValues",
    "uploadGlobalCanvasScripts",
    "uploadProjectCanvasScripts",
    "uploadTicketCanvasScripts",
    "resolveCanvasScript",
];
static REMOTE_PROJECT_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(|| {
        project_operation_descriptors_with_root_error::<YachError>()
            .into_iter()
            .filter(|operation| REMOTE_PROJECT_NAMES.contains(&operation.operation))
            .collect()
    });
static GATE_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> = LazyLock::new(|| {
    gate_operation_descriptors_with_root_error::<YachError>()
        .into_iter()
        .filter(|operation| operation.operation != "castAgentVote")
        .collect()
});
static PUBLISHING_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(publishing_operation_descriptors_with_root_error::<YachError>);
static TICKET_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(ticket_operation_descriptors_with_root_error::<YachError>);
static USER_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(user_operation_descriptors_with_root_error::<YachError>);
static WORKSHOP_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(workshop_operation_descriptors_with_root_error::<YachError>);
static TASK_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(task_operation_descriptors_with_root_error::<YachError>);
static DOCUMENTS_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(documents_operation_descriptors_with_root_error::<YachError>);
static REVIEW_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(review_operation_descriptors_with_root_error::<YachError>);
const REMOTE_WORKSHOP_NAMES: &[&str] = &[
    "listProjectBuilds",
    "getJustDoItSet",
    "listWorkshopPermissionSets",
    "listWorkshopWork",
];
static REMOTE_WORKSHOP_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(|| {
        workshop_operation_descriptors_with_root_error::<YachError>()
            .into_iter()
            .filter(|operation| REMOTE_WORKSHOP_NAMES.contains(&operation.operation))
            .collect()
    });
const REMOTE_TASK_NAMES: &[&str] = &["listStageTasks", "getStageTask", "listTaskSchemas", "listTaskLists"];
static REMOTE_TASK_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(|| {
        task_operation_descriptors_with_root_error::<YachError>()
            .into_iter()
            .filter(|operation| REMOTE_TASK_NAMES.contains(&operation.operation))
            .collect()
    });
const REMOTE_DOCUMENTS_NAMES: &[&str] = &[
    "getTicketBundle",
    "getTicketDocument",
    "readTicketDocumentVersions",
    "getWorkbookSchema",
    "listWorkbookSchemas",
];
static REMOTE_DOCUMENTS_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(|| {
        documents_operation_descriptors_with_root_error::<YachError>()
            .into_iter()
            .filter(|operation| REMOTE_DOCUMENTS_NAMES.contains(&operation.operation))
            .collect()
    });
const REMOTE_REVIEW_NAMES: &[&str] = &["listReviews", "readReview", "listReviewSchemas"];
static REMOTE_REVIEW_OPERATIONS: LazyLock<Vec<RequestOperationDescriptor<BusRpcContext, YachError>>> =
    LazyLock::new(|| {
        review_operation_descriptors_with_root_error::<YachError>()
            .into_iter()
            .filter(|operation| REMOTE_REVIEW_NAMES.contains(&operation.operation))
            .collect()
    });
fn domains() -> Vec<DomainDescriptor<EventBus<YachBroadcast>>> {
    vec![
        // aves core domains
        DomainDescriptor::for_domain::<ConfigDomain>("config"),
        DomainDescriptor::for_domain::<MachineDomain>("machine"),
        DomainDescriptor::for_domain::<CoordinationDomain>("coordination"),
        DomainDescriptor::for_domain::<ScriptsDomain>("scripts"),
        // aves supplemental domains
        DomainDescriptor::for_domain::<DiscussDomain>("discuss"),
        DomainDescriptor::for_domain::<DebateDomain>("debate"),
        DomainDescriptor::for_domain::<KnowledgeDomain>("knowledge"),
        DomainDescriptor::for_domain::<MessagingDomain>("messaging"),
        DomainDescriptor::for_domain::<HooksDomain>("hooks"),
        DomainDescriptor::for_domain::<SubscriptionDomain>("subscription"),
        // Yach's bus domains are constructed before Flow, which drains registrations.
        DomainDescriptor::for_domain::<YachCoordinationDomain>("yach_coordination"),
        DomainDescriptor::for_domain::<ProjectDomain>("project"),
        DomainDescriptor::for_domain::<TicketDomain>("ticket"),
        DomainDescriptor::for_domain::<GateDomain>("gate"),
        DomainDescriptor::for_domain::<TaskDomain>("ticket_tasks"),
        DomainDescriptor::for_domain::<DocumentsDomain>("documents"),
        DomainDescriptor::for_domain::<ReviewDomain>("ticket_reviews"),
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
        ("yach_config", "config", CONFIG_OPERATIONS.as_slice()),
        ("yach_discuss", "discuss", DISCUSS_OPERATIONS.as_slice()),
        ("yach_debate", "debate", DEBATE_OPERATIONS.as_slice()),
        ("yach_flow", "flow", FLOW_OPERATIONS.as_slice()),
        ("yach_knowledge", "knowledge", KNOWLEDGE_OPERATIONS.as_slice()),
        ("yach_machine", "machine", MACHINE_OPERATIONS.as_slice()),
        ("yach_messaging", "messaging", MESSAGING_OPERATIONS.as_slice()),
        ("yach_subscription", "subscription", SUBSCRIPTION_OPERATIONS.as_slice()),
        ("yach_project", "project", PROJECT_OPERATIONS.as_slice()),
        ("yach_ticket", "ticket", TICKET_OPERATIONS.as_slice()),
        ("yach_gate", "gate", GATE_OPERATIONS.as_slice()),
        ("yach_publishing", "publishing", PUBLISHING_OPERATIONS.as_slice()),
        ("yach_workshop", "workshop", WORKSHOP_OPERATIONS.as_slice()),
        ("yach_tasks", "ticket_tasks", TASK_OPERATIONS.as_slice()),
        ("yach_documents", "documents", DOCUMENTS_OPERATIONS.as_slice()),
        ("yach_reviews", "ticket_reviews", REVIEW_OPERATIONS.as_slice()),
        ("yach_user", "user", USER_OPERATIONS.as_slice()),
        ("yach_scripts", "scripts", &[]),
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
            if domain.route_slug == "debate" {
                &[]
            } else if domain.route_slug == "project" {
                REMOTE_PROJECT_OPERATIONS.as_slice()
            } else if domain.route_slug == "knowledge" {
                REMOTE_KNOWLEDGE_OPERATIONS.as_slice()
            } else if domain.route_slug == "workshop" {
                REMOTE_WORKSHOP_OPERATIONS.as_slice()
            } else if domain.route_slug == "ticket_tasks" {
                REMOTE_TASK_OPERATIONS.as_slice()
            } else if domain.route_slug == "documents" {
                REMOTE_DOCUMENTS_OPERATIONS.as_slice()
            } else if domain.route_slug == "ticket_reviews" {
                REMOTE_REVIEW_OPERATIONS.as_slice()
            } else {
                domain.operations
            }
        })
        .collect()
}

/// Composes Yach's backend domains and runtime.
pub struct YachBackend {
    data_dir: PathBuf,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    workspace_hook: Arc<YachWorkspaceHook>,
    session_enqueue: SessionEnqueueHandle,
    peer_inputs: PeerInputsSlot,
    runtime: Runtime<YachBroadcast>,
}

impl YachBackend {
    /// Opens Yach storage and constructs its native application domains.
    pub async fn new(options: YachStartOptions) -> Result<Self, YachError> {
        let YachStartOptions {
            config_dir: config_path,
            data_dir,
            cache_dir,
            credential_store,
            harness,
        } = options;
        let roots = ProfileRoots::new(data_dir.clone(), cache_dir.clone());
        let started = Instant::now();
        tracing::debug!("startup: maintaining yach.db");
        maintain_database(&data_dir).await;
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            "startup: applying migrations"
        );
        apply_all_migrations(&data_dir).await?;
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            "startup: ensuring Sonya project"
        );
        let sonya_project = ensure_sonya_project(&roots).await?;
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            "startup: constructing domains"
        );
        let mut jj_user_config = ConfigLayer::empty(ConfigSource::User);
        jj_user_config
            .set_value("user.name", "Yach")
            .expect("valid default jj author name");
        jj_user_config
            .set_value("user.email", "yach@localhost")
            .expect("valid default jj author email");
        let mut jj_config = StackedConfig::with_defaults();
        jj_config.add_layer(jj_user_config);
        let jj_settings =
            UserSettings::from_config_and_home_dir(jj_config, None).expect("app-owned default jj settings are valid");
        let workspace_hook = Arc::new(YachWorkspaceHook::new(data_dir.clone(), jj_settings.clone()));
        let coordination_registry = Arc::new(CoordinationRegistry::new());
        let coordination_factory = yach_coordination_factory(coordination_registry.clone());
        let session_enqueue = SessionEnqueueHandle::default();
        let peer_inputs = PeerInputsSlot::default();
        let flow_workspace_hook = workspace_hook.clone();
        let stage_node_kinds = StageNodeKinds::default();
        let boot_stage_node_kinds = stage_node_kinds.clone();
        let workspace_hook_factory: FlowWorkspaceHookFactory = Arc::new(move |boot| {
            let mut kinds: Vec<_> = boot
                .node_registry
                .iter()
                .filter(|registration| stage_node_kind_allowed(registration.descriptor.kind.as_str()))
                .map(|registration| registration.descriptor.kind.as_str().to_owned())
                .collect();
            kinds.sort_unstable();
            boot_stage_node_kinds
                .set(kinds)
                .expect("The Workshop node catalog was initialized twice");
            let hook: Arc<dyn FlowAppWorkspaceHook> = flow_workspace_hook.clone();
            Box::pin(async move { hook })
        });
        let node_registration_supply = NodeRegistrationSupply::default();
        let flow_options = FlowBootOptions {
            node_registration_supply: node_registration_supply.clone(),
            ..FlowBootOptions::open(data_dir.clone(), workspace_hook_factory).await?
        };

        let operations = agent_publications()
            .into_iter()
            .map(|domain| domain.operations)
            .collect();

        let mut trigger_registry = messaging_trigger_registry();
        register_hooks_triggers(&mut trigger_registry).expect("hooks trigger configuration registers once");
        trigger_registry
            .register_configuration::<Value, _>(ROUTINE_EVENT_ADAPTER_KIND, |config| {
                BroadcastSelector::from_config(config).map(|_| ()).ok_or(
                    TriggerRegistrationError::InvalidConfiguration {
                        reason: labels::INVALID_BROADCAST_SELECTOR,
                    },
                )
            })
            .expect("broadcast trigger configuration registers once");

        let construction_inputs = ConstructionInputs::new()
            .with(aves::auth::AuthBroadcastProjection(YachBroadcast::Auth))
            .with(BootDirectories {
                config_dir: config_path.clone(),
                data_dir: data_dir.clone(),
                cache_dir: cache_dir.clone(),
            })
            .with(LocalSonyaProjectId(ProjectId(sonya_project.id)))
            .with(jj_settings.clone())
            .with(workspace_hook.clone())
            .with(session_enqueue.clone())
            .with(peer_inputs.clone())
            .with(YachStartOptions {
                config_dir: config_path.clone(),
                data_dir: data_dir.clone(),
                cache_dir,
                credential_store,
                harness: harness.clone(),
            })
            .with(flow_options)
            .with(CoordinationAppInput::new(coordination_factory))
            .with(coordination_registry)
            .with(node_registration_supply)
            .with(stage_node_kinds)
            .with(trigger_registry)
            .with(generated_guest_rpc_factory(operations))
            .with(DiscussBootOptions {
                library: content_registry::library(),
                config_dir: data_dir.clone(),
                mcp_domains: || {
                    discuss_mcp_domains_with_resources(
                        &agent_publications(),
                        MCP_RESOURCES,
                        client_error_details,
                        APPLICATION_NAME,
                    )
                },
                stream_tx: harness.discuss_stream_tx.clone(),
            })
            .with(DebateBootOptions {
                config_dir: data_dir.clone(),
                stream_tx: harness.debate_stream_tx.clone(),
            });

        let runtime = Runtime::new(
            RuntimeOptions {
                keyring_service_namespace: ProfileRoots::keyring_service_for(&data_dir, APPLICATION_NAME),
                construction_inputs: Box::new(construction_inputs),
                transport_bindings: TransportBindings::new(
                    |listener, bus, shutdown| {
                        Box::pin(run_mcp_with_resources(
                            listener,
                            bus,
                            shutdown,
                            agent_publications,
                            MCP_RESOURCES,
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
                data_root: data_dir.clone(),
                remote_operation_installer: Some(RemoteOperationInstaller::for_operations(remote_operations())),
            },
            domains(),
        )
        .await?;
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            "startup: domains constructed"
        );
        Ok(Self {
            runtime,
            data_dir,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            workspace_hook,
            session_enqueue,
            peer_inputs,
        })
    }

    /// Seals configuration registration and starts the installed domains.
    pub async fn start(&mut self) -> Result<(), YachError> {
        let started = Instant::now();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Some(parent) = load_execution_workspace_settings(&self.runtime.rpc_context())
            .await?
            .parent
        {
            if !parent.is_absolute() {
                return Err(ProjectError::from(WorkspaceError::JobRecordPathInvalid).into());
            }
            std::fs::create_dir_all(&parent).map_err(|source| {
                ProjectError::from(WorkspaceError::WorkspaceIo {
                    path: parent.clone(),
                    source,
                })
            })?;
            let canonical = std::fs::canonicalize(&parent)
                .map_err(|source| ProjectError::from(WorkspaceError::WorkspaceIo { path: parent, source }))?;
            self.workspace_hook
                .set_managed_execution_parent(canonical)
                .map_err(ProjectError::from)?;
        }
        crate::project::retire_my_day_routines(&self.data_dir, &self.runtime.rpc_context()).await?;
        tracing::debug!("startup: starting domains");
        self.runtime.start().await?;
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            "startup: domains started; loading root"
        );
        self.enclave_management_service()
            .load_root(LoadRootInput {})
            .await?;
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            "startup: root loaded; reconciling tickets"
        );
        self.ticket_sudo_service()
            .reconcile_sequences(crate::ticket::ReconcileSequencesInput {})
            .await?;
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            "startup: tickets reconciled; reading user"
        );
        crate::user::dispatch_get_user_state(&self.runtime.rpc_context(), crate::user::GetUserStateInput {}).await?;
        tracing::debug!(elapsed_ms = started.elapsed().as_millis(), "startup: backend ready");
        Ok(())
    }

    /// Subscribes to broadcasts from all installed domains.
    pub fn subscribe_broadcasts(&self) -> broadcast::Receiver<YachBroadcast> {
        self.runtime.subscribe_broadcasts()
    }

    /// Observe changes to peer admission before reading a peer's current grants.
    pub fn subscribe_admission_changes(&self) -> watch::Receiver<u64> {
        self.runtime
            .auth_admission_registry()
            .subscribe_generation()
    }

    /// Returns the shared late-bound session enqueue handle.
    pub fn session_enqueue_handle(&self) -> SessionEnqueueHandle {
        self.session_enqueue.clone()
    }

    /// Returns the optional runtime peer transport services.
    pub fn machine_peer_services(&self) -> Option<MachinePeerServices> {
        self.peer_inputs.0.get().map(|(machine, _)| machine.clone())
    }

    /// Returns the optional runtime pairing owner.
    pub fn pairing_owner(&self) -> Option<PairingOwner> {
        self.peer_inputs.0.get().map(|(_, pairing)| pairing.clone())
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
            .expect("Auth sudo service must be published")
    }

    /// Returns the runtime-owned bus transport controller.
    pub fn bus_sudo_service(&self) -> Arc<dyn BusSudoService> {
        self.runtime
            .service_reader::<dyn BusSudoService>()
            .get()
            .expect("Bus sudo service must be published")
    }

    /// Returns the narrow Config setup authority for native owners.
    pub fn config_registration_service(&self) -> Arc<dyn ConfigRegistrationSudoService> {
        self.runtime
            .service_reader::<dyn ConfigRegistrationSudoService>()
            .get()
            .expect("Config registration service must be published")
    }

    /// Returns the narrow Discuss provider configuration authority for native owners.
    pub fn discuss_provider_config_service(&self) -> Arc<dyn DiscussProviderConfigSudoService> {
        self.runtime
            .service_reader::<dyn DiscussProviderConfigSudoService>()
            .get()
            .expect("Discuss provider configuration service must be published")
    }

    /// Returns Tyto's privileged in-memory messaging credential service.
    pub fn messaging_runtime_service(&self) -> Arc<dyn MessagingRuntimeService> {
        self.runtime
            .service_reader::<dyn MessagingRuntimeService>()
            .get()
            .expect("Messaging credential service must be published during runtime construction.")
    }

    /// Returns the privileged Hooks management service.
    pub fn hooks_management_service(&self) -> Arc<dyn HooksManagementService> {
        self.runtime
            .service_reader::<dyn HooksManagementService>()
            .get()
            .expect("Hooks management service must be published during runtime construction.")
    }

    /// Returns the privileged Hooks secret service.
    pub fn hooks_secret_service(&self) -> Arc<dyn HooksSecretService> {
        self.runtime
            .service_reader::<dyn HooksSecretService>()
            .get()
            .expect("Hooks secret service must be published during runtime construction.")
    }

    /// Returns the privileged Messaging routine service.
    pub fn messaging_routine_service(&self) -> Arc<dyn MessagingRoutineService> {
        self.runtime
            .service_reader::<dyn MessagingRoutineService>()
            .get()
            .expect("Messaging routine service must be published during runtime construction.")
    }

    /// Returns the published typed Discuss streaming service.
    pub fn discuss_streaming_service(&self) -> Arc<dyn DiscussStreamingService> {
        self.runtime
            .service_reader::<dyn DiscussStreamingService>()
            .get()
            .expect("Discuss streaming service must be published")
    }

    /// Returns the typed Gate decision and evaluation service.
    pub fn gate_sudo_service(&self) -> Arc<dyn GateSudoService> {
        self.runtime
            .service_reader::<dyn GateSudoService>()
            .get()
            .expect("The Gate decision service is unavailable.")
    }

    /// Returns the operator-only Debate service.
    pub fn debate_sudo_service(&self) -> Arc<dyn DebateOperatorService> {
        self.runtime
            .service_reader::<dyn DebateOperatorService>()
            .get()
            .expect("Debate operator service must be published")
    }

    /// Returns the user-only saved-reset service, if published.
    pub fn subscription_sudo_service(&self) -> Option<Arc<dyn SubscriptionSudoService>> {
        self.runtime
            .service_reader::<dyn SubscriptionSudoService>()
            .get()
    }

    /// Returns the runtime-owned User bookkeeping service.
    pub fn user_sudo_service(&self) -> Arc<dyn UserSudoService> {
        self.runtime
            .service_reader::<dyn UserSudoService>()
            .get()
            .expect("User service could not be published")
    }

    /// Returns the runtime-owned Project service.
    pub fn project_sudo_service(&self) -> Arc<dyn ProjectSudoService> {
        self.runtime
            .service_reader::<dyn ProjectSudoService>()
            .get()
            .expect("Project sudo service must be published")
    }

    /// Returns the user-only Workshop service.
    pub fn workshop_sudo_service(&self) -> Arc<dyn WorkshopSudoService> {
        self.runtime
            .service_reader::<dyn WorkshopSudoService>()
            .get()
            .expect("Workshop service could not be published")
    }

    /// Returns the Ticket service for internal lifecycle events.
    pub fn ticket_sudo_service(&self) -> Arc<dyn TicketSudoService> {
        self.runtime
            .service_reader::<dyn TicketSudoService>()
            .get()
            .expect("Discuss streaming service must be published")
    }

    /// Returns the user-only review decision service.
    pub fn reviews_sudo_service(&self) -> Arc<dyn ReviewSudoService> {
        self.runtime
            .service_reader::<dyn ReviewSudoService>()
            .get()
            .expect("Review sudo service must be published")
    }

    /// Returns the user-only task schema designation service.
    pub fn tasks_sudo_service(&self) -> Arc<dyn TaskSudoService> {
        self.runtime
            .service_reader::<dyn TaskSudoService>()
            .get()
            .expect("Task sudo service must be published")
    }

    /// Returns the native ticket workbook image service.
    pub fn documents_sudo_service(&self) -> Arc<dyn crate::documents::DocumentsSudoService> {
        self.runtime
            .service_reader::<dyn crate::documents::DocumentsSudoService>()
            .get()
            .expect("Documents sudo service must be published")
    }

    /// Returns the runtime-owned enclave root-custody management service.
    pub fn enclave_management_service(&self) -> Arc<dyn EnclaveManagementService> {
        self.runtime
            .service_reader::<dyn EnclaveManagementService>()
            .get()
            .expect("The enclave management service is not registered.")
    }

    /// Stops the runtime and its owned ingress.
    pub async fn shutdown(&self) -> Result<(), YachError> {
        let started = Instant::now();
        tracing::debug!("shutdown: stopping domains");
        let stopped = self.runtime.shutdown().await;
        match &stopped {
            Ok(()) => tracing::debug!(elapsed_ms = started.elapsed().as_millis(), "shutdown: domains stopped"),
            Err(error) => tracing::error!(
                %error,
                elapsed_ms = started.elapsed().as_millis(),
                "shutdown: domain stop failed; yach.db maintenance skipped"
            ),
        }
        stopped?;
        maintain_database(&self.data_dir).await;
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            "shutdown: yach.db maintained"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{GATE_OPERATIONS, agent_publications, gate_operation_descriptors_with_root_error, remote_operations};
    use crate::utils::error::YachError;

    #[test]
    fn debate_participant_tools_are_local_only_and_agent_gate_votes_are_unpublished() {
        let publications = agent_publications();
        let index = publications
            .iter()
            .position(|domain| domain.route_slug == "debate")
            .unwrap();
        let debate = &publications[index];
        assert_eq!(debate.server_name, "yach_debate");
        let mut names: Vec<_> = debate
            .operations
            .iter()
            .map(|operation| operation.operation)
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "agree",
                "disagree",
                "getProposal",
                "listen",
                "lowerHand",
                "propose",
                "raiseHand",
                "speak"
            ]
        );
        let remote = remote_operations();
        assert!(remote[index].is_empty());
        assert!(
            remote
                .iter()
                .flat_map(|ops| ops.iter())
                .all(|op| op.qualified_operation != "gate.castAgentVote")
        );
        let expected: Vec<_> = gate_operation_descriptors_with_root_error::<YachError>()
            .into_iter()
            .filter(|op| op.operation != "castAgentVote")
            .map(|op| op.qualified_operation)
            .collect();
        let actual: Vec<_> = GATE_OPERATIONS
            .iter()
            .map(|op| op.qualified_operation)
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn ticket_history_import_is_not_published() {
        for operation in agent_publications()
            .into_iter()
            .flat_map(|domain| domain.operations)
        {
            assert_ne!(operation.operation, "importTicketHistory");
        }
        for operation in remote_operations().into_iter().flatten() {
            assert_ne!(operation.operation, "importTicketHistory");
        }
    }

    #[test]
    fn delegated_capture_is_remote_only() {
        let project = agent_publications()
            .into_iter()
            .find(|domain| domain.route_slug == "project")
            .unwrap();
        assert!(
            !project
                .operations
                .iter()
                .any(|operation| operation.operation == "captureDelegatedTask")
        );
        assert!(
            remote_operations()
                .into_iter()
                .flatten()
                .any(|operation| operation.operation == "captureDelegatedTask")
        );
    }

    #[test]
    fn routine_source_operations_are_remote_only_and_hooks_are_unpublished() {
        let publications = agent_publications();
        let project = publications
            .iter()
            .find(|domain| domain.route_slug == "project")
            .unwrap();
        let remote = remote_operations();
        for name in [
            "announceProjectRoutineSource",
            "fireProjectRoutineSource",
            "discoverProjectRoutineSources",
        ] {
            assert!(
                !project
                    .operations
                    .iter()
                    .any(|operation| operation.operation == name)
            );
            assert!(
                remote
                    .iter()
                    .flat_map(|operations| operations.iter())
                    .any(|operation| {
                        operation.operation == name && operation.qualified_operation.starts_with("project.")
                    })
            );
        }
        assert!(
            publications
                .iter()
                .all(|domain| domain.route_slug != "hooks")
        );
        assert!(
            publications
                .iter()
                .flat_map(|domain| domain.operations.iter())
                .all(|operation| !operation.qualified_operation.starts_with("hooks."))
        );
        assert!(
            remote
                .iter()
                .flat_map(|operations| operations.iter())
                .all(|operation| !operation.qualified_operation.starts_with("hooks."))
        );
    }

    #[test]
    fn reviews_are_published_locally_and_only_reads_remotely() {
        let publications = agent_publications();
        let index = publications
            .iter()
            .position(|domain| domain.route_slug == "ticket_reviews")
            .unwrap();
        let reviews = &publications[index];
        assert_eq!(reviews.server_name, "yach_reviews");
        assert!(!reviews.operations.is_empty());
        let remote = remote_operations();
        let mut names: Vec<_> = remote[index]
            .iter()
            .map(|operation| operation.operation)
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["listReviewSchemas", "listReviews", "readReview"]);
        for operation in reviews.operations {
            if names.contains(&operation.operation) {
                continue;
            }
            assert!(
                remote
                    .iter()
                    .flat_map(|operations| operations.iter())
                    .all(|other| other.qualified_operation != operation.qualified_operation),
                "{} must not be remotely published",
                operation.qualified_operation
            );
        }
    }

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
            "project.listExecutionRecords",
            "project.openExecutionRecord",
        ] {
            assert!(!remote_names.contains(&name), "{name} must not be remotely published");
        }
        assert!(remote_names.contains(&"project.listProjects"));
        assert!(remote_names.contains(&"project.listWorkspaceSetup"));
        assert!(!remote_names.contains(&"project.approveWorkspaceSetupCommand"));
    }
}
