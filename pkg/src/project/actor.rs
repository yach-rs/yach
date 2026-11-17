use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aves::auth::messages::RevokePeerInput;
use aves::auth::{AuthSudoService, MachineIssuerId};
use aves::bus::BusRpcContext;
use aves::coordination::{MachineUnbound, SignedBody};
use aves::flow::{FlowExecutionId, FlowId};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use jj_lib::object_id::ObjectId as _;
use jj_lib::settings::UserSettings;
use serde_json::Value;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::application_ui::labels::{project as project_labels, ticket as ticket_labels};
use crate::enclave::{
    AcceptRotationInput, EnclaveManagementService, ImportMachineCertificatesInput, ReadMachineBindingInput,
};
use crate::gate::{DecisionKind, GateSudoService, ListDecisionsInput};
use crate::ticket::{
    CaptureTicketValuesInput, GetTicketInput, ProjectId, Ticket, TicketSudoService, dispatch_get_ticket,
};
use crate::user::{GetUserPublicIdentityInput, dispatch_get_user_public_identity};
use crate::utils::database::open_local_db;

use super::canvas::ProjectCanvasContext;
use super::delegation::client::DelegationPeer;
use super::messages::{GetProjectCanvasContextInput, dispatch_get_project_canvas_context};
use super::messages::{LandingOutcome, ProjectBroadcast, ProjectRequest, ProjectRequestPayload, ProjectResponse};
use super::types::{
    HandedOverProjectRoot, Project, ProjectCommitBack, ProjectError, ProjectLandingState, ProjectLocalBinding,
    ProjectMachineKind, ProjectRecordDependency, ProjectSlotDefinition, ProjectTicketCommit, ProjectWorkspaceIntent,
    PublicationProjectContext, created_at, project_id,
};
use super::workspace::{
    COMMIT_BACK_JOB_GET_SQL, ExecutionLandingRequest, HandedOverProjectRoot as WorkspaceHandedOverProjectRoot,
    JobRecordStore, ProjectGitHistory, ProjectHistoryEvidence, RootStore, SET_WORKSPACE_INTENT_CANCEL_MODE_SQL,
    WorkspaceCancelMode, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource, WorkspaceOwnerKind, YachWorkspaceHook,
    checked_out_branch, commit_back, compare_ref, git_head, read_dirty_count, read_history,
};
use super::{CREATE_PROJECT_SQL, GET_PROJECT_SQL, LIST_PROJECTS_SQL, RENAME_PROJECT_SQL, scripts};

const LIST_SLOT_DEFINITIONS_SQL: &str = include_str!("queries/list_slot_definitions.sql");
const GET_COMPARISON_BASE_SQL: &str = include_str!("queries/get_comparison_base.sql");
const INSERT_COMPARISON_BASE_SQL: &str = include_str!("queries/insert_comparison_base.sql");
const UPSERT_LOCAL_BINDING_SQL: &str = include_str!("queries/upsert_local_binding.sql");
const GET_KNOWN_BASE_SQL: &str = include_str!("queries/get_known_base.sql");
const LATEST_STAGE_CHECKOUT_SQL: &str = include_str!("queries/latest_stage_checkout.sql");
const SET_KNOWN_BASE_SQL: &str = include_str!("queries/set_known_base.sql");
const DELETE_LOCAL_BINDING_SQL: &str = include_str!("queries/delete_local_binding.sql");
const REGISTER_KNOWN_PROJECT_SQL: &str = include_str!("queries/register_known_project.sql");
type Capture = Result<(Option<(Ticket, BTreeMap<String, Value>)>, Option<ProjectCanvasContext>), ProjectError>;
pub(super) type AttachCompletion = (
    oneshot::Sender<Result<ProjectResponse, ProjectError>>,
    String,
    Result<ProjectResponse, ProjectError>,
);

