use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use aves::bus::BusRpcContext;
use aves::coordination::CoordinationSigningService;
use aves::coordination::{CoordinationEventId, DomainId};
use aves::flow::{FlowExecutionId, FlowId, NodeExecutionId, NodeKindRegistration};
use aves::runtime::ServiceReader;
use linkme::distributed_slice;
use serde_json::Value;
use tokio::sync::watch;
use uuid::Uuid;

use crate::enclave::{CredentialMetadata, EnclavePublishingCredentialsService, HttpsOrigin};
use crate::project::ProjectSudoService;
use crate::ticket::{ProjectId, TicketId};

use super::flow_nodes::PublishingNodeHandle;
use super::messages::SharedEnvelopeLookup;
use super::operations::{CommittedSharedIntent, IntentStore, SharedWrap, SharedWrapKey};
use super::types::{
    CredentialFact, OperationResult, OperationStatus, ProviderName, PublishingError, UnavailableReason,
};

mod git_https;
mod yach_share;

/// Provider-specific configuration and Flow registration.
#[async_trait]
pub(super) trait PublishingProvider: Send + Sync {
    fn identity(&self) -> &'static str;
    fn display_name(&self) -> ProviderName;
    fn schema(&self) -> Value;
    fn validate(&self, settings: &Value) -> Result<Value, PublishingError>;
    fn materialize(&self, settings: &Value) -> Result<Value, PublishingError>;
    async fn facts(
        &self,
        settings: &Value,
        inputs: &FactInputs,
        context: &QueryContext,
    ) -> (CredentialFact, Option<UnavailableReason>);
    async fn reconcile(&self, _input: ReconcileInput) -> OperationStatus {
        OperationStatus::Uncertain
    }
    async fn reconcile_coverage(&self, _input: CoverageInput) -> CoverageResult {
        CoverageResult::Complete
    }
    async fn resolve_retained_envelope(
        &self,
        _intent: &FrozenIntent,
        _key: &SharedWrapKey,
        _stored: Option<SharedWrap>,
    ) -> SharedEnvelopeLookup {
        SharedEnvelopeLookup::Missing
    }
    fn registration(&self, handle: PublishingNodeHandle) -> NodeKindRegistration;
}

#[derive(Clone)]
pub(super) struct QueryContext {
    pub(super) project_id: Option<ProjectId>,
    pub(super) bus: BusRpcContext,
}

pub(super) struct FrozenIntent(pub(super) Vec<u8>);

pub(super) struct ReconcileInput {
    pub(super) intent: IntentStore,
    pub(super) frozen_intent: Option<FrozenIntent>,
    pub(super) chain_event_id: Option<CoordinationEventId>,
    pub(super) query: QueryContext,
}

pub(super) struct CoverageInput {
    pub(super) domain: DomainId,
    pub(super) intents: Vec<CommittedSharedIntent>,
    pub(super) config_dir: PathBuf,
    pub(super) bus: BusRpcContext,
    pub(super) signing: Option<ServiceReader<dyn CoordinationSigningService>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CoverageResult {
    Complete,
    Pending,
}

pub(super) struct FactInputs {
    pub(super) credentials: Vec<CredentialMetadata>,
    pub(super) granted: Vec<Uuid>,
}

#[distributed_slice]
pub(super) static PUBLISHING_PROVIDERS: [&'static dyn PublishingProvider];

pub(super) fn provider(identity: &str) -> Option<&'static dyn PublishingProvider> {
    PUBLISHING_PROVIDERS
        .iter()
        .copied()
        .find(|provider| provider.identity() == identity)
}

/// A configured provider operation, kept outside Flow's generic lifecycle.
#[async_trait]
pub(super) trait ConfiguredPusher: Send + Sync {
    fn provider(&self) -> &'static str;
    fn destination(&self) -> String;
    fn credential(&self) -> Option<(Uuid, HttpsOrigin)>;
    async fn push(&self, context: PushContext) -> PushOutcome;
}

pub(super) struct PushContext {
    pub(super) operation_id: NodeExecutionId,
    pub(super) publication: PublicationContext,
    pub(super) project: Arc<dyn ProjectSudoService>,
    pub(super) intent: IntentStore,
    pub(super) query: QueryContext,
    pub(super) repository_path: PathBuf,
    pub(super) credentials: Arc<dyn EnclavePublishingCredentialsService>,
    pub(super) cancel: watch::Receiver<bool>,
    pub(super) signing: Option<ServiceReader<dyn CoordinationSigningService>>,
}

pub(super) struct PublicationContext {
    pub(super) ticket_id: TicketId,
    pub(super) project_id: ProjectId,
    pub(super) flow_id: FlowId,
    pub(super) execution_id: FlowExecutionId,
    pub(super) execution_root: PathBuf,
}

pub(super) struct PushOutcome {
    pub(super) status: OperationStatus,
    pub(super) result: OperationResult,
}
