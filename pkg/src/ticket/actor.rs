use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arrow::array::{ArrayRef, StringArray};
use arrow::datatypes::{Field, Metadata, Schema};
use arrow::record_batch::RecordBatch;
use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowId};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use corv::{DiscussSessionId, DiscussStreamingService};
use parquet::arrow::ArrowWriter;
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinError, JoinSet};
use uuid::Uuid;

use crate::application_ui::labels::ticket as labels;
use crate::gate::{GateRule, GateSudoService};
use crate::project::{
    GetProjectInput, ProjectError, ProjectLandingState, ProjectSudoService, ReadLandingColumnsInput,
    ReadStageLandingInput, ResolveTicketCommitInput, dispatch_get_project,
};
use crate::utils::database::open_local_db;

use super::capabilities::{CapabilityScope, CapabilityStore};
use super::completion::SequenceEvent;
use super::domain::TicketSudoService;
use super::engine::{Services as EngineServices, StageRun};
use super::handle::ServiceReaders;
use super::launch::{LaunchRecovery, MissingChild};
use super::messages::{
    LaunchCurrentStageInput, ReconcileSequencesInput, TicketBroadcast, TicketRequest, TicketRequestPayload,
    TicketResponse,
};
use super::reconcile::Services as ReconcileServices;
use super::session::SessionStore;
use super::types::{
    ChildSource, EntryStatus, InteractiveConfig, InteractiveSessionState, OpeningEffectOutcome, PendingOpeningEffect,
    ProjectId, SequenceDefinition, SequenceState, StageDefinition, StageIdentity, Ticket, TicketEntry, TicketError,
    TicketId, TicketShapeError, TicketState,
};
use super::{
    approve, capture, engine, launch, messages, opening_effect, opening_effects, read_model, reconcile, record_levels,
    settle, shape, values,
};

type Reply = oneshot::Sender<Result<TicketResponse, TicketError>>;
type LaunchResult = Result<(StageIdentity, FlowId, FlowExecutionId), TicketError>;
type LaunchCompletion = (TicketId, Option<StageIdentity>, Reply, LaunchResult);
type ShapeCompletion = (TicketId, Reply, Result<(), TicketError>);
type ValidationCompletion = (TicketRequest, Result<(), ProjectError>);
type SequenceResult = (TicketId, Result<bool, TicketError>);
type SequenceCompletion = Option<Result<SequenceResult, JoinError>>;

struct ExecutionWork {
    operations: JoinSet<OperationCompletion>,
    launches: JoinSet<LaunchCompletion>,
    reconciles: JoinSet<bool>,
    sequence: SequenceWork,
    launching: HashSet<TicketId>,
    requests_open: bool,
    reconcile_inflight: bool,
}

impl ExecutionWork {
    fn new() -> Self {
        Self {
            operations: JoinSet::new(),
            launches: JoinSet::new(),
            reconciles: JoinSet::new(),
            sequence: SequenceWork::new(),
            launching: HashSet::new(),
            requests_open: true,
            reconcile_inflight: false,
        }
    }

    fn active(&self) -> bool {
        self.requests_open
            || !self.operations.is_empty()
            || !self.launches.is_empty()
            || !self.reconciles.is_empty()
            || !self.sequence.operations.is_empty()
    }
}

enum ActorEvent {
    Request(Option<TicketRequest>),
    Sequence(SequenceEvent),
    SequenceComplete(SequenceCompletion),
    Operation(Option<Result<OperationCompletion, JoinError>>),
    Launch(Option<Result<LaunchCompletion, JoinError>>),
    Reconcile(Option<Result<bool, JoinError>>),
}

enum OperationCompletion {
    Validation(Box<ValidationCompletion>),
    Shape(ShapeCompletion),
    Complete,
}

const CREATE_TICKET: &str = include_str!("queries/create_ticket.sql");
const TICKET_BY_CREATION_KEY: &str = include_str!("queries/ticket_by_creation_key.sql");
const INSERT_SHAPE_HISTORY: &str = include_str!("queries/insert_shape_history.sql");
const CREATE_STAGE: &str = include_str!("queries/create_stage.sql");
const MARK_JUST_DO_IT: &str = include_str!("queries/mark_reopened_interactive.sql");
const GET_TICKET: &str = include_str!("queries/get_ticket.sql");
const LIST_TICKETS: &str = include_str!("queries/list_tickets.sql");
const LIST_STAGES: &str = include_str!("queries/list_stages.sql");
const STAGE_BY_CHILD: &str = include_str!("queries/stage_by_child.sql");

struct SequenceWork {
    operations: JoinSet<SequenceResult>,
    evaluating: HashSet<TicketId>,
    pending: HashMap<TicketId, SequenceEvent>,
    startup_reconcile: bool,
}

impl SequenceWork {
    fn new() -> Self {
        Self {
            operations: JoinSet::new(),
            evaluating: HashSet::new(),
            pending: HashMap::new(),
            startup_reconcile: true,
        }
    }

    fn defer(&mut self, ticket_id: TicketId, event: SequenceEvent) {
        let retain_reconcile = self
            .pending
            .get(&ticket_id)
            .is_some_and(|previous| matches!(previous, SequenceEvent::Terminal { reconcile: true, .. }));
        if !retain_reconcile || matches!(event, SequenceEvent::Terminal { reconcile: true, .. }) {
            self.pending.insert(ticket_id, event);
        }
    }
}

pub(super) struct Actor {
    pub(super) config_dir: PathBuf,
    pub(super) bus_context: BusRpcContext,
    requests: mpsc::Receiver<TicketRequest>,
    pub(super) broadcasts: mpsc::Sender<TicketBroadcast>,
    pub(super) gate: ServiceReader<dyn GateSudoService>,
    pub(super) discuss: ServiceReader<dyn DiscussStreamingService>,
    project: ServiceReader<dyn ProjectSudoService>,
    service: Arc<dyn TicketSudoService>,
    pub(super) interactive_failure_recording_failed: bool,
    sequence_sender: mpsc::Sender<SequenceEvent>,
    sequence_events: mpsc::Receiver<SequenceEvent>,
    ready_sessions: HashSet<DiscussSessionId>,
}

impl Actor {
    pub(super) fn new(
        config_dir: PathBuf,
        bus_context: BusRpcContext,
        requests: mpsc::Receiver<TicketRequest>,
        broadcasts: mpsc::Sender<TicketBroadcast>,
        readers: ServiceReaders,
        service: Arc<dyn TicketSudoService>,
        (sequence_sender, sequence_events): (mpsc::Sender<SequenceEvent>, mpsc::Receiver<SequenceEvent>),
    ) -> Self {
        Self {
            config_dir,
            bus_context,
            requests,
            broadcasts,
            gate: readers.gate,
            discuss: readers.discuss,
            project: readers.project,
            service,
            interactive_failure_recording_failed: false,
            sequence_sender,
            sequence_events,
            ready_sessions: HashSet::new(),
        }
    }

