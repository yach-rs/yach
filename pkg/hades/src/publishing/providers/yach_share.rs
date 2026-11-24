use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use aves::auth::MachineIssuerId;
use aves::coordination::messages::{
    GetMemberAuthorityInput, GetSubmissionStatusInput, ListEnvelopeAdditionsInput, ListMembersInput,
    ListPublicationsInput, ListShareGrantsInput, SignMachineRecordInput, SubmissionStatus, SubmitEnvelopeAdditionInput,
    SubmitStoryPublishedInput, dispatch_get_member_authority, dispatch_get_submission_status,
    dispatch_list_envelope_additions, dispatch_list_members, dispatch_list_publications, dispatch_list_share_grants,
    dispatch_submit_envelope_addition, dispatch_submit_story_published,
};
use aves::coordination::{
    BlobHash, CoordinationEventId, CoordinationExecutionId, CoordinationFlowId, DomainId, EnvelopeAddition,
    EnvelopeRef, MachineBound, MachineId, MemberAuthority, MemberRecord, MemberStatus, PublicationEnvelopeRef,
    PublishedRecordRef, RecordAttestation, RecordHash, ScopedPublicationKey, ShareGrantChanged, ShareScope,
    SignableMachineRecord, SignedBody, StoryPublished, UserId, VerificationReport,
};
use aves::flow::{FlowRegistrationError, NodeExecutionId, NodeKindRegistration};
use aves::machine::messages::{
    AddContentRecipientInput, PinContentInput, ReadContentInput, ReadMachineStatusInput,
    dispatch_add_content_recipient, dispatch_pin_content, dispatch_read_content, dispatch_read_machine_status,
};
use aves::machine::{ContentHash, ContentRoot, EncryptedContent};
use linkme::distributed_slice;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use uuid::Uuid;

use crate::enclave::HttpsOrigin;
use crate::project::{
    ProjectSharingState, PublicationAttestation, PublicationSnapshot, ReadProjectSharingInput,
    ReadPublicationRecordsInput, dispatch_read_project_sharing,
};

use super::super::flow_nodes::{self, PublishingNodeHandle};
use super::super::messages::SharedEnvelopeLookup;
use super::super::operations::{IntentStore, SharedWrap, SharedWrapKey};
use super::super::types::{
    CredentialFact, ItemCategory, ItemResult, ItemSummary, OperationResult, OperationStatus, ProviderName,
    PublishingError, SharedIntentPhase, UnavailableReason,
};
use super::{
    ConfiguredPusher, CoverageInput, CoverageResult, FactInputs, FrozenIntent, PUBLISHING_PROVIDERS,
    PublishingProvider, PushContext, PushOutcome, QueryContext, ReconcileInput,
};

