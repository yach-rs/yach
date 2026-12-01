use super::actor::Actor;
use super::messages::{
    ConnectionIntent, DeliverSharingDecisionInput, DeliverSharingInvitationInput, ProjectResponse,
    ReadSharingIdentityInput, SharingIdentityReadOutput,
};
use super::sharing_recovery::{INSERT_SHARING_INVITATION_SQL, SET_SHARING_DECISION_SQL};
use super::sharing_work::{
    SharingBinding, SharingOwnerSubmission, SharingWork, approved_sharing_operations, coordination_id_hex,
};
use super::types::{ProjectError, ProjectSharingNotice, SharingDecisionEvidence, SharingInvitationReceipt};
use crate::enclave::RootRecord;
use crate::user::{GetUserPublicIdentityInput, UserPublicIdentity, dispatch_get_user_public_identity};
use crate::utils::database::open_local_db;
use aves::auth::messages::{ReadPeerGrantsInput, SetPeerRelationshipInput};
use aves::auth::{AvesAuthError, MachineIssuerId, NativeProtocol, OperationGrants, PeerGrants, RelationshipKey};
use aves::coordination::messages::{
    ExportSnapshotInput, GetChainPolicyInput, GetMemberAuthorityInput, GetMemberPowerInput, GetSubmissionStatusInput,
    ListInvitationsForUserInput, SubmissionStatus, SubmitChainPolicyChangedInput, SubmitInvitationInput,
    SubmitMemberPowerChangedInput, SubmitMemberRemovedInput, SubmitMembershipDecisionInput, dispatch_export_snapshot,
    dispatch_get_chain_policy, dispatch_get_member_authority, dispatch_get_member_power,
    dispatch_get_submission_status, dispatch_list_invitations_for_user, dispatch_submit_chain_policy_changed,
    dispatch_submit_invitation, dispatch_submit_member_power_changed, dispatch_submit_member_removed,
    dispatch_submit_membership_decision,
};
use aves::coordination::{
    AUTHORITY_RULES_VERSION, BlobHash, ChainKind, ChainPolicyChanged, CoordinationEventId, DomainId, GenesisDescriptor,
    GenesisFingerprint, Invitation, InvitationId, InvitationRecord, MemberIdentityProof, MemberPowerChanged,
    MemberRemoved, MemberStatus, MembershipDecision, PublicKey, SharingBootstrap, SharingNoticeKey, SignedBody, UserId,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;

/// Applies peer effects only after committed decision evidence is observed.
pub(super) async fn finish_committed_decision<G, GF, D, DF>(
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
pub(super) async fn finish_member_removal<R, RF>(status: SubmissionStatus, revoke: R) -> Result<u64, ProjectError>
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

impl Actor {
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

    pub(super) async fn invite_sharing_member(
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

    pub(super) async fn decide_sharing_member(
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

    pub(super) async fn remove_sharing_member(
        &self,
        project_id: String,
        member: UserId,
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

    pub(super) async fn set_member_power(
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

    pub(super) async fn set_chain_policy(
        &self,
        project_id: String,
        rules_version: u32,
    ) -> Result<ProjectResponse, ProjectError> {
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
}
