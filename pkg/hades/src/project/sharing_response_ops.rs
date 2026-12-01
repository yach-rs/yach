use super::actor::Actor;
use super::delegation::client::{DelegationClientError, DelegationPeer};
use super::messages::{
    ProjectResponse, RespondToSharingInvitationInput, SharingInvitationRespondedOutput, SubmitSharingAcceptanceInput,
};
use super::sharing_recovery::{
    INSERT_SHARING_NOTICE_SUBMISSION_SQL, READ_SHARING_INVITATION_SQL, READ_SHARING_NOTICE_SUBMISSION_SQL,
    RECORD_SHARING_RESPONSE_SQL,
};
use super::sharing_work::{
    SharingInvitationKeyText, SharingInvitationResponseWork, SharingInvitationRow, sharing_submission_is_absent,
};
use super::types::{ProjectError, SharingAcceptanceEvidence, SharingInvitationResponse};
use crate::enclave::{EnclaveManagementService, ReadCertificateAnchorInput, ReadCertificateHistoryInput};
use crate::user::{
    GetUserPublicIdentityInput, PersonalChainState, ReadPersonalChainStateInput, dispatch_get_user_public_identity,
    dispatch_read_personal_chain_state,
};
use crate::utils::database::open_local_db;
use aves::auth::MachineIssuerId;
use aves::bus::{BusRpcContext, RemoteOperationError};
use aves::coordination::messages::{
    GetSharingNoticeInput, GetSubmissionStatusInput, SignMachineRecordInput, SignedMachineRecordOutput,
    SubmitSharingNoticeInput, dispatch_get_sharing_notice, dispatch_get_submission_status,
    dispatch_submit_sharing_notice,
};
use aves::coordination::{
    Acceptance, CoordinationSigningService, DomainId, Invitation, MemberIdentityProof, PublicKey, SharingNotice,
    SharingNoticeKey, SharingNoticeState, SharingResponse, SignableMachineRecord, SignedBody, UserId,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use turso::Connection;

use crate::enclave::certificates::PairingBundle;
use serde_json::Value;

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

pub(super) fn sharing_issuer_is_authorized(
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

impl Actor {
    pub(super) async fn respond_to_sharing_invitation(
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
}