#[derive(Deserialize, Serialize)]
struct FrozenStory {
    key: ScopedPublicationKey,
    snapshot: PublicationSnapshot,
    records: Vec<PublishedRecordRef>,
    digest: RecordHash,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum StoryScope {
    Ticket,
    Project,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct YachShareConfig {
    #[serde(default = "default_scope")]
    story_scope: StoryScope,
}

fn default_scope() -> StoryScope {
    StoryScope::Ticket
}

struct YachShare;

struct ConfiguredYachShare {
    config: YachShareConfig,
}

#[async_trait]
trait SubmissionTransport: Sync {
    async fn status(&self, domain: DomainId, event_id: CoordinationEventId) -> Option<SubmissionStatus>;
    async fn submit(&self, domain: DomainId, record: SignedBody<StoryPublished>);
}

struct BusSubmissionTransport(QueryContext);

#[async_trait]
impl SubmissionTransport for BusSubmissionTransport {
    async fn status(&self, domain: DomainId, event_id: CoordinationEventId) -> Option<SubmissionStatus> {
        dispatch_get_submission_status(&self.0.bus, GetSubmissionStatusInput { domain, event_id })
            .await
            .ok()
            .map(|response| response.status)
    }

    async fn submit(&self, domain: DomainId, record: SignedBody<StoryPublished>) {
        let _ = dispatch_submit_story_published(&self.0.bus, SubmitStoryPublishedInput { domain, record }).await;
    }
}

#[distributed_slice(PUBLISHING_PROVIDERS)]
static YACH_SHARE: &dyn PublishingProvider = &YachShare;

#[async_trait]
impl PublishingProvider for YachShare {
    fn identity(&self) -> &'static str {
        "YachShare"
    }

    fn display_name(&self) -> ProviderName {
        ProviderName::YachShare
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "story_scope": { "type": "string", "enum": ["ticket", "project"], "default": "ticket" }
            },
            "additionalProperties": false
        })
    }

    fn validate(&self, settings: &Value) -> Result<Value, PublishingError> {
        let config: YachShareConfig =
            serde_json::from_value(settings.clone()).map_err(|_| PublishingError::SettingsInvalid)?;
        serde_json::to_value(config).map_err(|_| PublishingError::SettingsInvalid)
    }

    fn materialize(&self, settings: &Value) -> Result<Value, PublishingError> {
        self.validate(settings)
    }

    async fn facts(
        &self,
        _settings: &Value,
        _inputs: &FactInputs,
        context: &QueryContext,
    ) -> (CredentialFact, Option<UnavailableReason>) {
        let availability = match context.project_id.as_ref() {
            Some(project_id) => dispatch_read_project_sharing(
                &context.bus,
                ReadProjectSharingInput {
                    project_id: project_id.0.clone(),
                },
            )
            .await
            .map(|output| matches!(output.state, ProjectSharingState::Enabled { .. }))
            .unwrap_or(false),
            None => false,
        };
        (
            CredentialFact::NotRequired,
            (!availability).then_some(UnavailableReason::SharingNotEnabled),
        )
    }

    async fn reconcile(&self, input: ReconcileInput) -> OperationStatus {
        let transport = BusSubmissionTransport(input.query.clone());
        reconcile_submission(input, &transport).await
    }

    async fn reconcile_coverage(&self, input: CoverageInput) -> CoverageResult {
        let query = QueryContext {
            project_id: None,
            bus: input.bus.clone(),
        };
        for entry in input
            .intents
            .into_iter()
            .filter(|entry| entry.provider == self.identity())
        {
            let Ok(frozen) = decode_frozen_story(&entry.intent.frozen) else {
                continue;
            };
            if frozen.key.domain != input.domain || entry.intent.phase != SharedIntentPhase::Committed {
                continue;
            }
            let Ok(publications) =
                dispatch_list_publications(&query.bus, ListPublicationsInput { domain: input.domain }).await
            else {
                return CoverageResult::Pending;
            };
            let Some(publication) = publications
                .records
                .into_iter()
                .find(|record| record.publication.key == frozen.key)
            else {
                return CoverageResult::Pending;
            };
            let scopes = [
                ShareScope::Ticket(frozen.key.source_ticket_id),
                ShareScope::Project(frozen.key.source_project_id),
            ];
            let mut grants = Vec::new();
            for scope in scopes {
                let Ok(response) = dispatch_list_share_grants(
                    &query.bus,
                    ListShareGrantsInput {
                        domain: input.domain,
                        scope: Some(scope),
                        recipient: None,
                    },
                )
                .await
                else {
                    return CoverageResult::Pending;
                };
                grants.extend(response.records);
            }
            let members = match dispatch_list_members(&query.bus, ListMembersInput { domain: input.domain }).await {
                Ok(response) => response.records,
                Err(_) => return CoverageResult::Pending,
            };
            let mut authorities = BTreeMap::new();
            for user in grants
                .iter()
                .filter(|grant| grant.grantor == frozen.key.origin_owner_user)
                .map(|grant| grant.recipient)
                .collect::<std::collections::BTreeSet<_>>()
            {
                match dispatch_get_member_authority(
                    &query.bus,
                    GetMemberAuthorityInput {
                        domain: input.domain,
                        member: user,
                    },
                )
                .await
                {
                    Ok(response) => {
                        if let Some(authority) = response.authority {
                            authorities.insert(user, authority);
                        }
                    }
                    Err(_) => return CoverageResult::Pending,
                }
            }
            let additions = match dispatch_list_envelope_additions(
                &query.bus,
                ListEnvelopeAdditionsInput {
                    domain: input.domain,
                    key: frozen.key,
                },
            )
            .await
            {
                Ok(additions) => additions.records,
                Err(_) => return CoverageResult::Pending,
            };
            let targets = match missing_coverage(&publication.publication, &grants, &members, &authorities, &additions)
            {
                Ok(targets) => targets,
                Err(_) => return CoverageResult::Pending,
            };
            let store = match IntentStore::new(
                NodeExecutionId(Uuid::from_bytes(frozen.key.operation_id)),
                &input.config_dir,
            )
            .await
            {
                Ok(store) => store,
                Err(_) => return CoverageResult::Pending,
            };
            let producer = match producer_machine(&query).await {
                Ok(machine) => machine,
                Err(_) => return CoverageResult::Pending,
            };
            for target in targets {
                let Some(record) = frozen
                    .snapshot
                    .records
                    .iter()
                    .find(|record| *record.root.hash().as_bytes() == target.record_root.0)
                else {
                    return CoverageResult::Pending;
                };
                let root = ContentRoot::Raw(record.root.hash());
                let root_text = root.hash().to_string();
                let recipient = target.recipient;
                let Ok(certificate_revision) = i64::try_from(recipient.revision) else {
                    return CoverageResult::Pending;
                };
                let slot = SharedWrapKey {
                    publication: frozen.key,
                    record_root: root_text.clone(),
                    target: recipient.machine,
                    certificate_revision,
                };
                let wrap = match store.read_wrap(&slot).await {
                    Ok(Some(wrap)) => wrap,
                    Ok(None) => {
                        let bytes = match dispatch_read_content(
                            &query.bus,
                            ReadContentInput {
                                hash: ContentHash(root.hash()),
                            },
                        )
                        .await
                        {
                            Ok(content) => content.bytes,
                            Err(_) => return CoverageResult::Pending,
                        };
                        let encrypted = EncryptedContent {
                            execution_id: record.execution_id.to_string(),
                            format_version: record.format_version,
                            ciphertext: bytes,
                            envelopes: record.envelopes.clone(),
                        };
                        let envelope = if recipient.machine == producer {
                            encrypted
                                .envelopes
                                .iter()
                                .find(|envelope| envelope.recipient == recipient.issuer)
                                .cloned()
                        } else {
                            match dispatch_add_content_recipient(
                                &query.bus,
                                AddContentRecipientInput {
                                    content: encrypted,
                                    recipient: recipient.issuer.clone(),
                                },
                            )
                            .await
                            {
                                Ok(prepared) => prepared
                                    .content
                                    .envelopes
                                    .into_iter()
                                    .find(|envelope| envelope.recipient == recipient.issuer),
                                Err(_) => return CoverageResult::Pending,
                            }
                        };
                        let Some(envelope) = envelope else {
                            return CoverageResult::Pending;
                        };
                        let envelope_bytes = match serde_json::to_vec(&envelope) {
                            Ok(bytes) => bytes,
                            Err(_) => return CoverageResult::Pending,
                        };
                        let digest = blake3::hash(&envelope_bytes);
                        match store
                            .upsert_wrap(
                                &slot,
                                SharedWrap {
                                    envelope_reference: digest.to_hex().to_string().into_bytes(),
                                    envelope_digest: digest.as_bytes().to_vec(),
                                    envelope_bytes,
                                },
                            )
                            .await
                        {
                            Ok(wrap) => wrap,
                            Err(_) => return CoverageResult::Pending,
                        }
                    }
                    Err(_) => return CoverageResult::Pending,
                };
                let reference = match String::from_utf8(wrap.envelope_reference.clone()) {
                    Ok(reference) => reference,
                    Err(_) => return CoverageResult::Pending,
                };
                let digest = match <[u8; 32]>::try_from(wrap.envelope_digest.as_slice()) {
                    Ok(digest) => RecordHash(digest),
                    Err(_) => return CoverageResult::Pending,
                };
                let addition = EnvelopeAddition {
                    key: frozen.key,
                    publisher: producer,
                    envelope: PublicationEnvelopeRef {
                        record_root: BlobHash(*root.hash().as_bytes()),
                        recipient: recipient.user,
                        target_machine: recipient.machine,
                        certificate_revision: recipient.revision,
                        envelope_ref: reference,
                        envelope_digest: digest,
                    },
                };
                let Some(signing) = input.signing.as_ref().and_then(|reader| reader.get()) else {
                    return CoverageResult::Pending;
                };
                let signed = match signing
                    .sign_machine_record(SignMachineRecordInput {
                        domain: input.domain,
                        record: SignableMachineRecord::EnvelopeAddition(addition),
                    })
                    .await
                {
                    Ok(signed) => signed,
                    Err(_) => return CoverageResult::Pending,
                };
                let record = match serde_json::from_slice::<SignedBody<EnvelopeAddition>>(&signed.signed_bytes) {
                    Ok(record) => record,
                    Err(_) => return CoverageResult::Pending,
                };
                if dispatch_submit_envelope_addition(
                    &query.bus,
                    SubmitEnvelopeAdditionInput {
                        domain: input.domain,
                        record,
                    },
                )
                .await
                .is_err()
                {
                    return CoverageResult::Pending;
                }
                let status = match dispatch_get_submission_status(
                    &query.bus,
                    GetSubmissionStatusInput {
                        domain: input.domain,
                        event_id: signed.event_id,
                    },
                )
                .await
                {
                    Ok(status) => status.status,
                    Err(_) => return CoverageResult::Pending,
                };
                if coverage_status(status) == CoverageResult::Pending {
                    return CoverageResult::Pending;
                }
            }
        }
        CoverageResult::Complete
    }

    async fn resolve_retained_envelope(
        &self,
        intent: &FrozenIntent,
        key: &SharedWrapKey,
        stored: Option<SharedWrap>,
    ) -> SharedEnvelopeLookup {
        let Ok(frozen) = decode_frozen_story(&intent.0) else {
            return SharedEnvelopeLookup::Missing;
        };
        let root_matches = frozen
            .snapshot
            .records
            .iter()
            .any(|record| record.root.hash().to_string() == key.record_root);
        if frozen.key != key.publication || !root_matches {
            return SharedEnvelopeLookup::Missing;
        }
        let Some(wrap) = stored else {
            return SharedEnvelopeLookup::Pending;
        };
        SharedEnvelopeLookup::Prepared {
            envelope_reference: wrap.envelope_reference,
            envelope_digest: wrap.envelope_digest,
            envelope_bytes: wrap.envelope_bytes,
        }
    }

    fn registration(&self, handle: PublishingNodeHandle) -> NodeKindRegistration {
        flow_nodes::registration::<YachShareConfig>("YachShare", validate, build, handle)
    }
}

fn validate(_config: &YachShareConfig) -> Result<(), FlowRegistrationError> {
    Ok(())
}

fn build(config: YachShareConfig) -> Arc<dyn ConfiguredPusher> {
    Arc::new(ConfiguredYachShare { config })
}

#[async_trait]
impl ConfiguredPusher for ConfiguredYachShare {
    fn provider(&self) -> &'static str {
        "YachShare"
    }

    fn destination(&self) -> String {
        ProviderName::YachShare.stable_name().to_owned()
    }

    fn credential(&self) -> Option<(Uuid, HttpsOrigin)> {
        None
    }

    async fn push(&self, context: PushContext) -> PushOutcome {
        match freeze_story(&context).await {
            Ok((frozen, phase)) => match stage_wraps(&context, frozen, phase, &self.config).await {
                Ok(frozen) => submit_story(&context, frozen, &self.config).await,
                Err(_) => failed_outcome(ItemCategory::Unavailable, ItemSummary::ServiceUnavailable),
            },
            Err(_) => failed_outcome(ItemCategory::Unavailable, ItemSummary::ServiceUnavailable),
        }
    }
}

