use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use aves::auth::{AuthSudoService, QualifiedOperation};
use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowTriggerSourceService};
use aves::machine::MachinePeerServices;
use aves::runtime::ServiceReader;
use corv::DiscussStreamingService;
use jj_lib::settings::UserSettings;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::JoinSet;
use tyto::{HooksManagementService, MessagingRoutineService};
use uuid::Uuid;

use crate::app::ProfileRoots;
use crate::coordination::YachCoordinationSudoService;
use crate::enclave::{EnclaveManagementService, EnclaveRootSigningService};
use crate::gate::GateSudoService;
use crate::publishing::PublishingSharedRecordsService;
use crate::ticket::{CaptureTicketValuesInput, GetTicketInput, TicketSudoService, dispatch_get_ticket};
use crate::user::UserSudoService;
use crate::utils::error::YachError;

use super::canvas::ProjectCanvasContext;
use super::delegation::client::DelegationPeer;
#[cfg(test)]
use super::member_work::MemberWork;
use super::messages::PrepareStageReviewWorkspaceInput;
use super::messages::{GetProjectCanvasContextInput, dispatch_get_project_canvas_context};
use super::messages::{LandingOutcome, ProjectBroadcast, ProjectRequest, ProjectRequestPayload, ProjectResponse};
use super::remote_build::OwnerCommand;
use super::routine_source_announce::RoutineSourceServices;
#[cfg(test)]
use super::sharing_member_ops::{finish_committed_decision, finish_member_removal};
#[cfg(test)]
use super::sharing_response_ops::sharing_issuer_is_authorized;
pub(super) use super::sharing_work::submit_member_authority_proofs;
use super::sharing_work::{
    SharingDecisionWork, SharingInvitationResponseWork, SharingWork, sharing_bootstrap_operations,
};
#[cfg(test)]
use super::sharing_work::{
    SharingRegistrationEvent, approved_sharing_operations, authority_set_id, coordination_id_hex,
    sharing_submission_is_absent,
};
use super::sonya_session::{ScopeSessionSpec, ensure_scope_session};
#[cfg(test)]
use super::types::ProjectSharingState;
use super::types::{ProjectError, ReviewBasisState, ReviewBasisUnavailable, ReviewCommitPair};
use super::vaults::VaultRegistry;
use super::workspace::{
    ExecutionLandingRequest, JobRecordStore, LandingWork, WorkspaceError, YachWorkspaceHook, read_history,
};
use super::{remote_changes, remote_records, routine_revision, scripts, shared_records, stage_review};

pub(super) const INSERT_COMPARISON_BASE_SQL: &str = include_str!("queries/insert_comparison_base.sql");
pub(super) const UPSERT_LOCAL_BINDING_SQL: &str = include_str!("queries/upsert_local_binding.sql");
pub(super) const SET_KNOWN_BASE_SQL: &str = include_str!("queries/set_known_base.sql");
pub(super) const REGISTER_KNOWN_PROJECT_SQL: &str = include_str!("queries/register_known_project.sql");
#[cfg(test)]
use super::CREATE_PROJECT_SQL;
#[cfg(test)]
use super::sharing_recovery::{
    AUTHORITY_SUBMISSION_PREPARE_SQL, AUTHORITY_SUBMISSION_READ_SQL, AUTHORITY_SUBMISSION_RECOVERY_SQL,
    AUTHORITY_SUBMISSION_SIGNED_SQL, AUTHORITY_SUBMISSION_STATUS_SQL, INSERT_COLLECTIVE_BINDING_SQL,
    INSERT_SHARING_INVITATION_SQL, READ_COLLECTIVE_BINDING_SQL, SET_SHARING_DECISION_SQL,
};

type Capture = Result<(Option<scripts::TicketCanvasCapture>, Option<ProjectCanvasContext>), ProjectError>;
struct RoutineSourceReaders {
    hooks: ServiceReader<dyn HooksManagementService>,
    messaging: ServiceReader<dyn MessagingRoutineService>,
    flow_triggers: ServiceReader<dyn FlowTriggerSourceService>,
}
pub(super) type AttachCompletion = (
    oneshot::Sender<Result<ProjectResponse, ProjectError>>,
    String,
    Result<ProjectResponse, ProjectError>,
);

