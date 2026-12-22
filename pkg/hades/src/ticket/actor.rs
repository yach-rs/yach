use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowId};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use corv::{DiscussSessionId, DiscussStreamingService};
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio::task::{JoinError, JoinSet};
use uuid::Uuid;

use crate::app::ProfileRoots;
use crate::documents::{
    DocumentSummary, GetTicketBundleInput, ReadTicketDocumentVersionsInput, TicketBundle, dispatch_get_ticket_bundle,
    dispatch_read_ticket_document_versions, pin_ticket_bundle,
};
use crate::gate::{GateError, GateSudoService};
use crate::project::{GetProjectInput, Project, ProjectError, ProjectSudoService, dispatch_get_project};
use crate::tasks::attach_stage_tasks;
use crate::utils::database::open_local_db;
use crate::utils::response_template::{ResponseContext, expand};
use crate::workshop::{
    GetJustDoItSetInput, JUST_DO_IT_SET, ListLinkedStageDefinitionsInput, dispatch_get_just_do_it_set,
    dispatch_list_linked_stage_definitions,
};

use super::completion::SequenceEvent;
use super::compose::validate_instruction_definitions;
use super::domain::TicketSudoService;
use super::engine::{LANDING_RETRY_DELAY, SequenceResult, SequenceWork, StageRun, SudoEffects};
use super::handle::ServiceReaders;
use super::interactive_node::reconcile_sonya;
use super::launch::MissingChild;
use super::messages::{
    LaunchCurrentStageInput, ReconcileSequencesInput, TicketBroadcast, TicketRequest, TicketRequestPayload,
    TicketResponse,
};
use super::reconcile::Services as ReconcileServices;
use super::review::{self, MessagingRequest, RetryRequest};
use super::session::SessionStore;
use super::types::{
    ChildSource, EntryStatus, FinishedStage, ProjectId, PublicationContext, SequenceDefinition, StageDefinition,
    StageIdentity, StageLaunch, Ticket, TicketEntry, TicketError, TicketId, TicketShapeError, TicketState,
};
use super::{approve, archive, capture, engine, launch, messages, placement, reconcile, settle, shape, values};

type Reply = oneshot::Sender<Result<TicketResponse, TicketError>>;
type LaunchResult = Result<(StageIdentity, StageLaunch), TicketError>;
type LaunchCompletion = (TicketId, Option<StageIdentity>, Reply, LaunchResult);
pub(super) type ShapeCompletion = (TicketId, Reply, Result<(), TicketError>);
type ValidationCompletion = (TicketRequest, Result<(), ProjectError>);
type SequenceCompletion = Option<Result<SequenceResult, JoinError>>;

struct ExecutionWork {
    operations: JoinSet<OperationCompletion>,
    builds: JoinSet<()>,
    build_cancels: HashMap<Uuid, watch::Sender<bool>>,
    launches: JoinSet<LaunchCompletion>,
    reconciles: JoinSet<bool>,
    sequence: SequenceWork,
    launching: HashSet<TicketId>,
    ticket_operations: HashMap<TicketId, usize>,
    requests_open: bool,
    reconcile_inflight: bool,
}

impl ExecutionWork {
    fn new() -> Self {
        Self {
            operations: JoinSet::new(),
            builds: JoinSet::new(),
            build_cancels: HashMap::new(),
            launches: JoinSet::new(),
            reconciles: JoinSet::new(),
            sequence: SequenceWork::new(),
            launching: HashSet::new(),
            ticket_operations: HashMap::new(),
            requests_open: true,
            reconcile_inflight: false,
        }
    }

    fn active(&self) -> bool {
        self.requests_open
            || !self.operations.is_empty()
            || !self.builds.is_empty()
            || !self.launches.is_empty()
            || !self.reconciles.is_empty()
            || !self.sequence.operations.is_empty()
    }

    fn track_ticket(&mut self, id: TicketId) {
        *self.ticket_operations.entry(id).or_default() += 1;
    }

    fn finish_ticket(&mut self, id: &TicketId) {
        if let Some(count) = self.ticket_operations.get_mut(id) {
            *count -= 1;
            if *count == 0 {
                self.ticket_operations.remove(id);
            }
        }
    }
}

enum ActorEvent {
    Request(Option<TicketRequest>),
    Sequence(SequenceEvent),
    SequenceComplete(SequenceCompletion),
    Operation(Option<Result<OperationCompletion, JoinError>>),
    Build(Option<Result<(), JoinError>>),
    Launch(Option<Result<LaunchCompletion, JoinError>>),
    Reconcile(Option<Result<bool, JoinError>>),
}

pub(super) enum OperationCompletion {
    Build(Reply, Box<Result<super::build_runs::PreparedBuild, TicketError>>),
    Validation(Box<ValidationCompletion>),
    Shape(ShapeCompletion),
    Ticket(TicketId),
    Complete,
}

const CREATE_TICKET: &str = include_str!("queries/create_ticket.sql");
const TICKET_BY_CREATION_KEY: &str = include_str!("queries/ticket_by_creation_key.sql");
const INSERT_SHAPE_HISTORY: &str = include_str!("queries/insert_shape_history.sql");
const CREATE_STAGE: &str = include_str!("queries/create_stage.sql");
const MARK_JUST_DO_IT: &str = include_str!("queries/mark_reopened_interactive.sql");
const LIST_TICKETS: &str = include_str!("queries/list_tickets.sql");
const SESSION_TICKET_STATE: &str = include_str!("queries/session_ticket_state.sql");
const FINALIZED_FLOW_OWNER: &str = include_str!("queries/finalized_flow_owner.sql");
const RECONCILIATION_TICKETS: &str = include_str!("queries/list_reconciliation_tickets.sql");
const STAGE_BY_CHILD: &str = include_str!("queries/stage_by_child.sql");
const PUBLICATION_LAUNCH_BY_FLOW: &str = include_str!("queries/publication_launch_by_flow.sql");
const HUMAN_REVIEW_OWNER: &str = include_str!("queries/human_review_owner.sql");
const CURRENT_GATE_TARGET: &str = include_str!("queries/current_gate_target.sql");
const LANDING_ASSOCIATION: &str = include_str!("queries/landing_capture_by_flow.sql");

pub(super) struct Actor {
    pub(super) config_dir: PathBuf,
    pub(super) roots: ProfileRoots,
    pub(super) bus_context: BusRpcContext,
    requests: mpsc::Receiver<TicketRequest>,
    pub(super) broadcasts: mpsc::Sender<TicketBroadcast>,
    pub(super) gate: ServiceReader<dyn GateSudoService>,
    pub(super) discuss: ServiceReader<dyn DiscussStreamingService>,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
    documents: Option<ServiceReader<dyn crate::documents::DocumentsSudoService>>,
    pub(super) tasks: Option<ServiceReader<dyn crate::tasks::TaskSudoService>>,
    pub(super) service: Arc<dyn TicketSudoService>,
    sequence_sender: mpsc::Sender<SequenceEvent>,
    sequence_events: mpsc::Receiver<SequenceEvent>,
    pub(super) ready_sessions: HashSet<DiscussSessionId>,
    messaging_requests: Arc<tokio::sync::Mutex<()>>,
    pub(super) instruction_delivery: Arc<Mutex<()>>,
    pub(super) interactive_start: Arc<Mutex<()>>,
    pub(super) session_enqueue: crate::utils::session_enqueue::SessionEnqueueHandle,
    archive_cleanups: Arc<Mutex<HashSet<TicketId>>>,
    reconciling_tickets: Arc<Mutex<HashSet<TicketId>>>,
}