impl YachShareConfig {
    fn sharing_scope(&self, snapshot: &PublicationSnapshot) -> Result<ShareScope, PublishingError> {
        let id = match self.story_scope {
            StoryScope::Ticket => Uuid::parse_str(&snapshot.ticket_id.0),
            StoryScope::Project => Uuid::parse_str(&snapshot.project_id.0),
        }
        .map_err(|_| PublishingError::ServiceUnavailable)?;
        Ok(match self.story_scope {
            StoryScope::Ticket => ShareScope::Ticket(*id.as_bytes()),
            StoryScope::Project => ShareScope::Project(*id.as_bytes()),
        })
    }
}

async fn freeze_story(context: &PushContext) -> Result<(FrozenStory, SharedIntentPhase), PublishingError> {
    let snapshot = context
        .project
        .read_publication_records(ReadPublicationRecordsInput {
            flow_id: context.publication.flow_id,
            execution_id: context.publication.execution_id,
            execution_root: context.publication.execution_root.clone(),
            project_id: context.publication.project_id.clone(),
        })
        .await
        .map_err(|_| PublishingError::ServiceUnavailable)?
        .snapshot;
    if snapshot.project_id != context.publication.project_id
        || snapshot.ticket_id != context.publication.ticket_id
        || snapshot.records.is_empty()
    {
        return Err(PublishingError::ServiceUnavailable);
    }
    let enabled = dispatch_read_project_sharing(
        &context.query.bus,
        ReadProjectSharingInput {
            project_id: context.publication.project_id.0.clone(),
        },
    )
    .await
    .map_err(|_| PublishingError::ServiceUnavailable)?;
    let ProjectSharingState::Enabled { domain, .. } = enabled.state else {
        return Err(PublishingError::ServiceUnavailable);
    };
    let project_uuid = Uuid::parse_str(&snapshot.project_id.0).map_err(|_| PublishingError::ServiceUnavailable)?;
    let ticket_uuid = Uuid::parse_str(&snapshot.ticket_id.0).map_err(|_| PublishingError::ServiceUnavailable)?;
    let key = ScopedPublicationKey {
        domain,
        origin_owner_user: snapshot.origin_owner_user,
        source_project_id: *project_uuid.as_bytes(),
        source_ticket_id: *ticket_uuid.as_bytes(),
        operation_id: *context.operation_id.0.as_bytes(),
    };
    let records = published_records(&snapshot)?;
    let canonical = serde_json::to_vec(&records)?;
    let digest = RecordHash(*blake3::hash(&canonical).as_bytes());
    let frozen = FrozenStory {
        key,
        snapshot,
        records,
        digest,
    };
    let bytes = serde_json::to_vec(&frozen)?;
    let stored = context
        .intent
        .persist_intent(key, bytes, &frozen.digest.0)
        .await?;
    let mut phase = stored.phase;
    if phase == SharedIntentPhase::Frozen {
        for record in &frozen.snapshot.records {
            let root = ContentRoot::Raw(record.root.hash());
            let root_name = root.hash().to_string();
            let pin_name = ["yach-share/", &context.operation_id.to_string(), "/", &root_name].concat();
            context.intent.record_pin(&pin_name, &root_name).await?;
            dispatch_pin_content(
                &context.query.bus,
                PinContentInput {
                    tag: pin_name.clone(),
                    root,
                },
            )
            .await
            .map_err(|_| PublishingError::ServiceUnavailable)?;
        }
        context
            .intent
            .transition(SharedIntentPhase::Frozen, SharedIntentPhase::Persisted)
            .await?;
        phase = SharedIntentPhase::Persisted;
    }
    Ok((frozen, phase))
}

fn decode_frozen_story(bytes: &[u8]) -> Result<FrozenStory, PublishingError> {
    let digest = bytes.get(..32).ok_or(PublishingError::ServiceUnavailable)?;
    let payload = bytes.get(32..).ok_or(PublishingError::ServiceUnavailable)?;
    let story: FrozenStory = serde_json::from_slice(payload)?;
    if digest != story.digest.0 {
        return Err(PublishingError::SharedIntentConflict);
    }
    Ok(story)
}

fn published_records(snapshot: &PublicationSnapshot) -> Result<Vec<PublishedRecordRef>, PublishingError> {
    snapshot
        .records
        .iter()
        .map(|record| {
            Ok(PublishedRecordRef {
                source_flow_id: CoordinationFlowId(record.flow_id),
                source_execution_id: CoordinationExecutionId(record.execution_id),
                stage_number: record.stage_number,
                root: BlobHash(*record.root.hash().as_bytes()),
                format_version: record.format_version,
                envelopes: Vec::new(),
                attestation: match &record.attestation {
                    PublicationAttestation::Unattested => RecordAttestation::Unattested,
                    PublicationAttestation::Attested {
                        source_proof_reference: Some(proof),
                        signed_bytes: Some(report),
                        ..
                    } => RecordAttestation::Reported {
                        report: Box::new(serde_json::from_slice::<SignedBody<VerificationReport>>(report)?),
                        source_proof: Box::new(serde_json::from_slice::<SignedBody<MachineBound>>(proof)?),
                    },
                    PublicationAttestation::Attested { .. } => RecordAttestation::Unattested,
                },
            })
        })
        .collect()
}

async fn reconcile_submission(input: ReconcileInput, transport: &dyn SubmissionTransport) -> OperationStatus {
    let Some(frozen) = input.frozen_intent.as_ref() else {
        return OperationStatus::Uncertain;
    };
    let Ok(story) = decode_frozen_story(&frozen.0) else {
        return OperationStatus::Uncertain;
    };
    let Ok(Some(intent)) = input.intent.read_intent().await else {
        return OperationStatus::Uncertain;
    };
    let Some(event_id) = input.chain_event_id.or(intent.event_id) else {
        return OperationStatus::Uncertain;
    };
    let Some(signed_bytes) = intent.signed_bytes else {
        return OperationStatus::Uncertain;
    };
    let Some(status) = transport.status(story.key.domain, event_id).await else {
        return OperationStatus::Uncertain;
    };
    match status {
        SubmissionStatus::Committed { .. } => {
            if advance_stored_phase(&input.intent, SharedIntentPhase::Committed)
                .await
                .is_ok()
            {
                OperationStatus::Succeeded
            } else {
                OperationStatus::Uncertain
            }
        }
        SubmissionStatus::Rejected { .. } => {
            if advance_stored_phase(&input.intent, SharedIntentPhase::Rejected)
                .await
                .is_ok()
            {
                OperationStatus::Failed
            } else {
                OperationStatus::Uncertain
            }
        }
        SubmissionStatus::Absent => {
            let Ok(record) = serde_json::from_slice::<SignedBody<StoryPublished>>(&signed_bytes) else {
                return OperationStatus::Uncertain;
            };
            transport.submit(story.key.domain, record).await;
            OperationStatus::Uncertain
        }
        SubmissionStatus::Pending => OperationStatus::Uncertain,
    }
}

#[cfg(test)]
fn submission_is_absent(status: &SubmissionStatus) -> bool {
    matches!(status, SubmissionStatus::Absent)
}

#[derive(Clone)]
struct Recipient {
    user: UserId,
    machine: MachineId,
    revision: u64,
    issuer: MachineIssuerId,
}

struct CoverageTarget {
    record_root: BlobHash,
    recipient: Recipient,
}

