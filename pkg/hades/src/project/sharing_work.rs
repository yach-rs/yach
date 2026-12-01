use super::delegation::client::DelegationPeer;
use super::messages::PROJECT_REQUEST_PAYLOAD_OPERATIONS;
use super::messages::ProjectBroadcast;
use super::sharing_recovery::{
    AUTHORITY_SUBMISSION_PREPARE_SQL, AUTHORITY_SUBMISSION_READ_SQL, AUTHORITY_SUBMISSION_SIGNED_SQL,
    AUTHORITY_SUBMISSION_STATUS_SQL, ENABLE_COLLECTIVE_BINDING_SQL, INSERT_COLLECTIVE_BINDING_SQL,
    LIST_ENABLED_COLLECTIVE_BINDINGS_SQL, READ_COLLECTIVE_BINDING_SQL, RESUME_COLLECTIVE_BINDING_SQL,
};
use super::types::{ProjectError, ProjectSharingState};
use super::types::{SharingDecisionEvidence, SharingInvitationResponse};
use crate::enclave::ReadSonyaPublicKeyInput;
use crate::enclave::{
    EnclaveError, EnclaveManagementService, EnclaveRootSigningService, RootRecord, SignRootRecordInput,
};
use crate::ticket::{GetTicketInput, ProjectId, TicketId, dispatch_get_ticket};
use crate::user::{
    GetUserPublicIdentityInput, PersonalChainState, ReadPersonalChainStateInput, dispatch_get_user_public_identity,
    dispatch_read_personal_chain_state,
};
use crate::utils::database::open_local_db;
use aves::auth::{AuthSudoService, MachineIssuerId, QualifiedOperation};
use aves::bus::BusRpcContext;
use aves::coordination::ScopedPublicationKey;
use aves::coordination::messages::{
    BindMachineInput, GenesisInput, GetMemberAuthorityInput, GetSubmissionStatusInput, ListEnvelopeAdditionsInput,
    ListMembersInput, ListPublicationsInput, ListShareGrantsInput, RegisterCollectiveOwnerInput, RegisterMachineInput,
    RegisterUserInput, RotateUserRootKeyInput, SignMachineRecordInput, StartServerInput, SubmissionStatus,
    SubmitMemberAuthorityUpdatedInput, SubmitShareGrantChangedInput, UnbindMachineInput, dispatch_bind_machine,
    dispatch_genesis, dispatch_get_member_authority, dispatch_get_submission_status, dispatch_list_envelope_additions,
    dispatch_list_members, dispatch_list_publications, dispatch_list_share_grants, dispatch_register_collective_owner,
    dispatch_register_machine, dispatch_register_user, dispatch_rotate_user_root_key, dispatch_start_server,
    dispatch_submit_member_authority_updated, dispatch_submit_share_grant_changed, dispatch_unbind_machine,
};
use aves::coordination::{
    AUTHORITY_RULES_VERSION, ChainKind, ChainPolicyChanged, CoordinationEventId, CoordinationSigningService, DomainId,
    EncKey, GenesisDescriptor, GenesisFingerprint, Invitation, MachineBound, MachineId, MachineRegistered,
    MachineUnbound, MemberAuthorityUpdated, MemberIdentityProof, MemberPowerChanged, MemberRecord, MemberRemoved,
    MemberStatus, MembershipDecision, OwnerRegistration, PublicKey, ShareGrantChanged, ShareScope, SharingNoticeKey,
    SignableMachineRecord, SignedBody, SourceProof, UserId, UserRegistered, UserRootRotated,
};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::mpsc;
use uuid::Uuid;

