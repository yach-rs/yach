use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use aves::flow::NodeKindRegistration;
use linkme::distributed_slice;
use serde_json::Value;
use tokio::sync::watch;
use uuid::Uuid;

use crate::enclave::{CredentialMetadata, EnclavePublishingCredentialsService, HttpsOrigin};

use super::flow_nodes::PublishingNodeHandle;
use super::types::{CredentialFact, OperationResult, OperationStatus, PublishingError, UnavailableReason};

mod git_https;
mod yach_share;

/// Provider-specific configuration and Flow registration.
pub(super) trait PublishingProvider: Send + Sync {
    fn identity(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn schema(&self) -> Value;
    fn validate(&self, settings: &Value) -> Result<Value, PublishingError>;
    fn materialize(&self, settings: &Value) -> Result<Value, PublishingError>;
    fn facts(&self, settings: &Value, inputs: &FactInputs) -> (CredentialFact, Option<UnavailableReason>);
    fn registration(&self, handle: PublishingNodeHandle) -> NodeKindRegistration;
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
    pub(super) repository_path: PathBuf,
    pub(super) credentials: Arc<dyn EnclavePublishingCredentialsService>,
    pub(super) cancel: watch::Receiver<bool>,
}

pub(super) struct PushOutcome {
    pub(super) status: OperationStatus,
    pub(super) result: OperationResult,
}