fn missing_coverage(
    story: &StoryPublished,
    grants: &[ShareGrantChanged],
    members: &[MemberRecord],
    authorities: &BTreeMap<UserId, MemberAuthority>,
    additions: &[EnvelopeAddition],
) -> Result<Vec<CoverageTarget>, PublishingError> {
    let scopes = [
        ShareScope::Ticket(story.key.source_ticket_id),
        ShareScope::Project(story.key.source_project_id),
    ];
    let mut latest = BTreeMap::<(UserId, ShareScope), &ShareGrantChanged>::new();
    for grant in grants.iter().filter(|grant| {
        grant.domain == story.key.domain
            && grant.grantor == story.key.origin_owner_user
            && scopes.contains(&grant.scope)
    }) {
        let key = (grant.recipient, grant.scope);
        if latest
            .get(&key)
            .is_none_or(|previous| grant.revision > previous.revision)
        {
            latest.insert(key, grant);
        }
    }
    let active_members = members
        .iter()
        .filter(|member| member.status == MemberStatus::Active)
        .map(|member| member.member)
        .collect::<std::collections::BTreeSet<_>>();
    let mut targets = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for ((user, _), _) in latest.into_iter().filter(|((user, _), grant)| {
        grant.active && *user != story.key.origin_owner_user && active_members.contains(user)
    }) {
        let Some(authority) = authorities.get(&user) else {
            continue;
        };
        for certificate in &authority.certified_machines {
            let issuer_key = iroh::PublicKey::from_bytes(&certificate.machine_key.0)
                .map(MachineIssuerId::from)
                .map_err(|_| PublishingError::ServiceUnavailable)?;
            let recipient = Recipient {
                user,
                machine: certificate.machine,
                revision: authority.proof_revision,
                issuer: issuer_key,
            };
            for record in &story.records {
                let committed = record.envelopes.iter().any(|envelope| {
                    envelope.target_machine == recipient.machine && envelope.certificate_revision == recipient.revision
                });
                let added = additions.iter().any(|addition| {
                    addition.key == story.key
                        && addition.envelope.record_root == record.root
                        && addition.envelope.recipient == user
                        && addition.envelope.target_machine == recipient.machine
                        && addition.envelope.certificate_revision == recipient.revision
                });
                let identity = (record.root, recipient.machine, recipient.revision);
                if !committed && !added && seen.insert(identity) {
                    targets.push(CoverageTarget {
                        record_root: record.root,
                        recipient: recipient.clone(),
                    });
                }
            }
        }
    }
    Ok(targets)
}

fn coverage_status(status: SubmissionStatus) -> CoverageResult {
    match status {
        SubmissionStatus::Committed { .. } => CoverageResult::Complete,
        SubmissionStatus::Absent | SubmissionStatus::Pending | SubmissionStatus::Rejected { .. } => {
            CoverageResult::Pending
        }
    }
}

async fn stage_wraps(
    context: &PushContext,
    mut frozen: FrozenStory,
    phase: SharedIntentPhase,
    config: &YachShareConfig,
) -> Result<FrozenStory, PublishingError> {
    if matches!(
        phase,
        SharedIntentPhase::SubmissionStarted
            | SharedIntentPhase::PendingUncertain
            | SharedIntentPhase::Committed
            | SharedIntentPhase::Rejected
    ) {
        return Ok(frozen);
    }
    let scope = config.sharing_scope(&frozen.snapshot)?;
    let recipients = recipients(context, frozen.key, scope, &frozen.snapshot.origin_owner_user).await?;
    let machine_status = dispatch_read_machine_status(&context.query.bus, ReadMachineStatusInput {})
        .await
        .map_err(|_| PublishingError::ServiceUnavailable)?
        .status;
    let producer = machine_status.transport_identity;
    let producer_machine = MachineId(*producer.public_key().as_bytes());
    let mut envelopes_by_record = Vec::with_capacity(frozen.records.len());
    for record in &frozen.snapshot.records {
        let root = ContentRoot::Raw(record.root.hash());
        let root_text = root.hash().to_string();
        let ciphertext = dispatch_read_content(
            &context.query.bus,
            ReadContentInput {
                hash: ContentHash(root.hash()),
            },
        )
        .await
        .map_err(|_| PublishingError::ServiceUnavailable)?
        .bytes;
        let encrypted = EncryptedContent {
            execution_id: record.execution_id.to_string(),
            format_version: record.format_version,
            ciphertext,
            envelopes: record.envelopes.clone(),
        };
        let mut staged = Vec::with_capacity(recipients.len());
        for recipient in &recipients {
            let key = SharedWrapKey {
                publication: frozen.key,
                record_root: root_text.clone(),
                target: recipient.machine,
                certificate_revision: i64::try_from(recipient.revision)
                    .map_err(|_| PublishingError::ServiceUnavailable)?,
            };
            let wrap = match context.intent.read_wrap(&key).await? {
                Some(existing) => existing,
                None => {
                    let envelope_bytes = if recipient.machine == producer_machine {
                        let envelope = encrypted
                            .envelopes
                            .iter()
                            .find(|envelope| envelope.recipient == producer)
                            .ok_or(PublishingError::ServiceUnavailable)?;
                        serde_json::to_vec(envelope)?
                    } else {
                        let prepared = dispatch_add_content_recipient(
                            &context.query.bus,
                            AddContentRecipientInput {
                                content: encrypted.clone(),
                                recipient: recipient.issuer.clone(),
                            },
                        )
                        .await
                        .map_err(|_| PublishingError::ServiceUnavailable)?
                        .content;
                        let envelope = prepared
                            .envelopes
                            .iter()
                            .find(|envelope| envelope.recipient == recipient.issuer)
                            .ok_or(PublishingError::ServiceUnavailable)?;
                        serde_json::to_vec(envelope)?
                    };
                    let digest = blake3::hash(&envelope_bytes);
                    context
                        .intent
                        .upsert_wrap(
                            &key,
                            SharedWrap {
                                envelope_reference: digest.to_hex().to_string().into_bytes(),
                                envelope_digest: digest.as_bytes().to_vec(),
                                envelope_bytes,
                            },
                        )
                        .await?
                }
            };
            staged.push(EnvelopeRef {
                target_machine: recipient.machine,
                certificate_revision: recipient.revision,
                envelope_reference: String::from_utf8(wrap.envelope_reference)
                    .map_err(|_| PublishingError::ServiceUnavailable)?,
                envelope_digest: RecordHash(
                    wrap.envelope_digest
                        .try_into()
                        .map_err(|_| PublishingError::ServiceUnavailable)?,
                ),
            });
        }
        envelopes_by_record.push(staged);
    }
    for (record, envelopes) in frozen.records.iter_mut().zip(envelopes_by_record) {
        record.envelopes = envelopes;
    }
    if phase == SharedIntentPhase::Persisted {
        context
            .intent
            .transition(SharedIntentPhase::Persisted, SharedIntentPhase::WrapsStaged)
            .await?;
    }
    Ok(frozen)
}

async fn submit_story(context: &PushContext, frozen: FrozenStory, config: &YachShareConfig) -> PushOutcome {
    let mut cancel = context.cancel.clone();
    let intent = match context.intent.read_intent().await {
        Ok(Some(intent)) => intent,
        _ => return failed_outcome(ItemCategory::Failed, ItemSummary::StorageFailed),
    };
    let phase = intent.phase;
    if *context.cancel.borrow() {
        return cancel_before_submission(context, phase).await;
    }
    if phase == SharedIntentPhase::WrapsStaged && recheck_authority(context, &frozen, config).await.is_err() {
        return failed_outcome(ItemCategory::Unavailable, ItemSummary::ServiceUnavailable);
    }
    let (event_id, signed_bytes) = match (intent.event_id, intent.signed_bytes) {
        (Some(event_id), Some(bytes)) => (event_id, bytes),
        (None, None) => {
            let publisher = match producer_machine(&context.query).await {
                Ok(publisher) => publisher,
                Err(_) => return uncertain_outcome(),
            };
            let digest = match story_records_digest(&frozen.records) {
                Ok(digest) => digest,
                Err(_) => return failed_outcome(ItemCategory::Failed, ItemSummary::StorageFailed),
            };
            let story = StoryPublished {
                key: frozen.key,
                publisher,
                records: frozen.records.clone(),
                digest,
            };
            let Some(signing) = context.signing.as_ref().and_then(|reader| reader.get()) else {
                return uncertain_outcome();
            };
            let signed = match signing
                .sign_machine_record(SignMachineRecordInput {
                    domain: frozen.key.domain,
                    record: SignableMachineRecord::StoryPublished(story),
                })
                .await
            {
                Ok(signed) => signed,
                Err(_) => return uncertain_outcome(),
            };
            if context
                .intent
                .record_submission(signed.event_id, signed.signed_bytes.clone())
                .await
                .is_err()
            {
                return uncertain_outcome();
            }
            (signed.event_id, signed.signed_bytes)
        }
        _ => return failed_outcome(ItemCategory::Failed, ItemSummary::StorageFailed),
    };
    // The signed event is durable before SubmissionStarted, so the cancellation boundary is decided here.
    if phase == SharedIntentPhase::WrapsStaged {
        if *context.cancel.borrow() {
            return cancel_before_submission(context, phase).await;
        }
        if context
            .intent
            .transition(SharedIntentPhase::WrapsStaged, SharedIntentPhase::SubmissionStarted)
            .await
            .is_err()
        {
            return failed_outcome(ItemCategory::Failed, ItemSummary::StorageFailed);
        }
    }
    let signed: SignedBody<StoryPublished> = match serde_json::from_slice(&signed_bytes) {
        Ok(signed) => signed,
        Err(_) => return failed_outcome(ItemCategory::Failed, ItemSummary::StorageFailed),
    };
    drop(signed);
    monitor_submission(context, &frozen, config, event_id, &signed_bytes, &mut cancel).await
}

