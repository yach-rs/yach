use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use aves::auth::messages::{ListPeersInput, ReadPeerGrantsInput, SetPeerRelationshipInput};
use aves::auth::{
    AuthSudoService, AvesAuthError, MachineIssuerId, NativeProtocol, OperationGrants, PeerGrants, PeerTrustState,
    QualifiedOperation, RelationshipKey,
};
use aves::bus::{BusRpcContext, RemoteOperationError};
use aves::coordination::messages::{
    BindMachineInput, ExportSnapshotInput, GenesisInput, GetChainPolicyInput, GetEffectiveRosterInput,
    GetMemberAuthorityInput, GetMemberPowerInput, GetSubmissionStatusInput, ListEnvelopeAdditionsInput,
    ListInvitationsForUserInput, ListMembersInput, ListPublicationsInput, ListShareGrantsInput,
    RegisterCollectiveOwnerInput, RegisterMachineInput, RegisterUserInput, RotateUserRootKeyInput,
    SignMachineRecordInput, StartServerInput, SubmissionStatus, SubmitChainPolicyChangedInput, SubmitInvitationInput,
    SubmitMemberAuthorityUpdatedInput, SubmitMemberMachineCertUpdateInput, SubmitMemberPowerChangedInput,
    SubmitMemberRemovedInput, SubmitMemberValidatorSplitChangedInput, SubmitMembershipDecisionInput,
    SubmitShareGrantChangedInput, UnbindMachineInput, dispatch_bind_machine, dispatch_export_snapshot,
    dispatch_genesis, dispatch_get_chain_policy, dispatch_get_effective_roster, dispatch_get_member_authority,
    dispatch_get_member_power, dispatch_get_submission_status, dispatch_list_envelope_additions,
    dispatch_list_invitations_for_user, dispatch_list_members, dispatch_list_publications, dispatch_list_share_grants,
    dispatch_register_collective_owner, dispatch_register_machine, dispatch_register_user,
    dispatch_rotate_user_root_key, dispatch_start_server, dispatch_submit_chain_policy_changed,
    dispatch_submit_invitation, dispatch_submit_member_authority_updated, dispatch_submit_member_machine_cert_update,
    dispatch_submit_member_power_changed, dispatch_submit_member_removed,
    dispatch_submit_member_validator_split_changed, dispatch_submit_membership_decision,
    dispatch_submit_share_grant_changed, dispatch_unbind_machine,
};
use aves::coordination::messages::{
    GetSharingNoticeInput, SignedMachineRecordOutput, SubmitSharingNoticeInput, dispatch_get_sharing_notice,
    dispatch_submit_sharing_notice,
};
use aves::coordination::messages::{JoinChainInput, dispatch_join_chain};
use aves::coordination::messages::{SubmitAcceptanceInput, dispatch_submit_acceptance};
use aves::coordination::{
    AUTHORITY_RULES_VERSION, Acceptance, ChainHalted, ChainKind, ChainPolicyChanged, CoordinationEventId,
    CoordinationSigningService, DomainId, EffectiveValidator, EncKey, GenesisDescriptor, GenesisFingerprint,
    Invitation, InvitationId, InvitationRecord, MachineBound, MachineId, MachineRegistered, MachineUnbound,
    MemberAuthorityUpdated, MemberIdentityProof, MemberMachineCertUpdate, MemberMachineSelfRegistration,
    MemberPowerChanged, MemberRecord, MemberRemoved, MemberStatus, MemberValidatorSplitChanged, MembershipDecision,
    OwnerRegistration, PublicKey, ShareGrantChanged, ShareScope, SharingBootstrap, SharingNoticeKey, SharingResponse,
    SignableMachineRecord, SignedBody, SourceProof, UserId, UserRegistered, UserRootRotated, ValidatorSplitPart,
};
use aves::coordination::{
    BlobHash, MemberPowerRecord, MemberValidatorSplitRecord, RecordHash, ScopedPublicationKey, SharingDecision,
    SharingNotice, SharingNoticeState,
};
use aves::flow::FlowExecutionId;
use aves::machine::MachinePeerServices;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use corv::DiscussStreamingService;
use jj_lib::settings::UserSettings;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::JoinSet;
use turso::Connection;
use uuid::Uuid;

use crate::app::ProfileRoots;
use crate::enclave::certificates::PairingBundle;
use crate::enclave::{
    AcceptRotationInput, EnclaveError, EnclaveManagementService, EnclaveRootSigningService, RootRecord,
    SignRootRecordInput,
};
use crate::enclave::{
    ReadCertificateAnchorInput, ReadCertificateHistoryInput, ReadRootStateInput, ReadSonyaPublicKeyInput, RootStatus,
};
use crate::gate::GateSudoService;
use crate::publishing::PublishingSharedRecordsService;
use crate::ticket::{
    CaptureTicketValuesInput, GetTicketInput, ProjectId, TicketId, TicketSudoService, dispatch_get_ticket,
};
use crate::user::{
    GetUserPublicIdentityInput, PersonalChainState, ReadPersonalChainStateInput, UserPublicIdentity,
    dispatch_get_user_public_identity, dispatch_read_personal_chain_state,
};
use crate::utils::database::open_local_db;
use crate::utils::error::YachError;

use super::canvas::ProjectCanvasContext;
use super::delegation::client::{DelegationClientError, DelegationPeer};
use super::messages::PROJECT_REQUEST_PAYLOAD_OPERATIONS;
use super::messages::{
    ConnectionIntent, DeliverSharingDecisionInput, DeliverSharingInvitationInput, PrepareStageReviewWorkspaceInput,
    ReadSharingIdentityInput, RespondToSharingInvitationInput, SharingIdentityReadOutput,
    SharingInvitationRespondedOutput, SubmitSharingAcceptanceInput,
};
use super::messages::{GetProjectCanvasContextInput, dispatch_get_project_canvas_context};
use super::messages::{LandingOutcome, ProjectBroadcast, ProjectRequest, ProjectRequestPayload, ProjectResponse};
use super::sonya_session::{
    ScopeSessionSpec, ensure_scope_session, list_scope_sessions, replace_missing_researcher_session, scope_for_session,
};
use super::types::{
    HandedOverProjectRoot, MemberMachineCertificationState, MemberParticipationStatus, Project, ProjectError,
    ProjectLocalBinding, ProjectMachineKind, ProjectMyCollectiveParticipation, ProjectSharingNotice,
    ProjectSharingState, SharingReceipt, SharingReceiptPhase, SharingReceiptResponseState, created_at, project_id,
};
use super::types::{
    SharingAcceptanceEvidence, SharingDecisionEvidence, SharingIdentityProof, SharingInvitationReceipt,
    SharingInvitationResponse,
};
use super::vaults::VaultRegistry;
use super::workspace::{
    ExecutionLandingRequest, JobRecordStore, WorkspaceError, YachWorkspaceHook, checked_out_branch, git_head,
    read_history,
};
use super::{
    CREATE_PROJECT_SQL, GET_PROJECT_SQL, LIST_PROJECTS_SQL, RENAME_PROJECT_SQL, agent_project, remote_records, removal,
    rotation_delivery, routine_revision, scripts, shared_records, stage_review,
};

const INSERT_COMPARISON_BASE_SQL: &str = include_str!("queries/insert_comparison_base.sql");
const UPSERT_LOCAL_BINDING_SQL: &str = include_str!("queries/upsert_local_binding.sql");
const SET_KNOWN_BASE_SQL: &str = include_str!("queries/set_known_base.sql");
const REGISTER_KNOWN_PROJECT_SQL: &str = include_str!("queries/register_known_project.sql");
const READ_COLLECTIVE_BINDING_SQL: &str = include_str!("queries/read_collective_binding.sql");
const INSERT_COLLECTIVE_BINDING_SQL: &str = include_str!("queries/insert_collective_binding.sql");
const ENABLE_COLLECTIVE_BINDING_SQL: &str = include_str!("queries/enable_collective_binding.sql");
const RESUME_COLLECTIVE_BINDING_SQL: &str = include_str!("queries/resume_collective_binding.sql");
const LIST_ENABLING_COLLECTIVE_BINDINGS_SQL: &str = include_str!("queries/list_enabling_collective_bindings.sql");
const LIST_ENABLED_COLLECTIVE_BINDINGS_SQL: &str = include_str!("queries/list_enabled_collective_bindings.sql");
const INSERT_SHARING_INVITATION_SQL: &str = include_str!("queries/insert_sharing_invitation.sql");
const READ_SHARING_INVITATION_SQL: &str = include_str!("queries/read_sharing_invitation.sql");
const LIST_SHARING_INVITATIONS_SQL: &str = include_str!("queries/list_sharing_invitations.sql");
const INSERT_SHARING_NOTICE_SUBMISSION_SQL: &str = include_str!("queries/insert_sharing_notice_submission.sql");
const READ_SHARING_NOTICE_SUBMISSION_SQL: &str = include_str!("queries/read_sharing_notice_submission.sql");
const SET_SHARING_DECISION_SQL: &str = include_str!("queries/set_sharing_decision.sql");
const LIST_SHARING_NOTICE_SUBMISSIONS_SQL: &str = include_str!("queries/list_sharing_notice_submissions.sql");
const LIST_SHARING_RECEIPTS_SQL: &str = include_str!("queries/list_sharing_receipts.sql");
const LIST_SHARING_APPROVALS_SQL: &str = include_str!("queries/list_sharing_approvals.sql");
const MARK_SHARING_NOTICE_SUBMISSION_SQL: &str = include_str!("queries/mark_sharing_notice_submission.sql");
const AUTHORITY_SUBMISSION_PREPARE_SQL: &str = include_str!("queries/authority_submission_prepare.sql");
const AUTHORITY_SUBMISSION_READ_SQL: &str = include_str!("queries/authority_submission_read.sql");
const AUTHORITY_SUBMISSION_SIGNED_SQL: &str = include_str!("queries/authority_submission_signed.sql");
const AUTHORITY_SUBMISSION_STATUS_SQL: &str = include_str!("queries/authority_submission_status.sql");
const AUTHORITY_SUBMISSION_RECOVERY_SQL: &str = include_str!("queries/authority_submission_recovery.sql");

