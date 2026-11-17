use std::sync::Arc;

use async_trait::async_trait;
use aves::flow::{FlowRegistrationError, NodeKindRegistration};
use linkme::distributed_slice;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::application_ui::labels::publishing as labels;
use crate::enclave::HttpsOrigin;

use super::super::flow_nodes::{self, PublishingNodeHandle};
use super::super::types::{
    CredentialFact, ItemCategory, ItemResult, OperationResult, OperationStatus, PublishingError, UnavailableReason,
};
use super::{ConfiguredPusher, FactInputs, PUBLISHING_PROVIDERS, PublishingProvider, PushContext, PushOutcome};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct YachShareConfig {}

struct YachShare;

#[distributed_slice(PUBLISHING_PROVIDERS)]
static YACH_SHARE: &dyn PublishingProvider = &YachShare;

impl PublishingProvider for YachShare {
    fn identity(&self) -> &'static str {
        "YachShare"
    }

    fn display_name(&self) -> &'static str {
        labels::YACH_SHARE
    }

    fn schema(&self) -> Value {
        json!({ "type": "object", "properties": {}, "additionalProperties": false })
    }

    fn validate(&self, settings: &Value) -> Result<Value, PublishingError> {
        let config: YachShareConfig =
            serde_json::from_value(settings.clone()).map_err(|_| PublishingError::SettingsInvalid)?;
        serde_json::to_value(config).map_err(|_| PublishingError::SettingsInvalid)
    }

    fn materialize(&self, settings: &Value) -> Result<Value, PublishingError> {
        self.validate(settings)
    }

    fn facts(&self, _settings: &Value, _inputs: &FactInputs) -> (CredentialFact, Option<UnavailableReason>) {
        (
            CredentialFact::NotRequired,
            Some(UnavailableReason::ProjectChainUnavailable),
        )
    }

    fn registration(&self, handle: PublishingNodeHandle) -> NodeKindRegistration {
        flow_nodes::registration::<YachShareConfig>("YachShare", validate, build, handle)
    }
}

fn validate(_config: &YachShareConfig) -> Result<(), FlowRegistrationError> {
    Ok(())
}

fn build(_config: YachShareConfig) -> Arc<dyn ConfiguredPusher> {
    Arc::new(YachShare)
}

#[async_trait]
impl ConfiguredPusher for YachShare {
    fn provider(&self) -> &'static str {
        "YachShare"
    }

    fn destination(&self) -> String {
        labels::YACH_SHARE.to_owned()
    }

    fn credential(&self) -> Option<(Uuid, HttpsOrigin)> {
        None
    }

    async fn push(&self, _context: PushContext) -> PushOutcome {
        PushOutcome {
            status: OperationStatus::Failed,
            result: OperationResult {
                items: vec![ItemResult {
                    item: labels::YACH_SHARE.to_owned(),
                    category: ItemCategory::Unavailable,
                    object_id: None,
                    summary: Some(labels::PROJECT_CHAIN_UNAVAILABLE.to_owned()),
                }],
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tokio::sync::watch;

    use crate::enclave::publishing_credentials_test_service;

    use super::*;

    #[test]
    fn identity_and_registration() {
        let provider = super::super::provider("YachShare").expect("YachShare registered");
        assert_eq!(provider.identity(), "YachShare");
        assert_eq!(provider.display_name(), labels::YACH_SHARE);
        assert_eq!(
            provider.schema(),
            json!({ "type": "object", "properties": {}, "additionalProperties": false })
        );
    }

    #[test]
    fn config_is_empty_and_rejects_unknown_fields() {
        assert_eq!(YachShare.validate(&json!({})).unwrap(), json!({}));
        assert_eq!(YachShare.materialize(&json!({})).unwrap(), json!({}));
        assert!(matches!(
            YachShare.validate(&json!({ "recipients": [] })),
            Err(PublishingError::SettingsInvalid)
        ));
        assert!(YachShare.validate(&json!(null)).is_err());
    }

    #[test]
    fn facts_report_unavailable_chain_without_credentials() {
        let inputs = FactInputs {
            credentials: vec![],
            granted: vec![],
        };
        assert_eq!(
            YachShare.facts(&json!({}), &inputs),
            (
                CredentialFact::NotRequired,
                Some(UnavailableReason::ProjectChainUnavailable)
            )
        );
    }

    #[tokio::test]
    async fn push_fails_without_sharing() {
        let (_sender, cancel) = watch::channel(false);
        let context = PushContext {
            repository_path: PathBuf::new(),
            credentials: publishing_credentials_test_service(vec![]),
            cancel,
        };
        assert_eq!(ConfiguredPusher::provider(&YachShare), "YachShare");
        assert_eq!(YachShare.destination(), labels::YACH_SHARE);
        assert!(YachShare.credential().is_none());
        let outcome = YachShare.push(context).await;
        assert_eq!(outcome.status, OperationStatus::Failed);
        assert_eq!(
            outcome.result.items,
            vec![ItemResult {
                item: labels::YACH_SHARE.to_owned(),
                category: ItemCategory::Unavailable,
                object_id: None,
                summary: Some("project chain unavailable".to_owned()),
            }]
        );
    }
}
