use std::fmt;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use aves::flow::{FlowRegistrationError, NodeKindRegistration};
use gix::refs::FullName;
use gix::url::{Scheme, parse as parse_git_url};
use grit_lib::config::environment::{Environment, RepositoryOptions};
use grit_lib::error::{Error as GritError, Result as GritResult};
use grit_lib::progress::CancelToken;
use grit_lib::refs::store::RefName;
use grit_lib::remote::RemoteError;
use grit_lib::remote::credentials::{Credential, CredentialProvider};
use grit_lib::remote::fetch::NoProgress;
use grit_lib::remote::push_report::PushRefStatus;
use grit_lib::remote::transfer::{PushOptions, PushRefSpec, TransferEndpoint};
use grit_lib::remote::transport::http::ureq_client::UreqHttpClient;
use grit_lib::repo::Repository;
use linkme::distributed_slice;
use serde::{Deserialize, Serialize};
use serde_json::{Value, from_value, json, to_value};
use tokio::spawn;
use tokio::task::spawn_blocking;
use url::Url;
use uuid::Uuid;

use crate::application_ui::labels::publishing as labels;
use crate::enclave::{EnclaveError, HttpsCredential, HttpsOrigin, ResolvePublishingCredentialInput};

use super::super::flow_nodes::{self, PublishingNodeHandle};
use super::super::types::{
    CredentialFact, ItemCategory, ItemResult, OperationResult, OperationStatus, PublishingError, UnavailableReason,
};
use super::{
    ConfiguredPusher, FactInputs, PUBLISHING_PROVIDERS, PublishingProvider, PushContext, PushOutcome, QueryContext,
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct GitHttpsPushConfig {
    url: String,
    refs: Vec<RefPair>,
    credential_id: Uuid,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RefPair {
    source: String,
    target: String,
}

struct GitHttpsPush {
    config: GitHttpsPushConfig,
    origin: HttpsOrigin,
}

struct GitHttpsPushProvider;

#[distributed_slice(PUBLISHING_PROVIDERS)]
static GIT_HTTPS_PUSH: &dyn PublishingProvider = &GitHttpsPushProvider;

#[async_trait]
impl PublishingProvider for GitHttpsPushProvider {
    fn identity(&self) -> &'static str {
        "GitHttpsPush"
    }

    fn display_name(&self) -> &'static str {
        labels::GIT_HTTPS_PUSH
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": { "type": "string" },
                "refs": { "type": "array", "minItems": 1, "items": {
                    "type": "object", "properties": {
                        "source": { "type": "string" }, "target": { "type": "string" }
                    }, "required": ["source", "target"], "additionalProperties": false
                } },
                "credential_id": { "type": "string", "format": "uuid" }
            },
            "required": ["url", "refs", "credential_id"], "additionalProperties": false
        })
    }

    fn validate(&self, settings: &Value) -> Result<Value, PublishingError> {
        let config: GitHttpsPushConfig = from_value(settings.clone()).map_err(|_| PublishingError::SettingsInvalid)?;
        check(&config)?;
        to_value(config).map_err(|_| PublishingError::SettingsInvalid)
    }

    fn materialize(&self, settings: &Value) -> Result<Value, PublishingError> {
        self.validate(settings)
    }

    async fn facts(
        &self,
        settings: &Value,
        inputs: &FactInputs,
        _context: &QueryContext,
    ) -> (CredentialFact, Option<UnavailableReason>) {
        let Ok(config) = from_value::<GitHttpsPushConfig>(settings.clone()) else {
            return (CredentialFact::Missing, None);
        };
        let Some(metadata) = inputs
            .credentials
            .iter()
            .find(|item| item.id == config.credential_id)
        else {
            return (CredentialFact::Missing, None);
        };
        let origin_matches = HttpsOrigin::parse(&config.url).is_ok_and(|origin| metadata.origin == origin);
        (
            CredentialFact::Present {
                granted: inputs.granted.contains(&config.credential_id),
                origin_matches,
            },
            None,
        )
    }

    fn registration(&self, handle: PublishingNodeHandle) -> NodeKindRegistration {
        flow_nodes::registration::<GitHttpsPushConfig>("GitHttpsPush", validate, build, handle)
    }
}