/// Hands one decision to the landing worker and waits for its typed result, off the Project actor.
pub(super) async fn land_execution(
    sender: Option<mpsc::UnboundedSender<LandingWork>>,
    execution_id: FlowExecutionId,
    decision: LandingOutcome,
    commit_message: Option<String>,
) -> Result<(), ProjectError> {
    let sender = sender.ok_or(WorkspaceError::LandingHandoffUnavailable)?;
    let (reply, response) = oneshot::channel();
    sender
        .send(LandingWork::Landing(ExecutionLandingRequest {
            execution_id,
            decision,
            commit_message,
            reply,
        }))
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
    pub(super) user: Option<ServiceReader<dyn UserSudoService>>,
    pub(super) discuss: Option<ServiceReader<dyn DiscussStreamingService>>,
    pub(super) gate: Option<ServiceReader<dyn GateSudoService>>,
    pub(super) enclave: Option<ServiceReader<dyn EnclaveManagementService>>,
    pub(super) root_signing: Option<ServiceReader<dyn EnclaveRootSigningService>>,
    pub(super) machine_signing: Option<ServiceReader<dyn YachCoordinationSudoService>>,
    pub(super) sharing_lock: Arc<Mutex<()>>,
    pub(super) auth: Option<ServiceReader<dyn AuthSudoService>>,
    pub(super) delegation_peer: Option<DelegationPeer>,
    routine_sources: Option<RoutineSourceReaders>,
    pub(super) remote_owners: Arc<std::sync::Mutex<HashMap<Uuid, mpsc::Sender<OwnerCommand>>>>,
    pub(super) local_outcome_watchers: Arc<std::sync::Mutex<std::collections::HashSet<Uuid>>>,
    pub(super) capture_drivers: Arc<
        std::sync::Mutex<
            std::collections::HashMap<
                FlowExecutionId,
                mpsc::UnboundedSender<super::messages::CaptureDelegatedTaskInput>,
            >,
        >,
    >,
    pub(super) machine_peer: Option<MachinePeerServices>,
    pub(super) landing: Option<mpsc::UnboundedSender<LandingWork>>,
    pub(super) stage_review_lock: Arc<Mutex<()>>,
    pub(super) profile_import_lock: Arc<Mutex<()>>,
    #[cfg(test)]
    pub(super) profile_list_gate: std::sync::Mutex<Option<super::profile_history_transfer::TestListGate>>,
    pub(super) workspace_hook: Option<Arc<YachWorkspaceHook>>,
    pub(super) context: BusRpcContext,
    pub(super) sharing_bootstrap_descriptors: Option<Vec<QualifiedOperation>>,
    pub(super) publishing_shared_records: Option<ServiceReader<dyn PublishingSharedRecordsService>>,
    pub(super) vault_registry: Arc<dyn VaultRegistry>,
}

