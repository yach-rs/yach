use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowId};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use jj_lib::object_id::ObjectId as _;
use jj_lib::settings::UserSettings;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

use crate::application_ui::labels::{project as project_labels, ticket as ticket_labels};
use crate::gate::{DecisionKind, GateSudoService, ListDecisionsInput};
use crate::ticket::{
    CaptureTicketValuesInput, GetTicketInput, ListProjectTicketIdsInput, ListTicketViewsInput, Ticket,
    TicketSudoService, dispatch_get_ticket, dispatch_list_ticket_views,
};
use crate::user::{GetUserStateInput, dispatch_get_user_state};
use crate::utils::database::open_local_db;

use super::canvas::{
    ProjectCanvasActors, ProjectCanvasAgent, ProjectCanvasAvailability, ProjectCanvasReadiness, ProjectCanvasTicketRef,
    ProjectCanvasUser,
};
use super::canvas::{
    ProjectCanvasContext, ProjectCanvasKnowledge, ProjectCanvasOwnershipArea, ProjectCanvasOwnershipStatus,
};
use super::knowledge_summary::read_knowledge_summary;
use super::messages::{
    GetProjectCanvasContextInput, ListProjectSlotValuesInput, ListProjectTasksInput,
    dispatch_get_project_canvas_context, dispatch_list_project_slot_values, dispatch_list_project_tasks,
};
use super::messages::{ProjectBroadcast, ProjectRequest, ProjectRequestPayload, ProjectResponse};
use super::types::{
    HandedOverProjectRoot, Project, ProjectCommitBack, ProjectError, ProjectLandingState, ProjectMachineKind,
    ProjectPermissionSet, ProjectRecordDependency, ProjectSlotDefinition, ProjectTicketCommit, ProjectWorkspaceIntent,
    created_at, project_id, validate_slot_value,
};
use super::workspace::codeowners::{Owner, OwnershipRead, read_areas};
use super::workspace::{
    COMMIT_BACK_JOB_GET_SQL, HandedOverProjectRoot as WorkspaceHandedOverProjectRoot, JobRecordStore,
    ProjectGitHistory, ProjectHistoryEvidence, RootStore, SET_WORKSPACE_INTENT_CANCEL_MODE_SQL, WorkspaceCancelMode,
    WorkspaceError, WorkspaceIntent, WorkspaceIntentSource, checked_out_branch, commit_back, compare_ref, git_head,
    read_dirty_count, read_history,
};
use super::{CREATE_PROJECT_SQL, GET_PROJECT_SQL, LIST_PROJECTS_SQL, RENAME_PROJECT_SQL, scripts};

const UPSERT_SLOT_DEFINITION_SQL: &str = include_str!("queries/upsert_slot_definition.sql");
const LIST_SLOT_DEFINITIONS_SQL: &str = include_str!("queries/list_slot_definitions.sql");
const UPSERT_PROJECT_SLOT_VALUE_SQL: &str = include_str!("queries/upsert_project_slot_value.sql");
const LIST_PROJECT_SLOT_VALUES_SQL: &str = include_str!("queries/list_project_slot_values.sql");
const UPSERT_PROJECT_PERMISSION_SET_SQL: &str = include_str!("queries/upsert_project_permission_set.sql");
const LIST_PROJECT_PERMISSION_SETS_SQL: &str = include_str!("queries/list_project_permission_sets.sql");
const FIND_PROJECT_PERMISSION_SET_SQL: &str = include_str!("queries/find_project_permission_set.sql");
const GET_COMPARISON_BASE_SQL: &str = include_str!("queries/get_comparison_base.sql");
const INSERT_COMPARISON_BASE_SQL: &str = include_str!("queries/insert_comparison_base.sql");
type Capture = Result<(Option<(Ticket, BTreeMap<String, Value>)>, Option<ProjectCanvasContext>), ProjectError>;
type AttachCompletion = (
    oneshot::Sender<Result<ProjectResponse, ProjectError>>,
    String,
    Result<ProjectResponse, ProjectError>,
);