#[derive(Serialize)]
enum PersonalAuthorityEvent<'a> {
    MachineBound(&'a SignedBody<MachineBound>),
    MachineUnbound(&'a SignedBody<MachineUnbound>),
    UserRootRotated(&'a SignedBody<UserRootRotated>),
}
const RECORD_SHARING_RESPONSE_SQL: &str = include_str!("queries/record_sharing_response.sql");

fn remote_error_code(value: &Value) -> Option<&str> {
    value
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| value.as_object()?.values().find_map(remote_error_code))
}

fn map_remote_sharing_response_error(error: DelegationClientError) -> ProjectError {
    let code = match &error {
        DelegationClientError::Domain(RemoteOperationError::Domain(value)) => remote_error_code(value),
        _ => None,
    };
    match code {
        Some("stale_sharing_response") => ProjectError::StaleSharingResponse,
        Some("conflicting_sharing_response") => ProjectError::ConflictingSharingResponse,
        _ => ProjectError::DelegationResult(Box::new(error)),
    }
}

fn authority_set_id(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

fn coordination_id_hex(bytes: &[u8; 32]) -> String {
    blake3::Hash::from_bytes(*bytes).to_hex().to_string()
}

/// Inverse of `coordination_id_hex` for stored event identities.
fn coordination_event_id_from_hex(text: &str) -> Option<CoordinationEventId> {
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

struct SharingDecisionWork {
    config_dir: PathBuf,
    context: BusRpcContext,
    machine_signer: Option<ServiceReader<dyn CoordinationSigningService>>,
    auth: Option<Arc<dyn AuthSudoService>>,
    descriptors: Option<Vec<QualifiedOperation>>,
    broadcasts: mpsc::Sender<ProjectBroadcast>,
    owner_peer: MachineIssuerId,
    evidence: SharingDecisionEvidence,
}

struct SharingInvitationResponseWork {
    config_dir: PathBuf,
    context: BusRpcContext,
    machine_signer: Option<ServiceReader<dyn CoordinationSigningService>>,
    enclave_reader: Option<ServiceReader<dyn EnclaveManagementService>>,
    peer: Option<DelegationPeer>,
    issuer: MachineIssuerId,
    notice_key: SharingNoticeKey,
    expected_revision: i64,
    response: SharingInvitationResponse,
}

struct SharingInvitationKeyText {
    collective_domain: String,
    invitation_id: String,
    target_user_text: String,
}

impl SharingInvitationKeyText {
    fn new(key: SharingNoticeKey) -> Result<Self, ProjectError> {
        Ok(Self {
            collective_domain: serde_json::to_string(&key.collective_domain)?,
            invitation_id: serde_json::to_string(&key.invitation)?,
            target_user_text: serde_json::to_string(&key.target_user)?,
        })
    }
}

struct SharingInvitationRow {
    owner_peer: MachineIssuerId,
    source_proof: MemberIdentityProof,
    invitation: SignedBody<Invitation>,
    current_revision: i64,
    current_state: String,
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

type Capture = Result<(Option<scripts::TicketCanvasCapture>, Option<ProjectCanvasContext>), ProjectError>;
pub(super) type AttachCompletion = (
    oneshot::Sender<Result<ProjectResponse, ProjectError>>,
    String,
    Result<ProjectResponse, ProjectError>,
);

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

fn sharing_submission_is_absent(status: &SubmissionStatus) -> bool {
    matches!(status, SubmissionStatus::Absent)
}

/// Applies peer effects only after committed decision evidence is observed.
async fn finish_committed_decision<G, GF, D, DF>(
    status: SubmissionStatus,
    approve: bool,
    apply_grants: G,
    deliver: D,
) -> Result<u64, ProjectError>
where
    G: FnOnce() -> GF,
    GF: std::future::Future<Output = Result<(), ProjectError>>,
    D: FnOnce() -> DF,
    DF: std::future::Future<Output = Result<(), ProjectError>>,
{
    let height = match status {
        SubmissionStatus::Committed { height } => height.0,
        SubmissionStatus::Rejected { .. } => return Err(ProjectError::SharingRejected),
        SubmissionStatus::Absent | SubmissionStatus::Pending => return Err(ProjectError::SharingPending),
    };
    if approve {
        apply_grants().await?;
    }
    deliver().await?;
    Ok(height)
}

/// Waits for Auth's revocation acknowledgement before reporting committed removal.
async fn finish_member_removal<R, RF>(status: SubmissionStatus, revoke: R) -> Result<u64, ProjectError>
where
    R: FnOnce() -> RF,
    RF: std::future::Future<Output = Result<(), ProjectError>>,
{
    let height = match status {
        SubmissionStatus::Committed { height } => height.0,
        SubmissionStatus::Rejected { .. } => return Err(ProjectError::SharingRejected),
        SubmissionStatus::Absent | SubmissionStatus::Pending => return Err(ProjectError::SharingPending),
    };
    revoke().await?;
    Ok(height)
}

fn sharing_issuer_is_authorized(
    bundle: &PairingBundle,
    target_user: UserId,
    current_root: PublicKey,
    issuer: &MachineIssuerId,
    local_machine: &MachineIssuerId,
) -> bool {
    if bundle.user_id != target_user || bundle.anchor.public_key != current_root {
        return false;
    }
    issuer == local_machine
        || bundle.bindings.iter().any(|binding| {
            binding.body.user == target_user
                && binding.body.machine_key.0 == *issuer.public_key().as_bytes()
                && !bundle.unbindings.iter().any(|revocation| {
                    revocation.body.user == target_user && revocation.body.machine == binding.body.machine
                })
        })
}

fn sharing_bootstrap_operations() -> Option<Vec<QualifiedOperation>> {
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
enum SharingRegistrationEvent<'a> {
    OwnerRegistration(&'a SignedBody<OwnerRegistration>),
    UserRegistered(&'a SignedBody<UserRegistered>),
    MachineBound(&'a SignedBody<MachineBound>),
}

#[derive(serde::Serialize)]
enum SharingGrantSubmission<'a> {
    ShareGrantChanged(&'a SignedBody<ShareGrantChanged>),
}

#[derive(serde::Serialize)]
enum SharingOwnerSubmission<'a> {
    Invitation(&'a SignedBody<Invitation>),
    MembershipDecision(&'a SignedBody<MembershipDecision>),
    MemberRemoved(&'a SignedBody<MemberRemoved>),
    MemberPowerChanged(&'a SignedBody<MemberPowerChanged>),
    ChainPolicyChanged(&'a SignedBody<ChainPolicyChanged>),
}

struct SharingBinding {
    domain: DomainId,
    owner: UserId,
    fingerprint: GenesisFingerprint,
    state: String,
}

struct SharingWork {
    config_dir: PathBuf,
    context: BusRpcContext,
    signer: Option<Arc<dyn EnclaveRootSigningService>>,
}

impl SharingWork {
    fn digest(bytes: &[u8]) -> Result<[u8; 32], ProjectError> {
        let mut hash = gix::hash::hasher(gix::hash::Kind::Sha256);
        hash.update(bytes);
        hash.try_finalize()
            .map_err(|_| ProjectError::SharingMalformedRecord)?
            .as_bytes()
            .try_into()
            .map_err(|_| ProjectError::SharingMalformedRecord)
    }

    async fn binding(&self, project_id: &str) -> Result<Option<SharingBinding>, ProjectError> {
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

    async fn sign<T: serde::de::DeserializeOwned>(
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

    async fn members(&self, binding: &SharingBinding) -> Result<Vec<MemberRecord>, ProjectError> {
        Ok(
            dispatch_list_members(&self.context, ListMembersInput { domain: binding.domain })
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                .records,
        )
    }

    async fn set_grant(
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

    async fn run(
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

struct MemberWork {
    config_dir: PathBuf,
    context: BusRpcContext,
    machine_signer: Option<ServiceReader<dyn CoordinationSigningService>>,
    root_signer: Option<Arc<dyn EnclaveRootSigningService>>,
    enclave: Option<Arc<dyn EnclaveManagementService>>,
    auth: Option<Arc<dyn AuthSudoService>>,
    sharing_bootstrap_descriptors: Option<Vec<QualifiedOperation>>,
}

impl MemberWork {
    async fn binding(&self, project_id: &str) -> Result<SharingBinding, ProjectError> {
        let sharing = SharingWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            signer: None,
        };
        let binding = sharing
            .binding(project_id)
            .await?
            .ok_or(ProjectError::SharingPending)?;
        if binding.state != "enabled" {
            return Err(ProjectError::SharingPending);
        }
        Ok(binding)
    }

    async fn identity(&self) -> Result<UserPublicIdentity, ProjectError> {
        Ok(
            dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
                .await
                .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
                .identity,
        )
    }

    async fn member(&self, domain: DomainId, member: UserId) -> Result<MemberRecord, ProjectError> {
        dispatch_list_members(&self.context, ListMembersInput { domain })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .records
            .into_iter()
            .find(|record| record.member == member && record.status == MemberStatus::Active)
            .ok_or(ProjectError::SharingMemberNotActive)
    }

    fn machine_identity(identity: &UserPublicIdentity) -> Result<(MachineId, PublicKey), ProjectError> {
        let key = gix::ObjectId::from_hex(identity.machine.transport_identity.to_string().as_bytes())
            .map_err(|_| ProjectError::SharingMalformedRecord)?;
        let bytes: [u8; 32] = key
            .as_bytes()
            .try_into()
            .map_err(|_| ProjectError::SharingMalformedRecord)?;
        let public_key = PublicKey(bytes);
        Ok((MachineId(bytes), public_key))
    }

    async fn register_machine(&self, project_id: &str) -> Result<MemberMachineCertificationState, ProjectError> {
        let binding = self.binding(project_id).await?;
        let identity = self.identity().await?;
        let member_id = identity.user_id.ok_or(ProjectError::SharingPending)?;
        let member = self.member(binding.domain, member_id).await?;
        let (machine, machine_key) = Self::machine_identity(&identity)?;
        let authority = dispatch_get_member_authority(
            &self.context,
            GetMemberAuthorityInput {
                domain: binding.domain,
                member: member_id,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .authority;
        if authority.as_ref().is_some_and(|authority| {
            authority
                .certified_machines
                .iter()
                .any(|certificate| certificate.machine == machine)
        }) {
            return Ok(MemberMachineCertificationState::Committed);
        }
        let registration = MemberMachineSelfRegistration {
            domain: binding.domain,
            member: member_id,
            machine,
            machine_key,
            revision: 1,
        };
        let registration = self
            .sign_machine_registration(binding.domain, registration)
            .await?;
        let root_status = self
            .enclave
            .as_ref()
            .ok_or(ProjectError::SharingPending)?
            .read_root_state(ReadRootStateInput {})
            .await
            .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
            .status;
        if !matches!(root_status, RootStatus::Unlocked { public_key } if identity.local_root_public_key == Some(public_key) && member.root == PublicKey(public_key))
        {
            return Ok(MemberMachineCertificationState::Pending);
        }
        let enclave = self.enclave.as_ref().ok_or(ProjectError::SharingPending)?;
        let history = enclave
            .read_certificate_history(ReadCertificateHistoryInput { user_id: member_id })
            .await
            .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
            .bundle;
        let certificate = history
            .bindings
            .into_iter()
            .find(|certificate| certificate.body.machine == machine)
            .ok_or(ProjectError::SharingPending)?;
        let proof = MemberIdentityProof {
            source_domain: member.proof.source_domain,
            certificate: certificate.clone(),
        };
        let body = MemberMachineCertUpdate {
            domain: binding.domain,
            member: member_id,
            machine,
            revision: 1,
            previous_revision: 0,
            registration,
            proof,
        };
        let signer = self
            .root_signer
            .as_ref()
            .ok_or(ProjectError::SharingPending)?;
        let signed = signer
            .sign_root_record(SignRootRecordInput {
                domain: binding.domain,
                record: RootRecord::MemberMachineCertification(Box::new(body)),
            })
            .await
            .map_err(|error| match error {
                EnclaveError::RootSigningLocked | EnclaveError::RootNotUnlocked => ProjectError::SharingRootLocked,
                error => ProjectError::SharingEnclave(Box::new(error)),
            })?;
        let record = serde_json::from_slice(&signed.signed_bytes).map_err(ProjectError::SharingSerialization)?;
        let submitted = dispatch_submit_member_machine_cert_update(
            &self.context,
            SubmitMemberMachineCertUpdateInput {
                domain: binding.domain,
                record,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let status = dispatch_get_submission_status(
            &self.context,
            GetSubmissionStatusInput {
                domain: binding.domain,
                event_id: submitted.event_id,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .status;
        match status {
            SubmissionStatus::Committed { .. } => {
                submit_member_authority_proofs(
                    &self.config_dir,
                    &self.context,
                    self.machine_signer.clone(),
                    member.proof.source_domain,
                    member_id,
                    vec![SourceProof::MachineBound(certificate)],
                )
                .await?;
                if self.sharing_bootstrap_descriptors.is_some() {
                    Actor::reconcile_owner_sharing_grants(
                        self.config_dir.clone(),
                        self.context.clone(),
                        self.auth.clone(),
                        self.sharing_bootstrap_descriptors.clone(),
                        false,
                    )
                    .await?;
                }
                Ok(MemberMachineCertificationState::Committed)
            }
            SubmissionStatus::Rejected { .. } => Ok(MemberMachineCertificationState::Rejected),
            SubmissionStatus::Absent | SubmissionStatus::Pending => Ok(MemberMachineCertificationState::Pending),
        }
    }

    async fn sign_machine_registration(
        &self,
        domain: DomainId,
        registration: MemberMachineSelfRegistration,
    ) -> Result<SignedBody<MemberMachineSelfRegistration>, ProjectError> {
        let signer = self
            .machine_signer
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        let output = signer
            .sign_machine_record(SignMachineRecordInput {
                domain,
                record: SignableMachineRecord::MachineSelfRegistration(registration),
            })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        serde_json::from_slice(&output.signed_bytes).map_err(ProjectError::SharingSerialization)
    }

    async fn participation(
        &self,
        domain: DomainId,
        member: UserId,
        status: MemberParticipationStatus,
    ) -> Result<ProjectMyCollectiveParticipation, ProjectError> {
        let power = dispatch_get_member_power(&self.context, GetMemberPowerInput { domain, member })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let roster = dispatch_get_effective_roster(&self.context, GetEffectiveRosterInput { domain, height: None })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        Ok(Self::participation_from_committed(
            power.power,
            power.split,
            status,
            member,
            roster.validators,
            roster.halted,
        ))
    }

    fn participation_from_committed(
        power: Option<MemberPowerRecord>,
        split: Option<MemberValidatorSplitRecord>,
        status: MemberParticipationStatus,
        member: UserId,
        validators: Vec<EffectiveValidator>,
        halted: Option<ChainHalted>,
    ) -> ProjectMyCollectiveParticipation {
        let total_power = power.map_or(0, |record| record.total);
        let my_split = split.map_or_else(Vec::new, |record| {
            record
                .splits
                .into_iter()
                .map(|part| (part.machine, part.parts))
                .collect()
        });
        ProjectMyCollectiveParticipation {
            total_power,
            effective_weights: validators
                .into_iter()
                .filter(|validator| validator.member == member)
                .map(|validator| (MachineId(validator.machine_key.0), validator.voting_power))
                .collect(),
            my_split,
            status,
            status_message: status,
            halted_message: halted.map(|_| ProjectSharingNotice::NoEligibleValidators),
            halted,
        }
    }

    fn split_submission_status(status: SubmissionStatus) -> MemberParticipationStatus {
        match status {
            SubmissionStatus::Committed { .. } => MemberParticipationStatus::Committed,
            SubmissionStatus::Rejected { .. } => MemberParticipationStatus::Rejected,
            SubmissionStatus::Absent | SubmissionStatus::Pending => MemberParticipationStatus::Pending,
        }
    }

    async fn set_split(
        &self,
        project_id: &str,
        parts: Vec<(MachineId, u32)>,
    ) -> Result<ProjectMyCollectiveParticipation, ProjectError> {
        let binding = self.binding(project_id).await?;
        let identity = self.identity().await?;
        let member = identity.user_id.ok_or(ProjectError::SharingPending)?;
        let _member_record = self.member(binding.domain, member).await?;
        let current = dispatch_get_member_power(
            &self.context,
            GetMemberPowerInput {
                domain: binding.domain,
                member,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let authority = dispatch_get_member_authority(
            &self.context,
            GetMemberAuthorityInput {
                domain: binding.domain,
                member,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .authority
        .ok_or(ProjectError::SharingPending)?;
        if parts.is_empty()
            || parts.iter().any(|(_, value)| *value == 0)
            || parts.iter().enumerate().any(|(index, (machine, _))| {
                parts[..index]
                    .iter()
                    .any(|(previous, _)| previous == machine)
            })
            || parts.iter().any(|(machine, _)| {
                !authority
                    .certified_machines
                    .iter()
                    .any(|certificate| certificate.machine == *machine)
            })
        {
            return Err(ProjectError::SharingSplitInvalid);
        }
        let previous_revision = current.split.as_ref().map_or(0, |record| record.revision);
        let revision = previous_revision
            .checked_add(1)
            .ok_or(ProjectError::SharingPending)?;
        let body = MemberValidatorSplitChanged {
            domain: binding.domain,
            member,
            revision,
            previous_revision,
            splits: parts
                .into_iter()
                .map(|(machine, parts)| ValidatorSplitPart {
                    machine,
                    parts: u64::from(parts),
                })
                .collect(),
        };
        let root_status = self
            .enclave
            .as_ref()
            .ok_or(ProjectError::SharingPending)?
            .read_root_state(ReadRootStateInput {})
            .await
            .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
            .status;
        let root_is_member_root = matches!(root_status, RootStatus::Unlocked { public_key }
            if identity.local_root_public_key == Some(public_key) && authority.root == PublicKey(public_key));
        let signed_bytes = if root_is_member_root {
            self.root_signer
                .as_ref()
                .ok_or(ProjectError::SharingPending)?
                .sign_root_record(SignRootRecordInput {
                    domain: binding.domain,
                    record: RootRecord::MemberValidatorSplitChanged(body),
                })
                .await
                .map_err(|error| match error {
                    EnclaveError::RootSigningLocked | EnclaveError::RootNotUnlocked => ProjectError::SharingRootLocked,
                    error => ProjectError::SharingEnclave(Box::new(error)),
                })?
                .signed_bytes
        } else {
            let machine = self
                .machine_signer
                .as_ref()
                .and_then(ServiceReader::get)
                .ok_or(ProjectError::SharingPending)?;
            machine
                .sign_machine_record(SignMachineRecordInput {
                    domain: binding.domain,
                    record: SignableMachineRecord::MemberValidatorSplitChanged(body),
                })
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                .signed_bytes
        };
        let record = serde_json::from_slice(&signed_bytes).map_err(ProjectError::SharingSerialization)?;
        let submitted = dispatch_submit_member_validator_split_changed(
            &self.context,
            SubmitMemberValidatorSplitChangedInput {
                domain: binding.domain,
                record,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let status = dispatch_get_submission_status(
            &self.context,
            GetSubmissionStatusInput {
                domain: binding.domain,
                event_id: submitted.event_id,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .status;
        let result_status = Self::split_submission_status(status);
        self.participation(binding.domain, member, result_status)
            .await
    }

    async fn read_participation(&self, project_id: &str) -> Result<ProjectMyCollectiveParticipation, ProjectError> {
        let binding = self.binding(project_id).await?;
        let identity = self.identity().await?;
        let member = identity.user_id.ok_or(ProjectError::SharingPending)?;
        self.member(binding.domain, member).await?;
        self.participation(binding.domain, member, MemberParticipationStatus::Committed)
            .await
    }
}

/// Hands one decision to the landing worker and waits for its typed result, off the Project actor.
pub(super) async fn land_execution(
    sender: Option<mpsc::Sender<ExecutionLandingRequest>>,
    execution_id: FlowExecutionId,
    decision: LandingOutcome,
    commit_message: Option<String>,
) -> Result<(), ProjectError> {
    let sender = sender.ok_or(WorkspaceError::LandingHandoffUnavailable)?;
    let (reply, response) = oneshot::channel();
    sender
        .send(ExecutionLandingRequest {
            execution_id,
            decision,
            commit_message,
            reply,
        })
        .await
        .map_err(|_| WorkspaceError::LandingHandoffUnavailable)?;
    response
        .await
        .map_err(|_| WorkspaceError::LandingHandoffUnavailable)??;
    Ok(())
}

/// Single owner of Project records in the shared application database.
pub(super) struct Actor {
    pub(super) config_dir: PathBuf,
    pub(super) roots: ProfileRoots,
    pub(super) settings: UserSettings,
    requests: mpsc::Receiver<ProjectRequest>,
    pub(super) broadcasts: mpsc::Sender<ProjectBroadcast>,
    pub(super) tickets: ServiceReader<dyn TicketSudoService>,
    pub(super) discuss: Option<ServiceReader<dyn DiscussStreamingService>>,
    pub(super) gate: Option<ServiceReader<dyn GateSudoService>>,
    pub(super) enclave: Option<ServiceReader<dyn EnclaveManagementService>>,
    root_signing: Option<ServiceReader<dyn EnclaveRootSigningService>>,
    pub(super) machine_signing: Option<ServiceReader<dyn CoordinationSigningService>>,
    sharing_lock: Arc<Mutex<()>>,
    pub(super) auth: Option<ServiceReader<dyn AuthSudoService>>,
    pub(super) delegation_peer: Option<DelegationPeer>,
    pub(super) machine_peer: Option<MachinePeerServices>,
    pub(super) landing: Option<mpsc::Sender<ExecutionLandingRequest>>,
    pub(super) stage_review_lock: Arc<Mutex<()>>,
    pub(super) workspace_hook: Option<Arc<YachWorkspaceHook>>,
    pub(super) context: BusRpcContext,
    pub(super) sharing_bootstrap_descriptors: Option<Vec<QualifiedOperation>>,
    pub(super) publishing_shared_records: Option<ServiceReader<dyn PublishingSharedRecordsService>>,
    pub(super) vault_registry: Arc<dyn VaultRegistry>,
}

impl Actor {
    async fn recover_authority_submissions(
        config_dir: PathBuf,
        context: BusRpcContext,
        auth: Option<Arc<dyn AuthSudoService>>,
        descriptors: Option<Vec<QualifiedOperation>>,
    ) -> Result<(), ProjectError> {
        let database = open_local_db(&config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(AUTHORITY_SUBMISSION_RECOVERY_SQL, ())
            .await?;
        let mut pending = Vec::new();
        while let Some(row) = rows.next().await? {
            pending.push((
                row.get::<String>(0)?,
                row.get::<String>(1)?,
                row.get::<String>(2)?,
                row.get::<Vec<u8>>(3)?,
                row.get::<String>(4)?,
                row.get::<String>(5)?,
                row.get::<Vec<u8>>(6)?,
                row.get::<String>(7)?,
            ));
        }
        drop(rows);
        for (kind, source_domain, source_user, proof_set, proof_set_id, target_domain, bytes, event_id) in pending {
            if !matches!(
                kind.as_str(),
                "member_authority_updated"
                    | "personal_machine_bound"
                    | "personal_machine_unbound"
                    | "personal_user_root_rotated"
            ) {
                continue;
            }
            if authority_set_id(&proof_set) != proof_set_id {
                return Err(ProjectError::SharingPending);
            }
            let domain = serde_json::from_str(&target_domain)?;
            let event_id = coordination_event_id_from_hex(&event_id).ok_or(ProjectError::SharingPending)?;
            let status = dispatch_get_submission_status(&context, GetSubmissionStatusInput { domain, event_id })
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                .status;
            let status = match status {
                SubmissionStatus::Absent => {
                    match kind.as_str() {
                        "member_authority_updated" => {
                            let record = serde_json::from_slice(&bytes)?;
                            dispatch_submit_member_authority_updated(
                                &context,
                                SubmitMemberAuthorityUpdatedInput { domain, record },
                            )
                            .await
                            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                        }
                        "personal_machine_bound" => {
                            let record = serde_json::from_slice(&bytes)?;
                            dispatch_bind_machine(&context, BindMachineInput { domain, record })
                                .await
                                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                        }
                        "personal_machine_unbound" => {
                            let record = serde_json::from_slice(&bytes)?;
                            dispatch_unbind_machine(&context, UnbindMachineInput { domain, record })
                                .await
                                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                        }
                        "personal_user_root_rotated" => {
                            let record = serde_json::from_slice(&bytes)?;
                            dispatch_rotate_user_root_key(&context, RotateUserRootKeyInput { domain, record })
                                .await
                                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
                        }
                        _ => return Err(ProjectError::SharingPending),
                    }
                    dispatch_get_submission_status(&context, GetSubmissionStatusInput { domain, event_id })
                        .await
                        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                        .status
                }
                status => status,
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
                        kind.as_str(),
                        source_domain.as_str(),
                        source_user.as_str(),
                        proof_set_id.as_str(),
                        target_domain.as_str(),
                    ),
                )
                .await?;
        }
        Self::reconcile_owner_sharing_grants(config_dir, context, auth, descriptors, false).await?;
        Ok(())
    }

    /// Rebuilds sharing relationships from committed members and their certified machines.
    pub(super) async fn reconcile_owner_sharing_grants(
        config_dir: PathBuf,
        context: BusRpcContext,
        auth: Option<Arc<dyn AuthSudoService>>,
        descriptors: Option<Vec<QualifiedOperation>>,
        clear_before_reconcile: bool,
    ) -> Result<(), ProjectError> {
        let auth = auth.ok_or(ProjectError::SharingPending)?;
        let peers = auth
            .list_peers(ListPeersInput {})
            .await
            .map_err(ProjectError::Auth)?;
        let mut confirmed = Vec::new();
        for record in peers
            .peers
            .into_iter()
            .filter(|peer| peer.state == PeerTrustState::Confirmed)
        {
            confirmed.push((MachineIssuerId::from(record.peer), record));
        }
        if clear_before_reconcile {
            for (peer, record) in &confirmed {
                if let Some(relationships) = &record.relationships {
                    for relationship in relationships
                        .keys()
                        .filter(|key| key.0.starts_with("sharing:"))
                    {
                        auth.set_peer_relationship(SetPeerRelationshipInput {
                            peer: peer.clone(),
                            relationship: relationship.clone(),
                            grants: None,
                        })
                        .await
                        .map_err(ProjectError::Auth)?;
                    }
                }
            }
        }
        let database = open_local_db(&config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_ENABLED_COLLECTIVE_BINDINGS_SQL, ())
            .await?;
        let mut bindings = Vec::new();
        while let Some(row) = rows.next().await? {
            bindings.push(serde_json::from_str::<DomainId>(&row.get::<String>(1)?)?);
        }
        drop(rows);
        let operations = approved_sharing_operations(descriptors.as_deref().ok_or(ProjectError::SharingPending)?);
        let grants = PeerGrants {
            protocols: [NativeProtocol::Bus, NativeProtocol::Gossip, NativeProtocol::Blobs]
                .into_iter()
                .collect(),
            operations: OperationGrants::Only(operations.into_iter().collect()),
        };
        let mut expected = Vec::<((MachineIssuerId, RelationshipKey), PeerGrants)>::new();
        for domain in bindings {
            let members = dispatch_list_members(&context, ListMembersInput { domain })
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                .records;
            for member in members
                .into_iter()
                .filter(|member| member.status == MemberStatus::Active)
            {
                let authority = dispatch_get_member_authority(
                    &context,
                    GetMemberAuthorityInput {
                        domain,
                        member: member.member,
                    },
                )
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                .authority
                .ok_or(ProjectError::SharingPending)?;
                for certificate in authority.certified_machines {
                    let peer = certificate
                        .machine_key
                        .to_string()
                        .parse::<MachineIssuerId>()
                        .map_err(|_| ProjectError::PeerIdentityMismatch)?;
                    if confirmed.iter().any(|(known, _)| known == &peer) {
                        let relationship =
                            RelationshipKey("sharing:".to_owned() + coordination_id_hex(&domain.0).as_str());
                        if !expected
                            .iter()
                            .any(|((known_peer, known_relationship), _)| {
                                known_peer == &peer && known_relationship == &relationship
                            })
                        {
                            expected.push(((peer, relationship), grants.clone()));
                        }
                    }
                }
            }
        }
        if !clear_before_reconcile {
            for (peer, record) in &confirmed {
                if let Some(relationships) = &record.relationships {
                    for relationship in relationships
                        .keys()
                        .filter(|key| key.0.starts_with("sharing:"))
                    {
                        if !expected
                            .iter()
                            .any(|((expected_peer, expected_relationship), _)| {
                                expected_peer == peer && expected_relationship == relationship
                            })
                        {
                            auth.set_peer_relationship(SetPeerRelationshipInput {
                                peer: peer.clone(),
                                relationship: relationship.clone(),
                                grants: None,
                            })
                            .await
                            .map_err(ProjectError::Auth)?;
                        }
                    }
                }
            }
        }
        for ((peer, relationship), grants) in expected {
            let already_current = !clear_before_reconcile
                && confirmed.iter().any(|(known, record)| {
                    known == &peer
                        && record
                            .relationships
                            .as_ref()
                            .and_then(|relationships| relationships.get(&relationship))
                            == Some(&grants)
                });
            if !already_current {
                auth.set_peer_relationship(SetPeerRelationshipInput {
                    peer,
                    relationship,
                    grants: Some(grants),
                })
                .await
                .map_err(ProjectError::Auth)?;
            }
        }
        Ok(())
    }

    async fn reconcile_sharing_notices(
        config_dir: PathBuf,
        context: BusRpcContext,
        auth: Option<Arc<dyn AuthSudoService>>,
        descriptors: Option<Vec<QualifiedOperation>>,
        broadcasts: mpsc::Sender<ProjectBroadcast>,
    ) {
        let Ok(database) = open_local_db(&config_dir).await else {
            return;
        };
        let Ok(connection) = connect_database(&database).await else {
            return;
        };
        let Ok(mut rows) = connection
            .query(LIST_SHARING_NOTICE_SUBMISSIONS_SQL, ())
            .await
        else {
            return;
        };
        let mut submissions = Vec::new();
        while let Ok(Some(row)) = rows.next().await {
            let record = (row.get::<String>(0), row.get::<Vec<u8>>(1), row.get::<String>(2));
            if let (Ok(domain), Ok(bytes), Ok(event_id)) = record {
                submissions.push((domain, bytes, event_id));
            }
        }
        drop(rows);
        for (domain, bytes, event_id) in submissions {
            let Ok(domain) = serde_json::from_str::<DomainId>(&domain) else {
                continue;
            };
            let Ok(event_id) = serde_json::from_str::<CoordinationEventId>(&event_id) else {
                continue;
            };
            let Ok(status) =
                dispatch_get_submission_status(&context, GetSubmissionStatusInput { domain, event_id }).await
            else {
                continue;
            };
            let phase = match status.status {
                SubmissionStatus::Absent => {
                    let Ok(record) = serde_json::from_slice(&bytes) else {
                        continue;
                    };
                    if dispatch_submit_sharing_notice(&context, SubmitSharingNoticeInput { domain, record })
                        .await
                        .is_ok()
                    {
                        "pending"
                    } else {
                        "prepared"
                    }
                }
                SubmissionStatus::Pending => "pending",
                SubmissionStatus::Committed { .. } => "committed",
                SubmissionStatus::Rejected { .. } => "rejected",
            };
            // Notice rows store `event_id` as serde JSON (see the insert paths), so the key must match.
            let Ok(event_id_text) = serde_json::to_string(&event_id) else {
                continue;
            };
            let _ = connection
                .execute(MARK_SHARING_NOTICE_SUBMISSION_SQL, (phase, event_id_text.as_str()))
                .await;
        }
        let Ok(mut rows) = connection.query(LIST_SHARING_APPROVALS_SQL, ()).await else {
            return;
        };
        let mut approvals = Vec::new();
        while let Ok(Some(row)) = rows.next().await {
            if let (Ok(owner), Ok(domain), Ok(invitation), Ok(user), Ok(decision)) = (
                row.get::<String>(0),
                row.get::<String>(1),
                row.get::<String>(2),
                row.get::<String>(3),
                row.get::<Option<Vec<u8>>>(4),
            ) && let Some(decision) = decision
            {
                approvals.push((owner, domain, invitation, user, decision));
            }
        }
        drop(rows);
        for (owner, domain, invitation, user, bytes) in approvals {
            let Ok(decision) = serde_json::from_slice::<SignedBody<MembershipDecision>>(&bytes) else {
                continue;
            };
            if !decision.body.approved {
                continue;
            }
            let Ok(owner) = owner.parse::<MachineIssuerId>() else {
                continue;
            };
            let Ok(domain) = serde_json::from_str::<DomainId>(&domain) else {
                continue;
            };
            let Ok(invitation) = serde_json::from_str::<InvitationId>(&invitation) else {
                continue;
            };
            let Ok(user) = serde_json::from_str::<UserId>(&user) else {
                continue;
            };
            if let Err(error) = Self::apply_recipient_approval(
                config_dir.clone(),
                context.clone(),
                auth.clone(),
                descriptors.clone(),
                broadcasts.clone(),
                owner,
                SharingNoticeKey {
                    collective_domain: domain,
                    invitation,
                    target_user: user,
                },
            )
            .await
            {
                tracing::warn!(%error, "project sharing approval recovery deferred");
            }
        }
    }

    fn spawn_sharing_recovery(&self, reads: &mut JoinSet<()>) {
        let config_dir = self.config_dir.clone();
        let context = self.context.clone();
        let auth = self.auth.as_ref().and_then(ServiceReader::get);
        let descriptors = self.sharing_bootstrap_descriptors.clone();
        let authority_config = self.config_dir.clone();
        let authority_context = self.context.clone();
        let authority_auth = self.auth.as_ref().and_then(ServiceReader::get);
        let authority_descriptors = self.sharing_bootstrap_descriptors.clone();
        reads.spawn(async move {
            let started = Instant::now();
            if let Err(error) = Self::recover_authority_submissions(
                authority_config,
                authority_context,
                authority_auth,
                authority_descriptors,
            )
            .await
            {
                tracing::warn!(%error, "project authority submissions remain unreconciled");
            }
            tracing::debug!(
                elapsed_ms = started.elapsed().as_millis(),
                "Project authority recovery finished"
            );
        });
        reads.spawn(async move {
            let started = Instant::now();
            if let Err(error) =
                Self::reconcile_owner_sharing_grants(config_dir, context, auth, descriptors, false).await
            {
                tracing::warn!(%error, "project sharing grants remain unreconciled");
            }
            tracing::debug!(
                elapsed_ms = started.elapsed().as_millis(),
                "Project sharing grant recovery finished"
            );
        });
        let notices = Self::reconcile_sharing_notices(
            self.config_dir.clone(),
            self.context.clone(),
            self.auth.as_ref().and_then(ServiceReader::get),
            self.sharing_bootstrap_descriptors.clone(),
            self.broadcasts.clone(),
        );
        reads.spawn(async move {
            let started = Instant::now();
            notices.await;
            tracing::debug!(
                elapsed_ms = started.elapsed().as_millis(),
                "Project sharing notice recovery finished"
            );
        });
        let work = SharingWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            signer: self.root_signing.as_ref().and_then(ServiceReader::get),
        };
        let lock = self.sharing_lock.clone();
        let machine_signer = self.machine_signing.as_ref().and_then(ServiceReader::get);
        let enclave = self.enclave.as_ref().and_then(ServiceReader::get);
        reads.spawn(async move {
            let started = Instant::now();
            let Ok(database) = open_local_db(&work.config_dir).await else {
                return;
            };
            let Ok(connection) = connect_database(&database).await else {
                return;
            };
            let Ok(mut rows) = connection
                .query(LIST_ENABLING_COLLECTIVE_BINDINGS_SQL, ())
                .await
            else {
                return;
            };
            let mut projects = Vec::new();
            while let Ok(Some(row)) = rows.next().await {
                if let Ok(id) = row.get::<String>(0) {
                    projects.push(id);
                }
            }
            drop(rows);
            for project in projects {
                let _guard = lock.lock().await;
                if let Err(error) = work
                    .run(&project, false, machine_signer.clone(), enclave.clone())
                    .await
                {
                    tracing::warn!(%error, "project sharing recovery deferred");
                }
            }
            tracing::debug!(
                elapsed_ms = started.elapsed().as_millis(),
                "Project collective recovery finished"
            );
        });
    }

    async fn spawn_project_sharing(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let (project_id, enable) = match &request.payload {
            ProjectRequestPayload::EnableProjectSharing { project_id } => (project_id.clone(), true),
            ProjectRequestPayload::ReadProjectSharing { project_id } => (project_id.clone(), false),
            _ => unreachable!(),
        };
        let project = self.load_project(&project_id).await;
        let work = SharingWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            signer: self.root_signing.as_ref().and_then(ServiceReader::get),
        };
        let lock = self.sharing_lock.clone();
        let machine_signer = self.machine_signing.as_ref().and_then(ServiceReader::get);
        let enclave = self.enclave.as_ref().and_then(ServiceReader::get);
        reads.spawn(async move {
            let result = async {
                let project = project?.ok_or(ProjectError::NotFound)?;
                if enable && project.local_root().is_err() {
                    return Err(ProjectError::SharingNotOwner);
                }
                let _guard = lock.lock().await;
                let state = work
                    .run(&project_id, enable, machine_signer, enclave)
                    .await?;
                Ok(ProjectResponse::ProjectSharingRead { state })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    async fn spawn_member_work(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let project_id = match &request.payload {
            ProjectRequestPayload::RegisterMemberMachine { project_id }
            | ProjectRequestPayload::SetMyValidatorSplit { project_id, .. }
            | ProjectRequestPayload::ReadMyCollectiveParticipation { project_id } => project_id.clone(),
            _ => unreachable!(),
        };
        let project = self.load_project(&project_id).await;
        let work = MemberWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            machine_signer: self.machine_signing.clone(),
            root_signer: self.root_signing.as_ref().and_then(ServiceReader::get),
            enclave: self.enclave.as_ref().and_then(ServiceReader::get),
            auth: self.auth.as_ref().and_then(ServiceReader::get),
            sharing_bootstrap_descriptors: self.sharing_bootstrap_descriptors.clone(),
        };
        let lock = self.sharing_lock.clone();
        reads.spawn(async move {
            let result = async {
                project?.ok_or(ProjectError::NotFound)?;
                let _guard = lock.lock().await;
                match request.payload {
                    ProjectRequestPayload::RegisterMemberMachine { project_id } => work
                        .register_machine(&project_id)
                        .await
                        .map(|certification| ProjectResponse::MemberMachineRegistered { certification }),
                    ProjectRequestPayload::SetMyValidatorSplit { project_id, parts } => work
                        .set_split(&project_id, parts)
                        .await
                        .map(|state| ProjectResponse::MyValidatorSplitSet { state }),
                    ProjectRequestPayload::ReadMyCollectiveParticipation { project_id } => work
                        .read_participation(&project_id)
                        .await
                        .map(|state| ProjectResponse::MyCollectiveParticipationRead { state }),
                    _ => unreachable!(),
                }
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(super) fn new(
        roots: ProfileRoots,
        settings: UserSettings,
        requests: mpsc::Receiver<ProjectRequest>,
        broadcasts: mpsc::Sender<ProjectBroadcast>,
        tickets: ServiceReader<dyn TicketSudoService>,
        context: BusRpcContext,
    ) -> Self {
        Self {
            config_dir: roots.data_dir().to_owned(),
            roots,
            settings,
            requests,
            broadcasts,
            tickets,
            discuss: None,
            gate: None,
            enclave: None,
            root_signing: None,
            machine_signing: None,
            sharing_lock: Arc::new(Mutex::new(())),
            auth: None,
            delegation_peer: None,
            machine_peer: None,
            landing: None,
            stage_review_lock: Arc::new(Mutex::new(())),
            workspace_hook: None,
            vault_registry: Arc::new(context.clone()),
            context,
            sharing_bootstrap_descriptors: sharing_bootstrap_operations(),
            publishing_shared_records: None,
        }
    }

    pub(super) fn with_publishing_shared_records(
        mut self,
        reader: ServiceReader<dyn PublishingSharedRecordsService>,
    ) -> Self {
        self.publishing_shared_records = Some(reader);
        self
    }

    pub(super) fn with_gate(mut self, gate: ServiceReader<dyn GateSudoService>) -> Self {
        self.gate = Some(gate);
        self
    }

    pub(super) fn with_discuss(mut self, discuss: ServiceReader<dyn DiscussStreamingService>) -> Self {
        self.discuss = Some(discuss);
        self
    }

    pub(super) fn with_workspace_hook(mut self, hook: Option<Arc<YachWorkspaceHook>>) -> Self {
        self.workspace_hook = hook;
        self
    }

    pub(super) fn with_enclave(mut self, enclave: ServiceReader<dyn EnclaveManagementService>) -> Self {
        self.enclave = Some(enclave);
        self
    }

    pub(super) fn with_root_signing(mut self, reader: ServiceReader<dyn EnclaveRootSigningService>) -> Self {
        self.root_signing = Some(reader);
        self
    }

    pub(super) fn with_machine_signing(mut self, reader: ServiceReader<dyn CoordinationSigningService>) -> Self {
        self.machine_signing = Some(reader);
        self
    }

    pub(super) fn with_auth(mut self, auth: ServiceReader<dyn AuthSudoService>) -> Self {
        self.auth = Some(auth);
        self
    }

    pub(super) fn with_delegation_peer(mut self, peer: Option<DelegationPeer>) -> Self {
        self.delegation_peer = peer;
        self
    }

    pub(super) fn with_machine_peer(mut self, peer: Option<MachinePeerServices>) -> Self {
        self.machine_peer = peer;
        self
    }

    pub(super) fn with_landing(mut self, landing: mpsc::Sender<ExecutionLandingRequest>) -> Self {
        self.landing = Some(landing);
        self
    }

    async fn read_sharing_identity(&self) -> Result<ProjectResponse, ProjectError> {
        let personal = dispatch_read_personal_chain_state(&self.context, ReadPersonalChainStateInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .state;
        let source_domain = match personal {
            PersonalChainState::Hosted { domain, .. } => domain,
            _ => return Err(ProjectError::SharingPending),
        };
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        let user = identity
            .user_id
            .ok_or(ProjectError::SharingHandshakeUnauthorized)?;
        let machine = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
            .status
            .transport_identity;
        let enclave = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        let bundle = enclave
            .read_certificate_history(ReadCertificateHistoryInput { user_id: user })
            .await
            .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
            .bundle;
        let certificate = bundle
            .bindings
            .into_iter()
            .rev()
            .find(|binding| binding.body.user == user && binding.body.machine_key.to_string() == machine.to_string())
            .ok_or(ProjectError::SharingHandshakeUnauthorized)?;
        Ok(ProjectResponse::SharingIdentityRead {
            proof: SharingIdentityProof {
                source_domain,
                certificate,
            },
        })
    }

    async fn deliver_sharing_decision(work: SharingDecisionWork) -> Result<ProjectResponse, ProjectError> {
        let SharingDecisionWork {
            config_dir,
            context,
            machine_signer,
            auth,
            descriptors,
            broadcasts,
            owner_peer,
            evidence,
        } = work;
        let decision = evidence.decision;
        let key = SharingNoticeKey {
            collective_domain: decision.body.domain,
            invitation: decision.body.invitation,
            target_user: decision.body.member,
        };
        let database = open_local_db(&config_dir).await?;
        let connection = connect_database(&database).await?;
        let collective_domain = serde_json::to_string(&key.collective_domain)?;
        let invitation_id = serde_json::to_string(&key.invitation)?;
        let target_user = serde_json::to_string(&key.target_user)?;
        let mut rows = connection
            .query(
                READ_SHARING_INVITATION_SQL,
                (collective_domain.as_str(), invitation_id.as_str(), target_user.as_str()),
            )
            .await?;
        let row = rows
            .next()
            .await?
            .ok_or(ProjectError::SharingHandshakeUnauthorized)?;
        let recorded_owner: String = row.get(0)?;
        let invitation: SignedBody<Invitation> = serde_json::from_slice(&row.get::<Vec<u8>>(2)?)?;
        let descriptor: SignedBody<GenesisDescriptor> = serde_json::from_slice(&row.get::<Vec<u8>>(4)?)?;
        drop(rows);
        if recorded_owner != owner_peer.to_string()
            || decision.signer != descriptor.body.owner_root
            || decision.body.domain != invitation.body.domain
            || decision.body.invitation != invitation.body.invitation
            || decision.body.member != invitation.body.target_user
            || decision.body.proof != invitation.body.proof
        {
            return Err(ProjectError::SharingHandshakeUnauthorized);
        }
        let decision_bytes = serde_json::to_vec(&decision)?;
        connection
            .execute(
                SET_SHARING_DECISION_SQL,
                (
                    decision_bytes.as_slice(),
                    collective_domain.as_str(),
                    invitation_id.as_str(),
                    target_user.as_str(),
                    decision_bytes.as_slice(),
                ),
            )
            .await?;
        let mut decision_rows = connection
            .query(
                READ_SHARING_INVITATION_SQL,
                (collective_domain.as_str(), invitation_id.as_str(), target_user.as_str()),
            )
            .await?;
        let decision_row = decision_rows
            .next()
            .await?
            .ok_or(ProjectError::SharingHandshakeUnauthorized)?;
        if decision_row.get::<Option<Vec<u8>>>(3)? != Some(decision_bytes.clone()) {
            return Err(ProjectError::ConflictingSharingResponse);
        }
        drop(decision_rows);
        let mut notice_rows = connection
            .query(
                READ_SHARING_NOTICE_SUBMISSION_SQL,
                (
                    collective_domain.as_str(),
                    invitation_id.as_str(),
                    target_user.as_str(),
                    0_i64,
                ),
            )
            .await?;
        let notice_row = notice_rows
            .next()
            .await?
            .ok_or(ProjectError::SharingPending)?;
        let personal_domain: DomainId = serde_json::from_str(&notice_row.get::<String>(0)?)?;
        let previous: SignedBody<SharingNotice> = serde_json::from_slice(&notice_row.get::<Vec<u8>>(1)?)?;
        drop(notice_rows);
        let decision_state = if decision.body.approved {
            SharingDecision::Approved
        } else {
            SharingDecision::Denied
        };
        let notice = SharingNotice {
            revision: previous
                .body
                .revision
                .checked_add(1)
                .ok_or(ProjectError::ConflictingSharingResponse)?,
            state: SharingNoticeState::Decided(decision_state),
            decision: Some(decision),
            ..previous.body
        };
        let signer = machine_signer
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        let signed = signer
            .sign_machine_record(SignMachineRecordInput {
                domain: personal_domain,
                record: SignableMachineRecord::SharingNotice(Box::new(notice)),
            })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let event_id = serde_json::to_string(&signed.event_id)?;
        let personal_domain_text = serde_json::to_string(&personal_domain)?;
        connection
            .execute(
                INSERT_SHARING_NOTICE_SUBMISSION_SQL,
                (
                    collective_domain.as_str(),
                    invitation_id.as_str(),
                    target_user.as_str(),
                    1_i64,
                    personal_domain_text.as_str(),
                    signed.signed_bytes.as_slice(),
                    event_id.as_str(),
                    "prepared",
                ),
            )
            .await?;
        if matches!(
            dispatch_get_submission_status(
                &context,
                GetSubmissionStatusInput {
                    domain: personal_domain,
                    event_id: signed.event_id
                }
            )
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .status,
            SubmissionStatus::Absent
        ) {
            let record = serde_json::from_slice(&signed.signed_bytes)?;
            dispatch_submit_sharing_notice(
                &context,
                SubmitSharingNoticeInput {
                    domain: personal_domain,
                    record,
                },
            )
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        }
        if decision_state == SharingDecision::Approved {
            Self::apply_recipient_approval(config_dir, context, auth, descriptors, broadcasts, owner_peer, key).await?;
        }
        Ok(ProjectResponse::SharingDecisionDelivered)
    }

    async fn apply_recipient_approval(
        config_dir: PathBuf,
        context: BusRpcContext,
        auth_service: Option<Arc<dyn AuthSudoService>>,
        sharing_bootstrap_descriptors: Option<Vec<QualifiedOperation>>,
        broadcasts: mpsc::Sender<ProjectBroadcast>,
        owner_peer: MachineIssuerId,
        key: SharingNoticeKey,
    ) -> Result<(), ProjectError> {
        let database = open_local_db(&config_dir).await?;
        let connection = connect_database(&database).await?;
        let domain_text = serde_json::to_string(&key.collective_domain)?;
        let invitation_text = serde_json::to_string(&key.invitation)?;
        let user_text = serde_json::to_string(&key.target_user)?;
        let mut rows = connection
            .query(
                READ_SHARING_INVITATION_SQL,
                (domain_text.as_str(), invitation_text.as_str(), user_text.as_str()),
            )
            .await?;
        let row = rows
            .next()
            .await?
            .ok_or(ProjectError::SharingHandshakeUnauthorized)?;
        let recorded_owner = row.get::<String>(0)?;
        let invitation: SignedBody<Invitation> = serde_json::from_slice(&row.get::<Vec<u8>>(2)?)?;
        let decision: Option<Vec<u8>> = row.get(3)?;
        let descriptor: SignedBody<GenesisDescriptor> = serde_json::from_slice(&row.get::<Vec<u8>>(4)?)?;
        let fingerprint: GenesisFingerprint = serde_json::from_str(&row.get::<String>(5)?)?;
        let snapshot_hash: Option<RecordHash> = row
            .get::<Option<String>>(6)?
            .map(|value| serde_json::from_str(&value))
            .transpose()?;
        drop(rows);
        let decision: SignedBody<MembershipDecision> =
            serde_json::from_slice(&decision.ok_or(ProjectError::SharingPending)?)?;
        let computed = GenesisFingerprint(SharingWork::digest(&serde_json::to_vec(&descriptor)?)?);
        let owner_key = gix::ObjectId::from_hex(owner_peer.to_string().as_bytes())
            .map_err(|_| ProjectError::SharingHandshakeUnauthorized)?;
        let owner_key_bytes: [u8; 32] = owner_key
            .as_bytes()
            .try_into()
            .map_err(|_| ProjectError::SharingHandshakeUnauthorized)?;
        if recorded_owner != owner_peer.to_string()
            || decision.signer != descriptor.body.owner_root
            || decision.body.domain != key.collective_domain
            || decision.body.invitation != key.invitation
            || decision.body.member != key.target_user
            || !decision.body.approved
            || decision.body.root != invitation.body.target_root
            || decision.body.proof != invitation.body.proof
            || invitation.body.domain != key.collective_domain
            || invitation.body.invitation != key.invitation
            || invitation.body.target_user != key.target_user
            || descriptor.body.domain != key.collective_domain
            || descriptor.body.kind != ChainKind::Collective
            || descriptor.body.owner_root != invitation.signer
            || descriptor.body.creator_machine.0 != owner_key_bytes
            || fingerprint != computed
            || snapshot_hash.is_none()
        {
            return Err(ProjectError::SharingHandshakeUnauthorized);
        }
        let owner_machine = PublicKey(owner_key_bytes);
        let mut alias = coordination_id_hex(&key.target_user.0);
        alias.push(':');
        alias.push_str(&coordination_id_hex(&key.invitation.0));
        let mut project_bytes = [0_u8; 16];
        project_bytes.copy_from_slice(&key.collective_domain.0[..16]);
        let project_id = Uuid::from_bytes(project_bytes).to_string();
        let existing = {
            let database = open_local_db(&config_dir).await?;
            let connection = connect_database(&database).await?;
            let mut rows = connection
                .query(READ_COLLECTIVE_BINDING_SQL, (project_id.as_str(),))
                .await?;
            if let Some(row) = rows.next().await? {
                let bound_domain: DomainId = serde_json::from_str(&row.get::<String>(0)?)?;
                let bound_owner: UserId = serde_json::from_str(&row.get::<String>(1)?)?;
                let bound_fingerprint: GenesisFingerprint = serde_json::from_str(&row.get::<String>(2)?)?;
                if bound_domain != key.collective_domain
                    || bound_owner != descriptor.body.owner_user
                    || bound_fingerprint != fingerprint
                {
                    return Err(ProjectError::SharingHandshakeUnauthorized);
                }
                true
            } else {
                false
            }
        };
        if !existing {
            let database = open_local_db(&config_dir).await?;
            let mut connection = connect_database(&database).await?;
            let transaction = connection.transaction().await?;
            transaction
                .execute(
                    REGISTER_KNOWN_PROJECT_SQL,
                    (project_id.as_str(), alias.trim(), created_at()?, "yach_agent"),
                )
                .await?;
            transaction
                .execute(
                    INSERT_COMPARISON_BASE_SQL,
                    (project_id.as_str(), Option::<&str>::None, "at_creation"),
                )
                .await?;
            let owner_text = serde_json::to_string(&descriptor.body.owner_user)?;
            let fingerprint_text = serde_json::to_string(&fingerprint)?;
            transaction
                .execute(
                    INSERT_COLLECTIVE_BINDING_SQL,
                    (
                        project_id.as_str(),
                        domain_text.as_str(),
                        owner_text.as_str(),
                        fingerprint_text.as_str(),
                    ),
                )
                .await?;
            transaction
                .execute(
                    ENABLE_COLLECTIVE_BINDING_SQL,
                    (project_id.as_str(), domain_text.as_str()),
                )
                .await?;
            transaction.commit().await?;
            let _ = broadcasts
                .send(ProjectBroadcast::ProjectCreated { project_id })
                .await;
        }
        let auth = auth_service.ok_or(ProjectError::SharingPending)?;
        let bootstrap = sharing_bootstrap_descriptors
            .as_deref()
            .ok_or(ProjectError::SharingPending)?;
        let operations = approved_sharing_operations(bootstrap);
        auth.set_peer_relationship(SetPeerRelationshipInput {
            peer: owner_peer,
            relationship: RelationshipKey(
                "sharing:".to_owned() + coordination_id_hex(&key.collective_domain.0).as_str(),
            ),
            grants: Some(PeerGrants {
                protocols: [NativeProtocol::Bus, NativeProtocol::Gossip, NativeProtocol::Blobs]
                    .into_iter()
                    .collect(),
                operations: OperationGrants::Only(operations.into_iter().collect()),
            }),
        })
        .await
        .map_err(ProjectError::Auth)?;
        dispatch_join_chain(
            &context,
            JoinChainInput {
                descriptor,
                expected_snapshot_hash: snapshot_hash,
                participants: vec![owner_machine],
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        Ok(())
    }

    async fn deliver_sharing_invitation(
        &self,
        receipt: SharingInvitationReceipt,
    ) -> Result<ProjectResponse, ProjectError> {
        let invite = &receipt.invitation.body;
        if receipt.key.collective_domain != invite.domain
            || receipt.key.invitation != invite.invitation
            || receipt.key.target_user != invite.target_user
            || receipt.source_proof != invite.proof
            || receipt.bootstrap.descriptor.body.domain != invite.domain
            || receipt.bootstrap.owner != receipt.bootstrap.descriptor.body.owner_user
            || receipt.bootstrap.owner_root != receipt.bootstrap.descriptor.body.owner_root
            || receipt.invitation.signer != receipt.bootstrap.owner_root
            || receipt.source_proof.certificate.signer != invite.target_root
            || receipt.source_proof.certificate.body.user != invite.target_user
            || receipt.bootstrap.genesis_fingerprint
                != GenesisFingerprint(SharingWork::digest(&serde_json::to_vec(
                    &receipt.bootstrap.descriptor,
                )?)?)
        {
            return Err(ProjectError::SharingHandshakeUnauthorized);
        }
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        if identity.user_id != Some(invite.target_user) {
            return Err(ProjectError::SharingHandshakeUnauthorized);
        }
        let enclave = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        let certificates = enclave
            .read_certificate_history(ReadCertificateHistoryInput {
                user_id: invite.target_user,
            })
            .await
            .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
            .bundle;
        if !certificates
            .bindings
            .contains(&receipt.source_proof.certificate)
            || certificates
                .unbindings
                .iter()
                .any(|record| record.body.machine == receipt.source_proof.certificate.body.machine)
        {
            return Err(ProjectError::SharingHandshakeUnauthorized);
        }
        let personal = dispatch_read_personal_chain_state(&self.context, ReadPersonalChainStateInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .state;
        let PersonalChainState::Hosted {
            domain: personal_domain,
            ..
        } = personal
        else {
            return Err(ProjectError::SharingPending);
        };
        let invitation_bytes = serde_json::to_vec(&receipt.invitation)?;
        let notice = SharingNotice {
            domain: personal_domain,
            key: receipt.key,
            revision: 0,
            state: SharingNoticeState::Invited,
            response: None,
            invitation: receipt.invitation,
            decision: None,
            bootstrap: receipt.bootstrap.clone(),
        };
        let signer = self
            .machine_signing
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        let signed = signer
            .sign_machine_record(SignMachineRecordInput {
                domain: personal_domain,
                record: SignableMachineRecord::SharingNotice(Box::new(notice)),
            })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let key = receipt.key;
        let source_proof = serde_json::to_vec(&receipt.source_proof)?;
        let bootstrap_descriptor = serde_json::to_vec(&receipt.bootstrap.descriptor)?;
        let genesis_fingerprint = serde_json::to_string(&receipt.bootstrap.genesis_fingerprint)?;
        let expected_hash = serde_json::to_string(&receipt.bootstrap.expected_snapshot_hash)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let collective_domain = serde_json::to_string(&key.collective_domain)?;
        let invitation_id = serde_json::to_string(&key.invitation)?;
        let target_user = serde_json::to_string(&key.target_user)?;
        let owner_peer_id = receipt.owner_peer_id.to_string();
        let personal_domain_id = serde_json::to_string(&personal_domain)?;
        let event_id = serde_json::to_string(&signed.event_id)?;
        connection
            .execute(
                INSERT_SHARING_INVITATION_SQL,
                (
                    collective_domain.as_str(),
                    invitation_id.as_str(),
                    target_user.as_str(),
                    owner_peer_id.as_str(),
                    source_proof.as_slice(),
                    invitation_bytes.as_slice(),
                    bootstrap_descriptor.as_slice(),
                    genesis_fingerprint.as_str(),
                    expected_hash.as_str(),
                ),
            )
            .await?;
        let mut stored = connection
            .query(
                READ_SHARING_INVITATION_SQL,
                (collective_domain.as_str(), invitation_id.as_str(), target_user.as_str()),
            )
            .await?;
        let row = stored.next().await?.ok_or(ProjectError::SharingPending)?;
        let matches_receipt = row.get::<String>(0)? == owner_peer_id
            && row.get::<Vec<u8>>(1)? == source_proof
            && row.get::<Vec<u8>>(2)? == invitation_bytes
            && row.get::<Vec<u8>>(4)? == bootstrap_descriptor
            && row.get::<String>(5)? == genesis_fingerprint
            && row.get::<String>(6)? == expected_hash;
        drop(stored);
        if !matches_receipt {
            return Err(ProjectError::ConflictingSharingResponse);
        }
        connection
            .execute(
                INSERT_SHARING_NOTICE_SUBMISSION_SQL,
                (
                    collective_domain.as_str(),
                    invitation_id.as_str(),
                    target_user.as_str(),
                    0_i64,
                    personal_domain_id.as_str(),
                    signed.signed_bytes.as_slice(),
                    event_id.as_str(),
                    "prepared",
                ),
            )
            .await?;
        let status = dispatch_get_submission_status(
            &self.context,
            GetSubmissionStatusInput {
                domain: personal_domain,
                event_id: signed.event_id,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .status;
        if sharing_submission_is_absent(&status) {
            let signed_notice = serde_json::from_slice(&signed.signed_bytes)?;
            dispatch_submit_sharing_notice(
                &self.context,
                SubmitSharingNoticeInput {
                    domain: personal_domain,
                    record: signed_notice,
                },
            )
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        }
        if matches!(status, SubmissionStatus::Rejected { .. }) {
            return Err(ProjectError::SharingRejected);
        }
        Ok(ProjectResponse::SharingInvitationDelivered)
    }

    async fn submit_sharing_acceptance(
        &self,
        requester: MachineIssuerId,
        evidence: SharingAcceptanceEvidence,
    ) -> Result<ProjectResponse, ProjectError> {
        let acceptance = evidence.acceptance;
        let body = &acceptance.body;
        let sender = acceptance
            .signer
            .to_string()
            .parse::<MachineIssuerId>()
            .map_err(|_| ProjectError::SharingHandshakeUnauthorized)?;
        if sender != requester
            || body
                .proof
                .certificate
                .body
                .machine_key
                .to_string()
                .parse::<MachineIssuerId>()
                .ok()
                .as_ref()
                != Some(&requester)
        {
            return Err(ProjectError::SharingHandshakeUnauthorized);
        }
        let invitations = dispatch_list_invitations_for_user(
            &self.context,
            ListInvitationsForUserInput {
                domain: body.domain,
                target_user: body.proof.certificate.body.user,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let pinned = invitations.records.iter().any(|record| {
            record.invitation.invitation == body.invitation
                && record.invitation.revision == body.revision
                && record.invitation.proof == body.proof
        });
        if !pinned {
            return Err(ProjectError::SharingHandshakeUnauthorized);
        }
        dispatch_submit_acceptance(
            &self.context,
            SubmitAcceptanceInput {
                domain: body.domain,
                record: acceptance,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        Ok(ProjectResponse::SharingAcceptanceSubmitted)
    }

    async fn read_addressed_sharing_status(
        &self,
        requester: MachineIssuerId,
        domain: DomainId,
        target_user: UserId,
        invitation_id: InvitationId,
    ) -> Result<ProjectResponse, ProjectError> {
        let invitations =
            dispatch_list_invitations_for_user(&self.context, ListInvitationsForUserInput { domain, target_user })
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let status = invitations.records.into_iter().find(|record| {
            record.invitation.invitation == invitation_id
                && record.invitation.proof.certificate.body.user == target_user
                && record
                    .invitation
                    .proof
                    .certificate
                    .body
                    .machine_key
                    .to_string()
                    .parse::<MachineIssuerId>()
                    .ok()
                    .as_ref()
                    == Some(&requester)
        });
        Ok(ProjectResponse::AddressedSharingStatusRead { status })
    }

    async fn respond_to_sharing_invitation(
        work: SharingInvitationResponseWork,
    ) -> Result<ProjectResponse, ProjectError> {
        let SharingInvitationResponseWork {
            config_dir,
            context,
            machine_signer,
            enclave_reader,
            peer,
            issuer,
            notice_key,
            expected_revision,
            response,
        } = work;
        if expected_revision < 0 {
            return Err(ProjectError::StaleSharingResponse);
        }
        let next_revision = expected_revision
            .checked_add(1)
            .ok_or(ProjectError::StaleSharingResponse)?;
        let domain = Self::read_sharing_personal_domain(&context, enclave_reader.as_ref()).await?;
        let signer = Self::read_sharing_notice_signer(&context, domain, notice_key).await?;
        let first_machine = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
            .await
            .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
            .status
            .transport_identity
            .to_string();
        if signer.to_string() != first_machine {
            return Self::forward_sharing_response(peer.as_ref(), signer, notice_key, expected_revision, response)
                .await;
        }
        let responder =
            Self::verify_local_sharing_responder(&context, enclave_reader.as_ref(), &issuer, notice_key).await?;
        let database = open_local_db(&config_dir).await?;
        let connection = connect_database(&database).await?;
        let keys = SharingInvitationKeyText::new(notice_key)?;
        let row = Self::read_sharing_invitation_row(&connection, &keys).await?;
        if row.source_proof.certificate.body.machine_key.to_string() != responder.to_string() {
            return Err(ProjectError::SharingHandshakeUnauthorized);
        }
        let response_state = match response {
            SharingInvitationResponse::Accept => "accept",
            SharingInvitationResponse::Dismiss => "dismiss",
        };
        Self::apply_sharing_response_revision(
            &connection,
            &keys,
            &row,
            expected_revision,
            next_revision,
            response_state,
        )
        .await?;
        let SharingInvitationRow {
            owner_peer,
            source_proof,
            invitation,
            ..
        } = row;
        let (personal_domain, previous) =
            Self::read_sharing_notice_previous(&connection, &keys, expected_revision).await?;
        let signed_acceptance =
            Self::sign_sharing_acceptance(machine_signer.as_ref(), notice_key, invitation, source_proof, response)
                .await?;
        let signed_notice = Self::record_sharing_notice_submission(
            &connection,
            machine_signer.as_ref(),
            &keys,
            personal_domain,
            previous,
            next_revision,
            response,
        )
        .await?;
        if let Some(acceptance) = signed_acceptance {
            Self::submit_sharing_acceptance_to_owner(peer.as_ref(), owner_peer, responder, acceptance).await?;
        }
        Self::publish_sharing_notice(&context, personal_domain, signed_notice).await?;
        Ok(ProjectResponse::SharingInvitationResponded {
            revision: next_revision,
        })
    }

    /// Resolves the personal domain: the hosted chain's domain, else the enclave certificate anchor.
    async fn read_sharing_personal_domain(
        context: &BusRpcContext,
        enclave_reader: Option<&ServiceReader<dyn EnclaveManagementService>>,
    ) -> Result<DomainId, ProjectError> {
        let personal_state = dispatch_read_personal_chain_state(context, ReadPersonalChainStateInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .state;
        match personal_state {
            PersonalChainState::Hosted { domain, .. } => Ok(domain),
            _ => {
                let enclave = enclave_reader
                    .and_then(ServiceReader::get)
                    .ok_or(ProjectError::SharingPending)?;
                Ok(enclave
                    .read_certificate_anchor(ReadCertificateAnchorInput {})
                    .await
                    .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
                    .domain)
            }
        }
    }

    /// Reads the notice's signer, the machine that owns the response.
    async fn read_sharing_notice_signer(
        context: &BusRpcContext,
        domain: DomainId,
        notice_key: SharingNoticeKey,
    ) -> Result<MachineIssuerId, ProjectError> {
        let notice = dispatch_get_sharing_notice(
            context,
            GetSharingNoticeInput {
                domain,
                key: notice_key,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .record
        .ok_or(ProjectError::StaleSharingResponse)?;
        notice
            .signer
            .ok_or(ProjectError::SharingPending)?
            .to_string()
            .parse::<MachineIssuerId>()
            .map_err(|_| ProjectError::SharingHandshakeUnauthorized)
    }

    /// Hands a response to the machine that owns the notice when this machine is not that owner.
    async fn forward_sharing_response(
        peer: Option<&DelegationPeer>,
        signer: MachineIssuerId,
        notice_key: SharingNoticeKey,
        expected_revision: i64,
        response: SharingInvitationResponse,
    ) -> Result<ProjectResponse, ProjectError> {
        let peer = peer.ok_or(ProjectError::RemoteUnavailable)?;
        let result: SharingInvitationRespondedOutput = peer
            .call(
                signer,
                "respondToSharingInvitation",
                RespondToSharingInvitationInput {
                    notice_key,
                    expected_revision,
                    response,
                },
            )
            .await
            .map_err(map_remote_sharing_response_error)?;
        Ok(ProjectResponse::SharingInvitationResponded {
            revision: result.revision,
        })
    }

    /// Confirms the local machine may respond for the invitation's target user; returns the local machine.
    async fn verify_local_sharing_responder(
        context: &BusRpcContext,
        enclave_reader: Option<&ServiceReader<dyn EnclaveManagementService>>,
        issuer: &MachineIssuerId,
        notice_key: SharingNoticeKey,
    ) -> Result<MachineIssuerId, ProjectError> {
        let identity = dispatch_get_user_public_identity(context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        let target_user = identity
            .user_id
            .ok_or(ProjectError::SharingHandshakeUnauthorized)?;
        if notice_key.target_user != target_user {
            return Err(ProjectError::SharingHandshakeUnauthorized);
        }
        let local_machine = dispatch_read_machine_status(context, ReadMachineStatusInput {})
            .await
            .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
            .status
            .transport_identity;
        let current_root = PublicKey(
            identity
                .local_root_public_key
                .ok_or(ProjectError::SharingHandshakeUnauthorized)?,
        );
        let enclave = enclave_reader
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        let certificate_history = enclave
            .read_certificate_history(ReadCertificateHistoryInput { user_id: target_user })
            .await
            .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
            .bundle;
        if !sharing_issuer_is_authorized(&certificate_history, target_user, current_root, issuer, &local_machine) {
            return Err(ProjectError::SharingHandshakeUnauthorized);
        }
        Ok(local_machine)
    }

    /// Reads the local invitation row that the owner's notice refers to.
    async fn read_sharing_invitation_row(
        connection: &Connection,
        keys: &SharingInvitationKeyText,
    ) -> Result<SharingInvitationRow, ProjectError> {
        let mut rows = connection
            .query(
                READ_SHARING_INVITATION_SQL,
                (
                    keys.collective_domain.as_str(),
                    keys.invitation_id.as_str(),
                    keys.target_user_text.as_str(),
                ),
            )
            .await?;
        let row = rows
            .next()
            .await?
            .ok_or(ProjectError::SharingHandshakeUnauthorized)?;
        let owner_peer: MachineIssuerId = row
            .get::<String>(0)?
            .parse()
            .map_err(|_| ProjectError::SharingHandshakeUnauthorized)?;
        let source_proof: MemberIdentityProof = serde_json::from_slice(&row.get::<Vec<u8>>(1)?)?;
        let invitation: SignedBody<Invitation> = serde_json::from_slice(&row.get::<Vec<u8>>(2)?)?;
        let current_revision: i64 = row.get(7)?;
        let current_state: String = row.get(8)?;
        Ok(SharingInvitationRow {
            owner_peer,
            source_proof,
            invitation,
            current_revision,
            current_state,
        })
    }

    /// Records the response revision once (compare-and-set); a replay of the same response is accepted.
    async fn apply_sharing_response_revision(
        connection: &Connection,
        keys: &SharingInvitationKeyText,
        row: &SharingInvitationRow,
        expected_revision: i64,
        next_revision: i64,
        response_state: &str,
    ) -> Result<(), ProjectError> {
        if row.current_revision != expected_revision {
            if row.current_revision != next_revision || row.current_state != response_state {
                return Err(ProjectError::StaleSharingResponse);
            }
            return Ok(());
        }
        connection
            .execute(
                RECORD_SHARING_RESPONSE_SQL,
                (
                    next_revision,
                    response_state,
                    keys.collective_domain.as_str(),
                    keys.invitation_id.as_str(),
                    keys.target_user_text.as_str(),
                    expected_revision,
                ),
            )
            .await?;
        let mut verify = connection
            .query(
                READ_SHARING_INVITATION_SQL,
                (
                    keys.collective_domain.as_str(),
                    keys.invitation_id.as_str(),
                    keys.target_user_text.as_str(),
                ),
            )
            .await?;
        let verify_row = verify
            .next()
            .await?
            .ok_or(ProjectError::SharingHandshakeUnauthorized)?;
        if verify_row.get::<i64>(7)? != next_revision || verify_row.get::<String>(8)? != response_state {
            return Err(ProjectError::ConflictingSharingResponse);
        }
        Ok(())
    }

    /// Reads the personal domain and the previous notice for the expected revision.
    async fn read_sharing_notice_previous(
        connection: &Connection,
        keys: &SharingInvitationKeyText,
        expected_revision: i64,
    ) -> Result<(DomainId, SignedBody<SharingNotice>), ProjectError> {
        let personal_domain: DomainId = {
            let mut notice_rows = connection
                .query(
                    READ_SHARING_NOTICE_SUBMISSION_SQL,
                    (
                        keys.collective_domain.as_str(),
                        keys.invitation_id.as_str(),
                        keys.target_user_text.as_str(),
                        expected_revision,
                    ),
                )
                .await?;
            let notice_row = notice_rows
                .next()
                .await?
                .ok_or(ProjectError::SharingPending)?;
            serde_json::from_str(&notice_row.get::<String>(0)?)?
        };
        let previous: SignedBody<SharingNotice> = {
            let mut notice_rows = connection
                .query(
                    READ_SHARING_NOTICE_SUBMISSION_SQL,
                    (
                        keys.collective_domain.as_str(),
                        keys.invitation_id.as_str(),
                        keys.target_user_text.as_str(),
                        expected_revision,
                    ),
                )
                .await?;
            let notice_row = notice_rows
                .next()
                .await?
                .ok_or(ProjectError::SharingPending)?;
            serde_json::from_slice(&notice_row.get::<Vec<u8>>(1)?)?
        };
        Ok((personal_domain, previous))
    }

    /// Signs the Acceptance on an Accept response; Dismiss signs nothing.
    async fn sign_sharing_acceptance(
        machine_signer: Option<&ServiceReader<dyn CoordinationSigningService>>,
        notice_key: SharingNoticeKey,
        invitation: SignedBody<Invitation>,
        source_proof: MemberIdentityProof,
        response: SharingInvitationResponse,
    ) -> Result<Option<SignedBody<Acceptance>>, ProjectError> {
        if !matches!(response, SharingInvitationResponse::Accept) {
            return Ok(None);
        }
        let acceptance = Acceptance {
            domain: notice_key.collective_domain,
            invitation: notice_key.invitation,
            revision: invitation.body.revision,
            proof: source_proof,
        };
        let signer = machine_signer
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        let signed = signer
            .sign_machine_record(SignMachineRecordInput {
                domain: notice_key.collective_domain,
                record: SignableMachineRecord::Acceptance {
                    body: acceptance,
                    invitation: Box::new(invitation),
                },
            })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        Ok(Some(serde_json::from_slice(&signed.signed_bytes)?))
    }

    /// Signs the next SharingNotice revision and records it as prepared before effects.
    async fn record_sharing_notice_submission(
        connection: &Connection,
        machine_signer: Option<&ServiceReader<dyn CoordinationSigningService>>,
        keys: &SharingInvitationKeyText,
        personal_domain: DomainId,
        previous: SignedBody<SharingNotice>,
        next_revision: i64,
        response: SharingInvitationResponse,
    ) -> Result<SignedMachineRecordOutput, ProjectError> {
        let notice_response = match response {
            SharingInvitationResponse::Accept => SharingResponse::Accept,
            SharingInvitationResponse::Dismiss => SharingResponse::Dismiss,
        };
        let notice = SharingNotice {
            revision: next_revision as u64,
            state: SharingNoticeState::Responded(notice_response),
            response: Some(notice_response),
            ..previous.body
        };
        let signer = machine_signer
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        let signed_notice = signer
            .sign_machine_record(SignMachineRecordInput {
                domain: personal_domain,
                record: SignableMachineRecord::SharingNotice(Box::new(notice)),
            })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let event_id = serde_json::to_string(&signed_notice.event_id)?;
        let personal_domain_text = serde_json::to_string(&personal_domain)?;
        connection
            .execute(
                INSERT_SHARING_NOTICE_SUBMISSION_SQL,
                (
                    keys.collective_domain.as_str(),
                    keys.invitation_id.as_str(),
                    keys.target_user_text.as_str(),
                    next_revision,
                    personal_domain_text.as_str(),
                    signed_notice.signed_bytes.as_slice(),
                    event_id.as_str(),
                    "prepared",
                ),
            )
            .await?;
        Ok(signed_notice)
    }

    /// Submits the signed Acceptance to the owner machine.
    async fn submit_sharing_acceptance_to_owner(
        peer: Option<&DelegationPeer>,
        owner_peer: MachineIssuerId,
        requester: MachineIssuerId,
        acceptance: SignedBody<Acceptance>,
    ) -> Result<(), ProjectError> {
        let peer = peer.ok_or(ProjectError::SharingPending)?;
        let _: serde_json::Value = peer
            .call(
                owner_peer,
                "submitSharingAcceptance",
                SubmitSharingAcceptanceInput {
                    requester,
                    acceptance: SharingAcceptanceEvidence { acceptance },
                },
            )
            .await
            .map_err(|error| ProjectError::SharingPeerCall(Box::new(error)))?;
        Ok(())
    }

    /// Publishes the prepared notice unless the submission is already present.
    async fn publish_sharing_notice(
        context: &BusRpcContext,
        personal_domain: DomainId,
        signed_notice: SignedMachineRecordOutput,
    ) -> Result<(), ProjectError> {
        let status = dispatch_get_submission_status(
            context,
            GetSubmissionStatusInput {
                domain: personal_domain,
                event_id: signed_notice.event_id,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .status;
        if sharing_submission_is_absent(&status) {
            let record = serde_json::from_slice(&signed_notice.signed_bytes)?;
            dispatch_submit_sharing_notice(
                context,
                SubmitSharingNoticeInput {
                    domain: personal_domain,
                    record,
                },
            )
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        }
        Ok(())
    }

    /// Recreates the pinned collective bootstrap only if it matches the durable fingerprint.
    async fn owner_sharing_bootstrap(
        &self,
        work: &SharingWork,
        binding: &SharingBinding,
        identity: &UserPublicIdentity,
        local_machine: &MachineIssuerId,
    ) -> Result<SharingBootstrap, ProjectError> {
        let root = PublicKey(
            identity
                .local_root_public_key
                .ok_or(ProjectError::SharingNotOwner)?,
        );
        let creator = gix::ObjectId::from_hex(local_machine.to_string().as_bytes())
            .map_err(|_| ProjectError::SharingMalformedRecord)?;
        let creator = PublicKey(
            creator
                .as_bytes()
                .try_into()
                .map_err(|_| ProjectError::SharingMalformedRecord)?,
        );
        let descriptor: SignedBody<GenesisDescriptor> = work
            .sign(
                binding.domain,
                RootRecord::CollectiveGenesis(GenesisDescriptor {
                    domain: binding.domain,
                    kind: ChainKind::Collective,
                    owner_user: binding.owner,
                    owner_root: root,
                    creator_machine: creator,
                    initial_roster: vec![(creator, 1)],
                    rules_version: AUTHORITY_RULES_VERSION,
                }),
            )
            .await?;
        let fingerprint = GenesisFingerprint(SharingWork::digest(&serde_json::to_vec(&descriptor)?)?);
        if fingerprint != binding.fingerprint {
            return Err(ProjectError::SharingGenesisInputsChanged);
        }
        let snapshot = dispatch_export_snapshot(&self.context, ExportSnapshotInput { domain: binding.domain })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .snapshot;
        let descriptor_bytes = serde_json::to_vec(&descriptor)?;
        let descriptor_ref = BlobHash(SharingWork::digest(&descriptor_bytes)?);
        Ok(SharingBootstrap {
            descriptor_ref,
            descriptor,
            genesis_fingerprint: fingerprint,
            expected_snapshot_hash: snapshot.hash,
            owner: binding.owner,
            owner_root: root,
        })
    }

    async fn invite_sharing_member(
        &self,
        project_id: String,
        expected_peer: MachineIssuerId,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        project.local_root()?;
        let work = SharingWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            signer: self.root_signing.as_ref().and_then(ServiceReader::get),
        };
        let binding = work
            .binding(&project_id)
            .await?
            .ok_or(ProjectError::SharingPending)?;
        if binding.state != "enabled" {
            return Err(ProjectError::SharingPending);
        }
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        if identity.user_id != Some(binding.owner) {
            return Err(ProjectError::SharingNotOwner);
        }
        self.confirm_connection(expected_peer.clone(), ConnectionIntent::Sharing)
            .await?;
        let peer = self
            .delegation_peer
            .as_ref()
            .ok_or(ProjectError::SharingHandshakeUnavailable)?;
        let remote: SharingIdentityReadOutput = peer
            .call(
                expected_peer.clone(),
                "readSharingIdentity",
                ReadSharingIdentityInput {},
            )
            .await
            .map_err(|_| ProjectError::SharingHandshakeUnavailable)?;
        let proof = remote.proof;
        if proof
            .certificate
            .body
            .machine_key
            .to_string()
            .parse::<MachineIssuerId>()
            .ok()
            .as_ref()
            != Some(&expected_peer)
        {
            return Err(ProjectError::PeerIdentityMismatch);
        }
        let local_machine = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
            .status
            .transport_identity;
        let mut invite_id = [0_u8; 32];
        getrandom::fill(&mut invite_id).map_err(ProjectError::SharingRandomness)?;
        let invitation = Invitation {
            domain: binding.domain,
            invitation: InvitationId(invite_id),
            revision: 1,
            target_user: proof.certificate.body.user,
            target_root: proof.certificate.signer,
            proof: MemberIdentityProof {
                source_domain: proof.source_domain,
                certificate: proof.certificate.clone(),
            },
        };
        let signed: SignedBody<Invitation> = work
            .sign(binding.domain, RootRecord::Invitation(Box::new(invitation)))
            .await?;

        let bootstrap = self
            .owner_sharing_bootstrap(&work, &binding, &identity, &local_machine)
            .await?;
        let key = SharingNoticeKey {
            collective_domain: binding.domain,
            invitation: signed.body.invitation,
            target_user: signed.body.target_user,
        };
        let domain_text = serde_json::to_string(&binding.domain)?;
        let invitation_text = serde_json::to_string(&key.invitation)?;
        let target_text = serde_json::to_string(&key.target_user)?;
        let source_proof = serde_json::to_vec(&signed.body.proof)?;
        let invitation_bytes = serde_json::to_vec(&signed)?;
        let descriptor_bytes = serde_json::to_vec(&bootstrap.descriptor)?;
        let fingerprint_text = serde_json::to_string(&bootstrap.genesis_fingerprint)?;
        let snapshot_text = serde_json::to_string(&bootstrap.expected_snapshot_hash)?;
        let owner_peer_text = local_machine.to_string();
        let connection = connect_database(&open_local_db(&self.config_dir).await?).await?;
        connection
            .execute(
                INSERT_SHARING_INVITATION_SQL,
                (
                    domain_text.as_str(),
                    invitation_text.as_str(),
                    target_text.as_str(),
                    owner_peer_text.as_str(),
                    source_proof.as_slice(),
                    invitation_bytes.as_slice(),
                    descriptor_bytes.as_slice(),
                    fingerprint_text.as_str(),
                    snapshot_text.as_str(),
                ),
            )
            .await?;
        let event_id = CoordinationEventId::from_bytes(SharingWork::digest(&serde_json::to_vec(
            &SharingOwnerSubmission::Invitation(&signed),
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
            let submitted = dispatch_submit_invitation(
                &self.context,
                SubmitInvitationInput {
                    domain: binding.domain,
                    record: signed.clone(),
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
            SubmissionStatus::Committed { .. } => {
                let receipt = SharingInvitationReceipt {
                    key,
                    owner_peer_id: local_machine,
                    source_proof: signed.body.proof.clone(),
                    invitation: signed,
                    bootstrap,
                };
                let invitation_record = InvitationRecord {
                    invitation: receipt.invitation.body.clone(),
                    acceptance: None,
                    decision: None,
                };
                let _: serde_json::Value = peer
                    .call(
                        expected_peer,
                        "deliverSharingInvitation",
                        DeliverSharingInvitationInput { receipt },
                    )
                    .await
                    .map_err(|_| ProjectError::SharingHandshakeUnavailable)?;
                Ok(ProjectResponse::SharingMemberInvited {
                    invitation: invitation_record,
                })
            }
            SubmissionStatus::Rejected { .. } => Err(ProjectError::SharingRejected),
            SubmissionStatus::Absent | SubmissionStatus::Pending => Err(ProjectError::SharingPending),
        }
    }

    async fn list_sharing_receipts(&self) -> Result<ProjectResponse, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_SHARING_RECEIPTS_SQL, ()).await?;
        let mut receipts = Vec::new();
        while let Some(row) = rows.next().await? {
            let key = SharingNoticeKey {
                collective_domain: serde_json::from_str(&row.get::<String>(0)?)?,
                invitation: serde_json::from_str(&row.get::<String>(1)?)?,
                target_user: serde_json::from_str(&row.get::<String>(2)?)?,
            };
            let response = match row.get::<String>(3)?.as_str() {
                "pending" => SharingReceiptResponseState::Pending,
                "accept" => SharingReceiptResponseState::Accepted,
                "dismiss" => SharingReceiptResponseState::Dismissed,
                _ => return Err(ProjectError::SharingPending),
            };
            let owner_decision = row
                .get::<Option<Vec<u8>>>(4)?
                .map(|bytes| serde_json::from_slice::<SignedBody<MembershipDecision>>(&bytes))
                .transpose()?
                .map(|decision| {
                    if decision.body.approved {
                        SharingDecision::Approved
                    } else {
                        SharingDecision::Denied
                    }
                });
            let revision = u64::try_from(row.get::<i64>(5)?).map_err(|_| ProjectError::SharingMalformedRecord)?;
            let phase = match row.get::<String>(6)?.as_str() {
                "committed" => SharingReceiptPhase::Committed,
                "pending" => SharingReceiptPhase::Admitted,
                "rejected" => SharingReceiptPhase::Rejected,
                "prepared" => SharingReceiptPhase::Prepared,
                _ => return Err(ProjectError::SharingPending),
            };
            let notice = serde_json::from_slice::<SignedBody<SharingNotice>>(&row.get::<Vec<u8>>(7)?)?;
            let signer = Some(
                notice
                    .signer
                    .to_string()
                    .parse::<MachineIssuerId>()
                    .map_err(|_| ProjectError::SharingMalformedRecord)?,
            );
            receipts.push(SharingReceipt {
                key,
                revision,
                phase,
                signer,
                response,
                owner_decision,
            });
        }
        Ok(ProjectResponse::SharingReceiptsListed { receipts })
    }

    async fn list_sharing_acceptances(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        project.local_root()?;
        let work = SharingWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            signer: None,
        };
        let binding = work
            .binding(&project_id)
            .await?
            .ok_or(ProjectError::SharingPending)?;
        if binding.state != "enabled" {
            return Err(ProjectError::SharingPending);
        }
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        if identity.user_id != Some(binding.owner) {
            return Err(ProjectError::SharingNotOwner);
        }
        let domain_text = serde_json::to_string(&binding.domain)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_SHARING_INVITATIONS_SQL, (domain_text.as_str(),))
            .await?;
        let mut targets = std::collections::BTreeSet::new();
        while let Some(row) = rows.next().await? {
            let target: UserId = serde_json::from_str(&row.get::<String>(2)?)?;
            targets.insert(target);
        }
        drop(rows);
        let mut acceptances = Vec::new();
        for target_user in targets {
            let records = dispatch_list_invitations_for_user(
                &self.context,
                ListInvitationsForUserInput {
                    domain: binding.domain,
                    target_user,
                },
            )
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .records;
            acceptances.extend(
                records
                    .into_iter()
                    .filter(|record| record.acceptance.is_some()),
            );
        }
        Ok(ProjectResponse::SharingAcceptancesListed { acceptances })
    }

    async fn decide_sharing_member(
        &self,
        project_id: String,
        invitation_id: InvitationId,
        target_user: UserId,
        approve: bool,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        project.local_root()?;
        let work = SharingWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            signer: self.root_signing.as_ref().and_then(ServiceReader::get),
        };
        let binding = work
            .binding(&project_id)
            .await?
            .ok_or(ProjectError::SharingPending)?;
        if binding.state != "enabled" {
            return Err(ProjectError::SharingPending);
        }
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        if identity.user_id != Some(binding.owner) {
            return Err(ProjectError::SharingNotOwner);
        }
        let records = dispatch_list_invitations_for_user(
            &self.context,
            ListInvitationsForUserInput {
                domain: binding.domain,
                target_user,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .records;
        let record = records
            .into_iter()
            .find(|record| record.invitation.invitation == invitation_id)
            .ok_or(ProjectError::SharingPending)?;
        let acceptance = record.acceptance.ok_or(ProjectError::SharingPending)?;
        let invitation = record.invitation;
        let decision: SignedBody<MembershipDecision> = work
            .sign(
                binding.domain,
                RootRecord::MembershipDecision(Box::new(MembershipDecision {
                    domain: binding.domain,
                    invitation: invitation_id,
                    revision: 1,
                    approved: approve,
                    member: target_user,
                    root: invitation.target_root,
                    proof: acceptance.proof,
                })),
            )
            .await?;
        let domain_text = serde_json::to_string(&binding.domain)?;
        let invitation_text = serde_json::to_string(&invitation_id)?;
        let target_text = serde_json::to_string(&target_user)?;
        let decision_bytes = serde_json::to_vec(&decision)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                SET_SHARING_DECISION_SQL,
                (
                    decision_bytes.as_slice(),
                    domain_text.as_str(),
                    invitation_text.as_str(),
                    target_text.as_str(),
                    decision_bytes.as_slice(),
                ),
            )
            .await?;
        let event_id = CoordinationEventId::from_bytes(SharingWork::digest(&serde_json::to_vec(
            &SharingOwnerSubmission::MembershipDecision(&decision),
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
            let submitted = dispatch_submit_membership_decision(
                &self.context,
                SubmitMembershipDecisionInput {
                    domain: binding.domain,
                    record: decision.clone(),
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
        let recipient = invitation
            .proof
            .certificate
            .body
            .machine_key
            .to_string()
            .parse::<MachineIssuerId>()
            .map_err(|_| ProjectError::PeerIdentityMismatch)?;
        let owner_peer = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
            .status
            .transport_identity;
        let peer = self
            .delegation_peer
            .as_ref()
            .ok_or(ProjectError::SharingHandshakeUnavailable)?;
        let height = finish_committed_decision(
            status,
            approve,
            || async {
                self.set_member_peer_grants(binding.domain, target_user, true)
                    .await
            },
            || async {
                let _: serde_json::Value = peer
                    .call(
                        recipient.clone(),
                        "deliverSharingDecision",
                        DeliverSharingDecisionInput {
                            owner_peer,
                            decision: SharingDecisionEvidence {
                                decision: decision.clone(),
                            },
                        },
                    )
                    .await
                    .map_err(|_| ProjectError::SharingHandshakeUnavailable)?;
                self.set_peer_relationship(recipient, "sharing_bootstrap", None)
                    .await?;
                Ok(())
            },
        )
        .await?;
        Ok(ProjectResponse::SharingMemberDecision {
            committed_height: height,
        })
    }

    async fn set_member_peer_grants(
        &self,
        domain: DomainId,
        member: UserId,
        approved: bool,
    ) -> Result<(), ProjectError> {
        let authority = dispatch_get_member_authority(&self.context, GetMemberAuthorityInput { domain, member })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .authority
            .ok_or(ProjectError::SharingPending)?;
        let peers = authority
            .certified_machines
            .into_iter()
            .map(|certificate| {
                certificate
                    .machine_key
                    .to_string()
                    .parse::<MachineIssuerId>()
                    .map_err(|_| ProjectError::PeerIdentityMismatch)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.set_sharing_grants_for_peers(domain, peers, approved)
            .await
    }

    async fn set_sharing_grants_for_peers(
        &self,
        domain: DomainId,
        peers: Vec<MachineIssuerId>,
        approved: bool,
    ) -> Result<(), ProjectError> {
        let auth = self
            .auth
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        let grants = if approved {
            let operations = approved_sharing_operations(
                self.sharing_bootstrap_descriptors
                    .as_deref()
                    .ok_or(ProjectError::SharingPending)?,
            );
            Some(PeerGrants {
                protocols: [NativeProtocol::Bus, NativeProtocol::Gossip, NativeProtocol::Blobs]
                    .into_iter()
                    .collect(),
                operations: OperationGrants::Only(operations.into_iter().collect()),
            })
        } else {
            None
        };
        for peer in peers {
            match auth
                .read_peer_grants(ReadPeerGrantsInput { peer: peer.clone() })
                .await
            {
                Ok(_) => {}
                Err(AvesAuthError::PeerNotTrusted) => continue,
                Err(_) => return Err(ProjectError::SharingPending),
            }
            auth.set_peer_relationship(SetPeerRelationshipInput {
                peer,
                relationship: RelationshipKey("sharing:".to_owned() + coordination_id_hex(&domain.0).as_str()),
                grants: grants.clone(),
            })
            .await
            .map_err(ProjectError::Auth)?;
        }
        Ok(())
    }

    async fn set_peer_relationship(
        &self,
        peer: MachineIssuerId,
        relationship: &str,
        grants: Option<PeerGrants>,
    ) -> Result<(), ProjectError> {
        let auth = self
            .auth
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        auth.set_peer_relationship(SetPeerRelationshipInput {
            peer,
            relationship: RelationshipKey(relationship.to_owned()),
            grants,
        })
        .await
        .map(|_| ())
        .map_err(ProjectError::Auth)
    }

    async fn remove_sharing_member(&self, project_id: String, member: UserId) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        project.local_root()?;
        let work = SharingWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            signer: self.root_signing.as_ref().and_then(ServiceReader::get),
        };
        let binding = work
            .binding(&project_id)
            .await?
            .ok_or(ProjectError::SharingPending)?;
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        if identity.user_id != Some(binding.owner) || binding.state != "enabled" {
            return Err(ProjectError::SharingNotOwner);
        }
        let members = work.members(&binding).await?;
        let member_record = members
            .iter()
            .find(|record| record.member == member)
            .ok_or(ProjectError::SharingMemberNotActive)?;
        let previous_revision = match member_record.status {
            MemberStatus::Active => member_record.revision,
            MemberStatus::Removed => member_record
                .revision
                .checked_sub(1)
                .ok_or(ProjectError::SharingPending)?,
        };
        let authority = dispatch_get_member_authority(
            &self.context,
            GetMemberAuthorityInput {
                domain: binding.domain,
                member,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .authority
        .ok_or(ProjectError::SharingPending)?;
        let member_peers = authority
            .certified_machines
            .into_iter()
            .map(|certificate| {
                certificate
                    .machine_key
                    .to_string()
                    .parse::<MachineIssuerId>()
                    .map_err(|_| ProjectError::PeerIdentityMismatch)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let revision = previous_revision
            .checked_add(1)
            .ok_or(ProjectError::SharingPending)?;
        let decision: SignedBody<MemberRemoved> = work
            .sign(
                binding.domain,
                RootRecord::MemberRemoved(MemberRemoved {
                    domain: binding.domain,
                    member,
                    revision,
                    previous_revision,
                }),
            )
            .await?;
        let event_id = CoordinationEventId::from_bytes(SharingWork::digest(&serde_json::to_vec(
            &SharingOwnerSubmission::MemberRemoved(&decision),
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
            let submitted = dispatch_submit_member_removed(
                &self.context,
                SubmitMemberRemovedInput {
                    domain: binding.domain,
                    record: decision,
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
        let height = finish_member_removal(status, || async {
            self.set_sharing_grants_for_peers(binding.domain, member_peers, false)
                .await
        })
        .await?;
        Ok(ProjectResponse::SharingMemberRemoved {
            committed_height: height,
            copies_notice: ProjectSharingNotice::CopiesNotRecalled,
        })
    }

    async fn set_member_power(
        &self,
        project_id: String,
        member: UserId,
        total: u64,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        project.local_root()?;
        let work = SharingWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            signer: self.root_signing.as_ref().and_then(ServiceReader::get),
        };
        let binding = work
            .binding(&project_id)
            .await?
            .ok_or(ProjectError::SharingPending)?;
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        if identity.user_id != Some(binding.owner) || binding.state != "enabled" {
            return Err(ProjectError::SharingNotOwner);
        }
        let current = dispatch_get_member_power(
            &self.context,
            GetMemberPowerInput {
                domain: binding.domain,
                member,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .power;
        let previous_revision = current.map_or(0, |record| record.revision);
        let revision = previous_revision
            .checked_add(1)
            .ok_or(ProjectError::SharingPending)?;
        let signed: SignedBody<MemberPowerChanged> = work
            .sign(
                binding.domain,
                RootRecord::MemberPowerChanged(MemberPowerChanged {
                    domain: binding.domain,
                    member,
                    revision,
                    previous_revision,
                    total,
                }),
            )
            .await?;
        let event_id = CoordinationEventId::from_bytes(SharingWork::digest(&serde_json::to_vec(
            &SharingOwnerSubmission::MemberPowerChanged(&signed),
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
            let submitted = dispatch_submit_member_power_changed(
                &self.context,
                SubmitMemberPowerChangedInput {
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
            SubmissionStatus::Committed { height } => Ok(ProjectResponse::SharingMemberPowerSet {
                committed_height: height.0,
            }),
            SubmissionStatus::Rejected { .. } => Err(ProjectError::SharingRejected),
            SubmissionStatus::Pending | SubmissionStatus::Absent => Err(ProjectError::SharingPending),
        }
    }

    async fn set_chain_policy(&self, project_id: String, rules_version: u32) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        project.local_root()?;
        if rules_version != AUTHORITY_RULES_VERSION {
            return Err(ProjectError::SharingPolicyUnsupported);
        }
        let work = SharingWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            signer: self.root_signing.as_ref().and_then(ServiceReader::get),
        };
        let binding = work
            .binding(&project_id)
            .await?
            .ok_or(ProjectError::SharingPending)?;
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
            .identity;
        if identity.user_id != Some(binding.owner) || binding.state != "enabled" {
            return Err(ProjectError::SharingNotOwner);
        }
        let previous = dispatch_get_chain_policy(&self.context, GetChainPolicyInput { domain: binding.domain })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .policy;
        let previous_version = previous.map_or(0, |record| record.version);
        let version = previous_version
            .checked_add(1)
            .ok_or(ProjectError::SharingPending)?;
        let signed: SignedBody<ChainPolicyChanged> = work
            .sign(
                binding.domain,
                RootRecord::ChainPolicyChanged(ChainPolicyChanged {
                    domain: binding.domain,
                    version,
                    previous_version,
                    rules_version,
                }),
            )
            .await?;
        let event_id = CoordinationEventId::from_bytes(SharingWork::digest(&serde_json::to_vec(
            &SharingOwnerSubmission::ChainPolicyChanged(&signed),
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
            let submitted = dispatch_submit_chain_policy_changed(
                &self.context,
                SubmitChainPolicyChangedInput {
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
            SubmissionStatus::Committed { height } => Ok(ProjectResponse::SharingChainPolicySet {
                committed_height: height.0,
            }),
            SubmissionStatus::Rejected { .. } => Err(ProjectError::SharingRejected),
            SubmissionStatus::Pending | SubmissionStatus::Absent => Err(ProjectError::SharingPending),
        }
    }

    async fn handle_payload(&mut self, payload: ProjectRequestPayload) -> Result<ProjectResponse, ProjectError> {
        match payload {
            ProjectRequestPayload::EnsureSonyaScopeSession { .. } => unreachable!(),
            ProjectRequestPayload::ListSonyaScopeSessions {} => {
                let sessions = list_scope_sessions(&self.config_dir).await?;
                Ok(ProjectResponse::SonyaScopeSessionsListed { sessions })
            }
            ProjectRequestPayload::GetSonyaScopeForSession { session_id } => {
                let scope = scope_for_session(&self.config_dir, session_id).await?;
                Ok(ProjectResponse::SonyaScopeForSessionFound { scope })
            }
            ProjectRequestPayload::EnableProjectSharing { .. }
            | ProjectRequestPayload::ReadProjectSharing { .. }
            | ProjectRequestPayload::RegisterMemberMachine { .. }
            | ProjectRequestPayload::SetMyValidatorSplit { .. }
            | ProjectRequestPayload::ReadMyCollectiveParticipation { .. } => unreachable!(),
            ProjectRequestPayload::InviteSharingMember {
                project_id,
                expected_peer,
            } => self.invite_sharing_member(project_id, expected_peer).await,
            ProjectRequestPayload::ListSharingAcceptances { project_id } => {
                self.list_sharing_acceptances(project_id).await
            }
            ProjectRequestPayload::ListSharingReceipts {} => self.list_sharing_receipts().await,
            ProjectRequestPayload::DecideSharingMember {
                project_id,
                invitation_id,
                target_user,
                approve,
            } => {
                self.decide_sharing_member(project_id, invitation_id, target_user, approve)
                    .await
            }
            ProjectRequestPayload::RemoveSharingMember { project_id, member } => {
                self.remove_sharing_member(project_id, member).await
            }
            ProjectRequestPayload::SetMemberPower {
                project_id,
                member,
                total,
            } => self.set_member_power(project_id, member, total).await,
            ProjectRequestPayload::SetChainPolicy {
                project_id,
                rules_version,
            } => self.set_chain_policy(project_id, rules_version).await,
            ProjectRequestPayload::SetShareGrant { .. }
            | ProjectRequestPayload::ListSharedStories { .. }
            | ProjectRequestPayload::OpenSharedStory { .. }
            | ProjectRequestPayload::ReadSharedRecipientEnvelope { .. }
            | ProjectRequestPayload::ListReceivedStories { .. }
            | ProjectRequestPayload::ListReceivedStoryNotices
            | ProjectRequestPayload::DismissReceivedStoryNotice { .. }
            | ProjectRequestPayload::OpenReceivedStory { .. }
            | ProjectRequestPayload::DeleteReceivedStory { .. } => Err(ProjectError::SharedRecordPending),
            ProjectRequestPayload::ReadSharingIdentity => self.read_sharing_identity().await,
            ProjectRequestPayload::DeliverSharingInvitation { receipt } => {
                self.deliver_sharing_invitation(receipt).await
            }
            ProjectRequestPayload::DeliverSharingDecision { owner_peer, decision } => {
                Self::deliver_sharing_decision(SharingDecisionWork {
                    config_dir: self.config_dir.clone(),
                    context: self.context.clone(),
                    machine_signer: self.machine_signing.clone(),
                    auth: self.auth.as_ref().and_then(ServiceReader::get),
                    descriptors: self.sharing_bootstrap_descriptors.clone(),
                    broadcasts: self.broadcasts.clone(),
                    owner_peer,
                    evidence: decision,
                })
                .await
            }
            ProjectRequestPayload::RespondToSharingInvitation { .. }
            | ProjectRequestPayload::AttributedSharingResponse { .. }
            | ProjectRequestPayload::QueueSessionMessage { .. }
            | ProjectRequestPayload::AttributedQueueSessionMessage { .. } => {
                Err(ProjectError::SharingHandshakeUnauthorized)
            }
            ProjectRequestPayload::SubmitSharingAcceptance { requester, acceptance } => {
                self.submit_sharing_acceptance(requester, acceptance).await
            }
            ProjectRequestPayload::ReadAddressedSharingStatus {
                requester,
                domain,
                target_user,
                invitation_id,
            } => {
                self.read_addressed_sharing_status(requester, domain, target_user, invitation_id)
                    .await
            }
            ProjectRequestPayload::ConfirmConnection { peer, intent } => self.confirm_connection(peer, intent).await,
            ProjectRequestPayload::EnsureResearcherProject { room } => {
                let researcher = room.researcher();
                let project =
                    agent_project::ensure_agent_project(&self.roots, researcher.agent_id(), researcher.stable_name())
                        .await?;
                Ok(ProjectResponse::ResearcherProjectEnsured { project })
            }
            ProjectRequestPayload::ReplaceMissingResearcherSession { session_id } => {
                replace_missing_researcher_session(&self.config_dir, session_id).await?;
                Ok(ProjectResponse::MissingResearcherSessionHandled)
            }
            ProjectRequestPayload::StartMachineRemoval { machine } => self.start_machine_removal(machine).await,
            ProjectRequestPayload::ListMachineRemovals => Ok(ProjectResponse::MachineRemovalsListed {
                removals: removal::statuses(&self.config_dir).await?,
            }),
            // The request forwarder releases the startup work; the actor has nothing to start.
            ProjectRequestPayload::StartRuntime => Ok(ProjectResponse::RuntimeStarted),
            ProjectRequestPayload::ListRotationDeliveries => Ok(ProjectResponse::RotationDeliveriesListed {
                pending_peers: rotation_delivery::pending(&self.config_dir)
                    .await?
                    .into_iter()
                    .map(|item| item.peer)
                    .collect(),
            }),
            ProjectRequestPayload::ReadPairingBundle {
                requester,
                machine_key,
                encryption_key,
                sonya_key,
            } => {
                self.read_pairing_bundle(requester, machine_key, encryption_key, sonya_key)
                    .await
            }
            ProjectRequestPayload::StagePairingAdoption { source_machine } => {
                self.stage_pairing_adoption(source_machine).await
            }
            ProjectRequestPayload::ApplyMachineUnbinding { unbinding } => self.apply_machine_unbinding(unbinding).await,
            ProjectRequestPayload::ApplyRotatedCertificates {
                link,
                anchor,
                bindings,
                unbindings,
            } => {
                let enclave = self
                    .enclave
                    .as_ref()
                    .and_then(ServiceReader::get)
                    .ok_or(ProjectError::PairingFailed)?;
                enclave
                    .accept_rotation(AcceptRotationInput {
                        link,
                        anchor,
                        bindings,
                        unbindings,
                    })
                    .await
                    .map_err(|_| ProjectError::PairingFailed)?;
                Ok(ProjectResponse::RotatedCertificatesApplied)
            }
            ProjectRequestPayload::CreateProject { root_path } => self.create_project(Path::new(&root_path)).await,
            ProjectRequestPayload::RegisterKnownProject {
                project_id,
                name,
                machine_kind,
                comparison_base,
            } => {
                self.register_known_project(project_id, name, machine_kind, comparison_base)
                    .await
            }
            ProjectRequestPayload::BindProjectRoot { project_id, root_path } => {
                self.bind_project_root(project_id, root_path.as_deref())
                    .await
            }
            ProjectRequestPayload::UnbindProject { project_id } => self.unbind_project(project_id).await,
            ProjectRequestPayload::CheckOutBranch { project_id, branch } => {
                self.check_out_branch(project_id, branch).await
            }
            ProjectRequestPayload::CreateBranch {
                project_id,
                branch,
                from,
            } => self.create_branch(project_id, branch, from).await,
            ProjectRequestPayload::DeleteBranch { project_id, branch } => self.delete_branch(project_id, branch).await,
            ProjectRequestPayload::SetProjectLogo { project_id, logo_path } => {
                self.set_project_logo(project_id, logo_path).await
            }
            ProjectRequestPayload::SetBuildLogDir { project_id, log_dir } => {
                self.set_build_log_dir(project_id, log_dir).await
            }
            ProjectRequestPayload::RenameProject { project_id, name } => self.rename_project(project_id, name).await,
            ProjectRequestPayload::SetProjectTicketOrder { project_id, ticket_ids } => {
                self.set_project_ticket_order(project_id, ticket_ids).await
            }
            ProjectRequestPayload::ListProjectTicketOrder { project_id } => {
                self.list_project_ticket_order(project_id).await
            }
            ProjectRequestPayload::ListProjects => self.list_projects().await,
            ProjectRequestPayload::GetProject { project_id } => self.get_project(project_id).await,
            ProjectRequestPayload::GetCommitInstructions { project_id } => {
                self.get_commit_instructions(project_id).await
            }
            ProjectRequestPayload::SetCommitInstructions { project_id, text } => {
                self.set_commit_instructions(project_id, text).await
            }
            ProjectRequestPayload::GetProjectVault { project_id } => self.get_project_vault(&project_id).await,
            ProjectRequestPayload::PromoteVaultNote { .. } => Err(ProjectError::ContextUnavailable),
            ProjectRequestPayload::ListProjectInstructions { project_id, folder } => {
                Ok(ProjectResponse::ProjectInstructionsListed {
                    inventory: self.instruction_inventory(&project_id, folder).await?,
                })
            }
            ProjectRequestPayload::ReadProjectInstruction { project_id, path } => {
                Ok(ProjectResponse::ProjectInstructionRead {
                    document: self.instruction_text(&project_id, path).await?,
                })
            }
            ProjectRequestPayload::ListWorkbooks { level, project_id } => Ok(ProjectResponse::WorkbooksListed {
                workbooks: self.list_workbooks(level, project_id).await?,
            }),
            ProjectRequestPayload::SaveWorkbook {
                project_id,
                workbook_id,
                name,
                description,
                files,
            } => Ok(ProjectResponse::WorkbookSaved {
                workbook: self
                    .save_workbook(project_id, workbook_id, name, description, files)
                    .await?,
            }),
            ProjectRequestPayload::DeleteWorkbook { workbook_id } => {
                self.delete_workbook(workbook_id).await?;
                Ok(ProjectResponse::WorkbookDeleted)
            }
            ProjectRequestPayload::SetDocumentWorkbooks {
                project_id,
                vault,
                path,
                workbook_ids,
            } => {
                self.set_document_workbooks(project_id, vault, path, workbook_ids)
                    .await?;
                Ok(ProjectResponse::DocumentWorkbooksSet)
            }
            ProjectRequestPayload::ResolveWorkbooks {
                project_id,
                workbook_ids,
            } => Ok(ProjectResponse::WorkbooksResolved {
                resolved: self.resolve_workbooks(project_id, workbook_ids).await?,
            }),
            ProjectRequestPayload::LocateWorkbookFile { project_id, role, path } => {
                Ok(ProjectResponse::WorkbookFileLocated {
                    file: self.locate_workbook_file(project_id, role, path).await?,
                })
            }
            ProjectRequestPayload::InspectProjectDoc {
                project_id,
                vault,
                path,
            } => Ok(ProjectResponse::ProjectDocInspected {
                inspection: self.inspect_doc(&project_id, vault, path).await?,
            }),
            ProjectRequestPayload::SetProjectVaultRoot { project_id, root } => {
                self.set_project_vault_root(&project_id, root).await
            }
            ProjectRequestPayload::FetchRepositoryPack {
                delegation_id,
                transfer_id,
                requester,
                wants,
                haves,
            } => {
                self.fetch_repository_pack(delegation_id, transfer_id, requester, wants, haves)
                    .await
            }
            ProjectRequestPayload::ReadDelegationForFlow { .. }
            | ProjectRequestPayload::ListExecutorDelegations { .. }
            | ProjectRequestPayload::RequestBuildAuthorization { .. }
            | ProjectRequestPayload::AuthorizeBuildRun { .. }
            | ProjectRequestPayload::ReadDelegationReview { .. }
            | ProjectRequestPayload::LaunchDelegatedStage { .. }
            | ProjectRequestPayload::LaunchDelegatedTrial { .. }
            | ProjectRequestPayload::ReadDelegatedTrial { .. }
            | ProjectRequestPayload::AcknowledgeDelegatedTrial { .. }
            | ProjectRequestPayload::LandDelegatedStage { .. }
            | ProjectRequestPayload::InterruptDelegatedStage { .. }
            | ProjectRequestPayload::DelegateFlow { .. }
            | ProjectRequestPayload::ReadDelegation { .. }
            | ProjectRequestPayload::AcknowledgeDelegationResult { .. }
            | ProjectRequestPayload::InterruptDelegation { .. }
            | ProjectRequestPayload::LandDelegation { .. } => unreachable!(),
            ProjectRequestPayload::ListProjectTickets { project_id } => self.list_project_tickets(project_id).await,
            ProjectRequestPayload::ListWorkspaceSetup { project_id } => self.list_workspace_setup(project_id).await,
            ProjectRequestPayload::ApproveWorkspaceSetupCommand { project_id, command } => {
                self.approve_workspace_setup_command(project_id, command)
                    .await
            }
            ProjectRequestPayload::AttachProjectTask { .. }
            | ProjectRequestPayload::ApplyTaskRevision { .. }
            | ProjectRequestPayload::RestoreTaskRevision { .. }
            | ProjectRequestPayload::HandOffProjectTask { .. }
            | ProjectRequestPayload::AdoptProjectTask { .. } => unreachable!(),
            ProjectRequestPayload::ListProjectTasks { project_id } => self.list_project_tasks(project_id).await,
            ProjectRequestPayload::ListExecutionRecords { project_id } => self.list_execution_records(project_id).await,
            ProjectRequestPayload::ListDelegatedExecutionRecords {
                project_id,
                requester,
                offset,
            } => {
                self.list_delegated_execution_records(project_id, requester, offset)
                    .await
            }
            ProjectRequestPayload::OpenDelegatedExecutionRecord {
                project_id,
                flow_id,
                execution_id,
                requester,
            } => {
                self.open_delegated_execution_record(project_id, flow_id, execution_id, requester)
                    .await
            }
            ProjectRequestPayload::OpenExecutionRecord {
                project_id,
                flow_id,
                execution_id,
            } => {
                self.open_execution_record(project_id, flow_id, execution_id)
                    .await
            }
            ProjectRequestPayload::ReadProjectGitHistory { project_id } => {
                let _ = project_id;
                unreachable!()
            }
            ProjectRequestPayload::GetProjectCanvasContext { .. } | ProjectRequestPayload::ReadProjectChecks { .. } => {
                unreachable!()
            }
            ProjectRequestPayload::CompareProjectTicketRef { project_id, name } => {
                self.compare_project_ticket_ref(project_id, name).await
            }
            ProjectRequestPayload::ReadProjectDirtyCount { project_id } => {
                self.read_project_dirty_count(project_id).await
            }
            ProjectRequestPayload::CompareProjectUserCopy { project_id } => {
                self.compare_project_user_copy(project_id).await
            }
            ProjectRequestPayload::UpsertProjectSlotDefinition {
                project_id,
                name,
                schema,
            } => self.upsert_slot_definition(project_id, name, schema).await,
            ProjectRequestPayload::ListProjectSlotDefinitions { project_id } => {
                self.list_slot_definitions(project_id).await
            }
            ProjectRequestPayload::UpsertProjectSlotValue {
                project_id,
                name,
                value,
            } => {
                self.upsert_project_slot_value(project_id, name, value)
                    .await
            }
            ProjectRequestPayload::ListProjectSlotValues { project_id } => {
                self.list_project_slot_values(project_id).await
            }
            ProjectRequestPayload::DefineProjectPermissionSet { project_id, id, name } => {
                self.define_permission_set(project_id, id, name).await
            }
            ProjectRequestPayload::ListProjectPermissionSets { project_id } => {
                self.list_permission_sets(project_id).await
            }
            ProjectRequestPayload::UploadGlobalCanvasScripts {
                scripts,
                project_context,
            } => {
                self.upload_canvas_scripts(None, scripts, None, project_context)
                    .await
            }
            ProjectRequestPayload::UploadProjectCanvasScripts { .. } => unreachable!(),
            ProjectRequestPayload::UploadTicketCanvasScripts { .. } => unreachable!(),
            ProjectRequestPayload::ResolveCanvasScript {
                project_id,
                tab,
                surface,
                width,
            } => {
                self.resolve_canvas_script(project_id, tab, surface, width)
                    .await
            }
            ProjectRequestPayload::ValidateProjectRoot { root_path } => {
                self.validate_project_root(Path::new(&root_path))
            }
            ProjectRequestPayload::SaveWorkspaceIntent { intent, if_absent } => {
                self.save_workspace_intent(intent, if_absent).await
            }
            ProjectRequestPayload::SetWorkspaceCancelMode { flow_id, cancel_mode } => {
                self.set_workspace_cancel_mode(flow_id, cancel_mode).await
            }
            ProjectRequestPayload::CommitBackStage {
                project_id,
                ticket_id,
                stage_number,
                flow_id,
                execution_id,
            } => {
                self.commit_back_stage(project_id, ticket_id, stage_number, flow_id, execution_id)
                    .await
            }
            ProjectRequestPayload::PrepareMergeBackWorktree { .. }
            | ProjectRequestPayload::WriteMergeBackResult { .. }
            | ProjectRequestPayload::VerifyMergeBackResult { .. }
            | ProjectRequestPayload::CleanupMergeBack { .. } => Err(WorkspaceError::LandingHandoffUnavailable.into()),
            // Routed through the landing worker in handle_message; reaching here means the route was bypassed.
            ProjectRequestPayload::LandExecution { .. } => Err(ProjectError::Workspace(Box::new(
                WorkspaceError::LandingHandoffUnavailable,
            ))),
            ProjectRequestPayload::PrepareStageReviewWorkspace { .. } => {
                Err(WorkspaceError::LandingHandoffUnavailable.into())
            }
            ProjectRequestPayload::ReadStageLanding { flow_id, execution_id } => {
                let state = JobRecordStore::new(&self.config_dir)
                    .read_landing(flow_id, execution_id)
                    .await?;
                Ok(ProjectResponse::StageLandingRead { state })
            }
            ProjectRequestPayload::ReadPublicationContext {
                flow_id,
                execution_id,
                execution_root,
                project_id,
            } => {
                let context = self
                    .read_publication_context(flow_id, execution_id, execution_root, project_id)
                    .await?;
                Ok(ProjectResponse::PublicationContextRead { context })
            }
            ProjectRequestPayload::ReadPublicationRecords { .. } => Err(ProjectError::PublicationSnapshotNotReady),
            ProjectRequestPayload::ReadWorkLocation {
                project_id,
                flow_id,
                execution_id,
            } => {
                self.read_work_location(project_id, flow_id, execution_id)
                    .await
            }
            ProjectRequestPayload::ResolveTicketCommit { .. } | ProjectRequestPayload::ReadLandingColumns { .. } => {
                unreachable!()
            }
            ProjectRequestPayload::ReadCurrentScripts { project_id } => self.read_current_scripts(project_id).await,
            ProjectRequestPayload::CheckRecordDependency {
                project_id,
                flow_id,
                execution_id,
                expected_parent,
                work_state,
            } => {
                self.check_record_dependency(project_id, flow_id, execution_id, expected_parent, work_state)
                    .await
            }
        }
    }

    async fn read_current_scripts(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let scripts = scripts::read_resolved_scripts(&self.config_dir, &project_id).await?;
        Ok(ProjectResponse::CurrentScriptsRead { scripts })
    }

    async fn create_project(&mut self, path: &Path) -> Result<ProjectResponse, ProjectError> {
        let (root, name) = HandedOverProjectRoot::validate(path)?;
        let root_path = root
            .path()
            .to_str()
            .ok_or(ProjectError::InvalidRootEncoding)?
            .to_owned();
        let project = Project {
            id: project_id(),
            name,
            local_binding: Some(ProjectLocalBinding {
                root: Some(PathBuf::from(&root_path)),
                logo: None,
            }),
            created_at: created_at()?,
            machine_kind: ProjectMachineKind::UserRepository,
            build_log_dir: None,
        };
        let branch = checked_out_branch(project.local_root()?.to_path_buf()).await?;
        let root_for_head = project.local_root()?.to_path_buf();
        let head = tokio::task::spawn_blocking(move || git_head(&root_for_head))
            .await
            .map_err(WorkspaceError::JobRecordWorker)?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        transaction
            .execute(
                CREATE_PROJECT_SQL,
                (project.id.as_str(), project.name.as_str(), project.created_at),
            )
            .await?;
        transaction
            .execute(UPSERT_LOCAL_BINDING_SQL, (project.id.as_str(), root_path.as_str()))
            .await?;
        transaction
            .execute(SET_KNOWN_BASE_SQL, (project.id.as_str(), head.as_deref()))
            .await?;
        transaction
            .execute(
                INSERT_COMPARISON_BASE_SQL,
                (project.id.as_str(), branch.as_deref(), "at_creation"),
            )
            .await?;
        transaction.commit().await?;
        self.register_project_vault_best_effort(&project.id).await;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectCreated {
                project_id: project.id.clone(),
            })
            .await;
        Ok(ProjectResponse::ProjectCreated { project })
    }

    async fn rename_project(&mut self, project_id: String, name: String) -> Result<ProjectResponse, ProjectError> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err(ProjectError::NameRequired);
        }
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(RENAME_PROJECT_SQL, (name.as_str(), project_id.as_str()))
            .await?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectRenamed {
                project_id,
                name: project.name.clone(),
            })
            .await;
        Ok(ProjectResponse::ProjectRenamed { project })
    }

    async fn register_known_project(
        &self,
        project_id: String,
        name: String,
        machine_kind: ProjectMachineKind,
        comparison_base: Option<String>,
    ) -> Result<ProjectResponse, ProjectError> {
        if project_id.trim().is_empty() || name.trim().is_empty() {
            return Err(ProjectError::NameRequired);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let kind = match machine_kind {
            ProjectMachineKind::UserRepository => "user_repository",
            ProjectMachineKind::YachAgent => "yach_agent",
        };
        transaction
            .execute(
                REGISTER_KNOWN_PROJECT_SQL,
                (project_id.as_str(), name.trim(), created_at()?, kind),
            )
            .await?;
        transaction
            .execute(
                INSERT_COMPARISON_BASE_SQL,
                (project_id.as_str(), comparison_base.as_deref(), "at_creation"),
            )
            .await?;
        transaction.commit().await?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectCreated { project_id })
            .await;
        Ok(ProjectResponse::KnownProjectRegistered { project })
    }

    pub(super) async fn list_projects(&self) -> Result<ProjectResponse, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_PROJECTS_SQL, ()).await?;
        let mut projects = Vec::new();
        while let Some(row) = rows.next().await? {
            projects.push(Project {
                id: row.get(0)?,
                name: row.get(1)?,
                local_binding: match row.get::<Option<String>>(5)? {
                    Some(_) => Some(ProjectLocalBinding {
                        root: row.get::<Option<String>>(2)?.map(PathBuf::from),
                        logo: row.get::<Option<Vec<u8>>>(6)?.map(Arc::from),
                    }),
                    None => None,
                },
                created_at: row.get(3)?,
                machine_kind: ProjectMachineKind::from_db(&row.get::<String>(4)?)?,
                build_log_dir: row.get(7)?,
            });
        }
        Ok(ProjectResponse::ProjectsListed { projects })
    }

    async fn get_project(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        Ok(ProjectResponse::ProjectFound { project })
    }

    fn validate_project_root(&self, path: &Path) -> Result<ProjectResponse, ProjectError> {
        let (root, name) = HandedOverProjectRoot::validate(path)?;
        let root_path = root
            .path()
            .to_str()
            .ok_or(ProjectError::InvalidRootEncoding)?
            .to_owned();
        Ok(ProjectResponse::ProjectRootValidated { name, root_path })
    }

    pub(super) async fn load_project(&self, project_id: &str) -> Result<Option<Project>, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(GET_PROJECT_SQL, (project_id,)).await?;
        let Some(row) = rows.next().await? else {
            return Ok(None);
        };
        Ok(Some(Project {
            id: row.get(0)?,
            name: row.get(1)?,
            local_binding: match row.get::<Option<String>>(5)? {
                Some(_) => Some(ProjectLocalBinding {
                    root: row.get::<Option<String>>(2)?.map(PathBuf::from),
                    logo: row.get::<Option<Vec<u8>>>(6)?.map(Arc::from),
                }),
                None => None,
            },
            created_at: row.get(3)?,
            machine_kind: ProjectMachineKind::from_db(&row.get::<String>(4)?)?,
            build_log_dir: row.get(7)?,
        }))
    }

    async fn handle_message(
        &mut self,
        request: ProjectRequest,
        captures: &mut JoinSet<(ProjectRequest, Capture)>,
        reads: &mut JoinSet<()>,
        attaches: &mut JoinSet<AttachCompletion>,
    ) {
        let merge_project = match &request.payload {
            ProjectRequestPayload::PrepareMergeBackWorktree { project_id, .. }
            | ProjectRequestPayload::WriteMergeBackResult { project_id, .. }
            | ProjectRequestPayload::VerifyMergeBackResult { project_id, .. }
            | ProjectRequestPayload::CleanupMergeBack { project_id, .. } => Some(project_id.clone()),
            _ => None,
        };
        if let Some(project_id) = merge_project {
            let prepared = async {
                let project = self
                    .load_project(&project_id)
                    .await?
                    .ok_or(ProjectError::NotFound)?;
                let root = project.local_root()?.to_path_buf();
                let parent = if matches!(&request.payload, ProjectRequestPayload::PrepareMergeBackWorktree { .. }) {
                    Some(
                        self.workspace_hook
                            .as_ref()
                            .ok_or(WorkspaceError::LandingHandoffUnavailable)?
                            .managed_parent()?,
                    )
                } else {
                    None
                };
                Ok::<_, ProjectError>((root, parent))
            }
            .await;
            match prepared {
                Ok((root, parent)) => {
                    let settings = self.settings.clone();
                    reads.spawn(async move {
                        let result =
                            super::workspace_ops::run_merge_back(root, parent, settings, request.payload).await;
                        let _ = request.reply_to.send(result);
                    });
                }
                Err(error) => {
                    let _ = request.reply_to.send(Err(error));
                }
            }
            return;
        }
        if let ProjectRequestPayload::EnsureSonyaScopeSession {
            scope,
            mode,
            provider,
            tooling,
        } = &request.payload
        {
            let roots = self.roots.clone();
            let context = self.context.clone();
            let discuss_reader = self.discuss.clone();
            let scope = scope.clone();
            let mode = *mode;
            let provider = provider.clone();
            let tooling = tooling.clone();
            let reply_to = request.reply_to;
            reads.spawn(async move {
                let discuss = discuss_reader.as_ref().and_then(ServiceReader::get);
                let result = ensure_scope_session(ScopeSessionSpec {
                    roots: &roots,
                    context: &context,
                    discuss: discuss.as_deref(),
                    scope,
                    mode,
                    provider: &provider,
                    tooling: &tooling,
                })
                .await
                .map(|session| ProjectResponse::SonyaScopeSessionEnsured {
                    session_id: session.session_id,
                    provider: session.provider,
                    deferred: session.deferred,
                })
                .map_err(|error| match error {
                    YachError::Project(error) => error,
                    error => ProjectError::SonyaSession(Box::new(error)),
                });
                let _ = reply_to.send(result);
            });
            return;
        }
        if let ProjectRequestPayload::DeliverSharingDecision { owner_peer, decision } = &request.payload {
            let config_dir = self.config_dir.clone();
            let context = self.context.clone();
            let machine_signer = self.machine_signing.clone();
            let auth = self.auth.as_ref().and_then(ServiceReader::get);
            let descriptors = self.sharing_bootstrap_descriptors.clone();
            let broadcasts = self.broadcasts.clone();
            let owner_peer = owner_peer.clone();
            let decision = decision.clone();
            let reply_to = request.reply_to;
            reads.spawn(async move {
                let result = Actor::deliver_sharing_decision(SharingDecisionWork {
                    config_dir,
                    context,
                    machine_signer,
                    auth,
                    descriptors,
                    broadcasts,
                    owner_peer,
                    evidence: decision,
                })
                .await;
                let _ = reply_to.send(result);
            });
            return;
        }
        if let ProjectRequestPayload::AttributedSharingResponse {
            issuer,
            notice_key,
            expected_revision,
            response,
        } = &request.payload
        {
            let config_dir = self.config_dir.clone();
            let context = self.context.clone();
            let machine_signer = self.machine_signing.clone();
            let enclave = self.enclave.clone();
            let peer = self.delegation_peer.clone();
            let issuer = issuer.clone();
            let notice_key = *notice_key;
            let expected_revision = *expected_revision;
            let response = *response;
            let reply_to = request.reply_to;
            reads.spawn(async move {
                let result = Actor::respond_to_sharing_invitation(SharingInvitationResponseWork {
                    config_dir,
                    context,
                    machine_signer,
                    enclave_reader: enclave,
                    peer,
                    issuer,
                    notice_key,
                    expected_revision,
                    response,
                })
                .await;
                let _ = reply_to.send(result);
            });
            return;
        }
        if matches!(request.payload, ProjectRequestPayload::ListReceivedStoryNotices) {
            let config_dir = self.config_dir.clone();
            let reply_to = request.reply_to;
            reads.spawn(async move {
                let result = shared_records::list_notices(&config_dir)
                    .await
                    .map(|notices| ProjectResponse::ReceivedStoryNoticesListed { notices });
                let _ = reply_to.send(result);
            });
            return;
        }
        if let ProjectRequestPayload::DismissReceivedStoryNotice { key, execution_id } = request.payload {
            let config_dir = self.config_dir.clone();
            let broadcasts = self.broadcasts.clone();
            let reply_to = request.reply_to;
            reads.spawn(async move {
                let result = shared_records::dismiss_notice(&config_dir, key, execution_id)
                    .await
                    .map(|()| ProjectResponse::ReceivedStoryNoticeDismissed);
                if result.is_ok() {
                    shared_records::notify_story_change(&config_dir, key.domain, &broadcasts).await;
                }
                let _ = reply_to.send(result);
            });
            return;
        }
        if let ProjectRequestPayload::ListReceivedStories { project_id } = &request.payload {
            let config_dir = self.config_dir.clone();
            let context = self.context.clone();
            let peer = self.delegation_peer.clone();
            let project_id = project_id.clone();
            let reply_to = request.reply_to;
            reads.spawn(async move {
                let result = shared_records::list_received(&config_dir, &context, peer.as_ref(), &project_id)
                    .await
                    .map(|stories| ProjectResponse::ReceivedStoriesListed { stories });
                let _ = reply_to.send(result);
            });
            return;
        }
        if let ProjectRequestPayload::OpenReceivedStory { key, execution_id } = request.payload {
            let config_dir = self.config_dir.clone();
            let context = self.context.clone();
            let peer = self.delegation_peer.clone();
            let broadcasts = self.broadcasts.clone();
            let reply_to = request.reply_to;
            reads.spawn(async move {
                let result = shared_records::open_received(&config_dir, &context, peer.as_ref(), key, execution_id)
                    .await
                    .map(|record| ProjectResponse::ReceivedStoryOpened { record });
                shared_records::notify_story_change(&config_dir, key.domain, &broadcasts).await;
                let _ = reply_to.send(result);
            });
            return;
        }
        if let ProjectRequestPayload::DeleteReceivedStory { key, execution_id } = request.payload {
            let config_dir = self.config_dir.clone();
            let context = self.context.clone();
            let reply_to = request.reply_to;
            reads.spawn(async move {
                let result = shared_records::delete_received(&config_dir, &context, key, execution_id)
                    .await
                    .map(|()| ProjectResponse::ReceivedStoryDeleted);
                let _ = reply_to.send(result);
            });
            return;
        }
        if matches!(
            &request.payload,
            ProjectRequestPayload::SetShareGrant { .. }
                | ProjectRequestPayload::ListSharedStories { .. }
                | ProjectRequestPayload::OpenSharedStory { .. }
                | ProjectRequestPayload::ReadSharedRecipientEnvelope { .. }
        ) {
            let config_dir = self.config_dir.clone();
            let context = self.context.clone();
            let publishing = self.publishing_shared_records.clone();
            let project = match &request.payload {
                ProjectRequestPayload::SetShareGrant { project_id, .. } => Some(self.load_project(project_id).await),
                _ => None,
            };
            let signer = self.root_signing.as_ref().and_then(ServiceReader::get);
            let grant_lock = self.sharing_lock.clone();
            reads.spawn(async move {
                let result = async {
                    match request.payload {
                        ProjectRequestPayload::SetShareGrant {
                            project_id,
                            recipient,
                            scope,
                            revoke,
                        } => {
                            let _project = project
                                .ok_or(ProjectError::TaskDataInvalid)??
                                .ok_or(ProjectError::NotFound)?;
                            let work = SharingWork {
                                config_dir,
                                context,
                                signer,
                            };
                            let _guard = grant_lock.lock().await;
                            let committed_height = work
                                .set_grant(&project_id, recipient, scope, revoke)
                                .await?;
                            Ok(ProjectResponse::ShareGrantSet { committed_height })
                        }
                        ProjectRequestPayload::ListSharedStories {
                            collective_domain,
                            requester,
                        } => {
                            remote_records::validate_shared_binding(&config_dir, collective_domain).await?;
                            let stories =
                                remote_records::list_shared_stories(&context, collective_domain, &requester).await?;
                            Ok(ProjectResponse::SharedStoriesListed { stories })
                        }
                        ProjectRequestPayload::OpenSharedStory { key, requester } => {
                            remote_records::validate_shared_binding(&config_dir, key.domain).await?;
                            let story = remote_records::open_shared_story(&context, key, &requester).await?;
                            Ok(ProjectResponse::SharedStoryOpened { story })
                        }
                        ProjectRequestPayload::ReadSharedRecipientEnvelope {
                            key,
                            record_root,
                            requester,
                        } => {
                            let reader = publishing
                                .as_ref()
                                .ok_or(ProjectError::SharedRecordPending)?;
                            let envelope = remote_records::read_shared_recipient_envelope(
                                &context,
                                reader,
                                key,
                                record_root,
                                &requester,
                            )
                            .await?;
                            Ok(ProjectResponse::SharedRecipientEnvelopeRead {
                                envelope_reference: envelope.envelope_reference,
                                envelope_digest: envelope.envelope_digest,
                                envelope_bytes: envelope.envelope_bytes,
                            })
                        }
                        _ => Err(ProjectError::TaskDataInvalid),
                    }
                }
                .await;
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::ReadPublicationRecords {
            flow_id,
            execution_id,
            execution_root,
            project_id,
        } = &request.payload
        {
            let (flow_id, execution_id) = (*flow_id, *execution_id);
            let execution_root = execution_root.clone();
            let project_id = project_id.clone();
            let config_dir = self.config_dir.clone();
            let context = self.context.clone();
            let tickets = self.tickets.get();
            let enclave = self.enclave.as_ref().and_then(ServiceReader::get);
            reads.spawn(async move {
                let result = async {
                    let tickets = tickets.ok_or(ProjectError::PublicationSnapshotNotReady)?;
                    let enclave = enclave.ok_or(ProjectError::PublicationSnapshotNotReady)?;
                    let snapshot = Self::publication_snapshot(
                        &config_dir,
                        &context,
                        tickets.as_ref(),
                        enclave.as_ref(),
                        (flow_id, execution_id),
                        execution_root,
                        project_id,
                    )
                    .await?;
                    Ok(ProjectResponse::PublicationRecordsRead { snapshot })
                }
                .await;
                let _ = request.reply_to.send(result);
            });
        } else if matches!(
            &request.payload,
            ProjectRequestPayload::EnableProjectSharing { .. } | ProjectRequestPayload::ReadProjectSharing { .. }
        ) {
            self.spawn_project_sharing(request, reads).await;
        } else if matches!(
            &request.payload,
            ProjectRequestPayload::RegisterMemberMachine { .. }
                | ProjectRequestPayload::SetMyValidatorSplit { .. }
                | ProjectRequestPayload::ReadMyCollectiveParticipation { .. }
        ) {
            self.spawn_member_work(request, reads).await;
        } else if matches!(
            &request.payload,
            ProjectRequestPayload::ListExecutorDelegations { .. }
                | ProjectRequestPayload::RequestBuildAuthorization { .. }
                | ProjectRequestPayload::AuthorizeBuildRun { .. }
        ) {
            self.spawn_remote_build(request, reads).await;
        } else if let ProjectRequestPayload::ReadDelegationForFlow { flow_id } = &request.payload {
            self.spawn_read_delegation_for_flow(*flow_id, request, reads);
        } else if let ProjectRequestPayload::ReadDelegationReview { .. } = &request.payload {
            self.spawn_read_delegation_review(request, reads);
        } else if matches!(
            &request.payload,
            ProjectRequestPayload::ReadDelegatedTrial { .. } | ProjectRequestPayload::AcknowledgeDelegatedTrial { .. }
        ) {
            self.spawn_delegated_trial_control(request, reads);
        } else if matches!(
            request.payload,
            ProjectRequestPayload::LandDelegatedStage { .. } | ProjectRequestPayload::InterruptDelegatedStage { .. }
        ) {
            self.spawn_delegated_stage_control(request, reads);
        } else if matches!(
            &request.payload,
            ProjectRequestPayload::LaunchDelegatedStage { .. } | ProjectRequestPayload::LaunchDelegatedTrial { .. }
        ) {
            self.spawn_launch_delegated_stage(request, reads).await;
        } else if matches!(
            request.payload,
            ProjectRequestPayload::DelegateFlow { .. }
                | ProjectRequestPayload::ReadDelegation { .. }
                | ProjectRequestPayload::AcknowledgeDelegationResult { .. }
                | ProjectRequestPayload::InterruptDelegation { .. }
                | ProjectRequestPayload::LandDelegation { .. }
        ) {
            self.spawn_delegation_control(request, reads).await;
        } else if matches!(
            request.payload,
            ProjectRequestPayload::ApplyTaskRevision { .. } | ProjectRequestPayload::RestoreTaskRevision { .. }
        ) {
            let config_dir = self.config_dir.clone();
            let context = self.context.clone();
            reads.spawn(async move {
                let result = match request.payload {
                    ProjectRequestPayload::ApplyTaskRevision {
                        project_id,
                        task_flow_id,
                        expected_revision,
                        definition,
                        schedule,
                    } => routine_revision::apply_revision(
                        &config_dir,
                        &context,
                        &project_id,
                        task_flow_id,
                        expected_revision,
                        definition,
                        &schedule,
                    )
                    .await
                    .map(|(applied_revision, trigger_id)| ProjectResponse::TaskRevisionApplied {
                        applied_revision,
                        trigger_id,
                    }),
                    ProjectRequestPayload::RestoreTaskRevision {
                        project_id,
                        task_flow_id,
                        revision,
                        schedule,
                    } => routine_revision::restore_revision(
                        &config_dir,
                        &context,
                        &project_id,
                        task_flow_id,
                        revision,
                        &schedule,
                    )
                    .await
                    .map(|()| ProjectResponse::TaskRevisionRestored),
                    _ => unreachable!(),
                };
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::HandOffProjectTask { .. } = &request.payload {
            self.spawn_hand_off_project_task(request, reads);
        } else if let ProjectRequestPayload::AdoptProjectTask { .. } = &request.payload {
            self.spawn_adopt_project_task(request, attaches).await;
        } else if matches!(request.payload, ProjectRequestPayload::AttachProjectTask { .. }) {
            self.start_attach(request, attaches).await;
        } else if let ProjectRequestPayload::PrepareStageReviewWorkspace {
            project_id,
            ticket_id,
            stage_number,
            flow_id,
            execution_id,
        } = &request.payload
        {
            let input = PrepareStageReviewWorkspaceInput {
                project_id: project_id.clone(),
                ticket_id: ticket_id.clone(),
                stage_number: *stage_number,
                flow_id: *flow_id,
                execution_id: *execution_id,
            };
            let config_dir = self.config_dir.clone();
            let stage_review_lock = self.stage_review_lock.clone();
            let hook = self.workspace_hook.clone();
            reads.spawn(async move {
                let _guard = stage_review_lock.lock().await;
                let result = stage_review::prepare(&config_dir, input, hook.as_deref())
                    .await
                    .map(|workspace| ProjectResponse::StageReviewWorkspacePrepared { workspace });
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::LandExecution {
            execution_id,
            outcome,
            commit_message,
        } = &request.payload
        {
            let (execution_id, decision) = (*execution_id, *outcome);
            let commit_message = commit_message.clone();
            let sender = self.landing.clone();
            reads.spawn(async move {
                let result = land_execution(sender, execution_id, decision, commit_message)
                    .await
                    .map(|()| ProjectResponse::LandingExecuted);
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::GetProjectCanvasContext { project_id } = &request.payload {
            let project_id = project_id.clone();
            self.handle_project_canvas_context(request, project_id, reads)
                .await;
        } else if let ProjectRequestPayload::ResolveTicketCommit {
            project_id,
            expected_commit,
        } = &request.payload
        {
            let (project_id, expected_commit) = (project_id.clone(), expected_commit.clone());
            self.handle_resolve_ticket_commit(request, project_id, expected_commit, reads)
                .await;
        } else if let ProjectRequestPayload::ReadLandingColumns { flow_id, execution_id } = &request.payload {
            // Decoding a landing record is a file read; keep it off the mailbox like the other reads.
            let (flow_id, execution_id) = (*flow_id, *execution_id);
            let store = JobRecordStore::new(&self.config_dir);
            let context = self.context.clone();
            reads.spawn(async move {
                let result = store
                    .read_columns(&context, flow_id, execution_id)
                    .await
                    .map(|columns| ProjectResponse::LandingColumnsRead { columns })
                    .map_err(ProjectError::from);
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::ReadProjectChecks { project_id } = &request.payload {
            let project_id = project_id.clone();
            self.handle_project_checks(request, project_id, reads).await;
        } else if let ProjectRequestPayload::PromoteVaultNote {
            project_id,
            source,
            path,
            target,
        } = &request.payload
        {
            let (project_id, source, path, target) = (project_id.clone(), *source, path.clone(), *target);
            let context = self.context.clone();
            reads.spawn(async move {
                let result = super::promotion::promote(&context, &project_id, source, path, target)
                    .await
                    .map(|path| ProjectResponse::VaultNotePromoted { path });
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::ReadProjectGitHistory { project_id } = &request.payload {
            let project = self.load_project(project_id).await;
            let prepared = match project {
                Ok(Some(project)) => self
                    .comparison_base(&project)
                    .await
                    .map(|base| (project, base)),
                Ok(None) => Err(ProjectError::NotFound),
                Err(error) => Err(error),
            };
            let gate = self.gate.as_ref().and_then(ServiceReader::get);
            let config_dir = self.config_dir.clone();
            reads.spawn(async move {
                let result = async {
                    let (project, (base, provenance)) = prepared?;
                    let mut history = read_history(project.local_root()?.to_path_buf(), base, provenance).await?;
                    Self::join_history_evidence(&config_dir, gate, &project, &mut history).await;
                    Ok(ProjectResponse::ProjectGitHistoryRead { history })
                }
                .await;
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::UploadTicketCanvasScripts {
            project_id,
            ticket_id,
            scripts,
        } = &request.payload
        {
            let project_id = project_id.clone();
            let ticket_id = ticket_id.clone();
            let has_project_scripts = scripts.has_project_scripts();
            let context = self.context.clone();
            let service = self.tickets.get();
            captures.spawn(async move {
                let result = async {
                    let ticket = dispatch_get_ticket(
                        &context,
                        GetTicketInput {
                            ticket_id: ticket_id.clone(),
                        },
                    )
                    .await?
                    .ticket;
                    if ticket.project_id.0 != project_id {
                        return Err(ProjectError::TicketProjectMismatch);
                    }
                    let service = service.ok_or(ProjectError::TicketServiceUnavailable)?;
                    let values = service
                        .capture_ticket_values(CaptureTicketValuesInput { ticket_id })
                        .await?
                        .values;
                    let project = if has_project_scripts {
                        Some(
                            dispatch_get_project_canvas_context(&context, GetProjectCanvasContextInput { project_id })
                                .await?
                                .context,
                        )
                    } else {
                        None
                    };
                    Ok((Some((ticket, values)), project))
                }
                .await;
                (request, result)
            });
        } else if let ProjectRequestPayload::UploadProjectCanvasScripts { project_id, scripts } = &request.payload {
            let project_id = project_id.clone();
            let has_project_scripts = scripts.has_project_scripts();
            let context = self.context.clone();
            captures.spawn(async move {
                let result = if has_project_scripts {
                    dispatch_get_project_canvas_context(&context, GetProjectCanvasContextInput { project_id })
                        .await
                        .map(|output| (None, Some(output.context)))
                } else {
                    Ok((None, None))
                };
                (request, result)
            });
        } else {
            let changed = match &request.payload {
                ProjectRequestPayload::UpsertProjectSlotDefinition { project_id, .. }
                | ProjectRequestPayload::UpsertProjectSlotValue { project_id, .. }
                | ProjectRequestPayload::DefineProjectPermissionSet { project_id, .. }
                | ProjectRequestPayload::ApproveWorkspaceSetupCommand { project_id, .. }
                | ProjectRequestPayload::SetCommitInstructions { project_id, .. }
                | ProjectRequestPayload::UploadProjectCanvasScripts { project_id, .. } => {
                    Some(ProjectBroadcast::ProjectChanged {
                        project_id: project_id.clone(),
                    })
                }
                ProjectRequestPayload::UploadGlobalCanvasScripts { .. } => Some(ProjectBroadcast::GlobalCanvasChanged),
                _ => None,
            };
            let result = self.handle_payload(request.payload).await;
            if result.is_ok()
                && let Some(event) = changed
            {
                let _ = self.broadcasts.send(event).await;
            }
            let _ = request.reply_to.send(result);
        }
    }

    /// Validates on the loop, then composes and creates the Flow off-loop so permission self-reads keep running.
    async fn start_attach(&self, request: ProjectRequest, attaches: &mut JoinSet<AttachCompletion>) {
        let ProjectRequestPayload::AttachProjectTask {
            project_id,
            name,
            schedule,
            definition,
        } = request.payload
        else {
            unreachable!()
        };
        match self
            .plan_project_task(project_id.clone(), name, schedule, definition)
            .await
        {
            Ok(planned) => {
                let reply_to = request.reply_to;
                attaches.spawn(async move {
                    let result = planned.run().await;
                    (reply_to, project_id, result)
                });
            }
            Err(error) => {
                let _ = request.reply_to.send(Err(error));
            }
        }
    }

    /// Broadcasts and replies exactly once after an off-loop attach completes.
    async fn finish_attach(
        &self,
        reply_to: oneshot::Sender<Result<ProjectResponse, ProjectError>>,
        project_id: String,
        result: Result<ProjectResponse, ProjectError>,
    ) {
        if result.is_ok() {
            let _ = self
                .broadcasts
                .send(ProjectBroadcast::ProjectChanged { project_id })
                .await;
        }
        let _ = reply_to.send(result);
    }

    async fn finish_capture(&self, request: ProjectRequest, capture: Capture) {
        let result = match capture {
            Ok((capture, project_context)) => {
                let (project_id, scripts) = match request.payload {
                    ProjectRequestPayload::UploadTicketCanvasScripts {
                        project_id, scripts, ..
                    }
                    | ProjectRequestPayload::UploadProjectCanvasScripts { project_id, scripts } => {
                        (project_id, scripts)
                    }
                    _ => unreachable!(),
                };
                let result = self
                    .upload_canvas_scripts(Some(project_id.clone()), scripts, capture, project_context)
                    .await;
                if result.is_ok() {
                    let _ = self
                        .broadcasts
                        .send(ProjectBroadcast::ProjectChanged { project_id })
                        .await;
                }
                result
            }
            Err(error) => Err(error),
        };
        let _ = request.reply_to.send(result);
    }
}

/// Drives Project requests while its generated bus handler remains open.
pub(super) async fn run_actor(mut actor: Actor) {
    actor.reconcile_project_vaults().await;
    if let Err(error) = Actor::reconcile_owner_sharing_grants(
        actor.config_dir.clone(),
        actor.context.clone(),
        actor.auth.as_ref().and_then(ServiceReader::get),
        actor.sharing_bootstrap_descriptors.clone(),
        true,
    )
    .await
    {
        tracing::warn!(%error, "project sharing grant reconciliation failed closed");
    }
    let mut captures = JoinSet::new();
    let mut reads = JoinSet::new();
    let mut attaches = JoinSet::new();
    let mut requests_open = true;
    let mut pairing_retry = tokio::time::interval(std::time::Duration::from_secs(30));
    while requests_open || !captures.is_empty() || !reads.is_empty() || !attaches.is_empty() {
        tokio::select! {
            _ = pairing_retry.tick(), if requests_open => {
                actor.reconcile_project_vaults().await;
                actor.spawn_sharing_recovery(&mut reads);
                let started = Instant::now();
                if let Err(error) = actor.recover_pairing_grants().await {
                    tracing::warn!(%error, "pairing grant recovery deferred");
                }
                tracing::debug!(elapsed_ms = started.elapsed().as_millis(), "Project pairing recovery finished");
            }
            request = actor.requests.recv(), if requests_open => match request {
                Some(request) => {
                    actor
                        .handle_message(request, &mut captures, &mut reads, &mut attaches)
                        .await
                }
                None => requests_open = false,
            },
            completed = captures.join_next(), if !captures.is_empty() => {
                if let Some(Ok((request, capture))) = completed { actor.finish_capture(request, capture).await; }
            }
            _ = reads.join_next(), if !reads.is_empty() => {}
            completed = attaches.join_next(), if !attaches.is_empty() => {
                if let Some(Ok((reply_to, project_id, result))) = completed {
                    actor.finish_attach(reply_to, project_id, result).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
