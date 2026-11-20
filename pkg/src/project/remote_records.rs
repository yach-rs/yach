//! Controller-side reads of delegation-authorized execution records.

use std::future::Future;
use std::path::Path;

use crate::publishing::{PublishingSharedRecordsService, ReadSharedEnvelopeInput, SharedEnvelopeLookup};
use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::coordination::messages::{
    GetMemberAuthorityInput, GetPublicationInput, ListEnvelopeAdditionsInput, ListMembersInput, ListPublicationsInput,
    ListShareGrantsInput, dispatch_get_member_authority, dispatch_get_publication, dispatch_list_envelope_additions,
    dispatch_list_members, dispatch_list_publications, dispatch_list_share_grants,
};
use aves::coordination::{
    BlobHash, DomainId, MachineId, MemberAuthority, MemberStatus, PublicationEnvelopeRef, PublicationRecord,
    ScopedPublicationKey, ShareGrantChanged, ShareScope, UserId,
};
use aves::flow::{FlowExecutionId, FlowId};
use aves::machine::messages::{
    FetchContentFromPeerInput, ReadMachineStatusInput, UnpinContentInput, dispatch_fetch_content_from_peer,
    dispatch_read_machine_status, dispatch_unpin_content,
};
use aves::machine::{ContentEnvelope, ContentPeer, ContentRoot};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;

use super::delegation::client::{DelegationClientError, DelegationPeer};
use super::delegation::{authorize_record_reader, authorized_executors};
use super::messages::{
    DelegatedExecutionRecordOpenedOutput, DelegatedExecutionRecordsListedOutput, ListDelegatedExecutionRecordsInput,
    OpenDelegatedExecutionRecordInput,
};
use super::records::{
    DelegatedExecutionRecord, DelegatedRecordDescriptor, ExecutionDisposition, SharedStory, SharedStoryDescriptor,
};
use super::types::ProjectError;
use super::workspace::{JobRecordStore, PublishedRecord, RecordColumns, RecordReadContext, WorkspaceError};
use crate::utils::database::open_local_db;

const MAX_PAGES: usize = 64;
const VALIDATE_BINDING_SQL: &str = include_str!("queries/validate_shared_collective.sql");

/// Require a local enabled binding for the requested collective.
pub(super) async fn validate_shared_binding(config_dir: &Path, domain: DomainId) -> Result<(), ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let domain = serde_json::to_string(&domain)?;
    let mut rows = connection
        .query(VALIDATE_BINDING_SQL, (domain.as_str(),))
        .await?;
    rows.next()
        .await?
        .ok_or(ProjectError::SharedRecordPending)?;
    Ok(())
}

/// Machine authority and active grant proven from the committed collective projection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SharedRecordAuthority {
    pub machine: MachineId,
    pub certificate_revision: i64,
    pub recipient: UserId,
}