impl Actor {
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
            user: None,
            discuss: None,
            gate: None,
            enclave: None,
            root_signing: None,
            machine_signing: None,
            sharing_lock: Arc::new(Mutex::new(())),
            auth: None,
            delegation_peer: None,
            routine_sources: None,
            remote_owners: Arc::new(std::sync::Mutex::new(HashMap::new())),
            local_outcome_watchers: Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
            capture_drivers: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            machine_peer: None,
            landing: None,
            stage_review_lock: Arc::new(Mutex::new(())),
            profile_import_lock: Arc::new(Mutex::new(())),
            #[cfg(test)]
            profile_list_gate: std::sync::Mutex::new(None),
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
    pub(super) fn with_user(mut self, user: ServiceReader<dyn UserSudoService>) -> Self {
        self.user = Some(user);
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
    pub(super) fn with_machine_signing(mut self, reader: ServiceReader<dyn YachCoordinationSudoService>) -> Self {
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

    pub(super) fn with_routine_sources(
        mut self,
        hooks: ServiceReader<dyn HooksManagementService>,
        messaging: ServiceReader<dyn MessagingRoutineService>,
        flow_triggers: ServiceReader<dyn FlowTriggerSourceService>,
    ) -> Self {
        self.routine_sources = Some(RoutineSourceReaders {
            hooks,
            messaging,
            flow_triggers,
        });
        self
    }

    pub(super) fn routine_source_services(&self) -> Result<RoutineSourceServices, ProjectError> {
        let readers = self
            .routine_sources
            .as_ref()
            .ok_or(ProjectError::RemoteUnavailable)?;
        Ok(RoutineSourceServices {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            peer: self.delegation_peer.clone(),
            hooks: readers.hooks.clone(),
            messaging: readers.messaging.clone(),
            flow_triggers: readers.flow_triggers.clone(),
        })
    }

    pub(super) fn with_machine_peer(mut self, peer: Option<MachinePeerServices>) -> Self {
        self.machine_peer = peer;
        self
    }

    pub(super) fn with_landing(mut self, landing: mpsc::UnboundedSender<LandingWork>) -> Self {
        self.landing = Some(landing);
        self
    }

    async fn handle_message(
        &mut self,
        request: ProjectRequest,
        captures: &mut JoinSet<(ProjectRequest, Capture)>,
        reads: &mut JoinSet<()>,
        attaches: &mut JoinSet<AttachCompletion>,
    ) {
        if let ProjectRequestPayload::ImportPairedProfile { peer, mappings } = &request.payload {
            let peer = peer.clone();
            let mappings = mappings.clone();
            let transport = self.delegation_peer.clone();
            let context = self.context.clone();
            let root = self.config_dir.clone();
            let guard = match self.profile_import_lock.clone().try_lock_owned() {
                Ok(guard) => guard,
                Err(_) => {
                    let _ = request.reply_to.send(Err(ProjectError::ProfileImportBusy));
                    return;
                }
            };
            let (_, requests) = mpsc::channel(1);
            let mut importer = Actor::new(
                self.roots.clone(),
                self.settings.clone(),
                requests,
                self.broadcasts.clone(),
                self.tickets.clone(),
                context.clone(),
            );
            importer.delegation_peer = transport.clone();
            importer.vault_registry = self.vault_registry.clone();
            #[cfg(test)]
            {
                *importer.profile_list_gate.lock().unwrap() = self.profile_list_gate.lock().unwrap().take();
            }
            reads.spawn(async move {
                let _guard = guard;
                let projects = importer.import_projects(peer.clone(), mappings).await;
                let mut summary =
                    super::profile_transfer::import_paired_profile(peer, transport.as_ref(), &context, &root).await;
                match projects {
                    Ok(entries) => summary.projects = entries,
                    Err(_) => summary.projects_error = Some(super::profile_transfer::ProfileImportFailure::ReadFailed),
                }
                let _ = request
                    .reply_to
                    .send(Ok(ProjectResponse::ProfileImported { summary }));
            });
            return;
        }
        let merge_project = match &request.payload {
            ProjectRequestPayload::PrepareMergeBackWorktree { project_id, .. }
            | ProjectRequestPayload::WriteMergeBackResult { project_id, .. }
            | ProjectRequestPayload::VerifyMergeBackResult { project_id, .. }
            | ProjectRequestPayload::CleanupMergeBack { project_id, .. }
            | ProjectRequestPayload::PrepareDirectMergeLocation { project_id, .. }
            | ProjectRequestPayload::ApplyDirectMerge { project_id, .. }
            | ProjectRequestPayload::RollbackUnpinnedMergeLocation { project_id, .. }
            | ProjectRequestPayload::CleanupDirectMerge { project_id, .. } => Some(project_id.clone()),
            _ => None,
        };
        if let Some(project_id) = merge_project {
            let prepared = async {
                let project = self
                    .load_project(&project_id)
                    .await?
                    .ok_or(ProjectError::NotFound)?;
                let parent = if matches!(
                    &request.payload,
                    ProjectRequestPayload::PrepareDirectMergeLocation { .. }
                        | ProjectRequestPayload::ApplyDirectMerge { .. }
                        | ProjectRequestPayload::RollbackUnpinnedMergeLocation { .. }
                        | ProjectRequestPayload::CleanupDirectMerge { .. }
                        | ProjectRequestPayload::PrepareMergeBackWorktree { location: Some(_), .. }
                ) {
                    Some(
                        self.workspace_hook
                            .as_ref()
                            .ok_or(WorkspaceError::LandingHandoffUnavailable)?
                            .managed_parent()?,
                    )
                } else {
                    None
                };
                Ok::<_, ProjectError>((project.local_root()?.to_path_buf(), parent))
            }
            .await;
            match prepared {
                Ok((root, parent)) => {
                    reads.spawn(async move {
                        let result = super::workspace_ops::run_merge_back(root, parent, request.payload).await;
                        let _ = request.reply_to.send(result);
                    });
                }
                Err(error) => {
                    let _ = request.reply_to.send(Err(error));
                }
            }
            return;
        }
        if let ProjectRequestPayload::ReleaseLandedExecution { flow_id, execution_id } = &request.payload {
            let (flow_id, execution_id) = (*flow_id, *execution_id);
            let sender = self.landing.clone();
            reads.spawn(async move {
                let result = async {
                    let sender = sender.ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                    let (reply, response) = oneshot::channel();
                    sender
                        .send(LandingWork::Release {
                            flow_id,
                            execution_id,
                            queued_at: Instant::now(),
                            reply,
                        })
                        .map_err(|_| WorkspaceError::LandingHandoffUnavailable)?;
                    let status = response
                        .await
                        .map_err(|_| WorkspaceError::LandingHandoffUnavailable)??;
                    Ok(ProjectResponse::LandedExecutionReleased { status })
                }
                .await;
                let _ = request.reply_to.send(result);
            });
            return;
        }
        if let ProjectRequestPayload::PrepareHelloWorld {} = &request.payload {
            let context = self.context.clone();
            let user = self.user.as_ref().and_then(ServiceReader::get);
            let reply_to = request.reply_to;
            reads.spawn(async move {
                let result = match user {
                    Some(user) => super::sonya_session::prepare_hello_world(&context, user.as_ref())
                        .await
                        .map(|ticket_id| ProjectResponse::HelloWorldPrepared { ticket_id })
                        .map_err(|error| match error {
                            YachError::Project(error) => error,
                            error => ProjectError::SonyaSession(Box::new(error)),
                        }),
                    None => Err(ProjectError::SonyaServiceUnavailable),
                };
                let _ = reply_to.send(result);
            });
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
            ProjectRequestPayload::ReadReceivedReview { .. }
                | ProjectRequestPayload::AcceptReceivedReviewFiles { .. }
                | ProjectRequestPayload::AddReceivedReviewNote { .. }
                | ProjectRequestPayload::SubmitReceivedReview { .. }
                | ProjectRequestPayload::RetryReceivedReviewRegistration { .. }
        ) {
            self.spawn_received_review(request, reads);
            return;
        }
        if matches!(
            &request.payload,
            ProjectRequestPayload::ListReceivedChanges { .. }
                | ProjectRequestPayload::OpenReceivedChange { .. }
                | ProjectRequestPayload::ReadReceivedChange { .. }
                | ProjectRequestPayload::DismissReceivedChangeNotice { .. }
                | ProjectRequestPayload::DeleteReceivedChange { .. }
        ) {
            let config_dir = self.config_dir.clone();
            let context = self.context.clone();
            let peer = self.delegation_peer.clone();
            let broadcasts = self.broadcasts.clone();
            reads.spawn(async move {
                let result = async {
                    match request.payload {
                        ProjectRequestPayload::ListReceivedChanges { project_id } => {
                            let changes =
                                super::received_changes::list(&config_dir, &context, peer.as_ref(), &project_id)
                                    .await?;
                            Ok(ProjectResponse::ReceivedChangesListed { changes })
                        }
                        ProjectRequestPayload::OpenReceivedChange { project_id, change_id } => {
                            let (domain, _) = shared_records::read_binding(&config_dir, &project_id).await?;
                            let artifact =
                                super::received_changes::open(&config_dir, &context, peer.as_ref(), domain, change_id)
                                    .await?;
                            Ok(ProjectResponse::ReceivedChangeOpened { artifact })
                        }
                        ProjectRequestPayload::ReadReceivedChange { project_id, change_id } => {
                            let (domain, _) = shared_records::read_binding(&config_dir, &project_id).await?;
                            let artifact =
                                super::received_changes::open(&config_dir, &context, None, domain, change_id).await?;
                            Ok(ProjectResponse::ReceivedChangeRead { artifact })
                        }
                        ProjectRequestPayload::DismissReceivedChangeNotice { project_id, change_id } => {
                            super::received_changes::dismiss(&config_dir, &project_id, change_id).await?;
                            let _ = broadcasts
                                .send(ProjectBroadcast::ProjectChanged { project_id })
                                .await;
                            Ok(ProjectResponse::ReceivedChangeNoticeDismissed)
                        }
                        ProjectRequestPayload::DeleteReceivedChange { project_id, change_id } => {
                            super::received_changes::delete(&config_dir, &context, &project_id, change_id).await?;
                            let _ = broadcasts
                                .send(ProjectBroadcast::ProjectChanged { project_id })
                                .await;
                            Ok(ProjectResponse::ReceivedChangeDeleted)
                        }
                        _ => unreachable!(),
                    }
                }
                .await;
                let _ = request.reply_to.send(result);
            });
            return;
        }
        if matches!(
            &request.payload,
            ProjectRequestPayload::SetShareGrant { .. }
                | ProjectRequestPayload::ListSharedChanges { .. }
                | ProjectRequestPayload::OpenSharedChange { .. }
                | ProjectRequestPayload::ReadSharedChangeEnvelope { .. }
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
                        ProjectRequestPayload::ListSharedChanges {
                            collective_domain,
                            requester,
                        } => {
                            let changes =
                                remote_changes::list(&config_dir, &context, collective_domain, &requester).await?;
                            Ok(ProjectResponse::SharedChangesListed { changes })
                        }
                        ProjectRequestPayload::OpenSharedChange {
                            collective_domain,
                            change_id,
                            requester,
                        } => {
                            let change =
                                remote_changes::open(&config_dir, &context, collective_domain, change_id, &requester)
                                    .await?;
                            Ok(ProjectResponse::SharedChangeOpened { change })
                        }
                        ProjectRequestPayload::ReadSharedChangeEnvelope {
                            collective_domain,
                            change_id,
                            requester,
                        } => {
                            let (envelope_reference, envelope_digest, envelope_bytes) = remote_changes::read_envelope(
                                &config_dir,
                                &context,
                                collective_domain,
                                change_id,
                                &requester,
                            )
                            .await?;
                            Ok(ProjectResponse::SharedChangeEnvelopeRead {
                                envelope_reference,
                                envelope_digest,
                                envelope_bytes,
                            })
                        }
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
        } else if matches!(
            &request.payload,
            ProjectRequestPayload::ListBuildTargets { .. }
                | ProjectRequestPayload::RecordBuildAdmission { .. }
                | ProjectRequestPayload::DispatchRemoteBuild { .. }
                | ProjectRequestPayload::RequestRemoteBuildCancel { .. }
                | ProjectRequestPayload::AdmitRemoteBuild { .. }
                | ProjectRequestPayload::ConfirmRemoteBuildAdmission { .. }
                | ProjectRequestPayload::BeginRemoteBuildStaging { .. }
                | ProjectRequestPayload::StageRemoteBuildChunk { .. }
                | ProjectRequestPayload::CompleteRemoteBuildStaging { .. }
                | ProjectRequestPayload::StartRemoteBuild { .. }
                | ProjectRequestPayload::AbandonRemoteBuild { .. }
                | ProjectRequestPayload::ReadRemoteBuild { .. }
                | ProjectRequestPayload::CancelRemoteBuild { .. }
                | ProjectRequestPayload::ReleaseRemoteBuild { .. }
                | ProjectRequestPayload::ReportRemoteBuild { .. }
                | ProjectRequestPayload::RunDelegatedWorkspaceBuild { .. }
        ) {
            self.route_remote_build(request, reads).await;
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
            &request.payload,
            ProjectRequestPayload::AnnounceProjectRoutineSource { .. }
                | ProjectRequestPayload::FireProjectRoutineSource { .. }
                | ProjectRequestPayload::DiscoverProjectRoutineSources { .. }
        ) {
            let services = self.routine_source_services();
            reads.spawn(async move {
                let result = async {
                    let services = services?;
                    match request.payload {
                        ProjectRequestPayload::AnnounceProjectRoutineSource {
                            requester,
                            routine_id,
                            source,
                            pair,
                            action,
                        } => {
                            let output = super::routine_source_announce::announce_routine_source(
                                &services,
                                super::messages::AnnounceProjectRoutineSourceInput {
                                    requester,
                                    routine_id,
                                    source,
                                    pair,
                                    action,
                                },
                            )
                            .await?;
                            Ok(ProjectResponse::RoutineSourceAnnounced {
                                outcome: output.outcome,
                            })
                        }
                        ProjectRequestPayload::FireProjectRoutineSource {
                            requester,
                            routine_id,
                            source_id,
                            event_id,
                            pair,
                            pulse,
                        } => {
                            let output = super::routine_source_fire::fire_routine_source(
                                &services,
                                super::messages::FireProjectRoutineSourceInput {
                                    requester,
                                    routine_id,
                                    source_id,
                                    event_id,
                                    pair,
                                    pulse,
                                },
                            )
                            .await?;
                            Ok(ProjectResponse::RoutineSourceFired {
                                outcome: output.outcome,
                            })
                        }
                        ProjectRequestPayload::DiscoverProjectRoutineSources {
                            requester,
                            kind,
                            target,
                        } => {
                            let output = super::routine_source_discovery::discover_routine_sources(
                                &services.config_dir,
                                &services.context,
                                services.peer.clone(),
                                services.hooks.clone(),
                                super::messages::DiscoverProjectRoutineSourcesInput {
                                    requester,
                                    kind,
                                    target,
                                },
                            )
                            .await?;
                            Ok(ProjectResponse::RoutineSourcesDiscovered {
                                machine: output.machine,
                                discovery: output.discovery,
                            })
                        }
                        _ => unreachable!(),
                    }
                }
                .await;
                let _ = request.reply_to.send(result);
            });
        } else if matches!(
            request.payload,
            ProjectRequestPayload::ApplyTaskRevision { .. } | ProjectRequestPayload::RestoreTaskRevision { .. }
        ) {
            let services = self.routine_source_services();
            reads.spawn(async move {
                let result = async {
                    let services = services?;
                    match request.payload {
                        ProjectRequestPayload::ApplyTaskRevision {
                            project_id,
                            task_flow_id,
                            expected_revision,
                            definition,
                            schedule,
                            event_selector,
                            source,
                        } => routine_revision::apply_revision(
                            &services,
                            routine_revision::RevisionRequest {
                                project_id: &project_id,
                                flow_id: task_flow_id,
                                expected: expected_revision,
                                definition,
                                schedule: &schedule,
                                event_selector: event_selector.as_ref(),
                                source: source.as_ref(),
                            },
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
                            event_selector,
                            source,
                        } => routine_revision::restore_revision(
                            &services,
                            &project_id,
                            task_flow_id,
                            revision,
                            &schedule,
                            event_selector.as_ref(),
                            source.as_ref(),
                        )
                        .await
                        .map(|()| ProjectResponse::TaskRevisionRestored),
                        _ => unreachable!(),
                    }
                }
                .await;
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
        } else if let ProjectRequestPayload::ReadLandedFile {
            ticket_id,
            stage_number,
            path,
        } = &request.payload
        {
            let bound = self.landed_file_binding(ticket_id, *stage_number).await;
            let path = path.clone();
            reads.spawn(async move {
                let result = Self::read_landed_file(bound, path).await;
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::ReadLandedAttribution {
            ticket_id,
            stage_number,
            path,
            snapshot,
            binding,
        } = &request.payload
        {
            let bound = self.landed_file_binding(ticket_id, *stage_number).await;
            let (ticket_id, stage_number, path, snapshot, binding) = (
                ticket_id.clone(),
                *stage_number,
                path.clone(),
                snapshot.clone(),
                binding.clone(),
            );
            let cache = self.roots.cache_dir().to_path_buf();
            let settings = self.settings.clone();
            reads.spawn(async move {
                let result = Self::read_landed_attribution(
                    bound,
                    cache,
                    settings,
                    super::workspace::task_attribution::AttributionRequest {
                        ticket_id,
                        stage_number,
                        path,
                        snapshot,
                        binding,
                    },
                )
                .await;
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::ReadReviewBasis {
            project_id,
            ticket_id,
            attempts,
        } = &request.payload
        {
            let prepared = match self.load_project(project_id).await {
                Ok(Some(project)) => project.local_root().map(|root| root.to_path_buf()),
                Ok(None) => Err(ProjectError::NotFound),
                Err(error) => Err(error),
            };
            let (project_id, ticket_id, attempts) = (project_id.clone(), ticket_id.clone(), attempts.clone());
            let config_dir = self.config_dir.clone();
            reads.spawn(async move {
                let result = match prepared {
                    Ok(root) => {
                        let running = (attempts.len() == 1).then(|| attempts[0].clone());
                        let basis = if attempts.len() > 1 {
                            ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnboundAttempt)
                        } else {
                            super::workspace::review_basis::read_review_basis(
                                &root,
                                &config_dir,
                                &project_id,
                                &ticket_id.0,
                                running.clone(),
                            )
                            .await
                        };
                        let verified_attempt = if matches!(&basis, ReviewBasisState::Live(_)) {
                            running
                        } else {
                            None
                        };
                        Ok(ProjectResponse::ReviewBasisRead {
                            basis,
                            verified_attempt,
                        })
                    }
                    Err(error) => Err(error),
                };
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::ReadReviewFileDiff {
            project_id,
            ticket_id,
            path,
            base_commit,
            landed_commit,
            running,
        } = &request.payload
        {
            let prepared = match self.load_project(project_id).await {
                Ok(Some(project)) => project.local_root().map(|root| root.to_path_buf()),
                Ok(None) => Err(ProjectError::NotFound),
                Err(error) => Err(error),
            };
            let (project_id, ticket_id, path, running) =
                (project_id.clone(), ticket_id.clone(), path.clone(), running.clone());
            let pair = ReviewCommitPair {
                base_commit: base_commit.clone(),
                landed_commit: landed_commit.clone(),
            };
            let config_dir = self.config_dir.clone();
            reads.spawn(async move {
                let result = match prepared {
                    Ok(root) => {
                        let outcome = super::workspace::review_basis::read_review_file_diff(
                            &root,
                            &config_dir,
                            &project_id,
                            &ticket_id.0,
                            &path,
                            pair,
                            running,
                        )
                        .await;
                        Ok(ProjectResponse::ReviewFileDiffRead { outcome })
                    }
                    Err(error) => Err(error),
                };
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::ReadTicketFileEvidence {
            project_id,
            ticket_id,
            attempts,
            declared_paths,
        } = &request.payload
        {
            let prepared = match self.load_project(project_id).await {
                Ok(Some(project)) => project.local_root().map(|root| root.to_path_buf()),
                Ok(None) => Err(ProjectError::NotFound),
                Err(error) => Err(error),
            };
            let declared_paths = declared_paths.clone();
            let (project_id, ticket_id, attempts) = (project_id.clone(), ticket_id.clone(), attempts.clone());
            let config_dir = self.config_dir.clone();
            reads.spawn(async move {
                let result = match prepared {
                    Ok(root) => {
                        let evidence = super::workspace::read_ticket_file_evidence(
                            &root,
                            &config_dir,
                            &project_id,
                            &ticket_id,
                            attempts,
                            declared_paths,
                        )
                        .await;
                        Ok(ProjectResponse::TicketFileEvidenceRead { evidence })
                    }
                    Err(error) => Err(error),
                };
                let _ = request.reply_to.send(result);
            });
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
            event_selector,
            source,
            definition,
        } = request.payload
        else {
            unreachable!()
        };
        match self
            .plan_project_task(project_id.clone(), name, schedule, event_selector, source, definition)
            .await
        {
            Ok(planned) => {
                let reply_to = request.reply_to;
                let services = self.routine_source_services();
                attaches.spawn(async move {
                    let result = match services {
                        Ok(services) => planned.run(&services).await,
                        Err(error) => Err(error),
                    };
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