async fn cancel_before_submission(context: &PushContext, phase: SharedIntentPhase) -> PushOutcome {
    if phase == SharedIntentPhase::WrapsStaged
        && context
            .intent
            .transition(
                SharedIntentPhase::WrapsStaged,
                SharedIntentPhase::CancelledBeforeSubmission,
            )
            .await
            .is_err()
    {
        return uncertain_outcome();
    }
    state_outcome(
        ItemCategory::Cancelled,
        ItemSummary::Cancelled,
        OperationStatus::Cancelled,
    )
}

fn story_records_digest(records: &[PublishedRecordRef]) -> Result<RecordHash, PublishingError> {
    let canonical = serde_json::to_vec(records)?;
    Ok(RecordHash(Sha256::digest(canonical).into()))
}

async fn monitor_submission(
    context: &PushContext,
    frozen: &FrozenStory,
    config: &YachShareConfig,
    event_id: CoordinationEventId,
    signed_bytes: &[u8],
    cancel: &mut watch::Receiver<bool>,
) -> PushOutcome {
    loop {
        if *context.cancel.borrow() {
            let _ = advance_phase(context, SharedIntentPhase::PendingUncertain).await;
            return uncertain_outcome();
        }
        let status = match dispatch_get_submission_status(
            &context.query.bus,
            GetSubmissionStatusInput {
                domain: frozen.key.domain,
                event_id,
            },
        )
        .await
        {
            Ok(result) => result.status,
            Err(_) => return uncertain_outcome(),
        };
        let absent = matches!(&status, SubmissionStatus::Absent);
        match status {
            SubmissionStatus::Committed { .. } => {
                if advance_phase(context, SharedIntentPhase::Committed)
                    .await
                    .is_err()
                {
                    return uncertain_outcome();
                }
                return item_outcome(frozen, event_id, ItemCategory::Applied, OperationStatus::Succeeded);
            }
            SubmissionStatus::Rejected { .. } => {
                if advance_phase(context, SharedIntentPhase::Rejected)
                    .await
                    .is_err()
                {
                    return uncertain_outcome();
                }
                return item_outcome(frozen, event_id, ItemCategory::Rejected, OperationStatus::Failed);
            }
            SubmissionStatus::Absent if absent => {
                if recheck_authority(context, frozen, config).await.is_err() {
                    return uncertain_outcome();
                }
                let retry: SignedBody<StoryPublished> = match serde_json::from_slice(signed_bytes) {
                    Ok(record) => record,
                    Err(_) => return failed_outcome(ItemCategory::Failed, ItemSummary::StorageFailed),
                };
                let _ = dispatch_submit_story_published(
                    &context.query.bus,
                    SubmitStoryPublishedInput {
                        domain: frozen.key.domain,
                        record: retry,
                    },
                )
                .await;
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            SubmissionStatus::Absent => return uncertain_outcome(),
            SubmissionStatus::Pending => {
                tokio::select! {
                    changed = cancel.changed() => {
                        if changed.is_err() || *cancel.borrow() {
                            let _ = advance_phase(context, SharedIntentPhase::PendingUncertain).await;
                            return uncertain_outcome();
                        }
                    }
                    () = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
                }
            }
        }
    }
}

async fn recheck_authority(
    context: &PushContext,
    frozen: &FrozenStory,
    config: &YachShareConfig,
) -> Result<(), PublishingError> {
    let scope = config.sharing_scope(&frozen.snapshot)?;
    let current = recipients(context, frozen.key, scope, &frozen.snapshot.origin_owner_user).await?;
    for record in &frozen.records {
        if record.envelopes.len() != current.len()
            || current.iter().any(|recipient| {
                !record.envelopes.iter().any(|envelope| {
                    envelope.target_machine == recipient.machine && envelope.certificate_revision == recipient.revision
                })
            })
        {
            return Err(PublishingError::ServiceUnavailable);
        }
    }
    Ok(())
}

async fn producer_machine(context: &QueryContext) -> Result<MachineId, PublishingError> {
    let status = dispatch_read_machine_status(&context.bus, ReadMachineStatusInput {})
        .await
        .map_err(|_| PublishingError::ServiceUnavailable)?
        .status;
    Ok(MachineId(*status.transport_identity.public_key().as_bytes()))
}

async fn advance_phase(context: &PushContext, target: SharedIntentPhase) -> Result<(), PublishingError> {
    advance_stored_phase(&context.intent, target).await
}

async fn advance_stored_phase(store: &IntentStore, target: SharedIntentPhase) -> Result<(), PublishingError> {
    loop {
        let Some(intent) = store.read_intent().await? else {
            return Err(PublishingError::SharedIntentConflict);
        };
        if intent.phase == target {
            return Ok(());
        }
        match store.transition(intent.phase, target).await {
            Ok(()) => return Ok(()),
            Err(PublishingError::SharedIntentConflict) => continue,
            Err(error) => return Err(error),
        }
    }
}

fn item_outcome(
    frozen: &FrozenStory,
    event_id: CoordinationEventId,
    category: ItemCategory,
    status: OperationStatus,
) -> PushOutcome {
    let event: String = event_id
        .as_bytes()
        .iter()
        .flat_map(|byte| {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            [
                char::from(HEX[usize::from(byte >> 4)]),
                char::from(HEX[usize::from(byte & 15)]),
            ]
        })
        .collect();
    PushOutcome {
        status,
        result: OperationResult {
            items: frozen
                .records
                .iter()
                .zip(&frozen.snapshot.records)
                .map(|(_, snapshot_record)| {
                    let root = snapshot_record.root.hash().to_string();
                    ItemResult {
                        item: ProviderName::YachShare.stable_name().to_owned(),
                        category,
                        object_id: Some([root.as_str(), ":", event.as_str()].concat()),
                        summary: None,
                    }
                })
                .collect(),
        },
    }
}

async fn recipients(
    context: &PushContext,
    key: ScopedPublicationKey,
    scope: ShareScope,
    owner: &UserId,
) -> Result<Vec<Recipient>, PublishingError> {
    recipients_for(&context.query, key, &[scope], owner).await
}

async fn recipients_for(
    query: &QueryContext,
    key: ScopedPublicationKey,
    scopes: &[ShareScope],
    owner: &UserId,
) -> Result<Vec<Recipient>, PublishingError> {
    let mut grants = Vec::new();
    for scope in scopes {
        grants.extend(
            dispatch_list_share_grants(
                &query.bus,
                ListShareGrantsInput {
                    domain: key.domain,
                    scope: Some(*scope),
                    recipient: None,
                },
            )
            .await
            .map_err(|_| PublishingError::ServiceUnavailable)?
            .records,
        );
    }
    let members = dispatch_list_members(&query.bus, ListMembersInput { domain: key.domain })
        .await
        .map_err(|_| PublishingError::ServiceUnavailable)?
        .records;
    let mut latest = BTreeMap::<(UserId, ShareScope), ShareGrantChanged>::new();
    for grant in grants.into_iter().filter(|grant| grant.grantor == *owner) {
        let key = (grant.recipient, grant.scope);
        if latest
            .get(&key)
            .is_none_or(|current| grant.revision > current.revision)
        {
            latest.insert(key, grant);
        }
    }
    let mut recipients = Vec::new();
    for grant in latest.into_values().filter(|grant| grant.active) {
        if !members
            .iter()
            .any(|member| member.member == grant.recipient && member.status == MemberStatus::Active)
        {
            continue;
        }
        let authority = dispatch_get_member_authority(
            &query.bus,
            GetMemberAuthorityInput {
                domain: key.domain,
                member: grant.recipient,
            },
        )
        .await
        .map_err(|_| PublishingError::ServiceUnavailable)?
        .authority;
        if let Some(authority) = authority {
            let revision = authority.proof_revision;
            for certificate in authority.certified_machines {
                let key = iroh::PublicKey::from_bytes(&certificate.machine_key.0)
                    .map(MachineIssuerId::from)
                    .map_err(|_| PublishingError::ServiceUnavailable)?;
                recipients.push(Recipient {
                    user: grant.recipient,
                    machine: certificate.machine,
                    revision,
                    issuer: key,
                });
            }
        }
    }
    let local = dispatch_read_machine_status(&query.bus, ReadMachineStatusInput {})
        .await
        .map_err(|_| PublishingError::ServiceUnavailable)?
        .status
        .transport_identity;
    let local_machine = MachineId(*local.public_key().as_bytes());
    let owner_authority = dispatch_get_member_authority(
        &query.bus,
        GetMemberAuthorityInput {
            domain: key.domain,
            member: *owner,
        },
    )
    .await
    .map_err(|_| PublishingError::ServiceUnavailable)?
    .authority;
    let local_revision = owner_authority
        .filter(|authority| {
            authority
                .certified_machines
                .iter()
                .any(|certificate| certificate.machine == local_machine)
        })
        .map_or(0, |authority| authority.proof_revision);
    if !recipients
        .iter()
        .any(|recipient| recipient.machine == local_machine)
    {
        recipients.push(Recipient {
            user: *owner,
            machine: local_machine,
            revision: local_revision,
            issuer: local,
        });
    }
    recipients.sort_by_key(|recipient| (recipient.machine, recipient.revision));
    recipients.dedup_by_key(|recipient| (recipient.machine, recipient.revision));
    Ok(recipients)
}

fn failed_outcome(category: ItemCategory, summary: ItemSummary) -> PushOutcome {
    state_outcome(category, summary, OperationStatus::Failed)
}

fn uncertain_outcome() -> PushOutcome {
    state_outcome(
        ItemCategory::Uncertain,
        ItemSummary::Uncertain,
        OperationStatus::Uncertain,
    )
}

fn state_outcome(category: ItemCategory, summary: ItemSummary, status: OperationStatus) -> PushOutcome {
    PushOutcome {
        status,
        result: OperationResult {
            items: vec![ItemResult {
                item: ProviderName::YachShare.stable_name().to_owned(),
                category,
                object_id: None,
                summary: Some(summary),
            }],
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use crate::project::PublicationAttestation;
    use crate::publishing::operations::{IntentStore, SharedWrap, SharedWrapKey};
    use crate::publishing::types::SharedIntentPhase;
    use aves::utils::database::connect_database;

    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use aves::coordination::{DomainId, UserId};
    use aves::flow::{FlowExecutionStatus, NodeExecutionId};
    use tokio::sync::watch;

    use crate::enclave::publishing_credentials_test_service;

    use super::*;

    #[test]
    fn identity_and_registration() {
        let provider = super::super::provider("YachShare").expect("YachShare registered");
        assert_eq!(provider.identity(), "YachShare");
        assert_eq!(provider.display_name(), ProviderName::YachShare);
        assert_eq!(
            provider.schema(),
            json!({
                "type": "object",
                "properties": { "story_scope": { "type": "string", "enum": ["ticket", "project"], "default": "ticket" } },
                "additionalProperties": false
            })
        );
    }

    #[test]
    fn config_is_empty_and_rejects_unknown_fields() {
        assert_eq!(
            YachShare.validate(&json!({})).unwrap(),
            json!({ "story_scope": "ticket" })
        );
        assert_eq!(
            YachShare.materialize(&json!({})).unwrap(),
            json!({ "story_scope": "ticket" })
        );
        assert_eq!(
            YachShare
                .validate(&json!({ "story_scope": "project" }))
                .unwrap(),
            json!({ "story_scope": "project" })
        );
        assert!(matches!(
            YachShare.validate(&json!({ "recipients": [] })),
            Err(PublishingError::SettingsInvalid)
        ));
        assert!(YachShare.validate(&json!(null)).is_err());
    }

    fn query_context() -> QueryContext {
        QueryContext {
            project_id: None,
            bus: aves::bus::BusRpcContext::unavailable(),
        }
    }

    /// Builds the snapshot through its public Deserialize contract, so the
    /// private record entry type never needs to be named here.
    fn publication_snapshot(attestation: PublicationAttestation) -> PublicationSnapshot {
        serde_json::from_value(json!({
            "project_id": crate::ticket::ProjectId("00000000-0000-0000-0000-000000000011".into()),
            "ticket_id": crate::ticket::TicketId("00000000-0000-0000-0000-000000000012".into()),
            "origin_owner_user": UserId([8; 32]),
            "records": [{
                "stage_number": 1,
                "flow_id": aves::flow::FlowId(Uuid::new_v4()),
                "execution_id": aves::flow::FlowExecutionId(Uuid::new_v4()),
                "outcome": FlowExecutionStatus::Succeeded,
                "root": ContentRoot::Raw([9_u8; 32].into()),
                "format_version": 1,
                "envelopes": [],
                "retention_deadline": null,
                "attestation": attestation,
            }],
        }))
        .expect("publication snapshot fixture deserializes")
    }

    fn test_key(operation_id: NodeExecutionId) -> ScopedPublicationKey {
        ScopedPublicationKey {
            domain: DomainId([1; 32]),
            origin_owner_user: UserId([2; 32]),
            source_project_id: [3; 16],
            source_ticket_id: [4; 16],
            operation_id: *operation_id.0.as_bytes(),
        }
    }

    async fn test_store(directory: &tempfile::TempDir, id: Uuid) -> IntentStore {
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        connect_database(&database).await.unwrap().execute(
            "INSERT INTO publishing_operations (id, flow_id, flow_node_id, flow_execution_id, provider, destination, status, started_at) VALUES (?1, 'flow', 'node', 'execution', 'YachShare', 'share', 'running', 0)",
            (id.to_string(),),
        ).await.unwrap();
        IntentStore::new(NodeExecutionId(id), directory.path())
            .await
            .unwrap()
    }

    struct AbsentTransport {
        event: CoordinationEventId,
        submitted: std::sync::Mutex<Vec<Vec<u8>>>,
    }

    #[async_trait]
    impl SubmissionTransport for AbsentTransport {
        async fn status(&self, _: DomainId, event_id: CoordinationEventId) -> Option<SubmissionStatus> {
            assert_eq!(event_id, self.event);
            Some(SubmissionStatus::Absent)
        }

        async fn submit(&self, _: DomainId, record: SignedBody<StoryPublished>) {
            self.submitted
                .lock()
                .unwrap()
                .push(serde_json::to_vec(&record).unwrap());
        }
    }

    #[tokio::test]
    async fn absent_submission_reuses_stored_signed_bytes_without_signing() {
        use aves::coordination::PublicKey;

        let directory = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let store = test_store(&directory, id).await;
        let key = test_key(NodeExecutionId(id));
        let snapshot = publication_snapshot(PublicationAttestation::Unattested);
        let records = published_records(&snapshot).unwrap();
        let frozen = FrozenStory {
            key,
            snapshot,
            records: records.clone(),
            digest: RecordHash([7; 32]),
        };
        store
            .persist_intent(key, serde_json::to_vec(&frozen).unwrap(), &[7; 32])
            .await
            .unwrap();
        store
            .transition(SharedIntentPhase::Frozen, SharedIntentPhase::Persisted)
            .await
            .unwrap();
        store
            .transition(SharedIntentPhase::Persisted, SharedIntentPhase::WrapsStaged)
            .await
            .unwrap();
        let signed = SignedBody {
            body: StoryPublished {
                key,
                publisher: MachineId([5; 32]),
                records,
                digest: RecordHash([6; 32]),
            },
            signer: PublicKey([8; 32]),
            sig: [9; 64],
        };
        let bytes = serde_json::to_vec(&signed).unwrap();
        let event = CoordinationEventId::from_bytes([5; 32]);
        store.record_submission(event, bytes.clone()).await.unwrap();
        store
            .transition(SharedIntentPhase::WrapsStaged, SharedIntentPhase::SubmissionStarted)
            .await
            .unwrap();
        let frozen_intent = store.read_intent().await.unwrap().unwrap().frozen;
        let transport = AbsentTransport {
            event,
            submitted: std::sync::Mutex::new(Vec::new()),
        };
        let input = ReconcileInput {
            intent: store.clone(),
            frozen_intent: Some(FrozenIntent(frozen_intent)),
            chain_event_id: Some(event),
            query: query_context(),
        };
        assert_eq!(
            reconcile_submission(input, &transport).await,
            OperationStatus::Uncertain
        );
        assert_eq!(*transport.submitted.lock().unwrap(), vec![bytes.clone()]);
        assert_eq!(store.read_intent().await.unwrap().unwrap().signed_bytes, Some(bytes));
        assert_eq!(
            store.read_intent().await.unwrap().unwrap().phase,
            SharedIntentPhase::SubmissionStarted
        );
    }

    #[test]
    fn unattested_publication_records_are_included_in_ordered_story_refs() {
        let snapshot = publication_snapshot(PublicationAttestation::Unattested);
        let records = published_records(&snapshot).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].stage_number, 1);
        assert_eq!(records[0].format_version, 1);
        assert!(matches!(&records[0].attestation, RecordAttestation::Unattested));
        let incomplete = publication_snapshot(PublicationAttestation::Attested {
            report_reference: None,
            source_proof_reference: None,
            signed_bytes: None,
        });
        assert!(matches!(
            &published_records(&incomplete).unwrap()[0].attestation,
            RecordAttestation::Unattested
        ));
    }

    #[test]
    fn only_absent_submission_status_allows_resubmission() {
        assert!(submission_is_absent(&SubmissionStatus::Absent));
        assert!(!submission_is_absent(&SubmissionStatus::Pending));
    }

    #[tokio::test]
    async fn retained_envelope_resolver_returns_the_persisted_wrap() {
        let snapshot = publication_snapshot(PublicationAttestation::Unattested);
        let key = test_key(NodeExecutionId(Uuid::new_v4()));
        let story = FrozenStory {
            records: published_records(&snapshot).unwrap(),
            snapshot,
            key,
            digest: RecordHash([7; 32]),
        };
        let mut frozen = story.digest.0.to_vec();
        frozen.extend(serde_json::to_vec(&story).unwrap());
        let wrap_key = SharedWrapKey {
            publication: key,
            record_root: story.snapshot.records[0].root.hash().to_string(),
            target: MachineId([5; 32]),
            certificate_revision: 1,
        };
        let make_wrap = || SharedWrap {
            envelope_reference: b"ref".to_vec(),
            envelope_digest: vec![8; 32],
            envelope_bytes: vec![9],
        };
        let wrap = make_wrap();
        let lookup = YachShare
            .resolve_retained_envelope(&FrozenIntent(frozen), &wrap_key, Some(make_wrap()))
            .await;
        assert!(
            matches!(lookup, SharedEnvelopeLookup::Prepared { envelope_reference, envelope_digest, envelope_bytes }
            if envelope_reference == wrap.envelope_reference && envelope_digest == wrap.envelope_digest && envelope_bytes == wrap.envelope_bytes)
        );
    }

    #[tokio::test]
    async fn changed_retry_digest_conflicts_and_staged_wrap_is_reused() {
        let directory = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let store = test_store(&directory, id).await;
        let key = test_key(NodeExecutionId(id));
        store.persist_intent(key, vec![1], &[1; 32]).await.unwrap();
        store
            .transition(SharedIntentPhase::Frozen, SharedIntentPhase::Persisted)
            .await
            .unwrap();
        store
            .transition(SharedIntentPhase::Persisted, SharedIntentPhase::WrapsStaged)
            .await
            .unwrap();
        assert!(matches!(
            store.persist_intent(key, vec![1], &[2; 32]).await,
            Err(PublishingError::SharedIntentConflict)
        ));
        let wrap_key = SharedWrapKey {
            publication: key,
            record_root: "root".into(),
            target: MachineId([5; 32]),
            certificate_revision: 2,
        };
        store
            .upsert_wrap(
                &wrap_key,
                SharedWrap {
                    envelope_reference: vec![1],
                    envelope_digest: vec![2],
                    envelope_bytes: vec![3],
                },
            )
            .await
            .unwrap();
        let retried = store
            .upsert_wrap(
                &wrap_key,
                SharedWrap {
                    envelope_reference: vec![4],
                    envelope_digest: vec![5],
                    envelope_bytes: vec![6],
                },
            )
            .await
            .unwrap();
        let reused = store.read_wrap(&wrap_key).await.unwrap().unwrap();
        assert_eq!(retried.envelope_bytes, vec![3]);
        assert_eq!(reused.envelope_reference, vec![1]);
        assert_eq!(reused.envelope_digest, vec![2]);
        assert_eq!(reused.envelope_bytes, vec![3]);
    }

    fn coverage_fixture(
        machine_keys: &[[u8; 32]],
    ) -> (
        StoryPublished,
        Vec<ShareGrantChanged>,
        Vec<MemberRecord>,
        BTreeMap<UserId, MemberAuthority>,
    ) {
        use aves::coordination::{
            BlobHash, CoordinationExecutionId, CoordinationFlowId, EncKey, MachineBound, MemberIdentityProof,
            PublicKey, SignedBody,
        };
        use aves::flow::{FlowExecutionId, FlowId};

        let key = test_key(NodeExecutionId(Uuid::from_bytes([7; 16])));
        let recipient = UserId([6; 32]);
        let certificates = machine_keys
            .iter()
            .map(|seed| {
                // Machine keys must be valid Ed25519 points; derive them from seeds.
                let key = *iroh::SecretKey::from_bytes(seed).public().as_bytes();
                let machine = MachineId(key);
                MachineBound {
                    user: recipient,
                    machine,
                    machine_key: PublicKey(key),
                    sonya_key: PublicKey([8; 32]),
                    enc_key: EncKey([9; 32]),
                    enc_epoch: 1,
                }
            })
            .collect::<Vec<_>>();
        let proof = MachineBound {
            user: recipient,
            machine: certificates[0].machine,
            machine_key: certificates[0].machine_key,
            sonya_key: certificates[0].sonya_key,
            enc_key: certificates[0].enc_key,
            enc_epoch: certificates[0].enc_epoch,
        };
        let member = MemberRecord {
            member: recipient,
            status: MemberStatus::Active,
            revision: 1,
            root: PublicKey([10; 32]),
            proof: MemberIdentityProof {
                source_domain: key.domain,
                certificate: SignedBody {
                    body: proof,
                    signer: PublicKey([10; 32]),
                    sig: [0; 64],
                },
            },
        };
        let authority = MemberAuthority {
            root: PublicKey([10; 32]),
            certified_machines: certificates,
            proof_revision: 3,
            history: Vec::new(),
        };
        let record = PublishedRecordRef {
            source_flow_id: CoordinationFlowId(FlowId(Uuid::from_bytes([1; 16]))),
            source_execution_id: CoordinationExecutionId(FlowExecutionId(Uuid::from_bytes([2; 16]))),
            stage_number: 1,
            root: BlobHash([9; 32]),
            format_version: 1,
            attestation: RecordAttestation::Unattested,
            envelopes: Vec::new(),
        };
        let story = StoryPublished {
            key,
            publisher: MachineId([5; 32]),
            records: vec![record],
            digest: RecordHash([4; 32]),
        };
        let grant = ShareGrantChanged {
            domain: key.domain,
            grantor: key.origin_owner_user,
            recipient,
            scope: ShareScope::Ticket(key.source_ticket_id),
            revision: 1,
            previous_revision: 0,
            active: true,
        };
        (
            story,
            vec![grant],
            vec![member],
            BTreeMap::from([(recipient, authority)]),
        )
    }

    #[test]
    fn new_grant_to_certified_member_creates_a_coverage_target() {
        let (story, grants, members, authorities) = coverage_fixture(&[[11; 32]]);
        let targets = missing_coverage(&story, &grants, &members, &authorities, &[]).unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].recipient.user, grants[0].recipient);
    }

    #[test]
    fn newly_certified_machine_creates_a_coverage_target() {
        use aves::coordination::EnvelopeRef;
        let (mut story, grants, members, authorities) = coverage_fixture(&[[11; 32], [12; 32]]);
        let current = &authorities[&grants[0].recipient];
        let existing = &current.certified_machines[0];
        story.records[0].envelopes.push(EnvelopeRef {
            target_machine: existing.machine,
            certificate_revision: current.proof_revision,
            envelope_reference: "existing".into(),
            envelope_digest: RecordHash([2; 32]),
        });
        let targets = missing_coverage(&story, &grants, &members, &authorities, &[]).unwrap();
        assert_eq!(targets.len(), 1);
        assert_ne!(targets[0].recipient.machine, existing.machine);
    }

    #[test]
    fn revoked_grant_creates_no_coverage_target() {
        let (story, mut grants, members, authorities) = coverage_fixture(&[[11; 32]]);
        grants[0].active = false;
        assert!(
            missing_coverage(&story, &grants, &members, &authorities, &[])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn committed_envelope_creates_no_coverage_target() {
        use aves::coordination::EnvelopeRef;
        let (mut story, grants, members, authorities) = coverage_fixture(&[[11; 32]]);
        let cert = &authorities[&grants[0].recipient].certified_machines[0];
        story.records[0].envelopes.push(EnvelopeRef {
            target_machine: cert.machine,
            certificate_revision: authorities[&grants[0].recipient].proof_revision,
            envelope_reference: "existing".into(),
            envelope_digest: RecordHash([2; 32]),
        });
        assert!(
            missing_coverage(&story, &grants, &members, &authorities, &[])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn pending_submission_status_maps_to_typed_pending_coverage() {
        assert_eq!(coverage_status(SubmissionStatus::Pending), CoverageResult::Pending);
    }

    #[tokio::test]
    async fn committed_coverage_enumeration_excludes_uncommitted_intents() {
        let directory = tempfile::tempdir().unwrap();
        let committed_id = Uuid::new_v4();
        let committed = test_store(&directory, committed_id).await;
        let committed_key = test_key(NodeExecutionId(committed_id));
        committed
            .persist_intent(committed_key, vec![1], &[1; 32])
            .await
            .unwrap();
        committed
            .transition(SharedIntentPhase::Frozen, SharedIntentPhase::Persisted)
            .await
            .unwrap();
        committed
            .transition(SharedIntentPhase::Persisted, SharedIntentPhase::WrapsStaged)
            .await
            .unwrap();
        committed
            .record_submission(CoordinationEventId::from_bytes([5; 32]), vec![7])
            .await
            .unwrap();
        committed
            .transition(SharedIntentPhase::WrapsStaged, SharedIntentPhase::SubmissionStarted)
            .await
            .unwrap();
        committed
            .transition(SharedIntentPhase::SubmissionStarted, SharedIntentPhase::Committed)
            .await
            .unwrap();

        let pending_id = Uuid::new_v4();
        let pending = test_store(&directory, pending_id).await;
        pending
            .persist_intent(test_key(NodeExecutionId(pending_id)), vec![2], &[2; 32])
            .await
            .unwrap();

        let rows = IntentStore::list_committed(directory.path(), Some(committed_key.domain))
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].provider, "YachShare");
        assert_eq!(rows[0].intent.key, committed_key);
        assert_eq!(rows[0].intent.phase, SharedIntentPhase::Committed);
    }

    #[tokio::test]
    async fn cancellation_boundary_is_before_or_after_submission_start() {
        let directory = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let store = test_store(&directory, id).await;
        let key = test_key(NodeExecutionId(id));
        store.persist_intent(key, vec![1], &[1; 32]).await.unwrap();
        store
            .transition(SharedIntentPhase::Frozen, SharedIntentPhase::CancelledBeforeSubmission)
            .await
            .unwrap();
        assert_eq!(
            store.read_intent().await.unwrap().unwrap().phase,
            SharedIntentPhase::CancelledBeforeSubmission
        );

        let another_id = Uuid::new_v4();
        let other_store = test_store(&directory, another_id).await;
        let other_key = test_key(NodeExecutionId(another_id));
        other_store
            .persist_intent(other_key, vec![1], &[1; 32])
            .await
            .unwrap();
        other_store
            .transition(SharedIntentPhase::Frozen, SharedIntentPhase::Persisted)
            .await
            .unwrap();
        other_store
            .transition(SharedIntentPhase::Persisted, SharedIntentPhase::WrapsStaged)
            .await
            .unwrap();
        other_store
            .record_submission(CoordinationEventId::from_bytes([5; 32]), vec![7])
            .await
            .unwrap();
        other_store
            .transition(SharedIntentPhase::WrapsStaged, SharedIntentPhase::SubmissionStarted)
            .await
            .unwrap();
        other_store
            .transition(
                SharedIntentPhase::SubmissionStarted,
                SharedIntentPhase::PendingUncertain,
            )
            .await
            .unwrap();
        assert_eq!(
            other_store.read_intent().await.unwrap().unwrap().phase,
            SharedIntentPhase::PendingUncertain
        );
        assert!(matches!(
            other_store
                .transition(
                    SharedIntentPhase::PendingUncertain,
                    SharedIntentPhase::CancelledBeforeSubmission
                )
                .await,
            Err(PublishingError::SharedIntentConflict)
        ));
    }

    #[tokio::test]
    async fn facts_report_unavailable_sharing_without_credentials() {
        let inputs = FactInputs {
            credentials: vec![],
            granted: vec![],
        };
        assert_eq!(
            YachShare.facts(&json!({}), &inputs, &query_context()).await,
            (CredentialFact::NotRequired, Some(UnavailableReason::SharingNotEnabled))
        );
    }

    #[tokio::test]
    async fn push_fails_without_sharing() {
        let (_sender, cancel) = watch::channel(false);
        let directory = tempfile::tempdir().unwrap();
        let operation_id = NodeExecutionId(Uuid::new_v4());
        let context = PushContext {
            operation_id,
            publication: super::super::PublicationContext {
                ticket_id: crate::ticket::TicketId("ticket".into()),
                project_id: crate::ticket::ProjectId("project".into()),
                flow_id: aves::flow::FlowId(Uuid::new_v4()),
                execution_id: aves::flow::FlowExecutionId(Uuid::new_v4()),
                execution_root: PathBuf::new(),
            },
            project: crate::project::unavailable_test_service(),
            query: query_context(),
            intent: crate::publishing::operations::IntentStore::new(operation_id, directory.path())
                .await
                .unwrap(),
            repository_path: PathBuf::new(),
            credentials: publishing_credentials_test_service(vec![]),
            signing: None,
            cancel,
        };
        let pusher = ConfiguredYachShare {
            config: YachShareConfig {
                story_scope: StoryScope::Ticket,
            },
        };
        assert_eq!(ConfiguredPusher::provider(&pusher), "YachShare");
        assert_eq!(pusher.destination(), ProviderName::YachShare.stable_name());
        assert!(pusher.credential().is_none());
        let outcome = pusher.push(context).await;
        assert_eq!(outcome.status, OperationStatus::Failed);
        assert_eq!(
            outcome.result.items,
            vec![ItemResult {
                item: ProviderName::YachShare.stable_name().to_owned(),
                category: ItemCategory::Unavailable,
                object_id: None,
                summary: Some(ItemSummary::ServiceUnavailable),
            }]
        );
    }
}