fn check(config: &GitHttpsPushConfig) -> Result<HttpsOrigin, PublishingError> {
    let url = parse_git_url(config.url.as_str()).map_err(|_| PublishingError::SettingsInvalid)?;
    if url.scheme != Scheme::Https
        || url.user().is_some()
        || url.password().is_some()
        || url.host().is_none_or(str::is_empty)
        || config.refs.is_empty()
    {
        return Err(PublishingError::SettingsInvalid);
    }
    for pair in &config.refs {
        for name in [&pair.source, &pair.target] {
            if name.starts_with('+') || FullName::try_from(name.as_str()).is_err() {
                return Err(PublishingError::SettingsInvalid);
            }
        }
    }
    HttpsOrigin::parse(&config.url).map_err(|_| PublishingError::SettingsInvalid)
}

fn validate(config: &GitHttpsPushConfig) -> Result<(), FlowRegistrationError> {
    check(config)
        .map(|_| ())
        .map_err(|_| FlowRegistrationError::Configuration {
            message: labels::SETTINGS_INVALID.to_owned(),
        })
}

fn build(config: GitHttpsPushConfig) -> Arc<dyn ConfiguredPusher> {
    let origin = check(&config).expect(labels::SETTINGS_INVALID);
    Arc::new(GitHttpsPush { config, origin })
}

#[async_trait]
impl ConfiguredPusher for GitHttpsPush {
    fn provider(&self) -> &'static str {
        "GitHttpsPush"
    }

    fn destination(&self) -> String {
        self.config.url.clone()
    }

    fn credential(&self) -> Option<(Uuid, HttpsOrigin)> {
        Some((self.config.credential_id, self.origin.clone()))
    }

    async fn push(&self, context: PushContext) -> PushOutcome {
        let credential = match context
            .credentials
            .resolve_publishing_credential(ResolvePublishingCredentialInput {
                id: self.config.credential_id,
                requested_url: self.config.url.clone(),
            })
            .await
        {
            Ok(output) => output.credential,
            Err(error) => {
                return uniform_outcome(
                    &self.config.refs,
                    OperationStatus::Failed,
                    ItemCategory::Denied,
                    credential_label(&error),
                );
            }
        };
        let token = CancelToken::new();
        let mut cancel = context.cancel;
        if *cancel.borrow() {
            token.cancel();
        }
        let bridge_token = token.clone();
        let bridge = spawn(async move {
            while cancel.changed().await.is_ok() {
                if *cancel.borrow() {
                    bridge_token.cancel();
                    break;
                }
            }
        });
        let refs = self.config.refs.clone();
        let result_refs = refs.clone();
        let url = self.config.url.clone();
        let origin = self.origin.clone();
        let path = context.repository_path;
        let worker_token = token.clone();
        let result = spawn_blocking(move || execute_push(&path, &url, &refs, origin, credential, &worker_token)).await;
        bridge.abort();
        match result {
            Ok(outcome) => outcome,
            Err(_) => uniform_outcome(
                &result_refs,
                OperationStatus::Uncertain,
                ItemCategory::Uncertain,
                labels::OPERATION_UNCERTAIN,
            ),
        }
    }
}

struct BoundCredential {
    origin: HttpsOrigin,
    credential: HttpsCredential,
}