impl Actor {
    pub(super) fn new(
        roots: ProfileRoots,
        bus_context: BusRpcContext,
        requests: mpsc::Receiver<TicketRequest>,
        broadcasts: mpsc::Sender<TicketBroadcast>,
        readers: ServiceReaders,
        service: Arc<dyn TicketSudoService>,
        (sequence_sender, sequence_events): (mpsc::Sender<SequenceEvent>, mpsc::Receiver<SequenceEvent>),
    ) -> Self {
        Self {
            config_dir: roots.data_dir().to_path_buf(),
            roots,
            bus_context,
            requests,
            broadcasts,
            gate: readers.gate,
            discuss: readers.discuss,
            project: readers.project,
            documents: readers.documents,
            tasks: readers.tasks,
            service,
            sequence_sender,
            sequence_events,
            ready_sessions: HashSet::new(),
            messaging_requests: Arc::new(tokio::sync::Mutex::new(())),
            instruction_delivery: Arc::new(tokio::sync::Mutex::new(())),
            interactive_start: Arc::new(tokio::sync::Mutex::new(())),
            session_enqueue: Default::default(),
            archive_cleanups: Arc::new(Mutex::new(HashSet::new())),
            reconciling_tickets: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub(super) fn with_session_enqueue(mut self, enqueue: crate::utils::session_enqueue::SessionEnqueueHandle) -> Self {
        self.session_enqueue = enqueue;
        self
    }

    async fn handle_message(&mut self, request: TicketRequest, work: &mut ExecutionWork, validated: bool) {
        let guarded = match &request.payload {
            TicketRequestPayload::SetUpcomingStages { ticket_id, .. }
            | TicketRequestPayload::SetStagePlacement { ticket_id, .. }
            | TicketRequestPayload::RenameStage { ticket_id, .. }
            | TicketRequestPayload::RefreshStageBase { ticket_id, .. }
            | TicketRequestPayload::SetTakeoffOverride { ticket_id, .. }
            | TicketRequestPayload::ResolveMergeBackSession { ticket_id, .. }
            | TicketRequestPayload::RerunMergeBack { ticket_id, .. }
            | TicketRequestPayload::LaunchCurrentStage { ticket_id }
            | TicketRequestPayload::RecoverMissingStage { ticket_id, .. }
            | TicketRequestPayload::ApproveStage { ticket_id, .. }
            | TicketRequestPayload::RunBuildAsUser { ticket_id, .. }
            | TicketRequestPayload::CancelTicket { ticket_id }
            | TicketRequestPayload::ArchiveTicket { ticket_id } => Some(ticket_id.clone()),
            TicketRequestPayload::RetryReview { ticket_id, .. }
            | TicketRequestPayload::RequestMessagingApproval { ticket_id, .. } => Some(TicketId(ticket_id.clone())),
            TicketRequestPayload::StartInteractiveSession { stage, .. } => Some(stage.ticket_id.clone()),
            _ => None,
        };
        if let Some(id) = guarded {
            match super::history_import::read(&self.config_dir, &id).await {
                Ok(Some(_)) => {
                    let _ = request.reply_to.send(Err(TicketError::HistoryOnly));
                    return;
                }
                Err(error) => {
                    let _ = request.reply_to.send(Err(error));
                    return;
                }
                Ok(None) => {}
            }
        }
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
                TicketRequestPayload::CancelTicket { .. } => {
                    self.answer_cancel(request, &work.launching).await;
                    return;
                }
                TicketRequestPayload::ArchiveTicket { ticket_id } => {
                    let id = ticket_id.clone();
                    let already_finalized = matches!(archive::status(&self.config_dir, &id).await, Ok(Some(true)));
                    let reserved = if already_finalized {
                        false
                    } else {
                        self.reconciling_tickets.lock().await.insert(id.clone())
                    };
                    let busy = (!reserved && !already_finalized)
                        || work.launching.contains(&id)
                        || work.sequence.evaluating.contains(ticket_id)
                        || work.ticket_operations.contains_key(ticket_id);
                    self.answer_archive(request, busy).await;
                    if reserved {
                        self.reconciling_tickets.lock().await.remove(&id);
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
                | TicketRequestPayload::GetTicketRecord { .. }
                | TicketRequestPayload::ReadTicketFiles { .. }
                | TicketRequestPayload::ReadTicketFileReview { .. } => {
                    self.start_record_read(request, &mut work.operations).await;
                    return;
                }
                TicketRequestPayload::SetUpcomingStages { .. } => {
                    self.start_shape(request, &mut work.operations, &mut work.launching)
                        .await;
                    return;
                }
                TicketRequestPayload::UpsertTicketValue { ticket_id, .. } => {
                    work.track_ticket(ticket_id.clone());
                    self.start_value_write(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::AddTicketTag { ticket_id, .. }
                | TicketRequestPayload::RemoveTicketTag { ticket_id, .. } => {
                    work.track_ticket(ticket_id.clone());
                    self.start_tag_write(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::ReadWorkbookMessage { .. } => {
                    self.start_workbook_message(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::RetryReview { ticket_id, .. } => {
                    work.track_ticket(TicketId(ticket_id.clone()));
                    self.start_review_retry(request, &mut work.operations).await;
                    return;
                }
                TicketRequestPayload::RequestMessagingApproval { ticket_id, .. } => {
                    work.track_ticket(TicketId(ticket_id.clone()));
                    self.start_messaging_approval(request, &mut work.operations)
                        .await;
                    return;
                }
                TicketRequestPayload::SetStagePlacement { ticket_id, .. }
                | TicketRequestPayload::RefreshStageBase { ticket_id, .. } => {
                    work.track_ticket(ticket_id.clone());
                    self.start_placement(request, &mut work.operations, &work.launching);
                    return;
                }
                TicketRequestPayload::StartInteractiveSession { stage, .. } => {
                    let id = stage.ticket_id.clone();
                    work.track_ticket(id.clone());
                    self.start_interactive_operation(request, &mut work.operations, Some(id));
                    return;
                }
                TicketRequestPayload::TickInteractiveSession { flow_id, .. } => {
                    let id = match self.ticket_for_flow(*flow_id).await {
                        Ok(id) => id,
                        Err(error) => {
                            let _ = request.reply_to.send(Err(error));
                            return;
                        }
                    };
                    if let Some(id) = &id {
                        work.track_ticket(id.clone());
                    }
                    self.start_interactive_operation(request, &mut work.operations, id);
                    return;
                }
                TicketRequestPayload::CreateTicket { .. } | TicketRequestPayload::CreateJustDoIt { .. } => {
                    self.start_validation(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::SetBuildGrant { .. }
                | TicketRequestPayload::ClearBuildGrant { .. }
                | TicketRequestPayload::ListBuildGrants { .. } => {
                    self.start_build_grant_operation(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::RunBuildAsUser { .. } => {
                    self.start_build_run(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::FallbackBuildAsUser { .. } => {
                    self.fallback_build_as_user(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::SetBuildDefault { .. } => {
                    self.set_build_default(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::ClearBuildDefault { .. } => {
                    self.clear_build_default(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::SetBuildAllowedMachine { .. } => {
                    self.set_build_allowed_machine(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::ClearBuildAllowedMachine { .. } => {
                    self.clear_build_allowed_machine(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::ListBuildTargeting { .. } => {
                    self.list_build_targeting(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::ReadBuildDefault { .. } => {
                    self.read_build_default(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::ClaimRemoteBuildRun { .. } => {
                    self.claim_remote_build_run(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::UpdateRemoteBuildFacts { .. } => {
                    self.update_remote_build_facts(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::AppendRemoteBuildOutput { .. } => {
                    self.append_remote_build_output(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::FinishRemoteBuild { .. } => {
                    self.finish_remote_build(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::MarkRemoteBuildUnknown { .. } => {
                    self.mark_remote_build_unknown(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::ConfirmBuildAdmission { .. } => {
                    self.confirm_build_admission(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::PrepareRemoteExecution { .. } => {
                    self.prepare_remote_execution(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::CancelBuildRun { run_id } => {
                    if !work.build_cancels.contains_key(run_id) {
                        self.cancel_remote_build_run(request, &mut work.operations);
                        return;
                    }
                    let result = work
                        .build_cancels
                        .get(run_id)
                        .filter(|cancel| cancel.send(true).is_ok())
                        .map(|_| TicketResponse::BuildCancellationRequested { run_id: *run_id })
                        .ok_or(TicketError::NotFound);
                    let _ = request.reply_to.send(result);
                    return;
                }
                TicketRequestPayload::ExecutorRunBuild { .. } => {
                    self.start_executor_build_run(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::AuthorizeRemoteBuild { .. } => {
                    self.authorize_remote_build(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::AttributedRunBuild { .. } => {
                    self.start_attributed_build(request, &mut work.operations)
                        .await;
                    return;
                }
                TicketRequestPayload::AttributedMyAllocation { .. } => {
                    self.start_my_allocation(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::AttributedMyWork { .. } => {
                    self.start_my_work(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::AttributedMyFileReviews { .. }
                | TicketRequestPayload::SetFileReviewAcceptance { .. }
                | TicketRequestPayload::AddFileReviewNote { .. }
                | TicketRequestPayload::SubmitFileReview { .. } => {
                    self.start_file_review(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::AttributedAwaitBuildResult { .. } => {
                    self.await_build_result(request, &mut work.operations);
                    return;
                }
                TicketRequestPayload::ListBuildRuns { .. }
                | TicketRequestPayload::ReadBuildRun { .. }
                | TicketRequestPayload::ListRunningBuilds => {
                    self.read_build_runs(request, &mut work.operations);
                    return;
                }
                _ => {}
            }
        }
        let result = self.answer_message(request.payload).await;
        let _ = request.reply_to.send(result);
    }

    async fn answer_message(&mut self, payload: TicketRequestPayload) -> Result<TicketResponse, TicketError> {
        async {
            match payload {
                TicketRequestPayload::ExportTicketHistory {
                    project_id,
                    after,
                    limit,
                } => {
                    let (records, next) =
                        super::history_export::export(&self.config_dir, &project_id, after, limit).await?;
                    Ok(TicketResponse::TicketHistoryExported { records, next })
                }
                TicketRequestPayload::ImportTicketHistory { records } => {
                    let mut projects = HashMap::new();
                    for record in &records {
                        projects
                            .entry(record.id.clone())
                            .or_insert_with(|| record.project_id.0.clone());
                    }
                    let results = super::history_import::import(&self.config_dir, records).await?;
                    for result in &results {
                        if result.outcome == super::types::TicketHistoryImportOutcome::Imported
                            && let Some(project_id) = projects.get(&result.ticket_id)
                        {
                            let _ = self
                                .broadcasts
                                .send(TicketBroadcast::TicketCreated {
                                    ticket_id: result.ticket_id.clone(),
                                    project_id: project_id.clone(),
                                })
                                .await;
                        }
                    }
                    Ok(TicketResponse::TicketHistoryImported { results })
                }
                TicketRequestPayload::GetTicketHistory { ticket_id } => {
                    let history = super::history_import::read(&self.config_dir, &ticket_id).await?;
                    Ok(TicketResponse::TicketHistoryFound { history })
                }
                TicketRequestPayload::ListArchivedTickets { project_id } => {
                    let tickets = super::archived::list(&self.config_dir, &project_id).await?;
                    Ok(TicketResponse::ArchivedTicketsListed { tickets })
                }
                TicketRequestPayload::ShareArchivedTicket { ticket_id } => {
                    let project = self.project.get().ok_or(TicketError::NotFound)?;
                    let (change_id, state) =
                        super::collaborator_share::share(&self.config_dir, project.as_ref(), &ticket_id).await?;
                    Ok(TicketResponse::ArchivedTicketShared { change_id, state })
                }
                TicketRequestPayload::ReadArchivedTicket { ticket_id } => {
                    let archive = if super::archive_artifact::is_indexed(&self.config_dir, &ticket_id.0).await? {
                        let ticket = shape::read_ticket(&self.config_dir, &ticket_id, &self.ready_sessions).await?;
                        super::archived::read(&self.config_dir, ticket).await?
                    } else {
                        super::types::ArchivedTicketRead::Legacy
                    };
                    Ok(TicketResponse::ArchivedTicketRead { archive })
                }
                TicketRequestPayload::CreateTicket {
                    project_id,
                    title,
                    entries,
                    creation_key,
                    work_instruction,
                } => {
                    let ticket = self
                        .create_ticket(project_id, title, entries, creation_key, work_instruction)
                        .await?;
                    Ok(TicketResponse::TicketCreated { ticket })
                }
                TicketRequestPayload::CreateResolvedJustDoIt {
                    project_id,
                    title,
                    entries,
                    creation_key,
                    work_instruction,
                } => {
                    let ticket = self
                        .create_ticket_inner(project_id, title, entries, true, (creation_key, work_instruction))
                        .await?;
                    Ok(TicketResponse::JustDoItCreated { ticket })
                }
                TicketRequestPayload::CreateJustDoIt { .. } => unreachable!(),
                TicketRequestPayload::GetTicket { ticket_id } => Ok(TicketResponse::TicketFound {
                    ticket: self.get_ticket(&ticket_id).await?,
                }),
                TicketRequestPayload::CurrentGateTarget { ticket_id } => Ok(TicketResponse::CurrentGateTargetRead {
                    stage_number: self.current_gate_target(&ticket_id).await?,
                }),
                TicketRequestPayload::GetTicketRecord { .. } => unreachable!(),
                TicketRequestPayload::ReadTicketFiles { .. } => unreachable!(),
                TicketRequestPayload::ReadTicketFileReview { .. } => unreachable!(),
                TicketRequestPayload::ListTicketViews { .. } => unreachable!(),
                TicketRequestPayload::GetTicketDetail { .. } => unreachable!(),
                TicketRequestPayload::SetUpcomingStages { .. } => unreachable!(),
                TicketRequestPayload::SetStagePlacement { .. } | TicketRequestPayload::RefreshStageBase { .. } => {
                    unreachable!()
                }
                TicketRequestPayload::CaptureTicketValues { ticket_id } => Ok(TicketResponse::TicketValuesCaptured {
                    values: if archive::hidden(&self.config_dir, &ticket_id).await? {
                        return Err(TicketError::NotFound);
                    } else {
                        capture::capture(&self.config_dir, &ticket_id).await?
                    },
                }),
                TicketRequestPayload::CaptureLanding { flow_id, execution_id } => Ok(TicketResponse::LandingCaptured {
                    capture: capture::landing_capture(&self.config_dir, flow_id, execution_id).await?,
                }),
                TicketRequestPayload::ReadWorkbookMessage { .. } => unreachable!(),
                TicketRequestPayload::ReadPublicationContext { flow_id, execution_id } => {
                    Ok(TicketResponse::PublicationContextRead {
                        context: self.read_publication_context(flow_id, execution_id).await?,
                    })
                }
                TicketRequestPayload::LaunchCurrentStage { .. } => unreachable!(),
                TicketRequestPayload::RecoverMissingStage { .. } => unreachable!(),
                TicketRequestPayload::SetTakeoffOverride {
                    ticket_id,
                    stage_number,
                    branch,
                } => {
                    self.set_takeoff_override(ticket_id, stage_number, branch)
                        .await?;
                    Ok(TicketResponse::TakeoffOverrideSet)
                }
                TicketRequestPayload::ResolveMergeBackSession {
                    ticket_id,
                    stage_number,
                    attempt_id,
                    returned_commit,
                } => {
                    self.resolve_merge_back_session(ticket_id.clone(), stage_number, attempt_id, returned_commit)
                        .await?;
                    let sender = self.sequence_sender.clone();
                    tokio::spawn(async move {
                        let _ = sender
                            .send(SequenceEvent::Decision {
                                ticket_id: ticket_id.0,
                                stage_number,
                            })
                            .await;
                    });
                    Ok(TicketResponse::MergeBackSessionResolved)
                }
                TicketRequestPayload::RerunMergeBack {
                    ticket_id,
                    stage_number,
                    destination,
                } => {
                    self.rerun_merge_back(ticket_id, stage_number, destination)
                        .await?;
                    Ok(TicketResponse::MergeBackRerun)
                }
                TicketRequestPayload::ReconcileSequences => unreachable!(),
                TicketRequestPayload::CancelTicket { .. } => unreachable!(),
                TicketRequestPayload::ArchiveTicket { .. } => unreachable!(),
                TicketRequestPayload::IsJustDoItStage {
                    ticket_id,
                    stage_number,
                } => Ok(TicketResponse::JustDoItStageChecked {
                    marked: approve::is_just_do_it(&self.config_dir, &ticket_id, stage_number).await?,
                }),
                TicketRequestPayload::ApproveStage {
                    ticket_id,
                    stage_number,
                    run,
                    destination_override,
                    prepared_message_edit,
                } => {
                    let ticket = self.get_ticket(&ticket_id).await?;
                    let gate = self.gate.get().ok_or(TicketError::NotFound)?;
                    approve::approve(
                        &self.config_dir,
                        &self.bus_context,
                        gate.as_ref(),
                        &ticket,
                        stage_number,
                        run,
                        (destination_override, prepared_message_edit),
                    )
                    .await?;
                    Ok(TicketResponse::StageApproved)
                }
                TicketRequestPayload::SetBuildGrant { .. }
                | TicketRequestPayload::SetBuildDefault { .. }
                | TicketRequestPayload::ClearBuildDefault { .. }
                | TicketRequestPayload::SetBuildAllowedMachine { .. }
                | TicketRequestPayload::ClearBuildAllowedMachine { .. }
                | TicketRequestPayload::ListBuildTargeting { .. }
                | TicketRequestPayload::ReadBuildDefault { .. }
                | TicketRequestPayload::FallbackBuildAsUser { .. }
                | TicketRequestPayload::ClaimRemoteBuildRun { .. }
                | TicketRequestPayload::UpdateRemoteBuildFacts { .. }
                | TicketRequestPayload::AppendRemoteBuildOutput { .. }
                | TicketRequestPayload::FinishRemoteBuild { .. }
                | TicketRequestPayload::MarkRemoteBuildUnknown { .. }
                | TicketRequestPayload::ConfirmBuildAdmission { .. }
                | TicketRequestPayload::PrepareRemoteExecution { .. }
                | TicketRequestPayload::ClearBuildGrant { .. }
                | TicketRequestPayload::ListBuildGrants { .. } => unreachable!(),
                TicketRequestPayload::ListBuildRuns { .. }
                | TicketRequestPayload::ReadBuildRun { .. }
                | TicketRequestPayload::ListRunningBuilds => unreachable!(),
                TicketRequestPayload::RunBuildAsUser { .. }
                | TicketRequestPayload::CancelBuildRun { .. }
                | TicketRequestPayload::AttributedRunBuild { .. }
                | TicketRequestPayload::ExecutorRunBuild { .. }
                | TicketRequestPayload::AuthorizeRemoteBuild { .. } => unreachable!(),
                TicketRequestPayload::RunBuild { .. } => Err(TicketError::BuildAttributionDenied),
                TicketRequestPayload::MyWork => Err(TicketError::CallerUnverified),
                TicketRequestPayload::MyFileReviews => Err(TicketError::CallerUnverified),
                TicketRequestPayload::AttributedMyFileReviews { .. }
                | TicketRequestPayload::SetFileReviewAcceptance { .. }
                | TicketRequestPayload::AddFileReviewNote { .. }
                | TicketRequestPayload::SubmitFileReview { .. } => unreachable!(),
                TicketRequestPayload::MyAllocation => Err(TicketError::CallerUnverified),
                TicketRequestPayload::AwaitBuildResult { .. } => Err(TicketError::BuildAttributionDenied),
                TicketRequestPayload::AttributedAwaitBuildResult { .. } => unreachable!(),
                TicketRequestPayload::AttributedMyWork { .. } => unreachable!(),
                TicketRequestPayload::AttributedMyAllocation { .. } => unreachable!(),
                TicketRequestPayload::UpsertTicketValue { .. }
                | TicketRequestPayload::AddTicketTag { .. }
                | TicketRequestPayload::RemoveTicketTag { .. } => {
                    unreachable!()
                }
                TicketRequestPayload::RetryReview { .. } => unreachable!(),
                TicketRequestPayload::RequestMessagingApproval { .. } => unreachable!(),
                TicketRequestPayload::ListTickets { project_id } => Ok(TicketResponse::TicketsListed {
                    tickets: self.tickets_for_project(project_id.as_deref()).await?,
                }),
                TicketRequestPayload::RenameTicket { ticket_id, title } => Ok(TicketResponse::TicketRenamed {
                    ticket: self.rename_ticket(&ticket_id, &title).await?,
                }),
                TicketRequestPayload::RenameStage {
                    ticket_id,
                    stage_number,
                    name,
                } => {
                    self.rename_stage(&ticket_id, stage_number, &name).await?;
                    Ok(TicketResponse::StageRenamed)
                }
                TicketRequestPayload::ListProjectTicketIds { project_id } => {
                    Ok(TicketResponse::ProjectTicketIdsListed {
                        ticket_ids: self.list_ids(Some(&project_id)).await?,
                    })
                }
                TicketRequestPayload::GetSessionDriver { session_id } => Ok(TicketResponse::SessionDriverFound {
                    driver: self.sessions().session_driver(session_id).await?,
                }),
                TicketRequestPayload::ResolveSessionStage { session_id } => Ok(TicketResponse::SessionStageResolved {
                    resolution: self.sessions().resolve_stage(session_id).await?,
                }),
                TicketRequestPayload::ReadSessionTicketState { session_id } => {
                    let state = self.session_ticket_state(session_id).await?;
                    Ok(TicketResponse::SessionTicketStateRead { state })
                }
                TicketRequestPayload::ListArchivedTicketSessions => Ok(TicketResponse::ArchivedTicketSessionsListed {
                    session_ids: archive::sessions(&self.config_dir).await?,
                }),
                TicketRequestPayload::ListTicketSessions { ticket_id } => Ok(TicketResponse::TicketSessionsListed {
                    session_ids: archive::ticket_sessions(&self.config_dir, &ticket_id).await?,
                }),
                TicketRequestPayload::HandOverSession { session_id } => {
                    self.require_live_session(session_id).await?;
                    self.sessions().mark_handed_over(session_id).await?;
                    let _ = self
                        .broadcasts
                        .send(TicketBroadcast::SessionChanged { session_id })
                        .await;
                    Ok(TicketResponse::SessionHandedOver)
                }
                TicketRequestPayload::TakeBackSession { session_id } => {
                    self.require_live_session(session_id).await?;
                    self.sessions().mark_taken_back(session_id).await?;
                    let _ = self
                        .broadcasts
                        .send(TicketBroadcast::SessionChanged { session_id })
                        .await;
                    Ok(TicketResponse::SessionTakenBack)
                }
                TicketRequestPayload::RecordJoinOutcome { outcome } => {
                    self.require_live_session(outcome.anchor.session_id).await?;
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
                TicketRequestPayload::StartInteractiveSession { .. } => unreachable!(),
                TicketRequestPayload::TickInteractiveSession { .. } => unreachable!(),
                TicketRequestPayload::CancelInteractiveSession { flow_id, execution_id } => {
                    let database = open_local_db(&self.config_dir).await?;
                    let connection = connect_database(&database).await?;
                    let mut rows = connection
                        .query(FINALIZED_FLOW_OWNER, (flow_id.to_string(),))
                        .await?;
                    if rows.next().await?.is_some() {
                        return Err(TicketError::NotFound);
                    }
                    self.interactive_services()
                        .cancel_interactive_session(flow_id, execution_id)
                        .await?;
                    Ok(TicketResponse::InteractiveSessionCancelled)
                }
                TicketRequestPayload::RecordInteractiveFailure { session_id, error } => {
                    self.require_live_session(session_id).await?;
                    self.ready_sessions.remove(&session_id);
                    if let Err(error) = self
                        .interactive_services()
                        .record_interactive_failure(session_id, error)
                        .await
                    {
                        tracing::warn!(%session_id, ?error, "Could not persist interactive session failure");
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
                        execution_root: self
                            .interactive_services()
                            .interactive_session_root(session_id)
                            .await?,
                    })
                }
                TicketRequestPayload::GetRecordedSessionRoot { session_id } => {
                    let (execution_root, ticket_id, stage_number) = self
                        .interactive_services()
                        .recorded_session_root(session_id)
                        .await?;
                    Ok(TicketResponse::RecordedSessionRootFound {
                        execution_root,
                        ticket_id,
                        stage_number,
                    })
                }
            }
        }
        .await
    }

    fn sessions(&self) -> SessionStore {
        SessionStore {
            config_dir: self.config_dir.clone(),
        }
    }

    async fn session_ticket_state(&self, id: DiscussSessionId) -> Result<Option<TicketState>, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(SESSION_TICKET_STATE, (id.to_string(),))
            .await?;
        rows.next()
            .await?
            .map(|row| -> Result<TicketState, TicketError> { Ok(serde_json::from_str(&row.get::<String>(0)?)?) })
            .transpose()
    }

    async fn require_live_session(&self, id: DiscussSessionId) -> Result<(), TicketError> {
        if self
            .session_ticket_state(id)
            .await?
            .is_some_and(|state| state != TicketState::Active)
        {
            return Err(TicketError::StageFrozen);
        }
        Ok(())
    }

    async fn create_ticket(
        &self,
        project_id: String,
        title: String,
        definitions: Vec<SequenceDefinition>,
        creation_key: Option<String>,
        work_instruction: Option<String>,
    ) -> Result<Ticket, TicketError> {
        self.create_ticket_inner(project_id, title, definitions, false, (creation_key, work_instruction))
            .await
    }

    pub(super) async fn create_ticket_inner(
        &self,
        project_id: String,
        title: String,
        definitions: Vec<SequenceDefinition>,
        just_do_it: bool,
        (creation_key, work_instruction): (Option<String>, Option<String>),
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
        if work_instruction.is_some() {
            validate_instruction_definitions(&definitions)?;
        }
        shape::validate_policies(&self.bus_context, &project_id, &definitions).await?;
        let entries = definitions
            .into_iter()
            .enumerate()
            .map(|(index, definition)| {
                let stage_number = u32::try_from(index + 1).map_err(|_| TicketError::StageNumberInvalid)?;
                Ok(TicketEntry {
                    stage_number,
                    definition: definition.with_step_name(stage_number),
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
            creation_key: creation_key.clone(),
            just_do_it,
            title,
            work_instruction,
            tags: Vec::new(),
            state: TicketState::Active,
            current_stage: 1,
            entries,
            closed_at: None,
        };
        let directory = self.config_dir.join("ticket_shapes");
        let path = directory.join([ticket.id.0.as_str(), ".parquet"].concat());
        let write_path = path.clone();
        let write_ticket = ticket.clone();
        let written = tokio::task::spawn_blocking(move || {
            fs::create_dir_all(&directory).map_err(shape_error)?;
            shape::write_shape(&write_path, &write_ticket)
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
                    ticket.work_instruction.as_deref(),
                ),
            )
            .await?;
        if inserted == 0 {
            super::queries::require_open_project(&transaction, &ticket.project_id.0).await?;
            let mut rows = transaction
                .query(TICKET_BY_CREATION_KEY, (ticket.project_id.0.as_str(), creation_key))
                .await?;
            let row = rows.next().await?.ok_or(TicketError::NotFound)?;
            return Ok(Some(TicketId(row.get(0)?)));
        }
        transaction
            .execute(INSERT_SHAPE_HISTORY, (ticket.id.0.as_str(), 0_i64, path))
            .await?;
        let workbooks: Vec<_> = ticket
            .entries
            .iter()
            .filter_map(|entry| match &entry.definition {
                SequenceDefinition::Stage { stage } => stage.workbook.as_ref().map(|setup| setup.schema_id),
                _ => None,
            })
            .collect();
        pin_ticket_bundle(
            &transaction,
            &ticket.id,
            &workbooks,
            chrono::Utc::now().timestamp_millis(),
        )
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
            if let SequenceDefinition::Stage { stage } = &entry.definition {
                attach_stage_tasks(
                    &transaction,
                    &ticket.project_id,
                    &ticket.id,
                    entry.stage_number,
                    &stage.task,
                )
                .await?;
            }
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
        if archive::hidden(&self.config_dir, id).await? {
            return Err(TicketError::NotFound);
        }
        shape::read_ticket(&self.config_dir, id, &self.ready_sessions).await
    }

    /// Capture the revision before reading the editable ticket shape.
    pub(super) async fn get_ticket_with_revision(&self, id: &TicketId) -> Result<(Ticket, i64), TicketError> {
        if archive::hidden(&self.config_dir, id).await? {
            return Err(TicketError::NotFound);
        }
        shape::read_ticket_with_revision(&self.config_dir, id, &self.ready_sessions).await
    }

    async fn ticket_for_flow(&self, flow_id: FlowId) -> Result<Option<TicketId>, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(STAGE_BY_CHILD, (flow_id.to_string(),))
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(TicketId(row.get(0)?))),
            None => Ok(None),
        }
    }

    /// Read only the durable current ticket and stage, without resolving Gate policy.
    async fn current_gate_target(&self, id: &TicketId) -> Result<Option<u32>, TicketError> {
        if archive::hidden(&self.config_dir, id).await? {
            return Err(TicketError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(CURRENT_GATE_TARGET, (id.0.as_str(),))
            .await?;
        let row = rows.next().await?.ok_or(TicketError::NotFound)?;
        let state: TicketState = serde_json::from_str(&row.get::<String>(0)?)?;
        let number = u32::try_from(row.get::<i64>(1)?).map_err(|_| TicketError::StageNumberInvalid)?;
        let definition: Option<String> = row.get(2)?;
        let definition = definition
            .map(|value| serde_json::from_str::<SequenceDefinition>(&value))
            .transpose()?;
        Ok(
            (state == TicketState::Active && matches!(definition, Some(SequenceDefinition::Stage { .. })))
                .then_some(number),
        )
    }

    /// Correlates a running child with the ticket's final publication entry.
    async fn read_publication_context(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<PublicationContext, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(PUBLICATION_LAUNCH_BY_FLOW, (flow_id.to_string(),))
            .await?;
        let row = rows.next().await?.ok_or(TicketError::NotPublication)?;
        let ticket_id = TicketId(row.get(0)?);
        let stage_number = u32::try_from(row.get::<i64>(1)?).map_err(|_| TicketError::StageNumberInvalid)?;
        let adopted: Option<String> = row.get(2)?;
        drop(rows);
        let ticket = self.get_ticket(&ticket_id).await?;
        Self::validate_publication_context(ticket, stage_number, flow_id, execution_id, adopted.as_deref())
    }

    /// Checks the durable ticket projection against the launch correlation.
    fn validate_publication_context(
        ticket: Ticket,
        stage_number: u32,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        adopted: Option<&str>,
    ) -> Result<PublicationContext, TicketError> {
        let entry = ticket.entries.last().ok_or(TicketError::NotPublication)?;
        if ticket.state != TicketState::Active
            || ticket.current_stage != stage_number
            || entry.stage_number != stage_number
            || entry.child_flow_id != Some(flow_id)
            || !matches!(entry.definition, SequenceDefinition::Publication { .. })
        {
            return Err(TicketError::NotPublication);
        }
        if adopted.is_some_and(|id| id != execution_id.to_string()) {
            return Err(TicketError::PublicationExecutionMismatch);
        }
        let previous = ticket
            .entries
            .iter()
            .rev()
            .nth(1)
            .ok_or(TicketError::PublicationPreviousUnsettled)?;
        if previous.stage_number.checked_add(1) != Some(stage_number)
            || !matches!(
                previous.status,
                EntryStatus::Finished {
                    outcome: FinishedStage::Completed | FinishedStage::OverrideSettled
                }
            )
            || previous.handoff_pending()
        {
            return Err(TicketError::PublicationPreviousUnsettled);
        }
        Ok(PublicationContext {
            ticket_id: ticket.id,
            project_id: ticket.project_id,
        })
    }

    /// Answers a cancel request; launch-busy is decided before any durable cancel write.
    async fn answer_cancel(&self, request: TicketRequest, launching: &HashSet<TicketId>) {
        let result = async {
            match &request.payload {
                TicketRequestPayload::CancelTicket { ticket_id } => {
                    if archive::hidden(&self.config_dir, ticket_id).await? {
                        Err(TicketError::NotFound)
                    } else {
                        settle::request_cancel(
                            &self.config_dir,
                            ticket_id,
                            launching.contains(ticket_id),
                            &self.ready_sessions,
                            &self.sequence_sender,
                            &self.broadcasts,
                        )
                        .await
                        .map(|ticket| TicketResponse::TicketCancellationRequested { ticket })
                    }
                }
                _ => unreachable!(),
            }
        }
        .await;
        let _ = request.reply_to.send(result);
    }

    async fn answer_archive(&self, request: TicketRequest, busy: bool) {
        let TicketRequestPayload::ArchiveTicket { ticket_id } = request.payload else {
            unreachable!()
        };
        let result = async {
            let previous = archive::status(&self.config_dir, &ticket_id).await?;
            if previous == Some(true) {
                return Ok(TicketResponse::TicketArchiveRequested {
                    ticket_id,
                    pending: false,
                });
            }
            archive::check_completion(&self.config_dir, &ticket_id).await?;
            if busy {
                return Err(TicketError::LaunchBusy);
            }
            let pending = archive::request(&self.config_dir, &ticket_id).await?;
            if previous.is_none() {
                let _ = self
                    .broadcasts
                    .send(TicketBroadcast::TicketChanged {
                        ticket_id: ticket_id.clone(),
                    })
                    .await;
            }
            if pending {
                self.start_archive_cleanup(ticket_id.clone()).await;
            }
            Ok(TicketResponse::TicketArchiveRequested { ticket_id, pending })
        }
        .await;
        let _ = request.reply_to.send(result);
    }

    async fn start_archive_cleanup(&self, ticket_id: TicketId) {
        if !self.archive_cleanups.lock().await.insert(ticket_id.clone()) {
            return;
        }
        let cleanups = self.archive_cleanups.clone();
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        let project = self.project.clone();
        let discuss = self.discuss.clone();
        let documents = self.documents.clone();
        tokio::spawn(async move {
            loop {
                match archive::status(&config_dir, &ticket_id).await {
                    Ok(Some(true)) | Ok(None) => break,
                    Ok(Some(false)) => {}
                    Err(error) => tracing::warn!(%error, "Archive status recovery failed"),
                }
                match super::archive_artifact::pipeline::run(
                    &config_dir,
                    &context,
                    project.get(),
                    discuss.get(),
                    documents.as_ref().and_then(ServiceReader::get),
                    &ticket_id,
                )
                .await
                {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(error) => tracing::warn!(%error, "Archive pipeline left pending"),
                }
                tokio::time::sleep(LANDING_RETRY_DELAY).await;
            }
            cleanups.lock().await.remove(&ticket_id);
        });
    }

    pub(super) async fn tickets_for_project(&self, project_id: Option<&str>) -> Result<Vec<Ticket>, TicketError> {
        let ids = self.list_ids(project_id).await?;
        let mut tickets = Vec::with_capacity(ids.len());
        for id in ids {
            tickets.push(self.get_ticket(&TicketId(id)).await?);
        }
        Ok(tickets)
    }

    async fn start_reconcile(&self, request: TicketRequest, operations: &mut JoinSet<bool>, startup: bool) {
        let started = Instant::now();
        let tickets = self.reconciliation_tickets().await;
        if let Ok(inventory) = &tickets {
            for ticket in inventory {
                if matches!(archive::status(&self.config_dir, &ticket.id).await, Ok(Some(false))) {
                    self.start_archive_cleanup(ticket.id.clone()).await;
                }
            }
        }
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            tickets = tickets.as_ref().map_or(0, Vec::len),
            "Ticket reconciliation inventory read finished"
        );
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        let sender = self.sequence_sender.clone();
        let broadcasts = self.broadcasts.clone();
        let service = self.service.clone();
        let gate = self.gate.get();
        let project = self.project.get();
        let discuss = self.discuss.get();
        let reconciling = self.reconciling_tickets.clone();
        operations.spawn(async move {
            let result = match (tickets, gate, project) {
                (Ok(tickets), Some(gate), Some(project)) => {
                    let mut result = Ok(TicketResponse::SequencesReconciled);
                    for original in tickets {
                        let id = original.id;
                        if !reconciling.lock().await.insert(id.clone()) {
                            continue;
                        }
                        let pass = async {
                            if archive::status(&config_dir, &id).await? == Some(true) {
                                return Ok(());
                            }
                            let ticket = shape::read_ticket(&config_dir, &id, &HashSet::new()).await?;
                            if !archive::hidden(&config_dir, &id).await?
                                && let Err(error) = reconcile_sonya(
                                    &config_dir,
                                    &context,
                                    project.as_ref(),
                                    discuss.as_deref(),
                                    &ticket,
                                )
                                .await
                            {
                                tracing::warn!(%error, "Sonya reconciliation recovery failed");
                            }
                            reconcile::reconcile(
                                &config_dir,
                                &context,
                                ReconcileServices {
                                    service: service.clone(),
                                    gate: gate.clone(),
                                    project: project.clone(),
                                },
                                &sender,
                                &broadcasts,
                                vec![ticket],
                                startup,
                            )
                            .await
                        }
                        .await;
                        reconciling.lock().await.remove(&id);
                        if let Err(error) = pass {
                            result = Err(error);
                            break;
                        }
                    }
                    result
                }
                (Err(error), _, _) => Err(error),
                (_, None, _) => Err(TicketError::NotFound),
                (_, _, None) => Err(TicketError::ProjectNotFound),
            };
            let succeeded = result.is_ok();
            let _ = request.reply_to.send(result);
            succeeded
        });
    }

    async fn reconciliation_tickets(&self) -> Result<Vec<Ticket>, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(RECONCILIATION_TICKETS, ()).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(TicketId(row.get(0)?));
        }
        drop(rows);
        let mut tickets = Vec::with_capacity(ids.len());
        for id in ids {
            tickets.push(shape::read_ticket(&self.config_dir, &id, &self.ready_sessions).await?);
        }
        Ok(tickets)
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
        let gate = self.gate.get();
        let discuss = self.discuss.clone();
        let context = self.bus_context.clone();
        let config_dir = self.config_dir.clone();
        let sender = self.sequence_sender.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let discuss = discuss.get();
            let result = match (ticket, project, gate) {
                (Ok(ticket), Some(project), Some(gate)) => match recovery {
                    Some((stage_number, flow_id, execution_id)) => {
                        let stage = StageIdentity {
                            ticket_id: ticket_id.clone(),
                            stage_number,
                        };
                        launch::recover_missing(
                            &config_dir,
                            &context,
                            (project, gate, discuss),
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
                    None => {
                        launch::launch_current(&config_dir, &context, (project, gate, discuss), ticket, broadcasts)
                            .await
                    }
                },
                (Err(error), _, _) => Err(error),
                (_, None, _) => Err(TicketError::ProjectNotFound),
                (_, _, None) => Err(TicketError::NotFound),
            };
            (ticket_id, stage, request.reply_to, result)
        });
    }

    async fn start_review_retry(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::RetryReview {
            ticket_id,
            stage_number,
            execution_id,
            member_key,
        } = request.payload
        else {
            unreachable!()
        };
        let id = TicketId(ticket_id);
        let ticket = self.get_ticket(&id).await;
        let project = self.project.get();
        let gate = self.gate.get();
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = async {
                let ticket = ticket?;
                let project = project.ok_or(TicketError::ProjectNotFound)?;
                let gate = gate.ok_or(TicketError::NotFound)?;
                let attempt_number = review::retry(
                    &config_dir,
                    &context,
                    gate.as_ref(),
                    project.as_ref(),
                    &ticket,
                    RetryRequest {
                        stage_number,
                        execution_id,
                        member_key,
                    },
                )
                .await?;
                Ok(TicketResponse::ReviewRetried { attempt_number })
            }
            .await;
            if result.is_ok() {
                let _ = broadcasts
                    .send(TicketBroadcast::TicketChanged { ticket_id: id.clone() })
                    .await;
            }
            let _ = request.reply_to.send(result);
            OperationCompletion::Ticket(id)
        });
    }

    async fn start_messaging_approval(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::RequestMessagingApproval {
            ticket_id,
            stage_number,
            execution_id,
            connection_id,
            provider,
            destination,
            duration_seconds,
        } = request.payload
        else {
            unreachable!()
        };
        let id = TicketId(ticket_id);
        let ticket = if id.0.trim().is_empty() {
            Err(TicketError::MessagingRequestInvalid)
        } else {
            self.get_ticket(&id).await
        };
        let project = self.project.get();
        let gate = self.gate.get();
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        let broadcasts = self.broadcasts.clone();
        let lock = self.messaging_requests.clone();
        operations.spawn(async move {
            let _guard = lock.lock().await;
            let result = async {
                let ticket = ticket?;
                let project = project.ok_or(TicketError::ProjectNotFound)?;
                let gate = gate.ok_or(TicketError::NotFound)?;
                let result = review::request_messaging(
                    &config_dir,
                    &context,
                    gate.as_ref(),
                    project.as_ref(),
                    &ticket,
                    MessagingRequest {
                        stage_number,
                        execution_id,
                        connection_id,
                        provider,
                        destination,
                        duration_seconds,
                    },
                )
                .await?;
                Ok(TicketResponse::MessagingApprovalRequested {
                    request_id: result.request_id,
                    attempt_number: result.attempt_number,
                    status: result.status,
                })
            }
            .await;
            if result.is_ok() {
                let _ = broadcasts
                    .send(TicketBroadcast::TicketChanged { ticket_id: id.clone() })
                    .await;
            }
            let _ = request.reply_to.send(result);
            OperationCompletion::Ticket(id)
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
                    .send(TicketBroadcast::TicketChanged {
                        ticket_id: ticket_id.clone(),
                    })
                    .await;
            }
            let _ = request.reply_to.send(result);
            OperationCompletion::Ticket(ticket_id)
        });
    }

    fn start_workbook_message(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        let ready_sessions = self.ready_sessions.clone();
        operations.spawn(async move {
            let TicketRequestPayload::ReadWorkbookMessage { flow_id, execution_id } = request.payload else {
                unreachable!();
            };
            let result = Self::workbook_message(&config_dir, &context, &ready_sessions, flow_id, execution_id)
                .await
                .map(|message| TicketResponse::WorkbookMessageRead { message });
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    async fn workbook_message(
        config_dir: &Path,
        context: &BusRpcContext,
        ready_sessions: &HashSet<DiscussSessionId>,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<Option<String>, TicketError> {
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LANDING_ASSOCIATION, (flow_id.to_string(), execution_id.to_string()))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        let ticket_id = TicketId(row.get(0)?);
        let project_id: String = row.get(1)?;
        let stage_number = u32::try_from(row.get::<i64>(2)?).map_err(|_| TicketError::LaunchAmbiguous)?;
        if rows.next().await?.is_some() {
            return Err(TicketError::LaunchAmbiguous);
        }
        drop(rows);
        let ticket = shape::read_ticket(config_dir, &ticket_id, ready_sessions).await?;
        if ticket.project_id.0 != project_id
            || !ticket.entries.iter().any(|entry| {
                entry.stage_number == stage_number
                    && entry.child_flow_id == Some(flow_id)
                    && entry.execution_id.is_none_or(|id| id == execution_id)
            })
        {
            return Err(TicketError::LaunchAmbiguous);
        }
        Self::marked_workbook_message(context, &ticket).await
    }

    pub(super) async fn marked_workbook_message(
        context: &BusRpcContext,
        ticket: &Ticket,
    ) -> Result<Option<String>, TicketError> {
        let bundle = dispatch_get_ticket_bundle(
            context,
            GetTicketBundleInput {
                ticket_id: ticket.id.clone(),
            },
        )
        .await
        .map_err(Self::documents_read_error)?
        .bundle;
        let Some(document) = Self::latest_workbook_document(&bundle) else {
            return Ok(None);
        };
        let text = dispatch_read_ticket_document_versions(
            context,
            ReadTicketDocumentVersionsInput {
                ticket_id: ticket.id.clone(),
                document_id: document.document_id,
                version: document.current_version,
                compare_with: None,
            },
        )
        .await
        .map_err(Self::documents_read_error)?
        .version
        .content;
        let project = dispatch_get_project(
            context,
            GetProjectInput {
                project_id: ticket.project_id.0.clone(),
            },
        )
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .project;
        Ok(Self::render_workbook_message(&text, ticket, &project))
    }

    fn documents_read_error(error: crate::documents::DocumentsError) -> TicketError {
        TicketError::DocumentsRead(Box::new(error))
    }

    fn latest_workbook_document(bundle: &TicketBundle) -> Option<&DocumentSummary> {
        bundle
            .slots
            .iter()
            .find(|entry| entry.slot.marked)?
            .documents
            .iter()
            .max_by_key(|document| (document.updated_at, document.document_id.0))
    }

    fn render_workbook_message(text: &str, ticket: &Ticket, project: &Project) -> Option<String> {
        let rendered = expand(
            text,
            &ResponseContext {
                ticket: Some(ticket),
                project: Some(project),
            },
        );
        (!rendered.trim().is_empty()).then_some(rendered)
    }

    fn start_tag_write(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let config_dir = self.config_dir.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let (ticket_id, tag, added, result, response) = match request.payload {
                TicketRequestPayload::AddTicketTag { ticket_id, tag } => {
                    let result = super::tags::add(&config_dir, &ticket_id, &tag).await;
                    (ticket_id, tag, true, result, TicketResponse::TicketTagAdded)
                }
                TicketRequestPayload::RemoveTicketTag { ticket_id, tag } => {
                    let result = super::tags::remove(&config_dir, &ticket_id, &tag).await;
                    (ticket_id, tag, false, result, TicketResponse::TicketTagRemoved)
                }
                _ => unreachable!(),
            };
            if matches!(result, Ok(true)) {
                let _ = broadcasts
                    .send(TicketBroadcast::TicketChanged {
                        ticket_id: ticket_id.clone(),
                    })
                    .await;
                let _ = broadcasts
                    .send(TicketBroadcast::TicketTagsChanged {
                        ticket_id: ticket_id.clone(),
                        tag: tag.trim().to_owned(),
                        added,
                    })
                    .await;
            }
            let _ = request.reply_to.send(result.map(|_| response));
            OperationCompletion::Ticket(ticket_id)
        });
    }

    fn start_placement(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
        launching: &HashSet<TicketId>,
    ) {
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        let broadcasts = self.broadcasts.clone();
        let launch_busy = match &request.payload {
            TicketRequestPayload::SetStagePlacement { ticket_id, .. }
            | TicketRequestPayload::RefreshStageBase { ticket_id, .. } => launching.contains(ticket_id),
            _ => false,
        };
        operations.spawn(async move {
            let (ticket_id, result) = match request.payload {
                TicketRequestPayload::SetStagePlacement {
                    ticket_id,
                    stage_number,
                    machine,
                } => {
                    let input = placement::PlacementInput {
                        ticket_id: ticket_id.clone(),
                        stage_number,
                        machine,
                        expected_machine: None,
                    };
                    let result = placement::set(&config_dir, &context, launch_busy, input)
                        .await
                        .map(|()| TicketResponse::StagePlacementSet);
                    (ticket_id, result)
                }
                TicketRequestPayload::RefreshStageBase {
                    ticket_id,
                    stage_number,
                } => {
                    let result =
                        placement::refresh(&config_dir, &context, launch_busy, ticket_id.clone(), stage_number)
                            .await
                            .map(|()| TicketResponse::StageBaseRefreshed);
                    (ticket_id, result)
                }
                _ => unreachable!(),
            };
            if result.is_ok() {
                let _ = broadcasts
                    .send(TicketBroadcast::TicketChanged {
                        ticket_id: ticket_id.clone(),
                    })
                    .await;
            }
            let _ = request.reply_to.send(result);
            OperationCompletion::Ticket(ticket_id)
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
            let mut request = request;
            // A Just do it ticket takes its phases from the built-in set, read here off the mailbox.
            if let TicketRequestPayload::CreateJustDoIt {
                project_id,
                title,
                creation_key,
                work_instruction,
                chat,
            } = &request.payload
            {
                let mut set = match dispatch_get_just_do_it_set(&context, GetJustDoItSetInput {}).await {
                    Ok(output) => output.set,
                    Err(error) => {
                        tracing::warn!(%error, "The Just do it phase set could not be read");
                        let _ = request
                            .reply_to
                            .send(Err(TicketError::JustDoItSetUnavailable));
                        return OperationCompletion::Complete;
                    }
                };
                Self::attach_just_do_it_provenance(&context, project_id, &mut set.stages).await;
                if let Some(chat) = chat.clone()
                    && let Err(error) = super::compose::configure_just_do_it_chat(&mut set.stages, chat)
                {
                    let _ = request.reply_to.send(Err(error));
                    return OperationCompletion::Complete;
                }
                request.payload = TicketRequestPayload::CreateResolvedJustDoIt {
                    project_id: project_id.clone(),
                    title: title.clone(),
                    entries: set
                        .stages
                        .into_iter()
                        .map(|stage| SequenceDefinition::Stage { stage: Box::new(stage) })
                        .collect(),
                    creation_key: creation_key.clone(),
                    work_instruction: work_instruction.clone(),
                };
            }
            let result = dispatch_get_project(&context, GetProjectInput { project_id })
                .await
                .map(|_| ());
            OperationCompletion::Validation(Box::new((request, result)))
        });
    }

    /// Records the project's link to the Just do it set on each phase, as a linked set's phases carry it, so
    /// build grants for those phases apply. A phase whose Flow the linked revision lacks keeps none.
    async fn attach_just_do_it_provenance(context: &BusRpcContext, project_id: &str, stages: &mut [StageDefinition]) {
        let linked = match dispatch_list_linked_stage_definitions(
            context,
            ListLinkedStageDefinitionsInput {
                project_id: project_id.to_owned(),
            },
        )
        .await
        {
            Ok(output) => output.sets,
            Err(error) => {
                tracing::warn!(%error, "The project's linked phase sets could not be read for Just do it");
                return;
            }
        };
        let just_do_it = JUST_DO_IT_SET.to_string();
        let Some(set) = linked.iter().find(|set| set.work_item_id == just_do_it) else {
            return;
        };
        for stage in stages {
            let ChildSource::Pinned { definition, provenance } = &mut stage.child else {
                continue;
            };
            *provenance = set.stages.iter().find_map(|linked| match &linked.child {
                ChildSource::Pinned {
                    definition: linked_definition,
                    provenance: Some(linked_provenance),
                } if linked_definition.flow_id == definition.flow_id => Some(linked_provenance.clone()),
                _ => None,
            });
        }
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

    async fn complete_launch(
        &self,
        completed: Option<Result<LaunchCompletion, JoinError>>,
        launching: &mut HashSet<TicketId>,
    ) {
        if let Some(Ok((ticket_id, stage, reply, result))) = completed {
            launching.remove(&ticket_id);
            let result = match result {
                Ok((stage, launch)) => {
                    let adopted = match &launch {
                        StageLaunch::Execution { flow_id, execution_id } => {
                            launch::adopt_child(&self.config_dir, &stage, *flow_id, *execution_id, &self.broadcasts)
                                .await
                        }
                    };
                    if adopted.is_ok() {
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
                    adopted.map(|()| TicketResponse::StageLaunched { launch })
                }
                Err(error) if matches!(&error, TicketError::ProjectValidation(source) if matches!(source.as_ref(), crate::project::ProjectError::RemoteUnavailable)) => {
                    Err(error)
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
            completed = work.builds.join_next(), if !work.builds.is_empty() => ActorEvent::Build(completed),
            completed = work.reconciles.join_next(), if !work.reconciles.is_empty() => ActorEvent::Reconcile(completed),
            completed = work.launches.join_next(), if !work.launches.is_empty() => ActorEvent::Launch(completed),
        }
    }

    async fn dispatch_event(&mut self, event: ActorEvent, work: &mut ExecutionWork) {
        match event {
            ActorEvent::Request(Some(request)) => self.handle_message(request, work, false).await,
            ActorEvent::Request(None) => {
                work.requests_open = false;
                work.builds.abort_all();
            }
            ActorEvent::Sequence(event) => self.handle_sequence_event(event, &mut work.sequence).await,
            ActorEvent::SequenceComplete(completed) => self.complete_sequence(completed, &mut work.sequence),
            ActorEvent::Operation(Some(Ok(OperationCompletion::Validation(completed)))) => {
                self.complete_validation(*completed, work).await
            }
            ActorEvent::Operation(Some(Ok(OperationCompletion::Shape(completed)))) => {
                self.complete_shape(completed, &mut work.launching).await
            }
            ActorEvent::Operation(Some(Ok(OperationCompletion::Ticket(ticket_id)))) => {
                work.finish_ticket(&ticket_id);
            }
            ActorEvent::Operation(Some(Ok(OperationCompletion::Build(reply, result)))) => match *result {
                Ok(prepared) if work.requests_open => {
                    if let Some(execution) = prepared.execution {
                        let (cancel, cancelled) = watch::channel(false);
                        work.build_cancels.insert(prepared.run.run_id, cancel);
                        work.builds.spawn(execution.run(cancelled));
                    }
                    let _ = reply.send(Ok(TicketResponse::BuildStarted { run: prepared.run }));
                }
                Ok(prepared) => {
                    if prepared.execution.is_some()
                        && let Err(error) = super::build_store::finish(
                            &self.config_dir,
                            prepared.run.run_id,
                            super::types::BuildRunState::Failed,
                            Some(super::types::BuildFailure::Cancelled),
                            None,
                            chrono::Utc::now().timestamp(),
                        )
                        .await
                    {
                        tracing::warn!(%error, "Could not finish cancelled build claim");
                    }
                    let _ = reply.send(Err(TicketError::BuildClaimUnavailable));
                }
                Err(error) => {
                    let _ = reply.send(Err(error));
                }
            },
            ActorEvent::Build(result) => {
                work.build_cancels.retain(|_, cancel| !cancel.is_closed());
                if let Some(Err(error)) = result
                    && !error.is_cancelled()
                {
                    tracing::error!(?error, "Build task failed");
                }
            }
            ActorEvent::Operation(Some(Err(error))) => {
                tracing::error!(?error, "Ticket operation task failed");
            }
            ActorEvent::Operation(_) => {}
            ActorEvent::Launch(completed) => self.complete_launch(completed, &mut work.launching).await,
            ActorEvent::Reconcile(completed) => {
                work.reconcile_inflight = false;
                self.complete_reconcile(completed, &mut work.sequence);
            }
        }
        if work.operations.is_empty() {
            work.ticket_operations.clear();
        }
    }

    async fn session_ready(&mut self, session_id: DiscussSessionId) {
        if self.require_live_session(session_id).await.is_err() {
            return;
        }
        if !self.ready_sessions.insert(session_id) {
            return;
        }
        // A reconnect ends a recorded failure; the phase carries on as before.
        if let Err(error) = self
            .interactive_services()
            .clear_interactive_failure(session_id)
            .await
        {
            tracing::warn!(%error, %session_id, "Could not clear the reconnected session's failure");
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
        if let SequenceEvent::Terminal { snapshot, .. } = &event {
            let Some(gate) = self.gate.get() else { return };
            match super::debate_outcome::handle(gate.as_ref(), snapshot).await {
                Ok(true) => return,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%error, "Could not process debate terminal");
                    return;
                }
            }
        }
        let event = if let SequenceEvent::Terminal { snapshot, .. } = &event {
            match self.human_review_event(snapshot.flow_id).await {
                Ok(Some(event)) => event,
                Ok(None) => event,
                Err(error) => {
                    tracing::warn!(%error, "Could not locate messaging review owner");
                    return;
                }
            }
        } else {
            event
        };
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

    async fn human_review_event(&self, flow_id: FlowId) -> Result<Option<SequenceEvent>, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(HUMAN_REVIEW_OWNER, (flow_id.to_string(),))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        Ok(Some(SequenceEvent::Decision {
            ticket_id: row.get(0)?,
            stage_number: u32::try_from(row.get::<i64>(1)?).map_err(|_| TicketError::StageNumberInvalid)?,
        }))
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
            SequenceEvent::Decision { .. } | SequenceEvent::LandingRetry { .. } => {
                entry.and_then(|entry| Some((entry.child_flow_id?, entry.execution_id?)))
            }
            _ => None,
        };
        match (identities, self.gate.get(), self.project.get()) {
            (Some((flow_id, execution_id)), Some(gate), Some(project)) => {
                let discuss = self.discuss.get();
                let config_dir = self.config_dir.clone();
                let context = self.bus_context.clone();
                let stage_number = ticket.current_stage;
                let broadcasts = self.broadcasts.clone();
                let sender = self.sequence_sender.clone();
                let retries = work.retries.clone();
                let recheck_landing = matches!(event, SequenceEvent::Terminal { reconcile: true, .. });
                let terminal = matches!(event, SequenceEvent::Terminal { .. });
                let retry_event = event.clone();
                work.operations.spawn(async move {
                    if ticket.state == TicketState::Active
                        && let Err(error) = review::reconcile_messaging(&config_dir, &context, gate.as_ref(), &ticket).await
                    {
                        tracing::warn!(%error, "Messaging review reconciliation failed");
                    }
                    let result = engine::process(
                        &config_dir,
                        &context,
                        &SudoEffects {
                            gate: gate.as_ref(),
                            project: project.as_ref(),
                            discuss: discuss.as_deref(),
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
                    if terminal {
                        let _ = sender.send(SequenceEvent::Decision {
                            ticket_id: ticket_id.0.clone(), stage_number,
                        }).await;
                    }
                    // A pending landing or a failed pass is retried from the mailbox, never left stranded.
                    let retry = match &result {
                        Ok(_) => settle::landing_retry_due(&config_dir, execution_id)
                            .await
                            .unwrap_or(false),
                        Err(error) => {
                            let query_error = match error {
                                TicketError::Query(source) | TicketError::Gate(GateError::Query(source)) => Some(source),
                                _ => None,
                            };
                            tracing::warn!(ticket_id = %ticket_id.0, stage_number, %execution_id, %error, ?query_error, "Ticket settle pass failed; retrying");
                            true
                        }
                    };
                    if retry {
                        if terminal {
                            let retry_sender = sender.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(LANDING_RETRY_DELAY).await;
                                let _ = retry_sender.send(retry_event).await;
                            });
                        } else {
                            retries.schedule(sender.clone(), ticket_id.clone(), stage_number);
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
                        tracing::error!(%error, cause = ?error, "Next ticket stage launch failed");
                    }
                    (ticket_id, result)
                });
            }
            // A cancelling ticket's unstarted stage is settled by the cancel path, never declined or launched.
            (None, _, project) if matches!(ticket.state, TicketState::Cancelling { .. }) => {
                let config_dir = self.config_dir.clone();
                let context = self.bus_context.clone();
                let broadcasts = self.broadcasts.clone();
                let sender = self.sequence_sender.clone();
                let retries = work.retries.clone();
                let stage_number = ticket.current_stage;
                work.operations.spawn(async move {
                    let result = settle::cancel_unstarted(&config_dir, &context, &ticket, &sender, &broadcasts, project.as_deref()).await;
                    // A failed cancellation settle is retried from the mailbox, like a failed run pass; it is never stranded.
                    if let Err(error) = &result {
                        tracing::warn!(ticket_id = %ticket_id.0, stage_number, %error, "Ticket cancellation settle failed; retrying");
                        retries.schedule(sender.clone(), ticket_id.clone(), stage_number);
                    }
                    (ticket_id, result.map(|_| false))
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
                let query_error = match &error {
                    TicketError::Query(source) | TicketError::Gate(GateError::Query(source)) => Some(source),
                    _ => None,
                };
                tracing::error!(ticket_id = %ticket_id.0, %error, ?query_error, "Ticket sequence evaluation failed");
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
            }
            | SequenceEvent::LandingRetry {
                ticket_id,
                stage_number,
            } => {
                let id = TicketId(ticket_id.clone());
                if archive::status(&self.config_dir, &id).await? == Some(true) {
                    return Ok(None);
                }
                let ticket = shape::read_ticket(&self.config_dir, &id, &self.ready_sessions).await?;
                Ok((ticket.current_stage == *stage_number).then_some(ticket))
            }
            SequenceEvent::Terminal { snapshot, .. } => {
                let database = open_local_db(&self.config_dir).await?;
                let connection = connect_database(&database).await?;
                if let Some(record) =
                    super::queries::merge_back_by_execution(&connection, snapshot.flow_id, snapshot.execution_id)
                        .await?
                {
                    let ticket = shape::read_ticket(&self.config_dir, &record.ticket_id, &self.ready_sessions).await?;
                    return Ok(Some(ticket));
                }
                let mut rows = connection
                    .query(STAGE_BY_CHILD, (snapshot.flow_id.to_string(),))
                    .await?;
                let Some(row) = rows.next().await? else { return Ok(None) };
                let ticket_id = TicketId(row.get(0)?);
                if archive::status(&self.config_dir, &ticket_id).await? == Some(true) {
                    return Ok(None);
                }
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
                    launch::adopt_child(
                        &self.config_dir,
                        &stage,
                        snapshot.flow_id,
                        snapshot.execution_id,
                        &self.broadcasts,
                    )
                    .await?;
                }
                let ticket = shape::read_ticket(&self.config_dir, &ticket_id, &self.ready_sessions).await?;
                Ok((ticket.current_stage == stage_number).then_some(ticket))
            }
        }
    }
}

pub(super) fn shape_error(error: impl Into<TicketShapeError>) -> TicketError {
    TicketError::Shape(Box::new(error.into()))
}

pub(super) async fn run_actor(mut actor: Actor) {
    if let Err(error) = super::build_store::reconcile_orphans(&actor.config_dir, chrono::Utc::now().timestamp()).await {
        tracing::warn!(%error, "Could not reconcile interrupted local build runs");
    }
    let mut work = ExecutionWork::new();
    while work.active() {
        let event = actor.next_event(&mut work).await;
        actor.dispatch_event(event, &mut work).await;
    }
}

#[cfg(test)]
mod tests;