#[derive(Serialize)]
enum PersonalAuthorityEvent<'a> {
    MachineBound(&'a SignedBody<MachineBound>),
    MachineUnbound(&'a SignedBody<MachineUnbound>),
    UserRootRotated(&'a SignedBody<UserRootRotated>),
}

pub(super) fn authority_set_id(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

pub(super) fn coordination_id_hex(bytes: &[u8; 32]) -> String {
    blake3::Hash::from_bytes(*bytes).to_hex().to_string()
}

/// Inverse of `coordination_id_hex` for stored event identities.
pub(super) fn coordination_event_id_from_hex(text: &str) -> Option<CoordinationEventId> {
    blake3::Hash::from_hex(text)
        .ok()
        .map(|hash| CoordinationEventId::from_bytes(*hash.as_bytes()))
}

struct PersonalAuthorityProofSubmission<'a> {
    config_dir: &'a Path,
    context: &'a BusRpcContext,
    source_domain: DomainId,
    member: UserId,
    proof_set: &'a [u8],
    proof_set_id: &'a str,
    proof: &'a SourceProof,
    hosted: bool,
}

pub(super) struct SharingDecisionWork {
    pub(super) config_dir: PathBuf,
    pub(super) context: BusRpcContext,
    pub(super) machine_signer: Option<ServiceReader<dyn CoordinationSigningService>>,
    pub(super) auth: Option<Arc<dyn AuthSudoService>>,
    pub(super) descriptors: Option<Vec<QualifiedOperation>>,
    pub(super) broadcasts: mpsc::Sender<ProjectBroadcast>,
    pub(super) owner_peer: MachineIssuerId,
    pub(super) evidence: SharingDecisionEvidence,
}

pub(super) struct SharingInvitationResponseWork {
    pub(super) config_dir: PathBuf,
    pub(super) context: BusRpcContext,
    pub(super) machine_signer: Option<ServiceReader<dyn CoordinationSigningService>>,
    pub(super) enclave_reader: Option<ServiceReader<dyn EnclaveManagementService>>,
    pub(super) peer: Option<DelegationPeer>,
    pub(super) issuer: MachineIssuerId,
    pub(super) notice_key: SharingNoticeKey,
    pub(super) expected_revision: i64,
    pub(super) response: SharingInvitationResponse,
}

pub(super) struct SharingInvitationKeyText {
    pub(super) collective_domain: String,
    pub(super) invitation_id: String,
    pub(super) target_user_text: String,
}

impl SharingInvitationKeyText {
    pub(super) fn new(key: SharingNoticeKey) -> Result<Self, ProjectError> {
        Ok(Self {
            collective_domain: serde_json::to_string(&key.collective_domain)?,
            invitation_id: serde_json::to_string(&key.invitation)?,
            target_user_text: serde_json::to_string(&key.target_user)?,
        })
    }
}

pub(super) struct SharingInvitationRow {
    pub(super) owner_peer: MachineIssuerId,
    pub(super) source_proof: MemberIdentityProof,
    pub(super) invitation: SignedBody<Invitation>,
    pub(super) current_revision: i64,
    pub(super) current_state: String,
}

async fn submit_personal_authority_proof(submission: PersonalAuthorityProofSubmission<'_>) -> Result<(), ProjectError> {
    let PersonalAuthorityProofSubmission {
        config_dir,
        context,
        source_domain,
        member,
        proof_set,
        proof_set_id,
        proof,
        hosted,
    } = submission;
    // The event id names the tagged transaction; the saved bytes are the bare record that submission and recovery decode.
    let (kind, transaction, record_bytes) = match proof {
        SourceProof::MachineBound(signed) => (
            "personal_machine_bound",
            serde_json::to_vec(&PersonalAuthorityEvent::MachineBound(signed))?,
            serde_json::to_vec(signed)?,
        ),
        SourceProof::MachineUnbound(signed) => (
            "personal_machine_unbound",
            serde_json::to_vec(&PersonalAuthorityEvent::MachineUnbound(signed))?,
            serde_json::to_vec(signed)?,
        ),
        SourceProof::UserRootRotated(signed) => (
            "personal_user_root_rotated",
            serde_json::to_vec(&PersonalAuthorityEvent::UserRootRotated(signed))?,
            serde_json::to_vec(signed)?,
        ),
    };
    let event_id = CoordinationEventId::from_bytes(Sha256::digest(&transaction).into());
    let source_domain_text = serde_json::to_string(&source_domain)?;
    let target_domain_text = source_domain_text.clone();
    let member_text = serde_json::to_string(&member)?;
    let event_id_text = coordination_id_hex(event_id.as_bytes());
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(
            AUTHORITY_SUBMISSION_PREPARE_SQL,
            (
                kind,
                source_domain_text.as_str(),
                member_text.as_str(),
                proof_set,
                proof_set_id,
                target_domain_text.as_str(),
            ),
        )
        .await?;
    let mut rows = connection
        .query(
            AUTHORITY_SUBMISSION_READ_SQL,
            (
                kind,
                source_domain_text.as_str(),
                member_text.as_str(),
                proof_set_id,
                target_domain_text.as_str(),
            ),
        )
        .await?;
    let row = rows.next().await?.ok_or(ProjectError::SharingPending)?;
    if row.get::<Vec<u8>>(0)? != proof_set {
        return Err(ProjectError::SharingPending);
    }
    let saved = row.get::<Option<Vec<u8>>>(1)?;
    let saved_event = row.get::<Option<String>>(2)?;
    drop(rows);
    match (saved, saved_event) {
        (Some(saved), Some(saved_event)) if saved == record_bytes && saved_event == event_id_text => {}
        (None, None) => {
            connection
                .execute(
                    AUTHORITY_SUBMISSION_SIGNED_SQL,
                    (
                        record_bytes.as_slice(),
                        event_id_text.as_str(),
                        kind,
                        source_domain_text.as_str(),
                        member_text.as_str(),
                        proof_set_id,
                        target_domain_text.as_str(),
                    ),
                )
                .await?;
        }
        _ => return Err(ProjectError::SharingPending),
    }
    drop(connection);
    if !hosted {
        let connection = connect_database(&database).await?;
        connection
            .execute(
                AUTHORITY_SUBMISSION_STATUS_SQL,
                (
                    "pending",
                    kind,
                    source_domain_text.as_str(),
                    member_text.as_str(),
                    proof_set_id,
                    target_domain_text.as_str(),
                ),
            )
            .await?;
        return Ok(());
    }
    let status = dispatch_get_submission_status(
        context,
        GetSubmissionStatusInput {
            domain: source_domain,
            event_id,
        },
    )
    .await
    .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
    .status;
    let status = if matches!(&status, SubmissionStatus::Absent) {
        match proof {
            SourceProof::MachineBound(signed) => {
                dispatch_bind_machine(
                    context,
                    BindMachineInput {
                        domain: source_domain,
                        record: signed.clone(),
                    },
                )
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
            }
            SourceProof::MachineUnbound(signed) => {
                dispatch_unbind_machine(
                    context,
                    UnbindMachineInput {
                        domain: source_domain,
                        record: signed.clone(),
                    },
                )
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
            }
            SourceProof::UserRootRotated(signed) => {
                dispatch_rotate_user_root_key(
                    context,
                    RotateUserRootKeyInput {
                        domain: source_domain,
                        record: signed.clone(),
                    },
                )
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
            }
        }
        dispatch_get_submission_status(
            context,
            GetSubmissionStatusInput {
                domain: source_domain,
                event_id,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .status
    } else {
        status
    };
    let state = match status {
        SubmissionStatus::Absent => "prepared",
        SubmissionStatus::Pending => "pending",
        SubmissionStatus::Committed { .. } => "committed",
        SubmissionStatus::Rejected { .. } => "rejected",
    };
    let connection = connect_database(&database).await?;
    connection
        .execute(
            AUTHORITY_SUBMISSION_STATUS_SQL,
            (
                state,
                kind,
                source_domain_text.as_str(),
                member_text.as_str(),
                proof_set_id,
                target_domain_text.as_str(),
            ),
        )
        .await?;
    Ok(())
}

/// Persists each collective relay before submission and resolves only the exact saved event.
pub(super) async fn submit_member_authority_proofs(
    config_dir: &Path,
    context: &BusRpcContext,
    machine_signer: Option<ServiceReader<dyn CoordinationSigningService>>,
    source_domain: DomainId,
    member: UserId,
    proofs: Vec<SourceProof>,
) -> Result<(), ProjectError> {
    if proofs.is_empty() {
        return Ok(());
    }
    let proof_bytes = serde_json::to_vec(&proofs)?;
    let proof_set_id = authority_set_id(&proof_bytes);
    let personal_hosted = match dispatch_read_personal_chain_state(context, ReadPersonalChainStateInput {}).await {
        Ok(output) => matches!(output.state, PersonalChainState::Hosted { domain, .. } if domain == source_domain),
        Err(_) => false,
    };
    for proof in &proofs {
        let individual_proof_set = serde_json::to_vec(std::slice::from_ref(proof))?;
        let individual_proof_set_id = authority_set_id(&individual_proof_set);
        submit_personal_authority_proof(PersonalAuthorityProofSubmission {
            config_dir,
            context,
            source_domain,
            member,
            proof_set: &individual_proof_set,
            proof_set_id: &individual_proof_set_id,
            proof,
            hosted: personal_hosted,
        })
        .await?;
    }
    let source_domain_text = serde_json::to_string(&source_domain)?;
    let member_text = serde_json::to_string(&member)?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LIST_ENABLED_COLLECTIVE_BINDINGS_SQL, ())
        .await?;
    let mut domains = Vec::new();
    while let Some(row) = rows.next().await? {
        domains.push(serde_json::from_str::<DomainId>(&row.get::<String>(1)?)?);
    }
    drop(rows);
    drop(connection);

    for domain in domains {
        let Some(authority) = dispatch_get_member_authority(context, GetMemberAuthorityInput { domain, member })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .authority
        else {
            continue;
        };
        let next_revision = authority
            .proof_revision
            .checked_add(1)
            .ok_or(ProjectError::SharingPending)?;
        let target_domain_text = serde_json::to_string(&domain)?;
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                AUTHORITY_SUBMISSION_PREPARE_SQL,
                (
                    "member_authority_updated",
                    source_domain_text.as_str(),
                    member_text.as_str(),
                    proof_bytes.as_slice(),
                    proof_set_id.as_str(),
                    target_domain_text.as_str(),
                ),
            )
            .await?;
        let mut rows = connection
            .query(
                AUTHORITY_SUBMISSION_READ_SQL,
                (
                    "member_authority_updated",
                    source_domain_text.as_str(),
                    member_text.as_str(),
                    proof_set_id.as_str(),
                    target_domain_text.as_str(),
                ),
            )
            .await?;
        let row = rows.next().await?.ok_or(ProjectError::SharingPending)?;
        if row.get::<Vec<u8>>(0)? != proof_bytes {
            return Err(ProjectError::SharingPending);
        }
        let saved_bytes = row.get::<Option<Vec<u8>>>(1)?;
        let saved_event_id = row.get::<Option<String>>(2)?;
        drop(rows);
        let (bytes, event_id) = match (saved_bytes, saved_event_id) {
            (Some(bytes), Some(event_id)) => (bytes, event_id),
            (None, None) => {
                let signer = machine_signer
                    .as_ref()
                    .and_then(ServiceReader::get)
                    .ok_or(ProjectError::SharingPending)?;
                let signed = signer
                    .sign_machine_record(SignMachineRecordInput {
                        domain,
                        record: SignableMachineRecord::MemberAuthorityUpdated(MemberAuthorityUpdated {
                            domain,
                            member,
                            source_domain,
                            previous_revision: authority.proof_revision,
                            new_revision: next_revision,
                            proofs: proofs.clone(),
                        }),
                    })
                    .await
                    .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                let event_id = coordination_id_hex(signed.event_id.as_bytes());
                connection
                    .execute(
                        AUTHORITY_SUBMISSION_SIGNED_SQL,
                        (
                            signed.signed_bytes.as_slice(),
                            event_id.as_str(),
                            "member_authority_updated",
                            source_domain_text.as_str(),
                            member_text.as_str(),
                            proof_set_id.as_str(),
                            target_domain_text.as_str(),
                        ),
                    )
                    .await?;
                let mut rows = connection
                    .query(
                        AUTHORITY_SUBMISSION_READ_SQL,
                        (
                            "member_authority_updated",
                            source_domain_text.as_str(),
                            member_text.as_str(),
                            proof_set_id.as_str(),
                            target_domain_text.as_str(),
                        ),
                    )
                    .await?;
                let row = rows.next().await?.ok_or(ProjectError::SharingPending)?;
                let persisted_bytes = row
                    .get::<Option<Vec<u8>>>(1)?
                    .ok_or(ProjectError::SharingPending)?;
                let persisted_event_id = row
                    .get::<Option<String>>(2)?
                    .ok_or(ProjectError::SharingPending)?;
                drop(rows);
                (persisted_bytes, persisted_event_id)
            }
            _ => return Err(ProjectError::SharingPending),
        };
        drop(connection);
        let event_id_value = coordination_event_id_from_hex(&event_id).ok_or(ProjectError::SharingPending)?;
        let status = dispatch_get_submission_status(
            context,
            GetSubmissionStatusInput {
                domain,
                event_id: event_id_value,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .status;
        let status = match status {
            SubmissionStatus::Absent => {
                let record = serde_json::from_slice(&bytes)?;
                dispatch_submit_member_authority_updated(context, SubmitMemberAuthorityUpdatedInput { domain, record })
                    .await
                    .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                dispatch_get_submission_status(
                    context,
                    GetSubmissionStatusInput {
                        domain,
                        event_id: event_id_value,
                    },
                )
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                .status
            }
            status => status,
        };
        let status_text = match status {
            SubmissionStatus::Absent => "prepared",
            SubmissionStatus::Pending => "pending",
            SubmissionStatus::Committed { .. } => "committed",
            SubmissionStatus::Rejected { .. } => "rejected",
        };
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                AUTHORITY_SUBMISSION_STATUS_SQL,
                (
                    status_text,
                    "member_authority_updated",
                    source_domain_text.as_str(),
                    member_text.as_str(),
                    proof_set_id.as_str(),
                    target_domain_text.as_str(),
                ),
            )
            .await?;
    }
    Ok(())
}

/// Adds only Project's narrow shared-record operations to the supplied handshake descriptors.
pub(super) fn approved_sharing_operations(bootstrap: &[QualifiedOperation]) -> Vec<QualifiedOperation> {
    let bootstrap_names = [
        "readSharingIdentity",
        "deliverSharingInvitation",
        "deliverSharingDecision",
        "submitSharingAcceptance",
        "readAddressedSharingStatus",
    ];
    let mut operations: Vec<_> = bootstrap
        .iter()
        .filter_map(|qualified| {
            PROJECT_REQUEST_PAYLOAD_OPERATIONS
                .iter()
                .find(|descriptor| {
                    bootstrap_names.contains(&descriptor.operation)
                        && descriptor.qualified_operation == qualified.0.as_str()
                })
                .map(|descriptor| QualifiedOperation(descriptor.qualified_operation.to_owned()))
        })
        .collect();
    for name in ["listSharedStories", "openSharedStory", "readSharedRecipientEnvelope"] {
        if let Some(operation) = PROJECT_REQUEST_PAYLOAD_OPERATIONS
            .iter()
            .find(|descriptor| descriptor.operation == name)
        {
            operations.push(QualifiedOperation(operation.qualified_operation.to_owned()));
        }
    }
    operations
}

pub(super) fn sharing_submission_is_absent(status: &SubmissionStatus) -> bool {
    matches!(status, SubmissionStatus::Absent)
}

pub(super) fn sharing_bootstrap_operations() -> Option<Vec<QualifiedOperation>> {
    let names = [
        "readSharingIdentity",
        "deliverSharingInvitation",
        "deliverSharingDecision",
        "submitSharingAcceptance",
        "readAddressedSharingStatus",
    ];
    names
        .into_iter()
        .map(|name| {
            PROJECT_REQUEST_PAYLOAD_OPERATIONS
                .iter()
                .find(|descriptor| descriptor.operation == name)
                .map(|descriptor| QualifiedOperation(descriptor.qualified_operation.to_owned()))
        })
        .collect()
}

#[derive(serde::Serialize)]
pub(super) enum SharingRegistrationEvent<'a> {
    OwnerRegistration(&'a SignedBody<OwnerRegistration>),
    UserRegistered(&'a SignedBody<UserRegistered>),
    MachineBound(&'a SignedBody<MachineBound>),
}

#[derive(serde::Serialize)]
enum SharingGrantSubmission<'a> {
    ShareGrantChanged(&'a SignedBody<ShareGrantChanged>),
}

#[derive(serde::Serialize)]
pub(super) enum SharingOwnerSubmission<'a> {
    Invitation(&'a SignedBody<Invitation>),
    MembershipDecision(&'a SignedBody<MembershipDecision>),
    MemberRemoved(&'a SignedBody<MemberRemoved>),
    MemberPowerChanged(&'a SignedBody<MemberPowerChanged>),
    ChainPolicyChanged(&'a SignedBody<ChainPolicyChanged>),
}

pub(super) struct SharingBinding {
    pub(super) domain: DomainId,
    pub(super) owner: UserId,
    pub(super) fingerprint: GenesisFingerprint,
    pub(super) state: String,
}

pub(super) struct SharingWork {
    pub(super) config_dir: PathBuf,
    pub(super) context: BusRpcContext,
    pub(super) signer: Option<Arc<dyn EnclaveRootSigningService>>,
}

impl SharingWork {
    pub(super) fn digest(bytes: &[u8]) -> Result<[u8; 32], ProjectError> {
        let mut hash = gix::hash::hasher(gix::hash::Kind::Sha256);
        hash.update(bytes);
        hash.try_finalize()
            .map_err(|_| ProjectError::SharingMalformedRecord)?
            .as_bytes()
            .try_into()
            .map_err(|_| ProjectError::SharingMalformedRecord)
    }
    pub(super) async fn binding(&self, project_id: &str) -> Result<Option<SharingBinding>, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(READ_COLLECTIVE_BINDING_SQL, (project_id,))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        Ok(Some(SharingBinding {
            domain: serde_json::from_str(&row.get::<String>(0)?)?,
            owner: serde_json::from_str(&row.get::<String>(1)?)?,
            fingerprint: serde_json::from_str(&row.get::<String>(2)?)?,
            state: row.get(3)?,
        }))
    }
    pub(super) async fn sign<T: serde::de::DeserializeOwned>(
        &self,
        domain: DomainId,
        record: RootRecord,
    ) -> Result<SignedBody<T>, ProjectError> {
        let signer = self.signer.as_ref().ok_or(ProjectError::SharingPending)?;
        let output = signer
            .sign_root_record(SignRootRecordInput { domain, record })
            .await
            .map_err(|error| match error {
                EnclaveError::RootSigningLocked | EnclaveError::RootNotUnlocked => ProjectError::SharingRootLocked,
                error => ProjectError::SharingEnclave(Box::new(error)),
            })?;
        Ok(serde_json::from_slice(&output.signed_bytes)?)
    }
    pub(super) async fn members(&self, binding: &SharingBinding) -> Result<Vec<MemberRecord>, ProjectError> {
        Ok(
            dispatch_list_members(&self.context, ListMembersInput { domain: binding.domain })
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                .records,
        )
    }
    pub(super) async fn set_grant(
        &self,
        project_id: &str,
        recipient: UserId,
        scope: ShareScope,
        revoke: bool,
    ) -> Result<Option<u64>, ProjectError> {
        let binding = self
            .binding(project_id)
            .await?
            .ok_or(ProjectError::SharedRecordPending)?;
        if binding.state != "enabled" {
            return Err(ProjectError::SharedRecordPending);
        }
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        let grantor = identity.user_id.ok_or(ProjectError::SharingNotOwner)?;
        let members = self.members(&binding).await?;
        if grantor != binding.owner
            && !members
                .iter()
                .any(|member| member.member == grantor && member.status == MemberStatus::Active)
        {
            return Err(ProjectError::SharedRecordNotAuthorized);
        }
        if !revoke
            && recipient != binding.owner
            && !members
                .iter()
                .any(|member| member.member == recipient && member.status == MemberStatus::Active)
        {
            return Err(ProjectError::SharedRecordNotAuthorized);
        }
        let expected_project: [u8; 16] = Uuid::parse_str(project_id)
            .map_err(|_| ProjectError::TaskDataInvalid)?
            .into_bytes();
        match scope {
            ShareScope::Project(project) if project == expected_project => {}
            ShareScope::Ticket(ticket) => {
                let ticket = dispatch_get_ticket(
                    &self.context,
                    GetTicketInput {
                        ticket_id: TicketId(Uuid::from_bytes(ticket).to_string()),
                    },
                )
                .await?
                .ticket;
                if ticket.project_id != ProjectId(project_id.to_owned()) {
                    return Err(ProjectError::TicketProjectMismatch);
                }
            }
            _ => return Err(ProjectError::TicketProjectMismatch),
        }
        let grants = dispatch_list_share_grants(
            &self.context,
            ListShareGrantsInput {
                domain: binding.domain,
                scope: Some(scope),
                recipient: Some(recipient),
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .records;
        let previous = grants
            .into_iter()
            .filter(|grant| grant.grantor == grantor && grant.recipient == recipient && grant.scope == scope)
            .max_by_key(|grant| grant.revision);
        let previous_revision = previous.as_ref().map_or(0, |grant| grant.revision);
        let (revision, parent_revision) =
            if let Some(previous) = previous.as_ref().filter(|grant| grant.active == !revoke) {
                (previous.revision, previous.previous_revision)
            } else {
                (
                    previous_revision
                        .checked_add(1)
                        .ok_or(ProjectError::TaskDataInvalid)?,
                    previous_revision,
                )
            };
        let signed = self
            .sign(
                binding.domain,
                RootRecord::ShareGrantChanged(ShareGrantChanged {
                    domain: binding.domain,
                    grantor,
                    recipient,
                    scope,
                    revision,
                    previous_revision: parent_revision,
                    active: !revoke,
                }),
            )
            .await?;
        let event_id = CoordinationEventId::from_bytes(Self::digest(&serde_json::to_vec(
            &SharingGrantSubmission::ShareGrantChanged(&signed),
        )?)?);
        let mut status = dispatch_get_submission_status(
            &self.context,
            GetSubmissionStatusInput {
                domain: binding.domain,
                event_id,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .status;
        if status == SubmissionStatus::Absent {
            let submitted = dispatch_submit_share_grant_changed(
                &self.context,
                SubmitShareGrantChangedInput {
                    domain: binding.domain,
                    record: signed,
                },
            )
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
            if submitted.event_id != event_id {
                return Err(ProjectError::SharingGenesisInputsChanged);
            }
            status = dispatch_get_submission_status(
                &self.context,
                GetSubmissionStatusInput {
                    domain: binding.domain,
                    event_id,
                },
            )
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .status;
        }
        match status {
            SubmissionStatus::Absent | SubmissionStatus::Pending => Ok(None),
            SubmissionStatus::Committed { height } => {
                if !revoke {
                    self.ensure_grant_coverage(&binding, grantor, recipient, scope)
                        .await?;
                }
                Ok(Some(height.0))
            }
            SubmissionStatus::Rejected { .. } => Err(ProjectError::SharingRejected),
        }
    }
    async fn ensure_grant_coverage(
        &self,
        binding: &SharingBinding,
        grantor: UserId,
        recipient: UserId,
        scope: ShareScope,
    ) -> Result<(), ProjectError> {
        let members = self.members(binding).await?;
        if recipient != binding.owner
            && !members
                .iter()
                .any(|member| member.member == recipient && member.status == MemberStatus::Active)
        {
            return Err(ProjectError::SharedRecordNotAuthorized);
        }
        let authority = dispatch_get_member_authority(
            &self.context,
            GetMemberAuthorityInput {
                domain: binding.domain,
                member: recipient,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .authority
        .ok_or(ProjectError::SharedRecordPending)?;
        let revision = authority.proof_revision;
        let machines: Vec<_> = authority
            .certified_machines
            .into_iter()
            .map(|certificate| (certificate.machine, revision))
            .collect();
        let publications = dispatch_list_publications(&self.context, ListPublicationsInput { domain: binding.domain })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .records;
        for publication in publications.into_iter().filter(|publication| {
            publication.publication.key.origin_owner_user == grantor
                && share_scope_covers(scope, publication.publication.key)
        }) {
            let key = publication.publication.key;
            let extra = dispatch_list_envelope_additions(
                &self.context,
                ListEnvelopeAdditionsInput {
                    domain: binding.domain,
                    key,
                },
            )
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .records;
            for record in &publication.publication.records {
                for (machine, revision) in &machines {
                    let covered = record.envelopes.iter().any(|envelope| {
                        envelope.target_machine == *machine && envelope.certificate_revision == *revision
                    }) || extra.iter().any(|addition| {
                        addition.envelope.record_root == record.root
                            && addition.envelope.recipient == recipient
                            && addition.envelope.target_machine == *machine
                            && addition.envelope.certificate_revision == *revision
                    });
                    if !covered {
                        return Err(ProjectError::SharedRecordPending);
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) async fn run(
        &self,
        project_id: &str,
        enable: bool,
        machine_signer: Option<Arc<dyn CoordinationSigningService>>,
        enclave: Option<Arc<dyn EnclaveManagementService>>,
    ) -> Result<ProjectSharingState, ProjectError> {
        let binding = self.binding(project_id).await?;
        if let Some(binding) = &binding {
            if binding.state == "enabled" && !enable {
                return Ok(ProjectSharingState::Enabled {
                    domain: binding.domain,
                    owner: binding.owner,
                    members: self.members(binding).await?,
                });
            }
            if binding.state == "disabled" && !enable {
                return Ok(ProjectSharingState::Disabled);
            }
        } else if !enable {
            return Ok(ProjectSharingState::Disabled);
        }
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        let owner = identity.user_id.ok_or(ProjectError::SharingNotOwner)?;
        if let Some(binding) = &binding {
            if binding.owner != owner {
                return Err(ProjectError::SharingNotOwner);
            }
            if binding.state == "enabled" {
                return Ok(ProjectSharingState::Enabled {
                    domain: binding.domain,
                    owner: binding.owner,
                    members: self.members(binding).await?,
                });
            }
        }
        let root = PublicKey(
            identity
                .local_root_public_key
                .ok_or(ProjectError::SharingNotOwner)?,
        );
        let machine = gix::ObjectId::from_hex(identity.machine.transport_identity.to_string().as_bytes())
            .map_err(|_| ProjectError::SharingMalformedRecord)?;
        let machine = PublicKey(
            machine
                .as_bytes()
                .try_into()
                .map_err(|_| ProjectError::SharingMalformedRecord)?,
        );
        let domain = if let Some(binding) = &binding {
            if binding.owner != owner {
                return Err(ProjectError::SharingNotOwner);
            }
            binding.domain
        } else {
            let mut bytes = [0; 32];
            getrandom::fill(&mut bytes).map_err(ProjectError::SharingRandomness)?;
            DomainId(bytes)
        };
        let descriptor = GenesisDescriptor {
            domain,
            kind: ChainKind::Collective,
            owner_user: owner,
            owner_root: root,
            creator_machine: machine,
            initial_roster: vec![(machine, 1)],
            rules_version: AUTHORITY_RULES_VERSION,
        };
        let genesis = self
            .sign(domain, RootRecord::CollectiveGenesis(descriptor))
            .await?;
        let canonical = serde_json::to_vec(&serde_json::to_value(&genesis)?)?;
        let fingerprint = GenesisFingerprint(Self::digest(&canonical)?);
        if let Some(binding) = &binding {
            if binding.fingerprint != fingerprint {
                return Err(ProjectError::SharingGenesisInputsChanged);
            }
            if binding.state == "disabled" {
                let database = open_local_db(&self.config_dir).await?;
                connect_database(&database)
                    .await?
                    .execute(
                        RESUME_COLLECTIVE_BINDING_SQL,
                        (project_id, serde_json::to_string(&domain)?),
                    )
                    .await?;
            }
        } else {
            let database = open_local_db(&self.config_dir).await?;
            let connection = connect_database(&database).await?;
            connection
                .execute(
                    INSERT_COLLECTIVE_BINDING_SQL,
                    (
                        project_id,
                        serde_json::to_string(&domain)?,
                        serde_json::to_string(&owner)?,
                        serde_json::to_string(&fingerprint)?,
                    ),
                )
                .await?;
            let retained = self
                .binding(project_id)
                .await?
                .ok_or(ProjectError::SharingPending)?;
            if retained.domain != domain || retained.fingerprint != fingerprint {
                return Err(ProjectError::SharingGenesisInputsChanged);
            }
        }
        dispatch_genesis(&self.context, GenesisInput { domain, genesis })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        dispatch_start_server(&self.context, StartServerInput { domain })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let record = self
            .sign(
                domain,
                RootRecord::OwnerRegistration(OwnerRegistration {
                    domain,
                    owner,
                    root,
                    revision: 1,
                }),
            )
            .await?;
        let event_id = CoordinationEventId::from_bytes(Self::digest(&serde_json::to_vec(
            &SharingRegistrationEvent::OwnerRegistration(&record),
        )?)?);
        let status = dispatch_get_submission_status(&self.context, GetSubmissionStatusInput { domain, event_id })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .status;
        match status {
            SubmissionStatus::Absent => {
                let submitted =
                    dispatch_register_collective_owner(&self.context, RegisterCollectiveOwnerInput { domain, record })
                        .await
                        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                if submitted.event_id != event_id {
                    return Err(ProjectError::SharingGenesisInputsChanged);
                }
                Ok(ProjectSharingState::Enabling)
            }
            SubmissionStatus::Pending => Ok(ProjectSharingState::Enabling),
            SubmissionStatus::Rejected { .. } => Err(ProjectError::SharingRejected),
            SubmissionStatus::Committed { .. } => {
                let Some(machine_signer) = machine_signer else {
                    return Ok(ProjectSharingState::Enabling);
                };
                let Some(enclave) = enclave else {
                    return Ok(ProjectSharingState::Enabling);
                };
                let user = self
                    .sign(
                        domain,
                        RootRecord::CollectiveUserRegistered(UserRegistered {
                            user: owner,
                            root_key: root,
                            enc_key: EncKey(machine.0),
                            enc_epoch: 0,
                        }),
                    )
                    .await?;
                let event_id = CoordinationEventId::from_bytes(Self::digest(&serde_json::to_vec(
                    &SharingRegistrationEvent::UserRegistered(&user),
                )?)?);
                match dispatch_get_submission_status(&self.context, GetSubmissionStatusInput { domain, event_id })
                    .await
                    .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                    .status
                {
                    SubmissionStatus::Absent => {
                        let result = dispatch_register_user(&self.context, RegisterUserInput { domain, record: user })
                            .await
                            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                        if result.event_id != event_id {
                            return Err(ProjectError::SharingGenesisInputsChanged);
                        }
                        return Ok(ProjectSharingState::Enabling);
                    }
                    SubmissionStatus::Pending => return Ok(ProjectSharingState::Enabling),
                    SubmissionStatus::Rejected { .. } => return Err(ProjectError::SharingRejected),
                    SubmissionStatus::Committed { .. } => {}
                }
                let sonya_key = enclave
                    .read_sonya_public_key(ReadSonyaPublicKeyInput {})
                    .await
                    .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
                    .public_key;
                let registration = MachineRegistered {
                    machine: MachineId(machine.0),
                    name: identity.machine.inventory.local.machine_key,
                    machine_key: machine,
                    sonya_key,
                    enc_key: EncKey(machine.0),
                };
                let signed = machine_signer
                    .sign_machine_record(SignMachineRecordInput {
                        domain,
                        record: SignableMachineRecord::MachineRegistered(registration),
                    })
                    .await
                    .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                match dispatch_get_submission_status(
                    &self.context,
                    GetSubmissionStatusInput {
                        domain,
                        event_id: signed.event_id,
                    },
                )
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                .status
                {
                    SubmissionStatus::Absent => {
                        let record = serde_json::from_slice(&signed.signed_bytes)?;
                        let result = dispatch_register_machine(&self.context, RegisterMachineInput { domain, record })
                            .await
                            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                        if result.event_id != signed.event_id {
                            return Err(ProjectError::SharingGenesisInputsChanged);
                        }
                        return Ok(ProjectSharingState::Enabling);
                    }
                    SubmissionStatus::Pending => return Ok(ProjectSharingState::Enabling),
                    SubmissionStatus::Rejected { .. } => return Err(ProjectError::SharingRejected),
                    SubmissionStatus::Committed { .. } => {}
                }
                let binding = self
                    .sign(
                        domain,
                        RootRecord::CollectiveMachineBound(MachineBound {
                            user: owner,
                            machine: MachineId(machine.0),
                            machine_key: machine,
                            sonya_key,
                            enc_key: EncKey(machine.0),
                            enc_epoch: 0,
                        }),
                    )
                    .await?;
                let event_id = CoordinationEventId::from_bytes(Self::digest(&serde_json::to_vec(
                    &SharingRegistrationEvent::MachineBound(&binding),
                )?)?);
                match dispatch_get_submission_status(&self.context, GetSubmissionStatusInput { domain, event_id })
                    .await
                    .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                    .status
                {
                    SubmissionStatus::Absent => {
                        let result = dispatch_bind_machine(
                            &self.context,
                            BindMachineInput {
                                domain,
                                record: binding,
                            },
                        )
                        .await
                        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                        if result.event_id != event_id {
                            return Err(ProjectError::SharingGenesisInputsChanged);
                        }
                        return Ok(ProjectSharingState::Enabling);
                    }
                    SubmissionStatus::Pending => return Ok(ProjectSharingState::Enabling),
                    SubmissionStatus::Rejected { .. } => return Err(ProjectError::SharingRejected),
                    SubmissionStatus::Committed { .. } => {}
                }
                let database = open_local_db(&self.config_dir).await?;
                connect_database(&database)
                    .await?
                    .execute(
                        ENABLE_COLLECTIVE_BINDING_SQL,
                        (project_id, serde_json::to_string(&domain)?),
                    )
                    .await?;
                let binding = self
                    .binding(project_id)
                    .await?
                    .ok_or(ProjectError::SharingPending)?;
                Ok(ProjectSharingState::Enabled {
                    domain,
                    owner,
                    members: self.members(&binding).await?,
                })
            }
        }
    }
}

fn share_scope_covers(scope: ShareScope, key: ScopedPublicationKey) -> bool {
    match scope {
        ShareScope::Ticket(ticket) => ticket == key.source_ticket_id,
        ShareScope::Project(project) => project == key.source_project_id,
    }
}
