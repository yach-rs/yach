use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowId};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use jj_lib::object_id::ObjectId as _;
use jj_lib::settings::UserSettings;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::application_ui::labels::{project as project_labels, ticket as ticket_labels};
use crate::ticket::{
    CaptureTicketValuesInput, GetTicketInput, ListProjectTicketIdsInput, Ticket, TicketSudoService, dispatch_get_ticket,
};
use crate::utils::database::open_local_db;

use super::messages::{ProjectBroadcast, ProjectRequest, ProjectRequestPayload, ProjectResponse};
use super::types::{
    HandedOverProjectRoot, Project, ProjectCommitBack, ProjectError, ProjectLandingState, ProjectPermissionSet,
    ProjectRecordDependency, ProjectSlotDefinition, ProjectTicketCommit, ProjectWorkspaceIntent, created_at,
    project_id,
};
use super::workspace::{
    HandedOverProjectRoot as WorkspaceHandedOverProjectRoot, JobRecordStore, RootStore,
    SET_WORKSPACE_INTENT_CANCEL_MODE_SQL, WorkspaceCancelMode, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource,
    commit_back, git_head,
};
use super::{CREATE_PROJECT_SQL, GET_PROJECT_SQL, LIST_PROJECTS_SQL, RENAME_PROJECT_SQL, scripts};

const UPSERT_SLOT_DEFINITION_SQL: &str = include_str!("queries/upsert_slot_definition.sql");
const LIST_SLOT_DEFINITIONS_SQL: &str = include_str!("queries/list_slot_definitions.sql");
const UPSERT_PROJECT_PERMISSION_SET_SQL: &str = include_str!("queries/upsert_project_permission_set.sql");
const LIST_PROJECT_PERMISSION_SETS_SQL: &str = include_str!("queries/list_project_permission_sets.sql");
const FIND_PROJECT_PERMISSION_SET_SQL: &str = include_str!("queries/find_project_permission_set.sql");
type Capture = Result<(Ticket, BTreeMap<String, Value>), ProjectError>;

/// Single owner of Project records in the shared application database.
pub(super) struct Actor {
    pub(super) config_dir: PathBuf,
    settings: UserSettings,
    requests: mpsc::Receiver<ProjectRequest>,
    broadcasts: mpsc::Sender<ProjectBroadcast>,
    tickets: ServiceReader<dyn TicketSudoService>,
    context: BusRpcContext,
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
            context,
        }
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
            ProjectRequestPayload::UpsertProjectSlotDefinition {
                project_id,
                name,
                schema,
            } => self.upsert_slot_definition(project_id, name, schema).await,
            ProjectRequestPayload::ListProjectSlotDefinitions { project_id } => {
                self.list_slot_definitions(project_id).await
            }
            ProjectRequestPayload::DefineProjectPermissionSet { project_id, id, name } => {
                self.define_permission_set(project_id, id, name).await
            }
            ProjectRequestPayload::ListProjectPermissionSets { project_id } => {
                self.list_permission_sets(project_id).await
            }
            ProjectRequestPayload::UploadGlobalCanvasScripts { scripts } => {
                self.upload_canvas_scripts(None, scripts, None).await
            }
            ProjectRequestPayload::UploadProjectCanvasScripts { project_id, scripts } => {
                self.upload_canvas_scripts(Some(project_id), scripts, None)
                    .await
            }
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
        };
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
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
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectCreated {
                project_id: project.id.clone(),
            })
            .await;
        Ok(ProjectResponse::ProjectCreated { project })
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
                source,
                scope: intent.scope,
                agent_identity: intent.agent_identity,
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
        }))
    }

    async fn handle_message(&mut self, request: ProjectRequest, captures: &mut JoinSet<(ProjectRequest, Capture)>) {
        if let ProjectRequestPayload::UploadTicketCanvasScripts {
            project_id, ticket_id, ..
        } = &request.payload
        {
            let project_id = project_id.clone();
            let ticket_id = ticket_id.clone();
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
                    Ok((ticket, values))
                }
                .await;
                (request, result)
            });
        } else {
            let changed = match &request.payload {
                ProjectRequestPayload::UpsertProjectSlotDefinition { project_id, .. }
                | ProjectRequestPayload::DefineProjectPermissionSet { project_id, .. }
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

    async fn finish_capture(&self, request: ProjectRequest, capture: Capture) {
        let result = match capture {
            Ok(capture) => {
                let ProjectRequestPayload::UploadTicketCanvasScripts {
                    project_id, scripts, ..
                } = request.payload
                else {
                    unreachable!()
                };
                let result = self
                    .upload_canvas_scripts(Some(project_id.clone()), scripts, Some(capture))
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
    let mut requests_open = true;
    while requests_open || !captures.is_empty() {
        tokio::select! {
            request = actor.requests.recv(), if requests_open => match request {
                Some(request) => actor.handle_message(request, &mut captures).await,
                None => requests_open = false,
            },
            completed = captures.join_next(), if !captures.is_empty() => {
                if let Some(Ok((request, capture))) = completed { actor.finish_capture(request, capture).await; }
            }
        }
    }
}

#[cfg(test)]
mod tests;