/// Single owner of Project records in the shared application database.
pub(super) struct Actor {
    pub(super) config_dir: PathBuf,
    settings: UserSettings,
    requests: mpsc::Receiver<ProjectRequest>,
    broadcasts: mpsc::Sender<ProjectBroadcast>,
    tickets: ServiceReader<dyn TicketSudoService>,
    gate: Option<ServiceReader<dyn GateSudoService>>,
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
            context,
        }
    }

    pub(super) fn with_gate(mut self, gate: ServiceReader<dyn GateSudoService>) -> Self {
        self.gate = Some(gate);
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
            Path::new(&project.root_path),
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
            ProjectRequestPayload::CreateProject { root_path } => self.create_project(Path::new(&root_path)).await,
            ProjectRequestPayload::RenameProject { project_id, name } => self.rename_project(project_id, name).await,
            ProjectRequestPayload::ListProjects => self.list_projects().await,
            ProjectRequestPayload::GetProject { project_id } => self.get_project(project_id).await,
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
            ProjectRequestPayload::AttachProjectTask { .. } => unreachable!(),
            ProjectRequestPayload::ListProjectTasks { project_id } => self.list_project_tasks(project_id).await,
            ProjectRequestPayload::ReadProjectGitHistory { project_id } => {
                let _ = project_id;
                unreachable!()
            }
            ProjectRequestPayload::GetProjectCanvasContext { .. } => unreachable!(),
            ProjectRequestPayload::CompareProjectTicketRef { project_id, name } => {
                let project = self
                    .load_project(&project_id)
                    .await?
                    .ok_or(ProjectError::NotFound)?;
                let (base, _) = self.comparison_base(&project).await?;
                let comparison = compare_ref(PathBuf::from(project.root_path), base, Some(name)).await?;
                Ok(ProjectResponse::ProjectTicketRefCompared { comparison })
            }
            ProjectRequestPayload::ReadProjectDirtyCount { project_id } => {
                let project = self
                    .load_project(&project_id)
                    .await?
                    .ok_or(ProjectError::NotFound)?;
                let count = read_dirty_count(PathBuf::from(project.root_path)).await?;
                Ok(ProjectResponse::ProjectDirtyCountRead { count })
            }
            ProjectRequestPayload::CompareProjectUserCopy { project_id } => {
                let project = self
                    .load_project(&project_id)
                    .await?
                    .ok_or(ProjectError::NotFound)?;
                let (base, _) = self.comparison_base(&project).await?;
                let comparison = compare_ref(PathBuf::from(project.root_path), base, None).await?;
                Ok(ProjectResponse::ProjectUserCopyCompared { comparison })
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
            ProjectRequestPayload::SaveWorkspaceIntent { intent } => self.save_workspace_intent(intent).await,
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
            ProjectRequestPayload::ReadStageLanding { flow_id, execution_id } => {
                let state = JobRecordStore::new(&self.config_dir)
                    .read_landing(flow_id, execution_id)
                    .await?;
                Ok(ProjectResponse::StageLandingRead { state })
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
                let project = self
                    .load_project(&project_id)
                    .await?
                    .ok_or(ProjectError::NotFound)?;
                let root_path = project.root_path;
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
                    let id = gix::ObjectId::from_hex(commit_id.as_bytes())
                        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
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
            ProjectRequestPayload::ReadLandingColumns { flow_id, execution_id } => {
                let columns = JobRecordStore::new(&self.config_dir)
                    .read_columns(flow_id, execution_id)
                    .await?;
                Ok(ProjectResponse::LandingColumnsRead { columns })
            }
            ProjectRequestPayload::ReadCurrentScripts { project_id } => {
                if self.load_project(&project_id).await?.is_none() {
                    return Err(ProjectError::NotFound);
                }
                let scripts = scripts::read_resolved_scripts(&self.config_dir, &project_id).await?;
                Ok(ProjectResponse::CurrentScriptsRead { scripts })
            }
            ProjectRequestPayload::CheckRecordDependency {
                project_id,
                flow_id,
                execution_id,
                expected_parent,
                work_state,
            } => {
                let project = self
                    .load_project(&project_id)
                    .await?
                    .ok_or(ProjectError::NotFound)?;
                let root = RootStore::new(&self.config_dir)
                    .load_execution(flow_id, execution_id)
                    .await;
                let state = match root {
                    Ok(Some(root)) if root.project_root == Path::new(&project.root_path) => {
                        if expected_parent
                            .as_ref()
                            .is_some_and(|parent| parent != &root.commit_id)
                        {
                            ProjectRecordDependency::ChainUnavailable
                        } else {
                            tokio::task::spawn_blocking(move || {
                                let valid = (|| {
                                    let (handed, _) =
                                        HandedOverProjectRoot::validate(Path::new(&project.root_path)).ok()?;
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
        }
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
                if root.project_root != Path::new(&project.root_path) {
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
        let root = project.root_path;
        let remote_url = tokio::task::spawn_blocking(move || -> Result<Option<String>, ProjectError> {
            let (root, _) = HandedOverProjectRoot::validate(Path::new(&root))?;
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
            root_path,
            created_at: created_at()?,
            machine_kind: ProjectMachineKind::UserRepository,
        };
        let branch = checked_out_branch(PathBuf::from(&project.root_path)).await?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        transaction
            .execute(
                CREATE_PROJECT_SQL,
                (
                    project.id.as_str(),
                    project.name.as_str(),
                    project.root_path.as_str(),
                    project.created_at,
                ),
            )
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

    async fn comparison_base(&self, project: &Project) -> Result<(Option<String>, String), ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(GET_COMPARISON_BASE_SQL, (project.id.as_str(),))
            .await?;
        if let Some(row) = rows.next().await? {
            return Ok((row.get(0)?, row.get(1)?));
        }
        let branch = checked_out_branch(PathBuf::from(&project.root_path)).await?;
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

    /// Associate only execution-specific approvals with matching Project landing records.
    async fn join_history_evidence(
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
            if root.project_root != Path::new(&project.root_path) { return Ok(false); }
            let state = JobRecordStore::new(config_dir).read_landing(flow, execution).await?;
            Ok(matches!(state, ProjectLandingState::Landed { landing } if landing.work.as_ref().is_some_and(|work| work.state == commit)))
        }.await;
        result.unwrap_or(false)
    }

    async fn save_workspace_intent(&self, intent: ProjectWorkspaceIntent) -> Result<ProjectResponse, ProjectError> {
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
        };
        WorkspaceIntent::save(
            &self.config_dir,
            WorkspaceIntent {
                flow_id: intent.flow_id,
                project_id: intent.project_id,
                source,
                scope: intent.scope,
                agent_identity: intent.agent_identity,
                team: intent.team,
                cancel_mode: intent.cancel_mode,
            },
        )
        .await?;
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

    async fn list_projects(&self) -> Result<ProjectResponse, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_PROJECTS_SQL, ()).await?;
        let mut projects = Vec::new();
        while let Some(row) = rows.next().await? {
            projects.push(Project {
                id: row.get(0)?,
                name: row.get(1)?,
                root_path: row.get(2)?,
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

    async fn upsert_slot_definition(
        &self,
        project_id: String,
        name: String,
        schema: Value,
    ) -> Result<ProjectResponse, ProjectError> {
        if name.trim().is_empty() {
            return Err(ProjectError::SlotNameRequired);
        }
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        jsonschema::options()
            .offline()
            .build(&schema)
            .map_err(|error| ProjectError::InvalidSchema(Box::new(error)))?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(
                UPSERT_SLOT_DEFINITION_SQL,
                (project_id.as_str(), name.as_str(), schema.to_string()),
            )
            .await?;
        Ok(ProjectResponse::ProjectSlotDefinitionUpserted {
            definition: ProjectSlotDefinition { name, schema },
        })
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

    async fn upsert_project_slot_value(
        &self,
        project_id: String,
        name: String,
        value: Value,
    ) -> Result<ProjectResponse, ProjectError> {
        let ProjectResponse::ProjectSlotDefinitionsListed { definitions } =
            self.list_slot_definitions(project_id.clone()).await?
        else {
            unreachable!()
        };
        let definition = definitions
            .iter()
            .find(|definition| definition.name == name)
            .ok_or(ProjectError::SlotNotFound)?;
        validate_slot_value(&definition.schema, &value)?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(
                UPSERT_PROJECT_SLOT_VALUE_SQL,
                (project_id.as_str(), name.as_str(), value.to_string()),
            )
            .await?;
        Ok(ProjectResponse::ProjectSlotValueUpserted { name, value })
    }

    async fn list_project_slot_values(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_PROJECT_SLOT_VALUES_SQL, (project_id.as_str(),))
            .await?;
        let mut values = BTreeMap::new();
        while let Some(row) = rows.next().await? {
            values.insert(row.get(0)?, serde_json::from_str(&row.get::<String>(1)?)?);
        }
        Ok(ProjectResponse::ProjectSlotValuesListed { values })
    }

    async fn define_permission_set(
        &self,
        project_id: String,
        id: String,
        name: String,
    ) -> Result<ProjectResponse, ProjectError> {
        if id.trim().is_empty() || name.trim().is_empty() {
            return Err(ProjectError::PermissionSetRequired);
        }
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                UPSERT_PROJECT_PERMISSION_SET_SQL,
                (project_id.as_str(), id.as_str(), name.as_str(), created_at()?),
            )
            .await?;
        let mut rows = connection
            .query(FIND_PROJECT_PERMISSION_SET_SQL, (project_id.as_str(), id.as_str()))
            .await?;
        let row = rows
            .next()
            .await?
            .ok_or(ProjectError::PermissionSetNotFound)?;
        let permission_set = ProjectPermissionSet {
            id: row.get(0)?,
            name: row.get(1)?,
            created_at: row.get(2)?,
        };
        Ok(ProjectResponse::ProjectPermissionSetDefined { permission_set })
    }

    async fn list_permission_sets(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_PROJECT_PERMISSION_SETS_SQL, (project_id.as_str(),))
            .await?;
        let mut permission_sets = Vec::new();
        while let Some(row) = rows.next().await? {
            permission_sets.push(ProjectPermissionSet {
                id: row.get(0)?,
                name: row.get(1)?,
                created_at: row.get(2)?,
            });
        }
        Ok(ProjectResponse::ProjectPermissionSetsListed { permission_sets })
    }

    /// Reads ticket identities through the Ticket-owned service.
    async fn list_project_tickets(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let service = self
            .tickets
            .get()
            .ok_or(ProjectError::TicketServiceUnavailable)?;
        let output = service
            .list_project_ticket_ids(ListProjectTicketIdsInput { project_id })
            .await?;
        Ok(ProjectResponse::ProjectTicketsListed {
            ticket_ids: output.ticket_ids,
        })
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
            root_path: row.get(2)?,
            created_at: row.get(3)?,
            machine_kind: ProjectMachineKind::from_db(&row.get::<String>(4)?)?,
        }))
    }

    /// Assemble canvas facts in the existing off-actor read task.
    async fn handle_project_canvas_context(
        &self,
        request: ProjectRequest,
        project_id: String,
        reads: &mut JoinSet<()>,
    ) {
        let prepared = match self.load_project(&project_id).await {
            Ok(Some(project)) => self
                .comparison_base(&project)
                .await
                .map(|base| (project, base)),
            Ok(None) => Err(ProjectError::NotFound),
            Err(error) => Err(error),
        };
        let context = self.context.clone();
        let config_dir = self.config_dir.clone();
        let gate = self.gate.as_ref().and_then(ServiceReader::get);
        reads.spawn(async move {
            let result = async {
                let (project, (base, provenance)) = prepared?;
                let id = project.id.clone();
                let tickets = dispatch_list_ticket_views(
                    &context,
                    ListTicketViewsInput {
                        project_id: Some(id.clone()),
                    },
                )
                .await?
                .tickets;
                let tasks = dispatch_list_project_tasks(&context, ListProjectTasksInput { project_id: id.clone() })
                    .await?
                    .tasks;
                let fields =
                    dispatch_list_project_slot_values(&context, ListProjectSlotValuesInput { project_id: id.clone() })
                        .await?
                        .values;
                let root = PathBuf::from(&project.root_path);
                let mut history = read_history(root.clone(), base.clone(), provenance).await?;
                Self::join_history_evidence(&config_dir, gate, &project, &mut history).await;
                let user_copy = compare_ref(root.clone(), base.clone(), None).await?;
                let dirty_count = read_dirty_count(root.clone()).await?;
                let root_for_validation = root.clone();
                let project_root = match tokio::task::spawn_blocking(move || {
                    HandedOverProjectRoot::validate(&root_for_validation).is_ok()
                })
                .await
                {
                    Ok(true) => ProjectCanvasAvailability::Available,
                    Ok(false) => ProjectCanvasAvailability::Invalid,
                    Err(_) => ProjectCanvasAvailability::Unavailable,
                };
                let readiness = ProjectCanvasReadiness {
                    project_root,
                    comparison_base: if history.branch_ref.is_none() {
                        ProjectCanvasAvailability::NotChosen
                    } else if history.available {
                        ProjectCanvasAvailability::Available
                    } else {
                        ProjectCanvasAvailability::Unavailable
                    },
                    machine: ProjectCanvasAvailability::Unavailable,
                    network: ProjectCanvasAvailability::Unavailable,
                    pusher: ProjectCanvasAvailability::NotChosen,
                };
                let user = dispatch_get_user_state(&context, GetUserStateInput {})
                    .await
                    .ok()
                    .map(|output| ProjectCanvasUser {
                        display_name: output.state.display_name,
                        avatar_letter: output.state.avatar_letter,
                        identity_collected: output.state.identity_collected,
                    });
                let library = crate::utils::agents::library();
                let sonya = library
                    .agents_for()
                    .find(|agent| agent.id.as_ref() == "chief-of-staff")
                    .map(|agent| ProjectCanvasAgent {
                        id: agent.id.as_ref().to_owned(),
                        name: agent.name.to_owned(),
                    });
                let actors = ProjectCanvasActors {
                    user,
                    sonya,
                    pushers: ProjectCanvasAvailability::Unavailable,
                };
                let mut ticket_refs = Vec::new();
                let mut ticket_refs_truncated = false;
                for ticket in &tickets {
                    for entry in &ticket.ticket.entries {
                        let Some(crate::ticket::OpeningEffectOutcome::Done { local_ref, .. }) = entry
                            .sequence_state
                            .as_ref()
                            .and_then(|state| state.effect_outcome.as_ref())
                        else {
                            continue;
                        };
                        if ticket_refs.len() == 64 {
                            ticket_refs_truncated = true;
                            break;
                        }
                        let comparison = compare_ref(root.clone(), base.clone(), Some(local_ref.clone()))
                            .await
                            .ok();
                        ticket_refs.push(ProjectCanvasTicketRef {
                            ticket_id: ticket.ticket.id.0.clone(),
                            stage_number: entry.stage_number,
                            ref_name: local_ref.clone(),
                            comparison,
                        });
                    }
                    if ticket_refs_truncated {
                        break;
                    }
                }
                let (ownership_status, ownership) = tokio::task::spawn_blocking(move || {
                    let root = WorkspaceHandedOverProjectRoot::new(&root)?;
                    let (status, areas) = match read_areas(&root) {
                        OwnershipRead::Missing => (ProjectCanvasOwnershipStatus::Missing, Vec::new()),
                        OwnershipRead::Failed => (ProjectCanvasOwnershipStatus::ReadFailed, Vec::new()),
                        OwnershipRead::Present(areas) => (ProjectCanvasOwnershipStatus::Present, areas),
                    };
                    let areas = areas
                        .into_iter()
                        .map(|area| ProjectCanvasOwnershipArea {
                            pattern: area.pattern,
                            owners: area
                                .owners
                                .into_iter()
                                .map(|owner| match owner {
                                    Owner::User(value) | Owner::Team(value) | Owner::Email(value) => value,
                                })
                                .collect(),
                            user_matches: None,
                        })
                        .collect();
                    Ok::<_, WorkspaceError>((status, areas))
                })
                .await
                .map_err(WorkspaceError::JobRecordWorker)??;
                let knowledge = ProjectCanvasKnowledge::from(read_knowledge_summary(&context).await);
                Ok(ProjectResponse::ProjectCanvasContextFound {
                    context: ProjectCanvasContext {
                        project_id: id,
                        project_name: project.name,
                        tickets,
                        tasks,
                        history,
                        user_copy,
                        dirty_count,
                        fields,
                        ownership,
                        ownership_status,
                        readiness,
                        actors,
                        ticket_refs,
                        ticket_refs_truncated,
                        knowledge,
                    },
                })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    async fn handle_message(
        &mut self,
        request: ProjectRequest,
        captures: &mut JoinSet<(ProjectRequest, Capture)>,
        reads: &mut JoinSet<()>,
        attaches: &mut JoinSet<AttachCompletion>,
    ) {
        if matches!(request.payload, ProjectRequestPayload::AttachProjectTask { .. }) {
            self.start_attach(request, attaches).await;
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
                    let mut history = read_history(PathBuf::from(&project.root_path), base, provenance).await?;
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