/// Rechecks membership, machine certification and the grantor-scoped grant on the collective chain.
pub(super) async fn authorize_shared_record_reader(
    context: &BusRpcContext,
    domain: DomainId,
    key: ScopedPublicationKey,
    requester: &MachineIssuerId,
) -> Result<SharedRecordAuthority, ProjectError> {
    let members = dispatch_list_members(context, ListMembersInput { domain })
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .records;
    let machine_bytes =
        gix::ObjectId::from_hex(requester.to_string().as_bytes()).map_err(|_| ProjectError::PeerIdentityMismatch)?;
    let machine = MachineId(
        machine_bytes
            .as_bytes()
            .try_into()
            .map_err(|_| ProjectError::PeerIdentityMismatch)?,
    );
    let publication = dispatch_get_publication(context, GetPublicationInput { domain, key })
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .record;
    if publication
        .as_ref()
        .is_some_and(|record| record.publication.publisher == machine)
        && let Some(authority) = dispatch_get_member_authority(
            context,
            GetMemberAuthorityInput {
                domain,
                member: key.origin_owner_user,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .authority
        && authority
            .certified_machines
            .iter()
            .any(|certificate| certificate.machine == machine)
    {
        let certificate_revision =
            i64::try_from(authority.proof_revision).map_err(|_| ProjectError::SharedRecordNotAuthorized)?;
        return Ok(SharedRecordAuthority {
            machine,
            certificate_revision,
            recipient: key.origin_owner_user,
        });
    }
    for member in members
        .into_iter()
        .filter(|member| member.status == MemberStatus::Active)
    {
        let authority = dispatch_get_member_authority(
            context,
            GetMemberAuthorityInput {
                domain,
                member: member.member,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .authority;
        let Some(authority) = authority else { continue };
        let Some(certificate_revision) = current_machine_revision(&authority, machine)? else {
            continue;
        };
        let grants = dispatch_list_share_grants(
            context,
            ListShareGrantsInput {
                domain,
                scope: None,
                recipient: Some(member.member),
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .records;
        if grants.iter().any(|grant: &ShareGrantChanged| {
            grant.active
                && grant.grantor == key.origin_owner_user
                && grant.recipient == member.member
                && grant_covers(grant.scope, key)
        }) {
            return Ok(SharedRecordAuthority {
                machine,
                certificate_revision,
                recipient: member.member,
            });
        }
    }
    Err(ProjectError::SharedRecordNotAuthorized)
}

fn current_machine_revision(authority: &MemberAuthority, machine: MachineId) -> Result<Option<i64>, ProjectError> {
    if !authority
        .certified_machines
        .iter()
        .any(|certificate| certificate.machine == machine)
    {
        return Ok(None);
    }
    i64::try_from(authority.proof_revision)
        .map(Some)
        .map_err(|_| ProjectError::SharedRecordPending)
}

/// Lists only committed publications covered by a current member grant.
pub(super) async fn list_shared_stories(
    context: &BusRpcContext,
    domain: DomainId,
    requester: &MachineIssuerId,
) -> Result<Vec<SharedStory>, ProjectError> {
    let publications = dispatch_list_publications(context, ListPublicationsInput { domain })
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .records;
    let mut stories = Vec::new();
    for publication in publications {
        let key = publication.publication.key;
        match authorize_shared_record_reader(context, domain, key, requester).await {
            Ok(_) => stories.push(SharedStory { publication }),
            Err(ProjectError::SharedRecordNotAuthorized) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(stories)
}

/// Resolves the current committed envelope reference for one exact story record and member machine.
pub(super) async fn committed_recipient_envelope(
    context: &BusRpcContext,
    domain: DomainId,
    key: ScopedPublicationKey,
    root: BlobHash,
    requester: &MachineIssuerId,
) -> Result<(PublicationEnvelopeRef, SharedRecordAuthority), ProjectError> {
    let authority = authorize_shared_record_reader(context, domain, key, requester).await?;
    let publication = dispatch_get_publication(context, GetPublicationInput { domain, key })
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .record
        .ok_or(ProjectError::SharedRecordPending)?;
    let selected_record = publication
        .publication
        .records
        .iter()
        .find(|record| record.root == root)
        .ok_or(ProjectError::SharedRecordPending)?;
    let matching = selected_record
        .envelopes
        .iter()
        .find(|envelope| {
            envelope.target_machine == authority.machine
                && i64::try_from(envelope.certificate_revision).ok() == Some(authority.certificate_revision)
        })
        .map(|envelope| PublicationEnvelopeRef {
            record_root: selected_record.root,
            recipient: authority.recipient,
            target_machine: envelope.target_machine,
            certificate_revision: envelope.certificate_revision,
            envelope_ref: envelope.envelope_reference.clone(),
            envelope_digest: envelope.envelope_digest,
        });
    if let Some(envelope) = matching {
        return Ok((envelope, authority));
    }
    let additions = dispatch_list_envelope_additions(context, ListEnvelopeAdditionsInput { domain, key })
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .records;
    additions
        .into_iter()
        .map(|addition| addition.envelope)
        .find(|envelope| {
            envelope.record_root == root
                && envelope.recipient == authority.recipient
                && envelope.target_machine == authority.machine
                && i64::try_from(envelope.certificate_revision).ok() == Some(authority.certificate_revision)
        })
        .map(|envelope| (envelope, authority))
        .ok_or(ProjectError::SharedRecordPending)
}

/// Opens one committed story by its owner-qualified publication identity.
pub(super) async fn open_shared_story(
    context: &BusRpcContext,
    key: ScopedPublicationKey,
    requester: &MachineIssuerId,
) -> Result<SharedStoryDescriptor, ProjectError> {
    let authority = authorize_shared_record_reader(context, key.domain, key, requester).await?;
    let record = require_committed_publication(
        dispatch_get_publication(
            context,
            GetPublicationInput {
                domain: key.domain,
                key,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .record,
    )?;
    if record.publication.key != key {
        return Err(ProjectError::SharedRecordMismatch);
    }
    let additions = dispatch_list_envelope_additions(
        context,
        ListEnvelopeAdditionsInput {
            domain: key.domain,
            key,
        },
    )
    .await
    .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
    .records;
    let envelope_additions = additions
        .into_iter()
        .filter(|addition| {
            addition.key == key
                && addition.envelope.recipient == authority.recipient
                && addition.envelope.target_machine == authority.machine
                && i64::try_from(addition.envelope.certificate_revision).ok() == Some(authority.certificate_revision)
        })
        .map(|addition| addition.envelope)
        .collect();
    if authorize_shared_record_reader(context, key.domain, key, requester).await? != authority {
        return Err(ProjectError::SharedRecordNotAuthorized);
    }
    Ok(SharedStoryDescriptor {
        publication: record.publication,
        committed_height: record.height,
        certificate_revision: u64::try_from(authority.certificate_revision)
            .map_err(|_| ProjectError::SharedRecordPending)?,
        envelope_additions,
    })
}

/// Prepared envelope fields served to a recipient; the reference and digest name the envelope the bytes must match.
pub(super) struct SharedRecipientEnvelope {
    pub(super) envelope_reference: Vec<u8>,
    pub(super) envelope_digest: Vec<u8>,
    pub(super) envelope_bytes: Vec<u8>,
}

/// Returns envelope bytes only when committed metadata exactly matches the prepared producer slot.
pub(super) async fn read_shared_recipient_envelope(
    context: &BusRpcContext,
    publishing: &ServiceReader<dyn PublishingSharedRecordsService>,
    key: ScopedPublicationKey,
    record_root: BlobHash,
    requester: &MachineIssuerId,
) -> Result<SharedRecipientEnvelope, ProjectError> {
    let (committed, authority) = committed_recipient_envelope(context, key.domain, key, record_root, requester).await?;
    let service = publishing.get().ok_or(ProjectError::SharedRecordPending)?;
    let record_root_text = blake3::Hash::from_bytes(record_root.0).to_hex().to_string();
    let prepared = service
        .read_shared_envelope(ReadSharedEnvelopeInput {
            key,
            record_root: record_root_text,
            target_machine: authority.machine,
            certificate_revision: authority.certificate_revision,
        })
        .await
        .map_err(|error| ProjectError::SharingPublishing(Box::new(error)))?
        .lookup;
    let result = validate_prepared_envelope(&committed, prepared)?;
    let current = authorize_shared_record_reader(context, key.domain, key, requester).await?;
    if current != authority {
        return Err(ProjectError::SharedRecordNotAuthorized);
    }
    Ok(result)
}

fn require_committed_publication(record: Option<PublicationRecord>) -> Result<PublicationRecord, ProjectError> {
    record.ok_or(ProjectError::SharedRecordPending)
}

fn validate_prepared_envelope(
    committed: &PublicationEnvelopeRef,
    lookup: SharedEnvelopeLookup,
) -> Result<SharedRecipientEnvelope, ProjectError> {
    match lookup {
        SharedEnvelopeLookup::Missing | SharedEnvelopeLookup::Pending => Err(ProjectError::SharedRecordPending),
        SharedEnvelopeLookup::Prepared {
            envelope_reference,
            envelope_digest,
            envelope_bytes,
        } => {
            if committed.envelope_ref.as_bytes() != envelope_reference.as_slice()
                || committed.envelope_digest.0.as_slice() != envelope_digest.as_slice()
            {
                return Err(ProjectError::SharedRecordMismatch);
            }
            Ok(SharedRecipientEnvelope {
                envelope_reference,
                envelope_digest,
                envelope_bytes,
            })
        }
    }
}

fn grant_covers(scope: ShareScope, key: ScopedPublicationKey) -> bool {
    match scope {
        ShareScope::Ticket(ticket_id) => ticket_id == key.source_ticket_id,
        ShareScope::Project(project_id) => project_id == key.source_project_id,
    }
}

#[cfg(test)]
mod shared_serving_tests {
    use super::{
        current_machine_revision, require_committed_publication, validate_prepared_envelope, validate_shared_binding,
    };
    use crate::publishing::SharedEnvelopeLookup;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use aves::coordination::{DomainId, MachineId, PublicationEnvelopeRef, RecordHash, UserId};
    use aves::utils::database::connect_database;

    #[tokio::test]
    async fn shared_binding_is_resolved_by_collective_not_project_alias() {
        let directory = tempfile::TempDir::new().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let domain = DomainId([1; 32]);
        let domain_text = serde_json::to_string(&domain).unwrap();
        let owner_text = serde_json::to_string(&UserId([2; 32])).unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('producer', 'Producer', 1)",
                (),
            )
            .await
            .unwrap();
        connection.execute(
            "INSERT INTO project_collective_bindings (project_id, collective_domain_id, owner_user_id, genesis_fingerprint, enabled_state) VALUES ('producer', ?1, ?2, 'fixture', 'enabled')",
            (domain_text.as_str(), owner_text.as_str()),
        ).await.unwrap();
        assert!(
            validate_shared_binding(directory.path(), domain)
                .await
                .is_ok()
        );
        assert!(
            validate_shared_binding(directory.path(), DomainId([3; 32]))
                .await
                .is_err()
        );
    }

    #[test]
    fn uncommitted_publication_is_pending() {
        assert!(matches!(
            require_committed_publication(None),
            Err(crate::project::ProjectError::SharedRecordPending)
        ));
    }

    #[test]
    fn serving_uses_authority_proof_revision_not_encryption_epoch() {
        use aves::coordination::{EncKey, MachineBound, MemberAuthority, PublicKey};

        let machine = MachineId([3; 32]);
        let key = PublicKey([4; 32]);
        let authority = MemberAuthority {
            root: key,
            certified_machines: vec![MachineBound {
                user: UserId([2; 32]),
                machine,
                machine_key: key,
                sonya_key: key,
                enc_key: EncKey([5; 32]),
                enc_epoch: 1,
            }],
            proof_revision: 8,
            history: Vec::new(),
        };
        assert_eq!(current_machine_revision(&authority, machine).unwrap(), Some(8));
        assert_eq!(current_machine_revision(&authority, MachineId([9; 32])).unwrap(), None);
    }

    #[test]
    fn mismatched_prepared_digest_is_refused() {
        let committed = PublicationEnvelopeRef {
            record_root: aves::coordination::BlobHash([1; 32]),
            recipient: UserId([2; 32]),
            target_machine: MachineId([3; 32]),
            certificate_revision: 4,
            envelope_ref: "reference".to_owned(),
            envelope_digest: RecordHash([5; 32]),
        };
        assert!(matches!(
            validate_prepared_envelope(
                &committed,
                SharedEnvelopeLookup::Prepared {
                    envelope_reference: b"reference".to_vec(),
                    envelope_digest: vec![9; 32],
                    envelope_bytes: vec![7],
                }
            ),
            Err(crate::project::ProjectError::SharedRecordMismatch),
        ));
        assert!(matches!(
            validate_prepared_envelope(&committed, SharedEnvelopeLookup::Pending),
            Err(crate::project::ProjectError::SharedRecordPending),
        ));
    }
}

/// Typed remote Project calls, allowing isolated controller fixtures.
pub(super) trait RemoteRecordsPeer: Sync {
    fn list(
        &self,
        target: MachineIssuerId,
        input: ListDelegatedExecutionRecordsInput,
    ) -> impl Future<Output = Result<DelegatedExecutionRecordsListedOutput, DelegationClientError>> + Send;
    fn open(
        &self,
        target: MachineIssuerId,
        input: OpenDelegatedExecutionRecordInput,
    ) -> impl Future<Output = Result<DelegatedExecutionRecordOpenedOutput, DelegationClientError>> + Send;
}

impl RemoteRecordsPeer for DelegationPeer {
    async fn list(
        &self,
        target: MachineIssuerId,
        input: ListDelegatedExecutionRecordsInput,
    ) -> Result<DelegatedExecutionRecordsListedOutput, DelegationClientError> {
        self.call(target, "listDelegatedExecutionRecords", input)
            .await
    }

    async fn open(
        &self,
        target: MachineIssuerId,
        input: OpenDelegatedExecutionRecordInput,
    ) -> Result<DelegatedExecutionRecordOpenedOutput, DelegationClientError> {
        self.call(target, "openDelegatedExecutionRecord", input)
            .await
    }
}

/// A remote record and the executor that holds its immutable ciphertext.
pub(super) struct RemoteRecordRow {
    pub(super) executor: MachineIssuerId,
    pub(super) record: DelegatedExecutionRecord,
}

/// An executor whose record list could not be read.
pub(super) struct UnavailablePeer {
    pub(super) executor: MachineIssuerId,
}

async fn requester(context: &BusRpcContext) -> Result<MachineIssuerId, ProjectError> {
    Ok(dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::TaskDataInvalid)?
        .status
        .transport_identity)
}

/// Lists only records for which the local delegation journal grants access.
pub(super) async fn list_remote<P: RemoteRecordsPeer>(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&P>,
    project_id: &str,
) -> Result<(Vec<RemoteRecordRow>, Vec<UnavailablePeer>, bool), ProjectError> {
    let requester = requester(context).await?;
    list_for_requester(config_dir, peer, project_id, &requester).await
}

pub(super) async fn list_for_requester<P: RemoteRecordsPeer>(
    config_dir: &Path,
    peer: Option<&P>,
    project_id: &str,
    requester: &MachineIssuerId,
) -> Result<(Vec<RemoteRecordRow>, Vec<UnavailablePeer>, bool), ProjectError> {
    let executors = authorized_executors(config_dir, project_id, requester)
        .await
        .map_err(|_| ProjectError::TaskDataInvalid)?;
    let mut records = Vec::new();
    let mut unavailable = Vec::new();
    let mut truncated = false;
    for executor in executors {
        let Some(peer) = peer else {
            unavailable.push(UnavailablePeer { executor });
            continue;
        };
        let mut offset = 0;
        for page in 0..MAX_PAGES {
            let result = peer
                .list(
                    executor.clone(),
                    ListDelegatedExecutionRecordsInput {
                        project_id: project_id.to_owned(),
                        requester: requester.clone(),
                        offset,
                    },
                )
                .await;
            let output = match result {
                Ok(output) => output,
                Err(_) => {
                    unavailable.push(UnavailablePeer {
                        executor: executor.clone(),
                    });
                    break;
                }
            };
            for record in output.records {
                let grant = authorize_record_reader(config_dir, project_id, record.execution_id, requester)
                    .await
                    .map_err(|_| ProjectError::TaskDataInvalid)?;
                if record.project_id != project_id || grant.executor != executor || &grant.controller != requester {
                    return Err(ProjectError::TaskDataInvalid);
                }
                if !record_available(record.disposition, record.retention_deadline)? {
                    continue;
                }
                records.push(RemoteRecordRow {
                    executor: executor.clone(),
                    record,
                });
            }
            match output.next_offset {
                None => break,
                Some(next) if next <= offset => {
                    unavailable.push(UnavailablePeer {
                        executor: executor.clone(),
                    });
                    break;
                }
                Some(_) if page + 1 == MAX_PAGES => {
                    truncated = true;
                    break;
                }
                Some(next) => offset = next,
            }
        }
    }
    Ok((records, unavailable, truncated))
}

/// Fetches an authorized remote publication and uses the local validated record reader.
pub(super) async fn open_remote<P: RemoteRecordsPeer>(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&P>,
    project_id: &str,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
) -> Result<RecordColumns, ProjectError> {
    let peer = peer.ok_or_else(|| {
        WorkspaceError::RecordUnavailable(Box::new(std::io::Error::other(
            crate::application_ui::labels::project::DELEGATION_REMOTE_UNAVAILABLE,
        )))
    })?;
    let requester = requester(context).await?;
    open_for_requester(config_dir, context, peer, project_id, flow_id, execution_id, &requester).await
}

pub(super) async fn open_for_requester<P: RemoteRecordsPeer>(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: &P,
    project_id: &str,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    requester: &MachineIssuerId,
) -> Result<RecordColumns, ProjectError> {
    let grant = authorize_record_reader(config_dir, project_id, execution_id, requester)
        .await
        .map_err(|_| ProjectError::NotFound)?;
    let output = peer
        .open(
            grant.executor.clone(),
            OpenDelegatedExecutionRecordInput {
                project_id: project_id.to_owned(),
                flow_id,
                execution_id,
                requester: requester.clone(),
            },
        )
        .await
        .map_err(|error| WorkspaceError::RecordUnavailable(Box::new(error)))?;
    let record = output.record;
    if record.project_id != project_id
        || record.flow_id != flow_id
        || record.execution_id != execution_id
        || !record.complete
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    if !record_available(record.disposition, record.retention_deadline)? {
        return Err(WorkspaceError::RecordExpired.into());
    }
    let descriptor = record.descriptor.ok_or(ProjectError::NotFound)?;
    let result = fetch_columns(
        config_dir,
        context,
        &grant.executor,
        RemoteColumns {
            descriptor,
            additional_envelopes: output.additional_envelopes,
            retention_deadline: record.retention_deadline,
            flow_id,
            execution_id,
        },
    )
    .await;
    let current = authorize_record_reader(config_dir, project_id, execution_id, requester)
        .await
        .map_err(|_| ProjectError::NotFound)?;
    if current != grant {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    result
}

fn record_available(disposition: Option<ExecutionDisposition>, deadline: Option<i64>) -> Result<bool, ProjectError> {
    if matches!(disposition, Some(ExecutionDisposition::Discarded)) && deadline.is_none() {
        return Err(ProjectError::TaskDataInvalid);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| ProjectError::TaskDataInvalid)?
        .as_secs();
    Ok(!deadline.is_some_and(|value| value < 0 || now >= value as u64))
}

pub(super) struct RemoteColumns {
    pub(super) descriptor: DelegatedRecordDescriptor,
    pub(super) additional_envelopes: Vec<ContentEnvelope>,
    pub(super) retention_deadline: Option<i64>,
    pub(super) flow_id: FlowId,
    pub(super) execution_id: FlowExecutionId,
}

/// Fetches and verifies ciphertext before decrypting it in the existing confined reader.
pub(super) async fn fetch_columns(
    config_dir: &Path,
    context: &BusRpcContext,
    executor: &MachineIssuerId,
    columns: RemoteColumns,
) -> Result<RecordColumns, ProjectError> {
    let RemoteColumns {
        descriptor,
        additional_envelopes,
        retention_deadline,
        flow_id,
        execution_id,
    } = columns;
    if let Some(deadline) = retention_deadline {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ProjectError::TaskDataInvalid)?
            .as_secs();
        if deadline < 0 || now >= deadline as u64 {
            return Err(WorkspaceError::RecordExpired.into());
        }
    }
    let ContentRoot::Raw(hash) = descriptor.root else {
        return Err(ProjectError::TaskDataInvalid);
    };
    if descriptor.execution_id != execution_id
        || descriptor.envelopes.is_empty()
        || descriptor
            .envelopes
            .iter()
            .chain(&additional_envelopes)
            .any(|envelope| envelope.ciphertext_hash.0 != hash)
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let address = executor
        .to_string()
        .parse()
        .map_err(|_| ProjectError::PeerIdentityMismatch)?;
    let tag = ["yach-record-recv-", &uuid::Uuid::new_v4().to_string()].concat();
    let fetched = dispatch_fetch_content_from_peer(
        context,
        FetchContentFromPeerInput {
            peer: ContentPeer(address),
            tag: tag.clone(),
            root: descriptor.root,
        },
    )
    .await
    .map_err(|error| WorkspaceError::RecordUnavailable(Box::new(error)))?;
    let result = if fetched.root != descriptor.root {
        Err(WorkspaceError::JobRecordDescriptorMismatch)
    } else {
        let mut envelopes = descriptor.envelopes;
        envelopes.extend(additional_envelopes);
        let published = PublishedRecord {
            root: descriptor.root,
            execution_id,
            format_version: descriptor.format_version,
            envelopes,
        };
        JobRecordStore::new(config_dir)
            .read_remote_columns(
                context,
                published,
                retention_deadline,
                RecordReadContext::Attempt,
                flow_id,
                execution_id,
            )
            .await
    };
    dispatch_unpin_content(context, UnpinContentInput { tag })
        .await
        .map_err(|error| WorkspaceError::RecordUnavailable(Box::new(error)))?;
    Ok(result?)
}

#[cfg(test)]
mod retention_tests {
    use super::record_available;
    use crate::project::records::ExecutionDisposition;

    #[test]
    fn discarded_remote_records_require_the_original_unexpired_deadline() {
        assert!(record_available(Some(ExecutionDisposition::Discarded), None).is_err());
        assert!(!record_available(Some(ExecutionDisposition::Discarded), Some(0)).unwrap());
        assert!(record_available(Some(ExecutionDisposition::Accepted), None).unwrap());
        assert!(record_available(Some(ExecutionDisposition::Discarded), Some(i64::MAX)).unwrap());
    }
}