/// Hands one decision to the landing worker and waits for its typed result, off the Project actor.
pub(super) async fn land_execution(
    sender: Option<mpsc::Sender<ExecutionLandingRequest>>,
    execution_id: FlowExecutionId,
    decision: LandingOutcome,
) -> Result<(), ProjectError> {
    let sender = sender.ok_or(WorkspaceError::LandingHandoffUnavailable)?;
    let (reply, response) = oneshot::channel();
    sender
        .send(ExecutionLandingRequest {
            execution_id,
            decision,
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
    settings: UserSettings,
    requests: mpsc::Receiver<ProjectRequest>,
    broadcasts: mpsc::Sender<ProjectBroadcast>,
    pub(super) tickets: ServiceReader<dyn TicketSudoService>,
    pub(super) gate: Option<ServiceReader<dyn GateSudoService>>,
    pub(super) enclave: Option<ServiceReader<dyn EnclaveManagementService>>,
    auth: Option<ServiceReader<dyn AuthSudoService>>,
    pub(super) delegation_peer: Option<DelegationPeer>,
    pub(super) landing: Option<mpsc::Sender<ExecutionLandingRequest>>,
    pub(super) stage_review_lock: Arc<Mutex<()>>,
    pub(super) workspace_hook: Option<Arc<YachWorkspaceHook>>,
    pub(super) context: BusRpcContext,
}

impl Actor {
    pub(super) fn new(
        config_dir: PathBuf,
        settings: UserSettings,
        requests: mpsc::Receiver<ProjectRequest>,
        broadcasts: mpsc::Sender<ProjectBroadcast>,
        tickets: ServiceReader<dyn TicketSudoService>,
        context: BusRpcContext,
    ) -> Self {
        Self {
            config_dir,
            settings,
            requests,
            broadcasts,
            tickets,
            gate: None,
            enclave: None,
            auth: None,
            delegation_peer: None,
            landing: None,
            stage_review_lock: Arc::new(Mutex::new(())),
            workspace_hook: None,
            context,
        }
    }

    pub(super) fn with_gate(mut self, gate: ServiceReader<dyn GateSudoService>) -> Self {
        self.gate = Some(gate);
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

    pub(super) fn with_auth(mut self, auth: ServiceReader<dyn AuthSudoService>) -> Self {
        self.auth = Some(auth);
        self
    }

    async fn apply_machine_unbinding(
        &self,
        unbinding: SignedBody<MachineUnbound>,
    ) -> Result<ProjectResponse, ProjectError> {
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::UnbindingUser(Box::new(error)))?
            .identity;
        let user = identity.user_id.ok_or(ProjectError::MachineUserMissing)?;
        let enclave = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::MachineUnbindingFailed)?;
        let machine = unbinding.body.machine;
        enclave
            .import_machine_certificates(ImportMachineCertificatesInput {
                expected_user: user,
                bindings: Vec::new(),
                unbindings: vec![unbinding],
            })
            .await
            .map_err(|error| ProjectError::UnbindingEnclave(Box::new(error)))?;
        let binding = enclave
            .read_machine_binding(ReadMachineBindingInput { machine_id: machine })
            .await
            .map_err(|error| ProjectError::UnbindingEnclave(Box::new(error)))?
            .binding;
        let issuer = binding
            .map(|binding| {
                if binding.body.user != user {
                    return Err(ProjectError::MachineUnbindingFailed);
                }
                binding
                    .body
                    .machine_key
                    .to_string()
                    .parse::<MachineIssuerId>()
                    .map_err(ProjectError::UnbindingIssuer)
            })
            .transpose()?;
        super::delegation::mark_machine_removed(&self.config_dir, machine, issuer.as_ref())
            .await
            .map_err(|error| ProjectError::UnbindingJournal(Box::new(error)))?;
        if let Some(issuer) = issuer {
            super::delegation::revoke_machine_readers(&self.config_dir, &issuer)
                .await
                .map_err(|error| ProjectError::UnbindingJournal(Box::new(error)))?;
            let auth = self
                .auth
                .as_ref()
                .and_then(ServiceReader::get)
                .ok_or(ProjectError::MachineUnbindingFailed)?;
            auth.revoke_peer(RevokePeerInput { peer: issuer })
                .await
                .map_err(ProjectError::UnbindingAuth)?;
        }
        Ok(ProjectResponse::MachineUnbindingApplied)
    }

    pub(super) fn with_delegation_peer(mut self, peer: Option<DelegationPeer>) -> Self {
        self.delegation_peer = peer;
        self
    }

    pub(super) fn with_landing(mut self, landing: mpsc::Sender<ExecutionLandingRequest>) -> Self {
        self.landing = Some(landing);
        self
    }

    /// Commits a single landed stage under its ticket-specific ref.
    async fn commit_back_stage(
        &self,
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<ProjectResponse, ProjectError> {
        if ticket_id.contains('/') {
            return Err(WorkspaceError::CommitBackRefInvalid.into());
        }
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let state = JobRecordStore::new(&self.config_dir)
            .read_landing(flow_id, execution_id)
            .await?;
        if !matches!(state, ProjectLandingState::Landed { .. }) {
            return Err(WorkspaceError::CommitBackReleased {
                execution_id: execution_id.to_string(),
            }
            .into());
        }
        let requested_ref = ["yach/", &ticket_id, "/", &stage_number.to_string()].concat();
        let result = commit_back(
            &self.config_dir,
            &self.settings,
            project.local_root()?,
            &[execution_id],
            Some(&requested_ref),
        )
        .await?;
        Ok(ProjectResponse::StageCommittedBack {
            result: ProjectCommitBack {
                local_ref: result.local_ref.as_str().to_owned(),
                commit_id: result.final_commit_id.hex(),
                commits: result.commits.iter().map(|commit| commit.hex()).collect(),
                git_baseline: result.git_baseline,
                already_done: result.already_done,
            },
        })
    }

    async fn handle_payload(&mut self, payload: ProjectRequestPayload) -> Result<ProjectResponse, ProjectError> {
        match payload {
            ProjectRequestPayload::StartMachineRemoval { machine } => self.start_machine_removal(machine).await,
            ProjectRequestPayload::ListMachineRemovals => Ok(ProjectResponse::MachineRemovalsListed {
                removals: super::removal::statuses(&self.config_dir).await?,
            }),
            ProjectRequestPayload::ListRotationDeliveries => Ok(ProjectResponse::RotationDeliveriesListed {
                pending_peers: super::rotation_delivery::pending(&self.config_dir)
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
            ProjectRequestPayload::RenameProject { project_id, name } => self.rename_project(project_id, name).await,
            ProjectRequestPayload::ListProjects => self.list_projects().await,
            ProjectRequestPayload::GetProject { project_id } => self.get_project(project_id).await,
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
            | ProjectRequestPayload::ReadDelegationReview { .. }
            | ProjectRequestPayload::LaunchDelegatedStage { .. }
            | ProjectRequestPayload::LandDelegatedStage { .. }
            | ProjectRequestPayload::InterruptDelegatedStage { .. }
            | ProjectRequestPayload::DelegateFlow { .. }
            | ProjectRequestPayload::ReadDelegation { .. }
            | ProjectRequestPayload::AcknowledgeDelegationResult { .. }
            | ProjectRequestPayload::InterruptDelegation { .. }
            | ProjectRequestPayload::LandDelegation { .. } => unreachable!(),
            ProjectRequestPayload::ListProjectTickets { project_id } => self.list_project_tickets(project_id).await,
            ProjectRequestPayload::ListProjectCaches { project_id } => self.list_project_caches(project_id).await,
            ProjectRequestPayload::AddProjectCache {
                project_id,
                label,
                source,
                destination,
                mode,
            } => {
                self.add_project_cache(project_id, label, source, destination, mode)
                    .await
            }
            ProjectRequestPayload::RemoveProjectCache { project_id, id } => {
                self.remove_project_cache(project_id, id).await
            }
            ProjectRequestPayload::AttachProjectTask { .. }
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
            ProjectRequestPayload::GetProjectCanvasContext { .. } => unreachable!(),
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
            // Routed through the landing worker in handle_message; reaching here means the route was bypassed.
            ProjectRequestPayload::LandExecution { .. } => Err(ProjectError::Workspace(Box::new(
                crate::project::workspace::WorkspaceError::LandingHandoffUnavailable,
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
            ProjectRequestPayload::ReadWorkLocation {
                project_id,
                flow_id,
                execution_id,
            } => {
                self.read_work_location(project_id, flow_id, execution_id)
                    .await
            }
            ProjectRequestPayload::ResolveTicketCommit {
                project_id,
                expected_commit,
            } => {
                self.resolve_ticket_commit(project_id, expected_commit)
                    .await
            }
            ProjectRequestPayload::ReadLandingColumns { flow_id, execution_id } => {
                let columns = JobRecordStore::new(&self.config_dir)
                    .read_columns(&self.context, flow_id, execution_id)
                    .await?;
                Ok(ProjectResponse::LandingColumnsRead { columns })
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

    async fn compare_project_ticket_ref(
        &self,
        project_id: String,
        name: String,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let (base, _) = self.comparison_base(&project).await?;
        let comparison = compare_ref(project.local_root()?.to_path_buf(), base, Some(name)).await?;
        Ok(ProjectResponse::ProjectTicketRefCompared { comparison })
    }

    async fn read_project_dirty_count(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let count = read_dirty_count(project.local_root()?.to_path_buf()).await?;
        Ok(ProjectResponse::ProjectDirtyCountRead { count })
    }

    async fn compare_project_user_copy(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let (base, _) = self.comparison_base(&project).await?;
        let comparison = compare_ref(project.local_root()?.to_path_buf(), base, None).await?;
        Ok(ProjectResponse::ProjectUserCopyCompared { comparison })
    }

    async fn read_current_scripts(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let scripts = scripts::read_resolved_scripts(&self.config_dir, &project_id).await?;
        Ok(ProjectResponse::CurrentScriptsRead { scripts })
    }

    /// Resolves a publication execution to its explicitly handed-over repository.
    async fn read_publication_context(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        execution_root: PathBuf,
        project_id: ProjectId,
    ) -> Result<PublicationProjectContext, ProjectError> {
        let intent = WorkspaceIntent::load(&self.config_dir, flow_id)
            .await?
            .ok_or(ProjectError::PublicationIntentMissing)?;
        if !intent
            .owner
            .is_some_and(|owner| owner.kind == WorkspaceOwnerKind::Publication)
        {
            return Err(ProjectError::PublicationOwnerMismatch);
        }
        if intent.project_id.as_ref() != Some(&project_id) {
            return Err(ProjectError::PublicationProjectMismatch);
        }
        let record = RootStore::new(&self.config_dir)
            .load_execution(flow_id, execution_id)
            .await?
            .ok_or(ProjectError::PublicationRootMissing)?;
        if record.mount_point != execution_root {
            return Err(ProjectError::PublicationMountMismatch);
        }
        let project = self
            .load_project(&project_id.0)
            .await?
            .ok_or(ProjectError::PublicationBindingMissing)?;
        let root = project
            .local_root()
            .map_err(|_| ProjectError::PublicationBindingMissing)?;
        let (root, _) = HandedOverProjectRoot::validate(root)?;
        if root.path() != record.project_root {
            return Err(ProjectError::PublicationRootMismatch);
        }
        Ok(PublicationProjectContext {
            project_id,
            repository_path: root.path().to_path_buf(),
        })
    }

    async fn resolve_ticket_commit(
        &self,
        project_id: String,
        expected_commit: Option<String>,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let root_path = project
            .local_root()?
            .to_str()
            .ok_or(ProjectError::InvalidRootEncoding)?
            .to_owned();
        let commit = tokio::task::spawn_blocking(move || -> Result<_, ProjectError> {
            let (root, _) = HandedOverProjectRoot::validate(Path::new(&root_path))?;
            let repo = gix::open(root.path()).map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            let (commit_id, reason) = match expected_commit {
                Some(commit_id) => (commit_id, ticket_labels::REOPEN_GIT_SOURCE),
                None => (
                    git_head(root.path()).ok_or(WorkspaceError::ProjectNotGit)?,
                    ticket_labels::REOPEN_PROJECT_HEAD,
                ),
            };
            let id =
                gix::ObjectId::from_hex(commit_id.as_bytes()).map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            repo.find_commit(id)
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            Ok(ProjectTicketCommit {
                root_path,
                commit_id,
                reason: reason.to_owned(),
            })
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)??;
        Ok(ProjectResponse::TicketCommitResolved { commit })
    }

    async fn check_record_dependency(
        &self,
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        expected_parent: Option<String>,
        work_state: Option<String>,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let project_root = project.local_root()?.to_path_buf();
        let root = RootStore::new(&self.config_dir)
            .load_execution(flow_id, execution_id)
            .await;
        let state = match root {
            Ok(Some(root)) if root.project_root == project_root => {
                if expected_parent
                    .as_ref()
                    .is_some_and(|parent| parent != &root.commit_id)
                {
                    ProjectRecordDependency::ChainUnavailable
                } else {
                    tokio::task::spawn_blocking(move || {
                        let valid = (|| {
                            let (handed, _) = HandedOverProjectRoot::validate(&project_root).ok()?;
                            let repository = gix::open(handed.path()).ok()?;
                            for value in std::iter::once(&root.commit_id).chain(work_state.iter()) {
                                let id = gix::ObjectId::from_hex(value.as_bytes()).ok()?;
                                let commit = repository.find_commit(id).ok()?;
                                commit.tree().ok()?;
                            }
                            Some(())
                        })()
                        .is_some();
                        if valid {
                            ProjectRecordDependency::Available
                        } else {
                            ProjectRecordDependency::ObjectUnavailable
                        }
                    })
                    .await
                    .map_err(WorkspaceError::JobRecordWorker)?
                }
            }
            _ => ProjectRecordDependency::RootUnavailable,
        };
        Ok(ProjectResponse::RecordDependencyChecked { state })
    }

    async fn read_work_location(
        &self,
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let workspace_path = match RootStore::new(&self.config_dir)
            .load_execution(flow_id, execution_id)
            .await?
        {
            Some(root) => {
                if root.project_root != project.local_root()? {
                    return Err(WorkspaceError::CommitBackProjectMismatch.into());
                }
                Some(
                    root.mount_point
                        .to_str()
                        .ok_or(ProjectError::InvalidRootEncoding)?
                        .to_owned(),
                )
            }
            None => None,
        };
        let root = project.local_root()?.to_path_buf();
        let remote_url = tokio::task::spawn_blocking(move || -> Result<Option<String>, ProjectError> {
            let (root, _) = HandedOverProjectRoot::validate(&root)?;
            let repo = gix::open(root.path()).map_err(|source| ProjectError::NotGitRepository {
                reason: project_labels::PROJECT_NOT_GIT_REPOSITORY.to_owned(),
                source: Box::new(source),
            })?;
            let remote = repo
                .try_find_remote("origin")
                .transpose()
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            Ok(remote.and_then(|remote| {
                remote
                    .url(gix::remote::Direction::Fetch)
                    .map(ToString::to_string)
            }))
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)??;
        Ok(ProjectResponse::WorkLocationRead {
            workspace_path,
            remote_url,
        })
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
            }),
            created_at: created_at()?,
            machine_kind: ProjectMachineKind::UserRepository,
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
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectCreated {
                project_id: project.id.clone(),
            })
            .await;
        Ok(ProjectResponse::ProjectCreated { project })
    }

    pub(super) async fn comparison_base(&self, project: &Project) -> Result<(Option<String>, String), ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(GET_COMPARISON_BASE_SQL, (project.id.as_str(),))
            .await?;
        if let Some(row) = rows.next().await? {
            return Ok((row.get(0)?, row.get(1)?));
        }
        let branch = checked_out_branch(project.local_root()?.to_path_buf()).await?;
        connection
            .execute(
                INSERT_COMPARISON_BASE_SQL,
                (project.id.as_str(), branch.as_deref(), "adopted_on_read"),
            )
            .await?;
        let mut rows = connection
            .query(GET_COMPARISON_BASE_SQL, (project.id.as_str(),))
            .await?;
        let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
        Ok((row.get(0)?, row.get(1)?))
    }

    /// Associate execution-specific gate evidence with matching Project landing records.
    pub(super) async fn join_history_evidence(
        config_dir: &Path,
        gate: Option<std::sync::Arc<dyn GateSudoService>>,
        project: &Project,
        history: &mut ProjectGitHistory,
    ) {
        let Some(gate) = gate else { return };
        for landing in &mut history.landings {
            let Ok(output) = gate
                .list_decisions(ListDecisionsInput {
                    ticket_id: landing.ticket_id.clone(),
                    stage_number: landing.stage_number,
                })
                .await
            else {
                continue;
            };
            if let Some(opening) = output.opening
                && let Some(execution_id) = opening.execution_id
                && opening.ticket_id == landing.ticket_id
                && opening.stage_number == landing.stage_number
                && Self::landing_matches(config_dir, project, execution_id, &landing.commit_id).await
            {
                landing.evidence = ProjectHistoryEvidence::MatchedOpening {
                    opening,
                    counted_votes: output.counted_votes,
                };
                continue;
            }
            if output.decisions.is_empty() {
                landing.evidence = ProjectHistoryEvidence::NoDecision;
                continue;
            }
            for decision in output.decisions.into_iter().rev().take(256) {
                let Some(basis) = decision.basis.as_ref() else { continue };
                if decision.kind != DecisionKind::Approval
                    || basis.ticket_id != landing.ticket_id
                    || basis.stage_number != landing.stage_number
                {
                    continue;
                }
                if Self::landing_matches(config_dir, project, basis.execution_id, &landing.commit_id).await {
                    landing.evidence = ProjectHistoryEvidence::MatchedApproval { decision };
                    break;
                }
            }
        }
    }

    async fn landing_matches(config_dir: &Path, project: &Project, execution: FlowExecutionId, commit: &str) -> bool {
        let result = async {
            let database = open_local_db(config_dir).await?;
            let connection = connect_database(&database).await?;
            let mut rows = connection.query(COMMIT_BACK_JOB_GET_SQL, (execution.to_string(),)).await?;
            let Some(row) = rows.next().await? else { return Ok::<_, ProjectError>(false) };
            let flow = FlowId(uuid::Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::NotFound)?);
            drop(rows);
            let Some(root) = RootStore::new(config_dir).load_execution(flow, execution).await? else { return Ok(false) };
            if project.local_root().ok() != Some(root.project_root.as_path()) { return Ok(false); }
            let state = JobRecordStore::new(config_dir).read_landing(flow, execution).await?;
            Ok(matches!(state, ProjectLandingState::Landed { landing } if landing.work.as_ref().is_some_and(|work| work.state == commit)))
        }.await;
        result.unwrap_or(false)
    }

    async fn save_workspace_intent(
        &self,
        intent: ProjectWorkspaceIntent,
        if_absent: bool,
    ) -> Result<ProjectResponse, ProjectError> {
        let source = match intent.source {
            WorkspaceIntentSource::Project { root } => WorkspaceIntentSource::Project {
                root: WorkspaceHandedOverProjectRoot::new(root.as_path())?,
            },
            WorkspaceIntentSource::RecordedRoot { reference } => WorkspaceIntentSource::RecordedRoot { reference },
            WorkspaceIntentSource::RecordedLanding { flow_id, execution_id } => {
                WorkspaceIntentSource::RecordedLanding { flow_id, execution_id }
            }
            WorkspaceIntentSource::GitCommit { root, commit_id } => WorkspaceIntentSource::GitCommit {
                root: WorkspaceHandedOverProjectRoot::new(root.as_path())?,
                commit_id,
            },
            WorkspaceIntentSource::TransferCommit { commit_id } => WorkspaceIntentSource::TransferCommit { commit_id },
        };
        let intent = WorkspaceIntent {
            flow_id: intent.flow_id,
            project_id: intent.project_id,
            source,
            scope: intent.scope,
            agent_identity: intent.agent_identity,
            team: intent.team,
            cancel_mode: intent.cancel_mode,
            owner: intent.owner,
            controller: intent.controller,
            review_parent: intent.review_parent,
        };
        if if_absent {
            WorkspaceIntent::ensure(&self.config_dir, intent).await?;
        } else {
            WorkspaceIntent::save(&self.config_dir, intent).await?;
        }
        Ok(ProjectResponse::WorkspaceIntentSaved)
    }

    async fn set_workspace_cancel_mode(
        &self,
        flow_id: FlowId,
        cancel_mode: WorkspaceCancelMode,
    ) -> Result<ProjectResponse, ProjectError> {
        if WorkspaceIntent::load(&self.config_dir, flow_id)
            .await?
            .is_none()
        {
            return Err(WorkspaceError::IntentNotFound.into());
        }
        let cancel_mode = match cancel_mode {
            WorkspaceCancelMode::Discard => "discard",
            WorkspaceCancelMode::Archive => "archive",
        };
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(SET_WORKSPACE_INTENT_CANCEL_MODE_SQL, (cancel_mode, flow_id.to_string()))
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        Ok(ProjectResponse::WorkspaceCancelModeSet)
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

    async fn bind_project_root(
        &self,
        project_id: String,
        path: Option<&Path>,
    ) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let mut rows = connection
            .query(GET_KNOWN_BASE_SQL, (project_id.as_str(),))
            .await?;
        let base = match rows.next().await? {
            Some(row) => row.get::<Option<String>>(0)?,
            None => None,
        };
        drop(rows);
        let mut rows = connection
            .query(LATEST_STAGE_CHECKOUT_SQL, (project_id.as_str(),))
            .await?;
        let latest = match rows.next().await? {
            Some(row) => row.get::<Option<String>>(0)?,
            None => None,
        };
        drop(rows);
        let candidate = path.map(Path::to_path_buf);
        let store = super::transfer::store_path(&self.config_dir);
        let (path, head) = tokio::task::spawn_blocking(move || -> Result<_, ProjectError> {
            let Some(path) = candidate else {
                return Ok((None, None));
            };
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.is_dir()
                && !metadata.file_type().is_symlink()
                && std::fs::read_dir(&path)?.next().transpose()?.is_none()
            {
                let stage_ref = latest.ok_or(ProjectError::NothingToCheckOut)?;
                super::move_here::checkout_empty(&store, &path, &stage_ref, base.as_deref())?;
            }
            let (root, _) = HandedOverProjectRoot::validate(&path)?;
            if !super::workspace::supported_root(root.path()) {
                return Err(ProjectError::InvalidRoot);
            }
            let repo = gix::open::Options::isolated()
                .open(root.path())
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                .to_thread_local();
            if repo
                .config_snapshot()
                .plumbing()
                .sections_by_name("filter")
                .is_some()
            {
                return Err(ProjectError::InvalidRoot);
            }
            let head = repo
                .head_id()
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                .detach();
            if let Some(base) = base {
                let base =
                    gix::ObjectId::from_hex(base.as_bytes()).map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
                let walk = repo
                    .rev_walk([head])
                    .all()
                    .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
                let mut found = false;
                for entry in walk {
                    if entry
                        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                        .id
                        == base
                    {
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Err(ProjectError::RootDivergent);
                }
            }
            let path = root
                .path()
                .to_str()
                .ok_or(ProjectError::InvalidRootEncoding)?
                .to_owned();
            Ok((Some(path), Some(head.to_string())))
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)??;
        let transaction = connection.transaction().await?;
        transaction
            .execute(UPSERT_LOCAL_BINDING_SQL, (project_id.as_str(), path.as_deref()))
            .await?;
        if let Some(head) = head {
            transaction
                .execute(SET_KNOWN_BASE_SQL, (project_id.as_str(), head.as_str()))
                .await?;
        }
        transaction.commit().await?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectChanged { project_id })
            .await;
        Ok(ProjectResponse::ProjectBindingChanged { project })
    }

    async fn unbind_project(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(DELETE_LOCAL_BINDING_SQL, (project_id.as_str(),))
            .await?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectChanged { project_id })
            .await;
        Ok(ProjectResponse::ProjectBindingChanged { project })
    }

    async fn list_projects(&self) -> Result<ProjectResponse, ProjectError> {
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
                    }),
                    None => None,
                },
                created_at: row.get(3)?,
                machine_kind: ProjectMachineKind::from_db(&row.get::<String>(4)?)?,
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

    /// Resolves the frozen grant before loading the project's local binding or accessing its repository.
    async fn fetch_repository_pack(
        &self,
        delegation_id: Uuid,
        transfer_id: Uuid,
        requester: MachineIssuerId,
        wants: Vec<String>,
        haves: Vec<String>,
    ) -> Result<ProjectResponse, ProjectError> {
        let grant = super::delegation::read_pack_grant(&self.config_dir, delegation_id, transfer_id, &requester)
            .await
            .map_err(|error| match error {
                super::delegation::DelegationError::Project(source) => source,
                _ => ProjectError::TaskDataInvalid,
            })?;
        if grant.recipient != requester
            || wants.is_empty()
            || wants
                .iter()
                .any(|want| !grant.authorized_wants.contains(want))
        {
            return Err(ProjectError::TaskDataInvalid);
        }
        let record = super::delegation::read(&self.config_dir, delegation_id)
            .await
            .map_err(|_| ProjectError::TaskDataInvalid)?
            .ok_or(ProjectError::NotFound)?;
        if record
            .result
            .as_ref()
            .is_some_and(|result| result.transfer_id == transfer_id)
        {
            if wants != grant.authorized_wants || requester != record.manifest.controller || !haves.is_empty() {
                return Err(ProjectError::TaskDataInvalid);
            }
            let pack = super::transfer::publish_pack(
                &self.config_dir,
                &self.context,
                super::transfer::PackSource::TransferStore,
                super::transfer::PackIdentity {
                    delegation_id,
                    transfer_id,
                    recipient: grant.recipient,
                    wants,
                    haves,
                },
            )
            .await
            .map_err(|error| ProjectError::Transfer(Box::new(error)))?;
            return Ok(ProjectResponse::RepositoryPackPublished { pack });
        }
        let project = self
            .load_project(&grant.project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let path = project.local_root()?.to_owned();
        let root = tokio::task::spawn_blocking(move || HandedOverProjectRoot::validate(&path).map(|(root, _)| root))
            .await
            .map_err(|error| ProjectError::Transfer(Box::new(super::transfer::TransferError::Worker(error))))??;
        let pack = super::transfer::publish_pack(
            &self.config_dir,
            &self.context,
            super::transfer::PackSource::HandedOver(&root),
            super::transfer::PackIdentity {
                delegation_id,
                transfer_id,
                recipient: grant.recipient,
                wants,
                haves,
            },
        )
        .await
        .map_err(|error| ProjectError::Transfer(Box::new(error)))?;
        Ok(ProjectResponse::RepositoryPackPublished { pack })
    }

    pub(super) async fn list_slot_definitions(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_SLOT_DEFINITIONS_SQL, (project_id.as_str(),))
            .await?;
        let mut definitions = Vec::new();
        while let Some(row) = rows.next().await? {
            definitions.push(ProjectSlotDefinition {
                name: row.get(0)?,
                schema: serde_json::from_str(&row.get::<String>(1)?)?,
            });
        }
        Ok(ProjectResponse::ProjectSlotDefinitionsListed { definitions })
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
                }),
                None => None,
            },
            created_at: row.get(3)?,
            machine_kind: ProjectMachineKind::from_db(&row.get::<String>(4)?)?,
        }))
    }

    async fn handle_message(
        &mut self,
        request: ProjectRequest,
        captures: &mut JoinSet<(ProjectRequest, Capture)>,
        reads: &mut JoinSet<()>,
        attaches: &mut JoinSet<AttachCompletion>,
    ) {
        if let ProjectRequestPayload::ReadDelegationForFlow { flow_id } = &request.payload {
            self.spawn_read_delegation_for_flow(*flow_id, request, reads);
        } else if let ProjectRequestPayload::ReadDelegationReview { .. } = &request.payload {
            self.spawn_read_delegation_review(request, reads);
        } else if matches!(
            request.payload,
            ProjectRequestPayload::LandDelegatedStage { .. } | ProjectRequestPayload::InterruptDelegatedStage { .. }
        ) {
            self.spawn_delegated_stage_control(request, reads);
        } else if let ProjectRequestPayload::LaunchDelegatedStage { .. } = &request.payload {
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
            let input = super::messages::PrepareStageReviewWorkspaceInput {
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
                let result = super::stage_review::prepare(&config_dir, input, hook.as_deref())
                    .await
                    .map(|workspace| ProjectResponse::StageReviewWorkspacePrepared { workspace });
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::LandExecution { execution_id, outcome } = &request.payload {
            let (execution_id, decision) = (*execution_id, *outcome);
            let sender = self.landing.clone();
            reads.spawn(async move {
                let result = land_execution(sender, execution_id, decision)
                    .await
                    .map(|()| ProjectResponse::LandingExecuted);
                let _ = request.reply_to.send(result);
            });
        } else if let ProjectRequestPayload::GetProjectCanvasContext { project_id } = &request.payload {
            let project_id = project_id.clone();
            self.handle_project_canvas_context(request, project_id, reads)
                .await;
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
                | ProjectRequestPayload::AddProjectCache { project_id, .. }
                | ProjectRequestPayload::RemoveProjectCache { project_id, .. }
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
    let mut captures = JoinSet::new();
    let mut reads = JoinSet::new();
    let mut attaches = JoinSet::new();
    let mut requests_open = true;
    while requests_open || !captures.is_empty() || !reads.is_empty() || !attaches.is_empty() {
        tokio::select! {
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