impl fmt::Debug for BoundCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoundCredential")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl CredentialProvider for BoundCredential {
    fn fill(&self, input: &Credential) -> GritResult<Credential> {
        let host = input.host.as_deref().unwrap_or_default();
        let mut address = String::from("https://");
        address.push_str(host);
        let valid = input.protocol.as_deref() == Some("https")
            && !host.contains(['/', '\\', '?', '#', '@'])
            && Url::parse(&address).is_ok_and(|url| {
                url.username().is_empty()
                    && url.password().is_none()
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
            && HttpsOrigin::parse(&address).is_ok_and(|origin| origin == self.origin);
        if !valid {
            return Err(GritError::Remote(RemoteError::CredentialsUnavailable {
                helpers: vec![],
            }));
        }
        let mut output = input.clone();
        output.username = Some(self.credential.username.0.clone());
        output.password = Some(self.credential.token.0.clone());
        Ok(output)
    }
    fn approve(&self, _: &Credential) -> GritResult<()> {
        Ok(())
    }
    fn reject(&self, _: &Credential) -> GritResult<()> {
        Ok(())
    }
}

fn credential_label(error: &EnclaveError) -> &'static str {
    match error {
        EnclaveError::CredentialLocked
        | EnclaveError::CredentialRootless
        | EnclaveError::CredentialPlaintext
        | EnclaveError::CredentialTransitionPending => labels::PUSH_CUSTODY_REFUSED,
        EnclaveError::CredentialOriginMismatch | EnclaveError::CredentialOriginInvalid => labels::PUSH_ORIGIN_REFUSED,
        _ => labels::CREDENTIAL_REFUSED,
    }
}

fn item(pair: &RefPair, category: ItemCategory, summary: &'static str, object_id: Option<String>) -> ItemResult {
    let mut name = pair.source.clone();
    name.push_str(" -> ");
    name.push_str(&pair.target);
    ItemResult {
        item: name,
        category,
        object_id,
        summary: Some(summary.to_owned()),
    }
}

fn uniform_outcome(
    refs: &[RefPair],
    status: OperationStatus,
    category: ItemCategory,
    summary: &'static str,
) -> PushOutcome {
    PushOutcome {
        status,
        result: OperationResult {
            items: refs
                .iter()
                .map(|pair| item(pair, category, summary, None))
                .collect(),
        },
    }
}

fn push_status(status: &PushRefStatus) -> (ItemCategory, &'static str) {
    match status {
        PushRefStatus::Ok => (ItemCategory::Applied, labels::PUSH_APPLIED),
        PushRefStatus::UpToDate => (ItemCategory::AlreadyCurrent, labels::PUSH_CURRENT),
        PushRefStatus::RejectNonFastForward
        | PushRefStatus::RejectAlreadyExists
        | PushRefStatus::RejectFetchFirst
        | PushRefStatus::RejectNeedsForce
        | PushRefStatus::RejectStale
        | PushRefStatus::RemoteRejected
        | PushRefStatus::RejectRemoteRefMissing
        | PushRefStatus::AtomicPushFailed => (ItemCategory::Rejected, labels::PUSH_REJECTED),
    }
}

