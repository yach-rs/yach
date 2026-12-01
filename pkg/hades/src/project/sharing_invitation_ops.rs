use super::actor::{Actor, INSERT_COMPARISON_BASE_SQL, REGISTER_KNOWN_PROJECT_SQL};
use super::messages::{ProjectBroadcast, ProjectResponse};
use super::sharing_recovery::{
    ENABLE_COLLECTIVE_BINDING_SQL, INSERT_COLLECTIVE_BINDING_SQL, INSERT_SHARING_INVITATION_SQL,
    INSERT_SHARING_NOTICE_SUBMISSION_SQL, LIST_SHARING_INVITATIONS_SQL, LIST_SHARING_RECEIPTS_SQL,
    READ_COLLECTIVE_BINDING_SQL, READ_SHARING_INVITATION_SQL, READ_SHARING_NOTICE_SUBMISSION_SQL,
    SET_SHARING_DECISION_SQL,
};
use super::sharing_work::{
    SharingDecisionWork, SharingWork, approved_sharing_operations, coordination_id_hex, sharing_submission_is_absent,
};
use super::types::{ProjectError, SharingReceipt, SharingReceiptPhase, SharingReceiptResponseState, created_at};
use super::types::{SharingAcceptanceEvidence, SharingIdentityProof, SharingInvitationReceipt};
use crate::enclave::ReadCertificateHistoryInput;
use crate::user::{
    GetUserPublicIdentityInput, PersonalChainState, ReadPersonalChainStateInput, dispatch_get_user_public_identity,
    dispatch_read_personal_chain_state,
};
use crate::utils::database::open_local_db;
use aves::auth::messages::SetPeerRelationshipInput;
use aves::auth::{
    AuthSudoService, MachineIssuerId, NativeProtocol, OperationGrants, PeerGrants, QualifiedOperation, RelationshipKey,
};
use aves::bus::BusRpcContext;
use aves::coordination::messages::{
    GetSubmissionStatusInput, ListInvitationsForUserInput, SignMachineRecordInput, SubmissionStatus,
    dispatch_get_submission_status, dispatch_list_invitations_for_user,
};
use aves::coordination::messages::{JoinChainInput, dispatch_join_chain};
use aves::coordination::messages::{SubmitAcceptanceInput, dispatch_submit_acceptance};
use aves::coordination::messages::{SubmitSharingNoticeInput, dispatch_submit_sharing_notice};
use aves::coordination::{
    ChainKind, DomainId, GenesisDescriptor, GenesisFingerprint, Invitation, InvitationId, MembershipDecision,
    PublicKey, SharingNoticeKey, SignableMachineRecord, SignedBody, UserId,
};
use aves::coordination::{RecordHash, SharingDecision, SharingNotice, SharingNoticeState};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use uuid::Uuid;

impl Actor {
    pub(super) async fn read_sharing_identity(&self) -> Result<ProjectResponse, ProjectError> {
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

    pub(super) async fn deliver_sharing_decision(work: SharingDecisionWork) -> Result<ProjectResponse, ProjectError> {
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

    pub(super) async fn apply_recipient_approval(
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

    pub(super) async fn deliver_sharing_invitation(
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

    pub(super) async fn submit_sharing_acceptance(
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

    pub(super) async fn read_addressed_sharing_status(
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

    pub(super) async fn list_sharing_receipts(&self) -> Result<ProjectResponse, ProjectError> {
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

    pub(super) async fn list_sharing_acceptances(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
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
}
