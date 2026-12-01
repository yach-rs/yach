use super::actor::Actor;
use super::member_work::MemberWork;
use super::messages::{ProjectBroadcast, ProjectRequest, ProjectRequestPayload, ProjectResponse};
use super::sharing_work::{
    SharingWork, approved_sharing_operations, authority_set_id, coordination_event_id_from_hex, coordination_id_hex,
};
use super::types::ProjectError;
use crate::utils::database::open_local_db;
use aves::auth::messages::{ListPeersInput, SetPeerRelationshipInput};
use aves::auth::{
    AuthSudoService, MachineIssuerId, NativeProtocol, OperationGrants, PeerGrants, PeerTrustState, QualifiedOperation,
    RelationshipKey,
};
use aves::bus::BusRpcContext;
use aves::coordination::messages::{
    BindMachineInput, GetMemberAuthorityInput, GetSubmissionStatusInput, ListMembersInput, RotateUserRootKeyInput,
    SubmissionStatus, SubmitMemberAuthorityUpdatedInput, UnbindMachineInput, dispatch_bind_machine,
    dispatch_get_member_authority, dispatch_get_submission_status, dispatch_list_members,
    dispatch_rotate_user_root_key, dispatch_submit_member_authority_updated, dispatch_unbind_machine,
};
use aves::coordination::messages::{SubmitSharingNoticeInput, dispatch_submit_sharing_notice};
use aves::coordination::{
    CoordinationEventId, DomainId, InvitationId, MemberStatus, MembershipDecision, SharingNoticeKey, SignedBody, UserId,
};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

pub(super) const READ_COLLECTIVE_BINDING_SQL: &str = include_str!("queries/read_collective_binding.sql");
pub(super) const INSERT_COLLECTIVE_BINDING_SQL: &str = include_str!("queries/insert_collective_binding.sql");
pub(super) const ENABLE_COLLECTIVE_BINDING_SQL: &str = include_str!("queries/enable_collective_binding.sql");
pub(super) const RESUME_COLLECTIVE_BINDING_SQL: &str = include_str!("queries/resume_collective_binding.sql");
pub(super) const LIST_ENABLING_COLLECTIVE_BINDINGS_SQL: &str =
    include_str!("queries/list_enabling_collective_bindings.sql");
pub(super) const LIST_ENABLED_COLLECTIVE_BINDINGS_SQL: &str =
    include_str!("queries/list_enabled_collective_bindings.sql");
pub(super) const INSERT_SHARING_INVITATION_SQL: &str = include_str!("queries/insert_sharing_invitation.sql");
pub(super) const READ_SHARING_INVITATION_SQL: &str = include_str!("queries/read_sharing_invitation.sql");
pub(super) const LIST_SHARING_INVITATIONS_SQL: &str = include_str!("queries/list_sharing_invitations.sql");
pub(super) const INSERT_SHARING_NOTICE_SUBMISSION_SQL: &str =
    include_str!("queries/insert_sharing_notice_submission.sql");
pub(super) const READ_SHARING_NOTICE_SUBMISSION_SQL: &str = include_str!("queries/read_sharing_notice_submission.sql");
pub(super) const SET_SHARING_DECISION_SQL: &str = include_str!("queries/set_sharing_decision.sql");
pub(super) const LIST_SHARING_NOTICE_SUBMISSIONS_SQL: &str =
    include_str!("queries/list_sharing_notice_submissions.sql");
pub(super) const LIST_SHARING_RECEIPTS_SQL: &str = include_str!("queries/list_sharing_receipts.sql");
pub(super) const LIST_SHARING_APPROVALS_SQL: &str = include_str!("queries/list_sharing_approvals.sql");
pub(super) const MARK_SHARING_NOTICE_SUBMISSION_SQL: &str = include_str!("queries/mark_sharing_notice_submission.sql");
pub(super) const AUTHORITY_SUBMISSION_PREPARE_SQL: &str = include_str!("queries/authority_submission_prepare.sql");
pub(super) const AUTHORITY_SUBMISSION_READ_SQL: &str = include_str!("queries/authority_submission_read.sql");
pub(super) const AUTHORITY_SUBMISSION_SIGNED_SQL: &str = include_str!("queries/authority_submission_signed.sql");
pub(super) const AUTHORITY_SUBMISSION_STATUS_SQL: &str = include_str!("queries/authority_submission_status.sql");
pub(super) const AUTHORITY_SUBMISSION_RECOVERY_SQL: &str = include_str!("queries/authority_submission_recovery.sql");

pub(super) const RECORD_SHARING_RESPONSE_SQL: &str = include_str!("queries/record_sharing_response.sql");

impl Actor {
    pub(super) async fn recover_authority_submissions(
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

    pub(super) fn spawn_sharing_recovery(&self, reads: &mut JoinSet<()>) {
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

    pub(super) async fn spawn_project_sharing(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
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

    pub(super) async fn spawn_member_work(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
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
}