fn execute_push(
    path: &Path,
    url: &str,
    refs: &[RefPair],
    origin: HttpsOrigin,
    credential: HttpsCredential,
    cancel: &CancelToken,
) -> PushOutcome {
    let mut env = Environment::empty();
    env.git_config_nosystem = Some("1".to_owned());
    let Ok(repo) = Repository::open(path, &RepositoryOptions::with_environment(env)) else {
        return uniform_outcome(
            refs,
            OperationStatus::Failed,
            ItemCategory::Failed,
            labels::PUSH_TRANSPORT_FAILED,
        );
    };
    let mut specs = Vec::new();
    let mut items: Vec<Option<ItemResult>> = vec![None; refs.len()];
    for (index, pair) in refs.iter().enumerate() {
        let oid = RefName::try_from(pair.source.as_str())
            .ok()
            .and_then(|name| repo.references().resolve(&name).ok());
        if let Some(oid) = oid {
            specs.push(PushRefSpec {
                src: Some(oid),
                src_ref: Some(pair.source.clone()),
                dst: pair.target.clone(),
                force: false,
                delete: false,
                ..Default::default()
            });
        } else {
            items[index] = Some(item(pair, ItemCategory::Rejected, labels::PUSH_SOURCE_MISSING, None));
        }
    }
    if specs.is_empty() {
        return PushOutcome {
            status: OperationStatus::Failed,
            result: OperationResult {
                items: items.into_iter().flatten().collect(),
            },
        };
    }
    let client = Arc::new(UreqHttpClient::with_credentials(Box::new(BoundCredential {
        origin,
        credential,
    })));
    let options = PushOptions {
        no_verify: true,
        resumable_threshold: Some(16 * 1024 * 1024),
        ..Default::default()
    };
    let result = repo.remotes().push_to(
        TransferEndpoint::Http { client, url },
        &specs,
        &options,
        &mut NoProgress,
        cancel,
    );
    match result {
        Err(_) if cancel.is_cancelled() => uniform_outcome(
            refs,
            OperationStatus::Cancelled,
            ItemCategory::Cancelled,
            labels::OPERATION_CANCELLED,
        ),
        Err(GritError::Remote(RemoteError::Auth { .. } | RemoteError::CredentialsUnavailable { .. })) => {
            uniform_outcome(
                refs,
                OperationStatus::Failed,
                ItemCategory::Denied,
                labels::PUSH_AUTH_DENIED,
            )
        }
        Err(_) => uniform_outcome(
            refs,
            OperationStatus::Failed,
            ItemCategory::Failed,
            labels::PUSH_TRANSPORT_FAILED,
        ),
        Ok(result) => {
            let mut results = result.results;
            for (index, pair) in refs.iter().enumerate() {
                if items[index].is_none() {
                    let position = results.iter().position(|result| {
                        result.local_ref.as_deref() == Some(pair.source.as_str()) && result.remote_ref == pair.target
                    });
                    items[index] = Some(match position.map(|position| results.remove(position)) {
                        Some(result) => {
                            let (category, summary) = push_status(&result.status);
                            item(pair, category, summary, result.new_oid.map(|oid| oid.to_hex()))
                        }
                        None => item(pair, ItemCategory::Failed, labels::PUSH_TRANSPORT_FAILED, None),
                    });
                }
            }
            let items: Vec<_> = items.into_iter().flatten().collect();
            let status = if items
                .iter()
                .all(|item| matches!(item.category, ItemCategory::Applied | ItemCategory::AlreadyCurrent))
            {
                OperationStatus::Succeeded
            } else {
                OperationStatus::Failed
            };
            PushOutcome {
                status,
                result: OperationResult { items },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::enclave::{CredentialKind, CredentialMetadata, SecretString};

    use super::*;

    fn config() -> Value {
        json!({ "url": "https://example.com/repo.git", "refs": [
            { "source": "refs/heads/main", "target": "refs/heads/main" }
        ], "credential_id": "00000000-0000-0000-0000-000000000001" })
    }

    #[test]
    fn validates_config_and_rejects_invalid_inputs() {
        let valid = config();
        assert_eq!(GitHttpsPushProvider.validate(&valid).unwrap(), valid);
        assert_eq!(GitHttpsPushProvider.materialize(&valid).unwrap(), valid);
        let mut invalid = config();
        for url in [
            "http://example.com/repo",
            "https://user:password@example.com/repo",
            "https://user@example.com/repo",
        ] {
            invalid["url"] = json!(url);
            assert!(GitHttpsPushProvider.validate(&invalid).is_err());
        }
        for source in ["+refs/heads/main", "", "refs/heads/bad..name"] {
            invalid = config();
            invalid["refs"][0]["source"] = json!(source);
            assert!(GitHttpsPushProvider.validate(&invalid).is_err());
            let typed: GitHttpsPushConfig = serde_json::from_value(invalid.clone()).unwrap();
            assert!(validate(&typed).is_err());
        }
        invalid = config();
        invalid["refs"][0]["target"] = json!("refs/heads/bad..name");
        assert!(GitHttpsPushProvider.validate(&invalid).is_err());
        invalid["refs"] = json!([]);
        assert!(GitHttpsPushProvider.validate(&invalid).is_err());
    }

    #[test]
    fn configured_pusher_retains_url_and_normalized_origin() {
        for (url, expected) in [
            ("https://example.com/repo.git", "https://example.com:443"),
            ("https://example.com:8443/repo.git", "https://example.com:8443"),
        ] {
            let mut settings = config();
            settings["url"] = json!(url);
            let typed: GitHttpsPushConfig = serde_json::from_value(settings).unwrap();
            assert!(validate(&typed).is_ok());
            let pusher = build(typed);
            assert_eq!(pusher.provider(), "GitHttpsPush");
            assert_eq!(pusher.destination(), url);
            assert_eq!(pusher.credential().unwrap().1.as_origin_string(), expected);
        }
    }

    #[tokio::test]
    async fn facts_distinguish_credential_grant_and_origin() {
        let context = QueryContext {
            project_id: None,
            bus: aves::bus::BusRpcContext::unavailable(),
        };
        let settings = config();
        let id = Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
        let mut inputs = FactInputs {
            credentials: vec![],
            granted: vec![],
        };
        assert_eq!(
            GitHttpsPushProvider
                .facts(&settings, &inputs, &context)
                .await,
            (CredentialFact::Missing, None)
        );
        inputs.credentials.push(CredentialMetadata {
            id,
            display_name: "test".to_owned(),
            kind: CredentialKind::Https,
            origin: HttpsOrigin::parse("https://example.com:443").unwrap(),
            created_at: 0,
            updated_at: 0,
        });
        assert_eq!(
            GitHttpsPushProvider
                .facts(&settings, &inputs, &context)
                .await,
            (
                CredentialFact::Present {
                    granted: false,
                    origin_matches: true
                },
                None
            )
        );
        inputs.granted.push(id);
        assert_eq!(
            GitHttpsPushProvider
                .facts(&settings, &inputs, &context)
                .await,
            (
                CredentialFact::Present {
                    granted: true,
                    origin_matches: true
                },
                None
            )
        );
        inputs.credentials[0].origin = HttpsOrigin::parse("https://other.example").unwrap();
        assert_eq!(
            GitHttpsPushProvider
                .facts(&settings, &inputs, &context)
                .await,
            (
                CredentialFact::Present {
                    granted: true,
                    origin_matches: false
                },
                None
            )
        );
    }

    #[test]
    fn credential_provider_binds_https_origin_and_redacts_debug() {
        use std::fmt::Write;

        let provider = BoundCredential {
            origin: HttpsOrigin::parse("https://example.com").unwrap(),
            credential: HttpsCredential {
                username: SecretString("user".into()),
                token: SecretString("secret-token".into()),
            },
        };
        for host in ["example.com", "example.com:443"] {
            let input = Credential {
                protocol: Some("https".into()),
                host: Some(host.into()),
                ..Default::default()
            };
            let result = provider.fill(&input).unwrap();
            assert_eq!(result.username.as_deref(), Some("user"));
            assert_eq!(result.password.as_deref(), Some("secret-token"));
        }
        for (protocol, host) in [
            ("https", "other.example"),
            ("https", "example.com:8443"),
            ("http", "example.com"),
        ] {
            let input = Credential {
                protocol: Some(protocol.into()),
                host: Some(host.into()),
                ..Default::default()
            };
            assert!(provider.fill(&input).is_err());
        }
        let mut debug = String::new();
        write!(&mut debug, "{provider:?}").unwrap();
        assert!(!debug.contains("secret-token"));
    }

    #[test]
    fn maps_every_push_status() {
        assert_eq!(push_status(&PushRefStatus::Ok).0, ItemCategory::Applied);
        assert_eq!(push_status(&PushRefStatus::UpToDate).0, ItemCategory::AlreadyCurrent);
        for status in [
            PushRefStatus::RejectNonFastForward,
            PushRefStatus::RejectAlreadyExists,
            PushRefStatus::RejectFetchFirst,
            PushRefStatus::RejectNeedsForce,
            PushRefStatus::RejectStale,
            PushRefStatus::RemoteRejected,
            PushRefStatus::RejectRemoteRefMissing,
            PushRefStatus::AtomicPushFailed,
        ] {
            assert_eq!(push_status(&status).0, ItemCategory::Rejected);
        }
    }
}