    async fn handle_message(&mut self, request: TicketRequest, work: &mut ExecutionWork, validated: bool) {
        if !validated {
            match &request.payload {
                TicketRequestPayload::ReconcileSequences => {
                    if work.reconcile_inflight {
                        let _ = request.reply_to.send(Err(TicketError::LaunchBusy));
                    } else {
                        work.reconcile_inflight = true;
                        self.start_reconcile(request, &mut work.reconciles, work.sequence.startup_reconcile)
                            .await;
                    }
                    return;
                }
                TicketRequestPayload::LaunchCurrentStage { .. } | TicketRequestPayload::RecoverMissingStage { .. } => {
                    self.start_launch(request, &mut work.launches, &mut work.launching)
                        .await;
                    return;
                }
                TicketRequestPayload::GetTicketDetail { .. }
                | TicketRequestPayload::ListTicketViews { .. }
                | TicketRequestPayload::GetTicketRecord { .. } => {
                    self.start_record_read(request, &mut work.operations).await;
                    return;
                }
                TicketRequestPayload::SetUpcomingStages { .. } => {
                    self.start_shape(request, &mut work.operations, &mut work.launching)
                        .await;
                    return;
                }
                TicketRequestPayload::UpsertTicketValue { .. } => {
                    self.start_value_write(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::CreateTicket { .. } | TicketRequestPayload::CreateJustDoIt { .. } => {
                    self.start_validation(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::SetFlowPermissionGrant { .. }
                | TicketRequestPayload::GrantPermissionSetToFlow { .. }
                | TicketRequestPayload::WithholdPermissionSetFromFlow { .. }
                | TicketRequestPayload::ResolveProjectCapabilities { .. }
                | TicketRequestPayload::SetCapabilityReferences { .. }
                | TicketRequestPayload::SetGlobalCapabilityReferences { .. }
                | TicketRequestPayload::SetCapabilityAssignment { .. }
                | TicketRequestPayload::ResolveCapabilityAssignment { .. }
                | TicketRequestPayload::AttachProjectCapabilities { .. } => {
                    self.start_capability_operation(request, &mut work.operations);
                    return;
                }
                _ => {}
            }
        }
        let result = async {
            match request.payload {
                TicketRequestPayload::CreateTicket {
                    project_id,
                    title,
                    entries,
                } => {
                    let ticket = self.create_ticket(project_id, title, entries).await?;
                    Ok(TicketResponse::TicketCreated { ticket })
                }
                TicketRequestPayload::CreateJustDoIt {
                    project_id,
                    title,
                    provider,
                    creation_key,
                } => {
                    let stage = StageDefinition {
                        child: ChildSource::Interactive {
                            config: InteractiveConfig {
                                provider,
                                subject: None,
                                tooling: Default::default(),
                            },
                        },
                        gate: GateRule::FlowCompletesWithApproval,
                        permission_set_ids: Vec::new(),
                    };
                    let ticket = self
                        .create_ticket_inner(
                            project_id,
                            title,
                            vec![SequenceDefinition::Stage { stage }],
                            true,
                            creation_key,
                        )
                        .await?;
                    Ok(TicketResponse::JustDoItCreated { ticket })
                }
                TicketRequestPayload::GetTicket { ticket_id } => Ok(TicketResponse::TicketFound {
                    ticket: self.get_ticket(&ticket_id).await?,
                }),
                TicketRequestPayload::GetTicketRecord { .. } => unreachable!(),
                TicketRequestPayload::ListTicketViews { .. } => unreachable!(),
                TicketRequestPayload::GetTicketDetail { .. } => unreachable!(),
                TicketRequestPayload::SetUpcomingStages { .. } => unreachable!(),
                TicketRequestPayload::CaptureTicketValues { ticket_id } => Ok(TicketResponse::TicketValuesCaptured {
                    values: capture::capture(&self.config_dir, &ticket_id).await?,
                }),
                TicketRequestPayload::CaptureLanding { flow_id, execution_id } => Ok(TicketResponse::LandingCaptured {
                    capture: capture::landing_capture(&self.config_dir, flow_id, execution_id).await?,
                }),
                TicketRequestPayload::LaunchCurrentStage { .. } => unreachable!(),
                TicketRequestPayload::RecoverMissingStage { .. } => unreachable!(),
                TicketRequestPayload::ReconcileSequences => unreachable!(),
                TicketRequestPayload::ListPendingOpeningEffects => Ok(TicketResponse::PendingOpeningEffectsListed {
                    effects: opening_effects::pending(&self.config_dir).await?,
                }),
                TicketRequestPayload::IsJustDoItStage {
                    ticket_id,
                    stage_number,
                } => Ok(TicketResponse::JustDoItStageChecked {
                    marked: approve::is_just_do_it(&self.config_dir, &ticket_id, stage_number).await?,
                }),
                TicketRequestPayload::ApproveStage {
                    ticket_id,
                    stage_number,
                    execution_id,
                } => {
                    let ticket = self.get_ticket(&ticket_id).await?;
                    let gate = self.gate.get().ok_or(TicketError::NotFound)?;
                    approve::approve(&self.config_dir, gate.as_ref(), &ticket, stage_number, execution_id).await?;
                    Ok(TicketResponse::StageApproved)
                }
                TicketRequestPayload::UpsertTicketValue { .. } => unreachable!(),
                TicketRequestPayload::ListTickets { project_id } => Ok(TicketResponse::TicketsListed {
                    tickets: self.tickets_for_project(project_id.as_deref()).await?,
                }),
                TicketRequestPayload::ListProjectTicketIds { project_id } => {
                    Ok(TicketResponse::ProjectTicketIdsListed {
                        ticket_ids: self.list_ids(Some(&project_id)).await?,
                    })
                }
                TicketRequestPayload::GetSessionDriver { session_id } => Ok(TicketResponse::SessionDriverFound {
                    driver: self.sessions().session_driver(session_id).await?,
                }),
                TicketRequestPayload::HandOverSession { session_id } => {
                    self.sessions().mark_handed_over(session_id).await?;
                    let _ = self
                        .broadcasts
                        .send(TicketBroadcast::SessionChanged { session_id })
                        .await;
                    Ok(TicketResponse::SessionHandedOver)
                }
                TicketRequestPayload::TakeBackSession { session_id } => {
                    self.sessions().mark_taken_back(session_id).await?;
                    let _ = self
                        .broadcasts
                        .send(TicketBroadcast::SessionChanged { session_id })
                        .await;
                    Ok(TicketResponse::SessionTakenBack)
                }
                TicketRequestPayload::RecordJoinOutcome { outcome } => {
                    self.sessions().record_join_outcome(&outcome).await?;
                    let _ = self
                        .broadcasts
                        .send(TicketBroadcast::SessionChanged {
                            session_id: outcome.anchor.session_id,
                        })
                        .await;
                    Ok(TicketResponse::JoinOutcomeRecorded)
                }
                TicketRequestPayload::GetJoinOutcome { session_id } => Ok(TicketResponse::JoinOutcomeFound {
                    outcome: self.sessions().join_outcome(session_id).await?,
                }),
                TicketRequestPayload::StartInteractiveSession {
                    stage,
                    flow_id,
                    execution_id,
                    config,
                    execution_root,
                } => {
                    let session_id = self
                        .start_interactive_session(stage, flow_id, execution_id, config, execution_root)
                        .await?;
                    Ok(TicketResponse::InteractiveSessionStarted { session_id })
                }
                TicketRequestPayload::ListPermissionSets => Ok(TicketResponse::PermissionSetsListed {
                    permission_sets: self.capabilities().list_permission_sets().await?,
                }),
                TicketRequestPayload::AddPermissionSet { id, name } => {
                    let permission_set = self.capabilities().add_permission_set(id, name).await?;
                    let _ = self
                        .broadcasts
                        .send(TicketBroadcast::GlobalCapabilitiesChanged)
                        .await;
                    Ok(TicketResponse::PermissionSetAdded { permission_set })
                }
                TicketRequestPayload::SetPermissionRules { project_id, id, rules } => {
                    let permission_set = self
                        .capabilities()
                        .set_permission_rules(project_id, id, rules)
                        .await?;
                    let _ = self
                        .broadcasts
                        .send(TicketBroadcast::GlobalCapabilitiesChanged)
                        .await;
                    Ok(TicketResponse::PermissionRulesSet { permission_set })
                }
                TicketRequestPayload::SetFlowPermissionGrant { .. }
                | TicketRequestPayload::GrantPermissionSetToFlow { .. }
                | TicketRequestPayload::WithholdPermissionSetFromFlow { .. } => unreachable!(),
                TicketRequestPayload::ListFlowPermissionGrants { flow_id } => {
                    Ok(TicketResponse::FlowPermissionGrantsListed {
                        grants: self.capabilities().flow_permission_grants(flow_id).await?,
                    })
                }
                TicketRequestPayload::ResolveProjectCapabilities { .. }
                | TicketRequestPayload::SetCapabilityReferences { .. }
                | TicketRequestPayload::SetGlobalCapabilityReferences { .. }
                | TicketRequestPayload::SetCapabilityAssignment { .. }
                | TicketRequestPayload::ResolveCapabilityAssignment { .. }
                | TicketRequestPayload::AttachProjectCapabilities { .. } => unreachable!(),
                TicketRequestPayload::TickInteractiveSession { flow_id, execution_id } => {
                    Ok(TicketResponse::InteractiveSessionTicked {
                        decision: self.tick_interactive_session(flow_id, execution_id).await?,
                    })
                }
                TicketRequestPayload::CancelInteractiveSession { flow_id, execution_id } => {
                    self.cancel_interactive_session(flow_id, execution_id)
                        .await?;
                    Ok(TicketResponse::InteractiveSessionCancelled)
                }
                TicketRequestPayload::RecordInteractiveFailure { session_id, error } => {
                    self.ready_sessions.remove(&session_id);
                    if let Err(error) = self.record_interactive_failure(session_id, error).await {
                        self.interactive_failure_recording_failed = true;
                        return Err(error);
                    }
                    let _ = self
                        .broadcasts
                        .send(TicketBroadcast::SessionChanged { session_id })
                        .await;
                    Ok(TicketResponse::InteractiveFailureRecorded)
                }
                TicketRequestPayload::GetInteractiveSessionRoot { session_id } => {
                    Ok(TicketResponse::InteractiveSessionRootFound {
                        execution_root: self.interactive_session_root(session_id).await?,
                    })
                }
            }
        }
        .await;
        let _ = request.reply_to.send(result);
    }

    fn sessions(&self) -> SessionStore {
        SessionStore {
            config_dir: self.config_dir.clone(),
        }
    }

    fn capabilities(&self) -> CapabilityStore {
        CapabilityStore {
            config_dir: self.config_dir.clone(),
            bus_requests: self.bus_context.clone(),
        }
    }

    async fn create_ticket(
        &self,
        project_id: String,
        title: String,
        definitions: Vec<SequenceDefinition>,
    ) -> Result<Ticket, TicketError> {
        self.create_ticket_inner(project_id, title, definitions, false, None)
            .await
    }

    async fn create_ticket_inner(
        &self,
        project_id: String,
        title: String,
        definitions: Vec<SequenceDefinition>,
        just_do_it: bool,
        creation_key: Option<String>,
    ) -> Result<Ticket, TicketError> {
        if title.trim().is_empty() {
            return Err(TicketError::TitleRequired);
        }
        if definitions.is_empty() || !matches!(definitions.first(), Some(SequenceDefinition::Stage { .. })) {
            return Err(TicketError::StageRequired);
        }
        for (index, definition) in definitions.iter().enumerate() {
            if matches!(definition, SequenceDefinition::Publication { .. }) && index + 1 != definitions.len() {
                return Err(TicketError::PublicationPositionInvalid);
            }
        }
        let entries = definitions
            .into_iter()
            .enumerate()
            .map(|(index, definition)| {
                Ok(TicketEntry {
                    stage_number: u32::try_from(index + 1).map_err(|_| TicketError::StageNumberInvalid)?,
                    definition,
                    status: EntryStatus::Upcoming,
                    child_flow_id: None,
                    execution_id: None,
                    session_id: None,
                    session_state: None,
                    launch_failure: None,
                    sequence_state: None,
                    reopen_reason: None,
                })
            })
            .collect::<Result<Vec<_>, TicketError>>()?;
        let ticket = Ticket {
            id: TicketId(Uuid::new_v4().to_string()),
            project_id: ProjectId(project_id),
            title,
            state: TicketState::Active,
            current_stage: 1,
            entries,
        };
        let directory = self.config_dir.join("ticket_shapes");
        let path = directory.join([ticket.id.0.as_str(), ".parquet"].concat());
        let write_path = path.clone();
        let write_ticket = ticket.clone();
        let written = tokio::task::spawn_blocking(move || {
            fs::create_dir_all(&directory).map_err(shape_error)?;
            write_shape(&write_path, &write_ticket)
        })
        .await
        .map_err(shape_error)?;
        written?;
        let result = self
            .insert_ticket(&ticket, &path, just_do_it, creation_key.as_deref())
            .await;
        if !matches!(&result, Ok(None)) {
            let _ = fs::remove_file(&path);
        }
        if let Some(existing) = result? {
            return self.get_ticket(&existing).await;
        }
        let _ = self
            .broadcasts
            .send(TicketBroadcast::TicketCreated {
                ticket_id: ticket.id.clone(),
                project_id: ticket.project_id.0.clone(),
            })
            .await;
        Ok(ticket)
    }

    async fn insert_ticket(
        &self,
        ticket: &Ticket,
        path: &Path,
        just_do_it: bool,
        creation_key: Option<&str>,
    ) -> Result<Option<TicketId>, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let state = serde_json::to_string(&ticket.state)?;
        let path = path.to_str().ok_or(TicketError::StageNumberInvalid)?;
        let inserted = transaction
            .execute(
                CREATE_TICKET,
                (
                    ticket.id.0.as_str(),
                    ticket.project_id.0.as_str(),
                    ticket.title.as_str(),
                    state,
                    i64::from(ticket.current_stage),
                    path,
                    creation_key,
                ),
            )
            .await?;
        if inserted == 0 {
            let mut rows = transaction
                .query(TICKET_BY_CREATION_KEY, (ticket.project_id.0.as_str(), creation_key))
                .await?;
            let row = rows.next().await?.ok_or(TicketError::NotFound)?;
            return Ok(Some(TicketId(row.get(0)?)));
        }
        transaction
            .execute(INSERT_SHAPE_HISTORY, (ticket.id.0.as_str(), 0_i64, path))
            .await?;
        for entry in &ticket.entries {
            let definition = serde_json::to_string(&entry.definition)?;
            let status = serde_json::to_string(&entry.status)?;
            transaction
                .execute(
                    CREATE_STAGE,
                    (ticket.id.0.as_str(), i64::from(entry.stage_number), definition, status),
                )
                .await?;
        }
        if just_do_it
            && transaction
                .execute(MARK_JUST_DO_IT, (ticket.id.0.as_str(), 1_i64))
                .await?
                != 1
        {
            return Err(TicketError::StageFrozen);
        }
        transaction.commit().await?;
        Ok(None)
    }

    async fn list_ids(&self, project_id: Option<&str>) -> Result<Vec<String>, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_TICKETS, (project_id,)).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(row.get(0)?);
        }
        Ok(ids)
    }

    pub(super) async fn get_ticket(&self, id: &TicketId) -> Result<Ticket, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(GET_TICKET, (id.0.as_str(),)).await?;
        let row = rows.next().await?.ok_or(TicketError::NotFound)?;
        let project_id = ProjectId(row.get(1)?);
        let title = row.get(2)?;
        let state = serde_json::from_str(&row.get::<String>(3)?)?;
        let current_stage = u32::try_from(row.get::<i64>(4)?).map_err(|_| TicketError::StageNumberInvalid)?;
        let mut rows = connection.query(LIST_STAGES, (id.0.as_str(),)).await?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next().await? {
            let stage_number = u32::try_from(row.get::<i64>(0)?).map_err(|_| TicketError::StageNumberInvalid)?;
            let child_flow_id = row
                .get::<Option<String>>(3)?
                .map(|value| Uuid::parse_str(&value).map(FlowId))
                .transpose()
                .map_err(shape_error)?;
            let execution_id = row
                .get::<Option<String>>(4)?
                .map(|value| Uuid::parse_str(&value).map(FlowExecutionId))
                .transpose()
                .map_err(shape_error)?;
            let session_id = row
                .get::<Option<String>>(5)?
                .map(|value| serde_json::from_value(serde_json::Value::String(value)))
                .transpose()?;
            let launch_failure = row
                .get::<Option<String>>(6)?
                .map(|value| serde_json::from_str(&value))
                .transpose()?;
            let sequence_state = row
                .get::<Option<String>>(7)?
                .map(|landing| -> Result<_, TicketError> {
                    Ok(SequenceState {
                        landing: serde_json::from_str(&landing)?,
                        gate: serde_json::from_str(&row.get::<String>(8)?)?,
                        effect_pending: row.get::<String>(9)? == "pending",
                        effect_outcome: row
                            .get::<Option<String>>(10)?
                            .map(|value| serde_json::from_str(&value))
                            .transpose()?,
                    })
                })
                .transpose()?;
            let session_state = session_id.map(|id| {
                if self.ready_sessions.contains(&id) {
                    InteractiveSessionState::Ready
                } else {
                    InteractiveSessionState::UnknownInterrupted
                }
            });
            entries.push(TicketEntry {
                stage_number,
                definition: serde_json::from_str(&row.get::<String>(1)?)?,
                status: serde_json::from_str(&row.get::<String>(2)?)?,
                child_flow_id,
                execution_id,
                session_id,
                session_state,
                launch_failure,
                sequence_state,
                reopen_reason: row.get(11)?,
            });
        }
        Ok(Ticket {
            id: id.clone(),
            project_id,
            title,
            state,
            current_stage,
            entries,
        })
    }

    async fn tickets_for_project(&self, project_id: Option<&str>) -> Result<Vec<Ticket>, TicketError> {
        let ids = self.list_ids(project_id).await?;
        let mut tickets = Vec::with_capacity(ids.len());
        for id in ids {
            tickets.push(self.get_ticket(&TicketId(id)).await?);
        }
        Ok(tickets)
    }

    async fn start_reconcile(&self, request: TicketRequest, operations: &mut JoinSet<bool>, startup: bool) {
        let tickets = self.tickets_for_project(None).await;
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        let sender = self.sequence_sender.clone();
        let broadcasts = self.broadcasts.clone();
        let service = self.service.clone();
        let gate = self.gate.get();
        let project = self.project.get();
        operations.spawn(async move {
            let result = match (tickets, gate, project) {
                (Ok(tickets), Some(gate), Some(project)) => reconcile::reconcile(
                    &config_dir,
                    &context,
                    ReconcileServices { service, gate, project },
                    &sender,
                    &broadcasts,
                    tickets,
                    startup,
                )
                .await
                .map(|()| TicketResponse::SequencesReconciled),
                (Err(error), _, _) => Err(error),
                (_, None, _) => Err(TicketError::NotFound),
                (_, _, None) => Err(TicketError::ProjectNotFound),
            };
            let succeeded = result.is_ok();
            let _ = request.reply_to.send(result);
            succeeded
        });
    }

    async fn start_launch(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<LaunchCompletion>,
        launching: &mut HashSet<TicketId>,
    ) {
        let (ticket_id, recovery) = match &request.payload {
            TicketRequestPayload::LaunchCurrentStage { ticket_id } => (ticket_id.clone(), None),
            TicketRequestPayload::RecoverMissingStage {
                ticket_id,
                stage_number,
                flow_id,
                execution_id,
            } => (ticket_id.clone(), Some((*stage_number, *flow_id, *execution_id))),
            _ => unreachable!(),
        };
        if !launching.insert(ticket_id.clone()) {
            let _ = request.reply_to.send(Err(TicketError::LaunchBusy));
            return;
        }
        let ticket = self.get_ticket(&ticket_id).await;
        let stage = ticket.as_ref().ok().map(|ticket| StageIdentity {
            ticket_id: ticket.id.clone(),
            stage_number: ticket.current_stage,
        });
        let project = self.project.get();
        let service = self.service.clone();
        let context = self.bus_context.clone();
        let config_dir = self.config_dir.clone();
        let sender = self.sequence_sender.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = match (ticket, project) {
                (Ok(ticket), Some(project)) => match recovery {
                    Some((stage_number, flow_id, execution_id)) => {
                        let stage = StageIdentity {
                            ticket_id: ticket_id.clone(),
                            stage_number,
                        };
                        launch::recover_missing(
                            &config_dir,
                            &context,
                            project,
                            service,
                            sender,
                            broadcasts,
                            MissingChild {
                                ticket,
                                stage,
                                flow_id,
                                execution_id,
                            },
                        )
                        .await
                    }
                    None => launch::launch_current(&config_dir, &context, project, service, ticket, broadcasts).await,
                },
                (Err(error), _) => Err(error),
                (_, None) => Err(TicketError::ProjectNotFound),
            };
            (ticket_id, stage, request.reply_to, result)
        });
    }

    fn start_value_write(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let TicketRequestPayload::UpsertTicketValue { ticket_id, name, value } = request.payload else {
                unreachable!()
            };
            let result = values::upsert(config_dir, context, ticket_id.clone(), name, value)
                .await
                .map(|()| TicketResponse::TicketValueUpserted);
            if result.is_ok() {
                let _ = broadcasts
                    .send(TicketBroadcast::TicketChanged { ticket_id })
                    .await;
            }
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    fn start_validation(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let project_id = match &request.payload {
            TicketRequestPayload::CreateTicket { project_id, .. }
            | TicketRequestPayload::CreateJustDoIt { project_id, .. } => project_id.clone(),
            _ => unreachable!(),
        };
        let context = self.bus_context.clone();
        operations.spawn(async move {
            let result = dispatch_get_project(&context, GetProjectInput { project_id })
                .await
                .map(|_| ());
            OperationCompletion::Validation(Box::new((request, result)))
        });
    }

    fn start_capability_operation(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let capabilities = self.capabilities();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let changed_global = matches!(
                &request.payload,
                TicketRequestPayload::SetGlobalCapabilityReferences { .. }
            );
            let changed_flow = match &request.payload {
                TicketRequestPayload::SetFlowPermissionGrant { flow_id, .. }
                | TicketRequestPayload::GrantPermissionSetToFlow { flow_id, .. }
                | TicketRequestPayload::WithholdPermissionSetFromFlow { flow_id, .. }
                | TicketRequestPayload::AttachProjectCapabilities { flow_id, .. } => Some(*flow_id),
                _ => None,
            };
            let result = match request.payload {
                TicketRequestPayload::SetFlowPermissionGrant {
                    flow_id,
                    permission_set_id,
                    granted,
                } => capabilities
                    .set_flow_permission_grant(flow_id, permission_set_id, granted)
                    .await
                    .map(|grant| TicketResponse::FlowPermissionGrantSet { grant })
                    .map_err(TicketError::from),
                TicketRequestPayload::GrantPermissionSetToFlow {
                    flow_id,
                    permission_set_id,
                } => capabilities
                    .grant_permission_set_to_flow(flow_id, permission_set_id)
                    .await
                    .map(|grant| TicketResponse::FlowPermissionGranted { grant })
                    .map_err(TicketError::from),
                TicketRequestPayload::WithholdPermissionSetFromFlow {
                    flow_id,
                    permission_set_id,
                } => capabilities
                    .withhold_permission_set_from_flow(flow_id, permission_set_id)
                    .await
                    .map(|grant| TicketResponse::FlowPermissionWithheld { grant })
                    .map_err(TicketError::from),
                TicketRequestPayload::ResolveProjectCapabilities { project_id } => capabilities
                    .resolve_project(project_id)
                    .await
                    .map(|permission_sets| TicketResponse::ProjectCapabilitiesResolved { permission_sets }),
                TicketRequestPayload::SetCapabilityReferences {
                    project_id,
                    set_id,
                    references,
                } => capabilities
                    .set_references(CapabilityScope::Project(project_id), set_id, references)
                    .await
                    .map(|()| TicketResponse::CapabilityReferencesSet),
                TicketRequestPayload::SetGlobalCapabilityReferences { set_id, references } => capabilities
                    .set_references(CapabilityScope::Global, set_id, references)
                    .await
                    .map(|()| TicketResponse::GlobalCapabilityReferencesSet),
                TicketRequestPayload::SetCapabilityAssignment {
                    project_id,
                    subject,
                    set_ids,
                } => capabilities
                    .set_assignment(project_id, subject, set_ids)
                    .await
                    .map(|()| TicketResponse::CapabilityAssignmentSet),
                TicketRequestPayload::ResolveCapabilityAssignment { project_id, subject } => capabilities
                    .resolve_assignment(project_id, subject)
                    .await
                    .map(|permission_sets| TicketResponse::CapabilityAssignmentResolved { permission_sets }),
                TicketRequestPayload::AttachProjectCapabilities {
                    project_id,
                    flow_id,
                    permission_set_ids,
                } => capabilities
                    .attach_project(project_id, flow_id, permission_set_ids)
                    .await
                    .map(|grants| TicketResponse::ProjectCapabilitiesAttached { grants }),
                _ => unreachable!(),
            };
            if result.is_ok()
                && let Some(flow_id) = changed_flow
            {
                let _ = broadcasts
                    .send(TicketBroadcast::FlowCapabilitiesChanged { flow_id })
                    .await;
            }
            if result.is_ok() && changed_global {
                let _ = broadcasts
                    .send(TicketBroadcast::GlobalCapabilitiesChanged)
                    .await;
            }
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    async fn start_record_read(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let project = self.project.get();
        let gate = self.gate.get();
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        match &request.payload {
            TicketRequestPayload::GetTicketDetail { ticket_id } => {
                let ticket = self.get_ticket(ticket_id).await;
                operations.spawn(async move {
                    let result = async {
                        let ticket = ticket?;
                        let project = project.ok_or(TicketError::ProjectNotFound)?;
                        let gate = gate.ok_or(TicketError::NotFound)?;
                        read_model::detail(&config_dir, &context, gate.as_ref(), project.as_ref(), ticket)
                            .await
                            .map(|detail| TicketResponse::TicketDetailFound { detail })
                    }
                    .await;
                    let _ = request.reply_to.send(result);
                    OperationCompletion::Complete
                });
            }
            TicketRequestPayload::ListTicketViews { project_id } => {
                let tickets = self.tickets_for_project(project_id.as_deref()).await;
                operations.spawn(async move {
                    let result = async {
                        let project = project.ok_or(TicketError::ProjectNotFound)?;
                        let gate = gate.ok_or(TicketError::NotFound)?;
                        let mut views = Vec::new();
                        for ticket in tickets? {
                            views.push(
                                read_model::read(&config_dir, &context, gate.as_ref(), project.as_ref(), ticket)
                                    .await?,
                            );
                        }
                        Ok(TicketResponse::TicketViewsListed { tickets: views })
                    }
                    .await;
                    let _ = request.reply_to.send(result);
                    OperationCompletion::Complete
                });
            }
            TicketRequestPayload::GetTicketRecord { ticket_id } => {
                let ticket = self.get_ticket(ticket_id).await;
                operations.spawn(async move {
                    let result = match (ticket, project) {
                        (Ok(ticket), Some(project)) => record_levels::read(&config_dir, project.as_ref(), ticket)
                            .await
                            .map(|record| TicketResponse::TicketRecordFound { record }),
                        (Err(error), _) => Err(error),
                        (_, None) => Err(TicketError::ProjectNotFound),
                    };
                    let _ = request.reply_to.send(result);
                    OperationCompletion::Complete
                });
            }
            _ => unreachable!(),
        }
    }

    async fn start_shape(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
        launching: &mut HashSet<TicketId>,
    ) {
        let TicketRequestPayload::SetUpcomingStages { ticket_id, .. } = &request.payload else {
            unreachable!()
        };
        if !launching.insert(ticket_id.clone()) {
            let _ = request.reply_to.send(Err(TicketError::LaunchBusy));
            return;
        }
        let ticket = self.get_ticket(ticket_id).await;
        let context = self.bus_context.clone();
        let project = self.project.get();
        let config_dir = self.config_dir.clone();
        operations.spawn(async move {
            let TicketRequestPayload::SetUpcomingStages {
                ticket_id,
                from_stage,
                entries,
            } = request.payload
            else {
                unreachable!()
            };
            let result = async {
                let ticket = ticket?;
                let mut absent = HashSet::new();
                for entry in &ticket.entries {
                    if entry.stage_number >= from_stage
                        && entry.status == EntryStatus::LaunchFailed
                        && entry.execution_id.is_none()
                        && let Some(flow_id) = entry.child_flow_id
                        && matches!(launch::recover_child(&context, flow_id).await?, LaunchRecovery::Absent)
                    {
                        absent.insert(flow_id);
                    }
                }
                let source = if matches!(ticket.state, TicketState::Closed { .. }) {
                    let project = project.ok_or(TicketError::ProjectNotFound)?;
                    let mut commit_id = None;
                    let mut reason = None;
                    for entry in ticket.entries.iter().rev() {
                        if let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id)
                            && let Ok(result) = project
                                .read_stage_landing(ReadStageLandingInput { flow_id, execution_id })
                                .await
                            && let ProjectLandingState::Landed { landing } = result.state
                            && let Some(work) = landing.work
                        {
                            commit_id = Some(work.state);
                            reason = match project
                                .read_landing_columns(ReadLandingColumnsInput { flow_id, execution_id })
                                .await
                            {
                                Ok(output) => match output.columns {
                                    Some(columns) if columns.schema_version.as_deref() == Some("4") => {
                                        Some(labels::REOPEN_SCHEMA_MISSING)
                                    }
                                    Some(columns) if columns.schema_version.as_deref() == Some("5") => {
                                        if columns
                                            .columns
                                            .get("slot_schemas")
                                            .and_then(|values| values.first())
                                            .and_then(Option::as_ref)
                                            .is_none()
                                        {
                                            Some(labels::REOPEN_SCHEMA_MISSING)
                                        } else {
                                            None
                                        }
                                    }
                                    Some(_) => Some(labels::REOPEN_SCHEMA_UNKNOWN),
                                    None => Some(labels::REOPEN_RECORD_MISSING),
                                },
                                Err(_) => Some(labels::REOPEN_RECORD_MISSING),
                            };
                            break;
                        }
                        if let Some(OpeningEffectOutcome::Done { commit_id: id, .. }) = entry
                            .sequence_state
                            .as_ref()
                            .and_then(|state| state.effect_outcome.as_ref())
                        {
                            commit_id = Some(id.clone());
                            reason = Some(labels::REOPEN_RECORD_MISSING);
                            break;
                        }
                    }
                    let mut source = project
                        .resolve_ticket_commit(ResolveTicketCommitInput {
                            project_id: ticket.project_id.0.clone(),
                            expected_commit: commit_id,
                        })
                        .await
                        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
                        .commit;
                    if let Some(reason) = reason {
                        source.reason = reason.to_owned();
                    }
                    if let Some(dependency) =
                        record_levels::dependency_reason(&config_dir, project.as_ref(), &ticket).await?
                    {
                        source.reason = labels::reopen_dependency(&source.reason, dependency);
                    }
                    Some(source)
                } else {
                    None
                };
                shape::replace(&config_dir, ticket, from_stage, entries, source, &absent).await?;
                Ok(())
            }
            .await;
            OperationCompletion::Shape((ticket_id, request.reply_to, result))
        });
    }

    fn complete_reconcile(&self, completed: Option<Result<bool, JoinError>>, work: &mut SequenceWork) {
        if matches!(completed, Some(Ok(true))) && work.startup_reconcile {
            work.startup_reconcile = false;
            for (_, event) in work.pending.drain() {
                let sender = self.sequence_sender.clone();
                tokio::spawn(async move {
                    let _ = sender.send(event).await;
                });
            }
        }
    }

    async fn complete_validation(&mut self, (request, validation): ValidationCompletion, work: &mut ExecutionWork) {
        match validation {
            Ok(()) => self.handle_message(request, work, true).await,
            Err(ProjectError::NotFound) => {
                let _ = request.reply_to.send(Err(TicketError::ProjectNotFound));
            }
            Err(error) => {
                let _ = request
                    .reply_to
                    .send(Err(TicketError::ProjectValidation(Box::new(error))));
            }
        }
    }

    async fn complete_shape(&self, (ticket_id, reply, result): ShapeCompletion, launching: &mut HashSet<TicketId>) {
        launching.remove(&ticket_id);
        if result.is_ok() {
            let _ = self
                .broadcasts
                .send(TicketBroadcast::TicketChanged {
                    ticket_id: ticket_id.clone(),
                })
                .await;
        }
        let result = match result {
            Ok(()) => match self.get_ticket(&ticket_id).await {
                Ok(ticket) => {
                    if ticket.entries.iter().any(|entry| {
                        entry.stage_number == ticket.current_stage
                            && entry.reopen_reason.is_some()
                            && entry.status == EntryStatus::Upcoming
                    }) {
                        let context = self.bus_context.clone();
                        let ticket_id = ticket_id.clone();
                        tokio::spawn(async move {
                            if let Err(error) =
                                messages::dispatch_launch_current_stage(&context, LaunchCurrentStageInput { ticket_id })
                                    .await
                            {
                                tracing::error!(%error, "Reopened ticket stage launch failed");
                            }
                        });
                    }
                    Ok(TicketResponse::UpcomingStagesSet { ticket })
                }
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        let _ = reply.send(result);
    }

    async fn complete_launch(
        &self,
        completed: Option<Result<LaunchCompletion, JoinError>>,
        launching: &mut HashSet<TicketId>,
    ) {
        if let Some(Ok((ticket_id, stage, reply, result))) = completed {
            launching.remove(&ticket_id);
            let result = match result {
                Ok((stage, flow_id, execution_id)) => {
                    let adopted = launch::adopt_child(&self.config_dir, &stage, flow_id, execution_id).await;
                    if adopted.is_ok() {
                        let _ = self
                            .broadcasts
                            .send(TicketBroadcast::TicketChanged {
                                ticket_id: ticket_id.clone(),
                            })
                            .await;
                        let sender = self.sequence_sender.clone();
                        let ticket_id = stage.ticket_id.0.clone();
                        let stage_number = stage.stage_number;
                        tokio::spawn(async move {
                            let _ = sender
                                .send(SequenceEvent::Decision {
                                    ticket_id,
                                    stage_number,
                                })
                                .await;
                        });
                    }
                    adopted.map(|()| TicketResponse::StageLaunched { flow_id, execution_id })
                }
                Err(error) => match stage {
                    Some(stage) => match launch::record_failure(&self.config_dir, &stage, &error).await {
                        Ok(()) => {
                            let _ = self
                                .broadcasts
                                .send(TicketBroadcast::TicketChanged {
                                    ticket_id: ticket_id.clone(),
                                })
                                .await;
                            Err(error)
                        }
                        Err(record_error) => Err(record_error),
                    },
                    None => Err(error),
                },
            };
            let _ = reply.send(result);
        }
    }

    async fn next_event(&mut self, work: &mut ExecutionWork) -> ActorEvent {
        tokio::select! {
            Some(event) = self.sequence_events.recv(), if work.requests_open => ActorEvent::Sequence(event),
            completed = work.sequence.operations.join_next(), if !work.sequence.operations.is_empty() => ActorEvent::SequenceComplete(completed),
            request = self.requests.recv(), if work.requests_open => ActorEvent::Request(request),
            completed = work.operations.join_next(), if !work.operations.is_empty() => ActorEvent::Operation(completed),
            completed = work.reconciles.join_next(), if !work.reconciles.is_empty() => ActorEvent::Reconcile(completed),
            completed = work.launches.join_next(), if !work.launches.is_empty() => ActorEvent::Launch(completed),
        }
    }

    async fn dispatch_event(&mut self, event: ActorEvent, work: &mut ExecutionWork) {
        match event {
            ActorEvent::Request(Some(request)) => self.handle_message(request, work, false).await,
            ActorEvent::Request(None) => work.requests_open = false,
            ActorEvent::Sequence(event) => self.handle_sequence_event(event, &mut work.sequence).await,
            ActorEvent::SequenceComplete(completed) => self.complete_sequence(completed, &mut work.sequence),
            ActorEvent::Operation(Some(Ok(OperationCompletion::Validation(completed)))) => {
                self.complete_validation(*completed, work).await
            }
            ActorEvent::Operation(Some(Ok(OperationCompletion::Shape(completed)))) => {
                self.complete_shape(completed, &mut work.launching).await
            }
            ActorEvent::Operation(_) => {}
            ActorEvent::Launch(completed) => self.complete_launch(completed, &mut work.launching).await,
            ActorEvent::Reconcile(completed) => {
                work.reconcile_inflight = false;
                self.complete_reconcile(completed, &mut work.sequence);
            }
        }
    }

    async fn session_ready(&mut self, session_id: DiscussSessionId) {
        if !self.ready_sessions.insert(session_id) {
            return;
        }
        let _ = self
            .broadcasts
            .send(TicketBroadcast::SessionChanged { session_id })
            .await;
        match self.list_ids(None).await {
            Ok(ids) => {
                for id in ids {
                    match self.get_ticket(&TicketId(id)).await {
                        Ok(ticket)
                            if ticket
                                .entries
                                .iter()
                                .any(|entry| entry.session_id == Some(session_id)) =>
                        {
                            let _ = self
                                .broadcasts
                                .send(TicketBroadcast::TicketChanged { ticket_id: ticket.id })
                                .await;
                            break;
                        }
                        Ok(_) => {}
                        Err(error) => tracing::error!(%error, "Ticket session owner lookup failed"),
                    }
                }
            }
            Err(error) => tracing::error!(%error, "Ticket session owner lookup failed"),
        }
    }

    async fn handle_sequence_event(&mut self, event: SequenceEvent, work: &mut SequenceWork) {
        match &event {
            SequenceEvent::SessionReady(session_id) => {
                self.session_ready(*session_id).await;
                return;
            }
            SequenceEvent::SessionsUnknown => {
                self.ready_sessions.clear();
                return;
            }
            SequenceEvent::Reconcile => {
                let service = self.service.clone();
                tokio::spawn(async move {
                    if let Err(error) = service
                        .reconcile_sequences(ReconcileSequencesInput {})
                        .await
                    {
                        tracing::error!(%error, "Ticket decision reconciliation failed");
                    }
                });
                return;
            }
            _ => {}
        }
        match self.sequence_ticket(&event).await {
            Ok(Some(ticket)) => self.start_sequence(ticket, event, work),
            Ok(None) => {}
            Err(error) => tracing::error!(%error, "Ticket sequence event failed"),
        }
    }

    fn start_sequence(&self, ticket: Ticket, event: SequenceEvent, work: &mut SequenceWork) {
        let ticket_id = ticket.id.clone();
        if work.startup_reconcile || !work.evaluating.insert(ticket_id.clone()) {
            work.defer(ticket_id, event);
            return;
        }
        let entry = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == ticket.current_stage);
        let identities = match &event {
            SequenceEvent::Terminal { snapshot, .. } => Some((snapshot.flow_id, snapshot.execution_id)),
            SequenceEvent::Decision { .. } => entry.and_then(|entry| Some((entry.child_flow_id?, entry.execution_id?))),
            _ => None,
        };
        match (identities, self.gate.get(), self.project.get()) {
            (Some((flow_id, execution_id)), Some(gate), Some(project)) => {
                let config_dir = self.config_dir.clone();
                let context = self.bus_context.clone();
                let stage_number = ticket.current_stage;
                let project_id = ticket.project_id.0.clone();
                let broadcasts = self.broadcasts.clone();
                let recheck_landing = matches!(event, SequenceEvent::Terminal { reconcile: true, .. });
                work.operations.spawn(async move {
                    let result = engine::process(
                        &config_dir,
                        &context,
                        EngineServices {
                            gate: gate.as_ref(),
                            project: project.as_ref(),
                        },
                        ticket,
                        StageRun {
                            stage_number,
                            flow_id,
                            execution_id,
                        },
                        recheck_landing,
                        &broadcasts,
                    )
                    .await;
                    if result.is_ok() {
                        let effect = PendingOpeningEffect {
                            ticket_id: ticket_id.clone(),
                            stage_number,
                            flow_id,
                            execution_id,
                        };
                        match opening_effects::pending(&config_dir).await {
                            Ok(effects)
                                if effects.iter().any(|pending| {
                                    pending.ticket_id == ticket_id
                                        && pending.stage_number == stage_number
                                        && pending.flow_id == flow_id
                                        && pending.execution_id == execution_id
                                }) =>
                            {
                                match opening_effect::process(&config_dir, project.as_ref(), &project_id, &effect).await
                                {
                                    Ok(true) => {
                                        let _ = broadcasts
                                            .send(TicketBroadcast::TicketChanged {
                                                ticket_id: ticket_id.clone(),
                                            })
                                            .await;
                                    }
                                    Ok(false) => {}
                                    Err(error) => tracing::error!(%error, "Ticket opening effect deferred"),
                                }
                            }
                            Ok(_) => {}
                            Err(error) => tracing::error!(%error, "Ticket opening effects could not be read"),
                        }
                    }
                    if matches!(result, Ok(true))
                        && let Err(error) = messages::dispatch_launch_current_stage(
                            &context,
                            LaunchCurrentStageInput {
                                ticket_id: ticket_id.clone(),
                            },
                        )
                        .await
                    {
                        tracing::error!(%error, "Next ticket stage launch failed");
                    }
                    (ticket_id, result)
                });
            }
            (None, Some(gate), _) => {
                let config_dir = self.config_dir.clone();
                let broadcasts = self.broadcasts.clone();
                work.operations.spawn(async move {
                    let result = match settle::decline_unstarted(&config_dir, gate.as_ref(), &ticket, false).await {
                        Ok(changed) => {
                            if changed {
                                let _ = broadcasts
                                    .send(TicketBroadcast::TicketChanged {
                                        ticket_id: ticket_id.clone(),
                                    })
                                    .await;
                            }
                            Ok(false)
                        }
                        Err(error) => Err(error),
                    };
                    (ticket_id, result)
                });
            }
            _ => {
                work.evaluating.remove(&ticket_id);
            }
        }
    }

    fn complete_sequence(&self, completed: SequenceCompletion, work: &mut SequenceWork) {
        if let Some(Ok((ticket_id, result))) = completed {
            work.evaluating.remove(&ticket_id);
            if let Err(error) = result {
                tracing::error!(%error, "Ticket sequence evaluation failed");
            }
            if let Some(event) = work.pending.remove(&ticket_id) {
                let sender = self.sequence_sender.clone();
                tokio::spawn(async move {
                    let _ = sender.send(event).await;
                });
            }
        }
    }

    async fn sequence_ticket(&self, event: &SequenceEvent) -> Result<Option<Ticket>, TicketError> {
        match event {
            SequenceEvent::SessionReady(_) | SequenceEvent::SessionsUnknown | SequenceEvent::Reconcile => Ok(None),
            SequenceEvent::Decision {
                ticket_id,
                stage_number,
            } => {
                let ticket = self.get_ticket(&TicketId(ticket_id.clone())).await?;
                Ok((ticket.current_stage == *stage_number).then_some(ticket))
            }
            SequenceEvent::Terminal { snapshot, .. } => {
                let database = open_local_db(&self.config_dir).await?;
                let connection = connect_database(&database).await?;
                let mut rows = connection
                    .query(STAGE_BY_CHILD, (snapshot.flow_id.to_string(),))
                    .await?;
                let Some(row) = rows.next().await? else { return Ok(None) };
                let ticket_id = TicketId(row.get(0)?);
                let stage_number = u32::try_from(row.get::<i64>(1)?).map_err(|_| TicketError::StageNumberInvalid)?;
                let execution = row.get::<Option<String>>(2)?;
                if execution
                    .as_deref()
                    .is_some_and(|value| value != snapshot.execution_id.to_string())
                {
                    return Ok(None);
                }
                if execution.is_none() {
                    let stage = StageIdentity {
                        ticket_id: ticket_id.clone(),
                        stage_number,
                    };
                    launch::adopt_child(&self.config_dir, &stage, snapshot.flow_id, snapshot.execution_id).await?;
                }
                let ticket = self.get_ticket(&ticket_id).await?;
                Ok((ticket.current_stage == stage_number).then_some(ticket))
            }
        }
    }
}

pub(super) fn write_shape(path: &Path, ticket: &Ticket) -> Result<(), TicketError> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(shape_error)?;
    let result = write_shape_file(file, ticket).and_then(|()| {
        OpenOptions::new()
            .read(true)
            .open(path)
            .and_then(|file| file.sync_all())
            .map_err(shape_error)
    });
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

fn write_shape_file(file: std::fs::File, ticket: &Ticket) -> Result<(), TicketError> {
    let shape = serde_json::to_string(ticket)?;
    let schema = Arc::new(Schema::new_with_metadata(
        vec![Field::new("shape", arrow::datatypes::DataType::Utf8, false)],
        Metadata::from([
            ("yach.ticket_shape.schema_version".to_owned(), "1".to_owned()),
            ("yach.record.kind".to_owned(), "ticket_shape".to_owned()),
        ]),
    ));
    let column: ArrayRef = Arc::new(StringArray::from(vec![shape]));
    let batch = RecordBatch::try_new(schema.clone(), vec![column]).map_err(shape_error)?;
    let mut writer = ArrowWriter::try_new(file, schema, None).map_err(shape_error)?;
    writer.write(&batch).map_err(shape_error)?;
    writer.close().map_err(shape_error)?;
    Ok(())
}

pub(super) fn shape_error(error: impl Into<TicketShapeError>) -> TicketError {
    TicketError::Shape(Box::new(error.into()))
}

pub(super) async fn run_actor(mut actor: Actor) {
    let mut work = ExecutionWork::new();
    while work.active() {
        let event = actor.next_event(&mut work).await;
        actor.dispatch_event(event, &mut work).await;
    }
}

#[cfg(test)]
mod tests;
