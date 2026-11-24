use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use chrono::Utc;
use corv::{DiscussSessionId, SessionLaunchConfig};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::time::interval;
use uuid::Uuid;

use super::context_materialize::{ensure_context_skill, ensure_context_team};
use super::messages::{WorkshopRequest, WorkshopRequestPayload, WorkshopResponse};
use super::observer::{DispatchFlowCalls, FlowCalls, ObserverEvent, terminal_evidence};
use super::records::{BusFinishedWorkSource, list_finished_work};
use super::researchers::{BusResearcherSessions, ResearcherSessions, SessionSpec, persist_project, registered_project};
use super::trials::{BusTrialRuntime, TrialRuntime};
use super::trials_terrain::reconcile;
use super::types::{
    LaunchType, LinkMode, LinkRow, LinkedContextSkill, ROOM_PAYLOAD_VERSION, ResearcherRow, ResearcherSession,
    RoomPayload, StageGateKind, StageNodeKinds, SuggestionKind, SuggestionRow, SuggestionState, TrialRow, TrialStatus,
    WorkItemRow, WorkItemState, WorkRevision, WorkshopError,
};
use crate::project::delegation::DelegatedContext;
use crate::project::{LandExecutionInput, LandingOutcome, ProjectSudoService};
use crate::ticket::TicketId;
use crate::user::{UserSudoService, WorkshopRoom};
use crate::utils::database::open_local_db;

const LIST_SUGGESTIONS_SQL: &str = include_str!("queries/list_suggestions.sql");
const LIST_TRIALS_SQL: &str = include_str!("queries/list_trials.sql");
const LIST_WORK_SQL: &str = include_str!("queries/list_work.sql");
const LIST_REVISIONS_SQL: &str = include_str!("queries/list_revisions.sql");
const LIST_LINKS_SQL: &str = include_str!("queries/list_links.sql");
const LIST_RESEARCHERS_SQL: &str = include_str!("queries/list_researchers.sql");
const RUNNING_TRIALS_SQL: &str = include_str!("queries/running_trials.sql");
const RECORD_TERMINAL_SQL: &str = include_str!("queries/record_terminal.sql");
const RECORD_CONTEXT_LAUNCH_SQL: &str = include_str!("queries/record_context_launch.sql");
const RECORD_CONTEXT_SESSION_SQL: &str = include_str!("queries/record_context_launch_session.sql");

pub(super) struct Actor {
    pub(super) config_dir: PathBuf,
    pub(super) bus_context: BusRpcContext,
    requests: Receiver<WorkshopRequest>,
    observer_events: Receiver<ObserverEvent>,
    pub(super) broadcasts: Sender<WorkshopResponse>,
    pub(super) _user: ServiceReader<dyn UserSudoService>,
    pub(super) _project: ServiceReader<dyn ProjectSudoService>,
    pub(super) trial_runtime: Arc<dyn TrialRuntime>,
    researcher_sessions: Arc<dyn ResearcherSessions>,
    stage_node_kinds: StageNodeKinds,
    #[cfg(test)]
    pub(super) link_applier: Option<Arc<dyn super::apply::RoomApplier>>,
}

struct ActorServices {
    user: ServiceReader<dyn UserSudoService>,
    project: ServiceReader<dyn ProjectSudoService>,
}

impl Actor {
    async fn materialize_delegated_context(
        &self,
        project: &str,
        context: &DelegatedContext,
        flow: FlowId,
        execution: FlowExecutionId,
        ticket: &TicketId,
        stage: u32,
    ) -> Result<String, WorkshopError> {
        if context.skills.is_empty() {
            return Err(WorkshopError::InvalidInput);
        }
        let mut uses = Vec::with_capacity(context.skills.len());
        for skill in &context.skills {
            let expected = [
                "workshop-context-",
                &skill.work_item_id,
                "-r",
                &skill.revision.to_string(),
            ]
            .concat();
            if Uuid::parse_str(&skill.work_item_id).is_err()
                || skill.revision <= 0
                || skill.payload.payload_version != ROOM_PAYLOAD_VERSION
                || skill.skill_id != expected
            {
                return Err(WorkshopError::InvalidInput);
            }
            let id = ensure_context_skill(&self.bus_context, &skill.work_item_id, skill.revision, &skill.payload)
                .await
                .map_err(|_| WorkshopError::InvalidInput)?;
            if id != skill.skill_id {
                return Err(WorkshopError::InvalidInput);
            }
            uses.push(LinkedContextSkill {
                work_item_id: skill.work_item_id.clone(),
                revision: skill.revision,
                skill_id: id,
            });
        }
        let ids = uses
            .iter()
            .map(|item| item.skill_id.clone())
            .collect::<Vec<_>>();
        let leader = ensure_context_team(&self.bus_context, project, &context.leader_base, &ids).await?;
        self.record_context_launch(project, flow, execution, ticket, stage, &uses)
            .await?;
        Ok(leader)
    }

    async fn record_context_launch(
        &self,
        project: &str,
        flow: FlowId,
        execution: FlowExecutionId,
        ticket: &TicketId,
        stage: u32,
        uses: &[LinkedContextSkill],
    ) -> Result<(), WorkshopError> {
        if uses.is_empty() {
            return Err(WorkshopError::InvalidInput);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let flow = flow.to_string();
        let execution = execution.to_string();
        let evidence = serde_json::json!({"kind":"stage", "ticket_id": ticket.0, "stage": stage}).to_string();
        for item in uses {
            let anchor = [
                "context-session:",
                &execution,
                ":",
                &item.work_item_id,
                ":",
                &item.revision.to_string(),
            ]
            .concat();
            let target = serde_json::json!({"skill_id": item.skill_id}).to_string();
            let changed = transaction
                .execute(
                    RECORD_CONTEXT_LAUNCH_SQL,
                    (
                        Uuid::new_v4().to_string(),
                        flow.as_str(),
                        item.work_item_id.as_str(),
                        item.revision,
                        project,
                        target.as_str(),
                        execution.as_str(),
                        evidence.as_str(),
                        anchor.as_str(),
                        LaunchType::Session.as_str(),
                    ),
                )
                .await?;
            if changed != 1 {
                return Err(WorkshopError::InvalidInput);
            }
        }
        transaction.commit().await?;
        Ok(())
    }

    async fn record_context_launch_session(
        &self,
        project: &str,
        flow: FlowId,
        execution: FlowExecutionId,
        session: DiscussSessionId,
    ) -> Result<(), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let changed = connection
            .execute(
                RECORD_CONTEXT_SESSION_SQL,
                (
                    session.to_string(),
                    project,
                    execution.to_string(),
                    flow.to_string(),
                    LaunchType::Session.as_str(),
                ),
            )
            .await?;
        if changed == 0 {
            return Err(WorkshopError::InvalidInput);
        }
        Ok(())
    }

    pub(super) async fn record_terminal(&self, snapshot: FlowExecutionSnapshot) -> Result<(), WorkshopError> {
        self.record_terminal_with(snapshot, |execution_id| async move {
            self._project
                .get()
                .ok_or(WorkshopError::ResearcherUnavailable)?
                .land_execution(LandExecutionInput {
                    execution_id,
                    outcome: LandingOutcome::Discarded,
                })
                .await
                .map_err(|_| WorkshopError::InvalidInput)?;
            Ok(())
        })
        .await
    }

    async fn record_terminal_with<F>(
        &self,
        snapshot: FlowExecutionSnapshot,
        discard: impl FnOnce(FlowExecutionId) -> F,
    ) -> Result<(), WorkshopError>
    where
        F: Future<Output = Result<(), WorkshopError>>,
    {
        if !snapshot.status.is_terminal() {
            return Ok(());
        }
        let (trial_status, observed_value) = terminal_evidence(&snapshot);
        let outcome = match snapshot.status {
            FlowExecutionStatus::Succeeded => "succeeded",
            FlowExecutionStatus::Failed => "failed",
            FlowExecutionStatus::Aborted => "aborted",
            _ => return Ok(()),
        };
        let flow_id = snapshot.flow_id.to_string();
        let execution_id = snapshot.execution_id.to_string();
        let observed = serde_json::to_string(&observed_value)?;
        let database = open_local_db(&self.config_dir).await?;
        let changed = connect_database(&database)
            .await?
            .execute(
                RECORD_TERMINAL_SQL,
                (
                    trial_status.as_str(),
                    outcome,
                    execution_id.as_str(),
                    observed.as_str(),
                    Utc::now().timestamp(),
                    flow_id.as_str(),
                ),
            )
            .await?;
        if changed == 0 {
            return Ok(());
        }
        let _ = self.broadcasts.send(WorkshopResponse::TrialsChanged).await;
        discard(snapshot.execution_id).await?;
        Ok(())
    }

    async fn reconcile_trials_with(&self, calls: &dyn FlowCalls) -> Result<(), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        reconcile(&connection, self.trial_runtime.as_ref(), &self.broadcasts).await?;
        let mut rows = connection.query(RUNNING_TRIALS_SQL, ()).await?;
        let mut flows = Vec::new();
        while let Some(row) = rows.next().await? {
            flows.push(row.get::<String>(0)?);
        }
        drop(rows);
        let _active = calls.active().await?;
        let terminal = calls.terminal().await?;
        for flow in flows {
            let flow_id = FlowId(Uuid::parse_str(&flow).map_err(|_| WorkshopError::InvalidInput)?);
            let matches = terminal
                .iter()
                .filter(|snapshot| snapshot.flow_id == flow_id)
                .collect::<Vec<_>>();
            if matches.len() != 1 {
                continue;
            }
            let snapshot = calls.detail(matches[0].execution_id).await?;
            self.record_terminal(snapshot).await?;
        }
        Ok(())
    }

    pub(super) async fn reconcile_trials(&self) -> Result<(), WorkshopError> {
        self.reconcile_trials_with(&DispatchFlowCalls(&self.bus_context))
            .await
    }

    pub(super) fn new(
        config_dir: PathBuf,
        bus_context: BusRpcContext,
        requests: Receiver<WorkshopRequest>,
        broadcasts: Sender<WorkshopResponse>,
        user: ServiceReader<dyn UserSudoService>,
        project: ServiceReader<dyn ProjectSudoService>,
        observer_events: Receiver<ObserverEvent>,
    ) -> Self {
        let trial_runtime = Arc::new(BusTrialRuntime::new(
            config_dir.clone(),
            bus_context.clone(),
            project.clone(),
        ));
        Self::new_with_runtime(
            config_dir,
            bus_context,
            requests,
            broadcasts,
            ActorServices { user, project },
            observer_events,
            trial_runtime,
        )
    }

    #[cfg(test)]
    fn new_for_test(
        config_dir: PathBuf,
        bus_context: BusRpcContext,
        requests: Receiver<WorkshopRequest>,
        broadcasts: Sender<WorkshopResponse>,
        services: ActorServices,
        observer_events: Receiver<ObserverEvent>,
        trial_runtime: Arc<dyn TrialRuntime>,
    ) -> Self {
        Self::new_with_runtime(
            config_dir,
            bus_context,
            requests,
            broadcasts,
            services,
            observer_events,
            trial_runtime,
        )
    }

    fn new_with_runtime(
        config_dir: PathBuf,
        bus_context: BusRpcContext,
        requests: Receiver<WorkshopRequest>,
        broadcasts: Sender<WorkshopResponse>,
        services: ActorServices,
        observer_events: Receiver<ObserverEvent>,
        trial_runtime: Arc<dyn TrialRuntime>,
    ) -> Self {
        let ActorServices { user, project } = services;
        let researcher_sessions = Arc::new(BusResearcherSessions::new(
            config_dir.clone(),
            bus_context.clone(),
            project.clone(),
        ));
        Self {
            config_dir,
            bus_context,
            requests,
            observer_events,
            broadcasts,
            _user: user,
            _project: project,
            trial_runtime,
            researcher_sessions,
            stage_node_kinds: StageNodeKinds::default(),
            #[cfg(test)]
            link_applier: None,
        }
    }

    pub(super) fn with_stage_node_kinds(mut self, kinds: StageNodeKinds) -> Self {
        self.stage_node_kinds = kinds;
        self
    }

    #[cfg(test)]
    pub(super) fn with_researcher_sessions(mut self, sessions: Arc<dyn ResearcherSessions>) -> Self {
        self.researcher_sessions = sessions;
        self
    }

    async fn handle_message(&self, payload: WorkshopRequestPayload) -> Result<WorkshopResponse, WorkshopError> {
        match payload {
            WorkshopRequestPayload::ListStageBuildingBlocks => Ok(WorkshopResponse::StageBuildingBlocksListed {
                flow_node_kinds: self
                    .stage_node_kinds
                    .get()
                    .cloned()
                    .ok_or(WorkshopError::StageBuildingBlocksUnavailable)?,
                gate_kinds: vec![StageGateKind::UserOpen, StageGateKind::Quorum],
            }),
            WorkshopRequestPayload::DismissSuggestion { suggestion_id } => {
                self.dismiss_suggestion(&suggestion_id).await?;
                Ok(WorkshopResponse::SuggestionDismissed { suggestion_id })
            }
            WorkshopRequestPayload::SubmitWorkshopSuggestion { .. }
            // --- bill evidence (subtask 14) ---
            | WorkshopRequestPayload::SubmitRoomBillEvidence { .. }
            | WorkshopRequestPayload::ProposeProjectPatch { .. }
            | WorkshopRequestPayload::ProposeWorkshopTrial { .. }
            | WorkshopRequestPayload::RecordWorkshopTrialComparison { .. }
            | WorkshopRequestPayload::ProposeStageDraft { .. } => Err(WorkshopError::SubmitterMismatch),
            WorkshopRequestPayload::ListStageDrafts => Ok(WorkshopResponse::StageDraftsListed {
                drafts: self.list_stage_drafts().await?,
            }),
            WorkshopRequestPayload::SaveStageSet { draft_id, work_item_id, payload, project_id } => {
                let (work_item_id, revision, link) = self.save_stage_set(draft_id, work_item_id, payload, project_id).await?;
                Ok(WorkshopResponse::StageSetSaved { work_item_id, revision, link })
            }
            WorkshopRequestPayload::DismissStageDraft { draft_id } => {
                self.dismiss_stage_draft(draft_id).await?;
                Ok(WorkshopResponse::StageDraftDismissed { draft_id })
            }
            WorkshopRequestPayload::MoveStageSetToDrafts { work_item_id } => Ok(WorkshopResponse::StageSetMovedToDrafts {
                draft: self.move_stage_set_to_drafts(work_item_id).await?,
            }),
            WorkshopRequestPayload::GetJustDoItSet => Ok(WorkshopResponse::JustDoItSetFound {
                set: self.just_do_it_set(None).await?,
            }),
            WorkshopRequestPayload::SetJustDoItProvider { provider } => Ok(WorkshopResponse::JustDoItSetFound {
                set: self.just_do_it_set(Some(provider)).await?,
            }),
            WorkshopRequestPayload::ArchiveStageSet { work_item_id } => {
                self.change_stage_set_state(work_item_id, WorkItemState::Active, WorkItemState::Archived).await?;
                Ok(WorkshopResponse::StageSetStateChanged { work_item_id, state: WorkItemState::Archived })
            }
            WorkshopRequestPayload::RestoreStageSet { work_item_id } => {
                self.change_stage_set_state(work_item_id, WorkItemState::Archived, WorkItemState::Active).await?;
                Ok(WorkshopResponse::StageSetStateChanged { work_item_id, state: WorkItemState::Active })
            }
            WorkshopRequestPayload::CheckWorkshopReadiness { payload, source, baseline } => Ok(WorkshopResponse::ReadinessChecked {
                report: self.check_readiness(payload, source, baseline).await?,
            }),
            WorkshopRequestPayload::ListWorkshopSuggestions => Ok(WorkshopResponse::SuggestionsListed {
                suggestions: self.list_suggestions().await?,
            }),
            WorkshopRequestPayload::ListWorkshopTrials {} => Ok(WorkshopResponse::TrialsListed {
                trials: self.list_trials().await?,
            }),
            WorkshopRequestPayload::RunTrial { trial_id } => Ok(WorkshopResponse::TrialStarted {
                trial: self.run_trial(trial_id).await?,
            }),
            // --- acceptance (subtask 07) ---
            WorkshopRequestPayload::AcceptWorkshopTrial { trial_id, work_item_id } => {
                let (work_item_id, revision) = self.accept_trial(trial_id, work_item_id).await?;
                Ok(WorkshopResponse::WorkAccepted { work_item_id, revision })
            }
            // --- project patch (subtask 13) ---
            WorkshopRequestPayload::ApproveProjectPatch { patch_id } => Ok(WorkshopResponse::ProjectPatchApplied {
                patch_id: self.approve_project_patch(patch_id).await?,
            }),
            WorkshopRequestPayload::DismissProjectPatch { patch_id } => {
                self.dismiss_project_patch(patch_id).await?;
                Ok(WorkshopResponse::ProjectPatchDismissed { patch_id })
            }
            WorkshopRequestPayload::ListWorkshopProjectPatches { project_id, status } => Ok(WorkshopResponse::ProjectPatchesListed {
                patches: self.list_project_patches(project_id.as_deref(), status).await?,
            }),
            // --- links (subtask 07) ---
            WorkshopRequestPayload::LinkWork { work_item_id, project_id, revision } => Ok(WorkshopResponse::WorkLinked {
                link: self.link_work(work_item_id, project_id, revision, LinkMode::Linked).await?,
            }),
            WorkshopRequestPayload::CopyWork { work_item_id, project_id, revision } => Ok(WorkshopResponse::WorkLinked {
                link: self.link_work(work_item_id, project_id, revision, LinkMode::Copied).await?,
            }),
            WorkshopRequestPayload::UnlinkWork { link_id } => Ok(WorkshopResponse::WorkLinked {
                link: self.unlink_work(link_id).await?,
            }),
            WorkshopRequestPayload::SwitchWork { link_id, work_item_id, revision } => Ok(WorkshopResponse::WorkLinked {
                link: self.switch_work(link_id, work_item_id, revision).await?,
            }),
            WorkshopRequestPayload::ListWorkshopWork { room } => Ok(WorkshopResponse::WorkListed {
                items: self.list_work(room).await?,
            }),
            WorkshopRequestPayload::ListWorkshopFinishedWork { project_id } => Ok(WorkshopResponse::FinishedWorkListed {
                projects: list_finished_work(&BusFinishedWorkSource(&self.bus_context), project_id.as_deref()).await?,
            }),
            WorkshopRequestPayload::ListWorkshopLinks { project_id, room } => Ok(WorkshopResponse::LinksListed {
                links: self.list_links(project_id.as_deref(), room).await?,
            }),
            // --- stages apply (subtask 08) ---
            WorkshopRequestPayload::ListLinkedStageDefinitions { project_id } => {
                let sets = self.list_linked_stage_sets(&project_id).await?;
                let definitions = sets.iter().flat_map(|set| set.stages.iter().cloned()).collect();
                Ok(WorkshopResponse::LinkedStageDefinitionsListed { definitions, sets })
            }
            // --- context delivery (subtask 11) ---
            WorkshopRequestPayload::GetLinkedContextTeam { project_id, base_leader_id } => Ok(WorkshopResponse::LinkedContextTeamFound {
                team: self.get_linked_context_team(&project_id, &base_leader_id).await?,
            }),
            WorkshopRequestPayload::RecordContextLaunch { project_id, flow_id, execution_id, ticket_id, stage, uses } => {
                self.record_context_launch(&project_id, flow_id, execution_id, &ticket_id, stage, &uses).await?;
                Ok(WorkshopResponse::ContextLaunchRecorded)
            }
            WorkshopRequestPayload::RecordContextLaunchSession { project_id, flow_id, execution_id, session_id } => {
                self.record_context_launch_session(&project_id, flow_id, execution_id, session_id).await?;
                Ok(WorkshopResponse::ContextLaunchSessionRecorded)
            }
            WorkshopRequestPayload::MaterializeDelegatedContext { project_id, context, flow_id, execution_id, ticket_id, stage } => {
                let leader_id = self.materialize_delegated_context(&project_id, &context, flow_id, execution_id, &ticket_id, stage).await?;
                Ok(WorkshopResponse::DelegatedContextMaterialized { leader_id })
            }
            // --- publication apply (subtask 10) ---
            WorkshopRequestPayload::GetLinkedPublicationPin { project_id } => Ok(WorkshopResponse::LinkedPublicationPinFound {
                pin: self.get_linked_publication_pin(&project_id).await?,
            }),
            // --- terrain apply (subtask 12) ---
            WorkshopRequestPayload::GetLinkedPlacement { project_id } => Ok(WorkshopResponse::LinkedPlacementFound {
                placement: self.get_linked_placement(&project_id).await?,
            }),
            WorkshopRequestPayload::ApplyLinkedPlacement { project_id, ticket_id, stage } => {
                self.apply_linked_placement(&project_id, ticket_id, stage).await?;
                Ok(WorkshopResponse::LinkedPlacementApplied)
            }
            WorkshopRequestPayload::ListWorkshopResearchers => Ok(WorkshopResponse::ResearchersListed {
                researchers: self.list_researchers().await?,
            }),
            WorkshopRequestPayload::OpenResearcherSession { room } => {
                let project_id = match registered_project(&self.config_dir, room).await? {
                    Some(project_id) => project_id,
                    None => {
                        let project = self.researcher_sessions.ensure_project(room).await?;
                        persist_project(&self.config_dir, room, &project.0).await?;
                        registered_project(&self.config_dir, room).await?
                            .ok_or(WorkshopError::ResearcherUnavailable)?
                    }
                };
                let provider = self.researcher_sessions.sonya_provider().await?
                    .ok_or(WorkshopError::ResearcherUnavailable)?;
                let session = self.researcher_sessions.start_session(
                    SessionSpec { room, project_id: &project_id, provider: &provider },
                    &SessionLaunchConfig::default(),
                ).await?;
                Ok(WorkshopResponse::ResearcherSessionOpened {
                    session: ResearcherSession {
                        room,
                        project_id,
                        session_id: session.to_string(),
                    },
                })
            }
            WorkshopRequestPayload::AttributedSubmission { payload, attribution } => self.handle_submission(*payload, attribution).await,
        }
    }

    pub(super) async fn list_suggestions(&self) -> Result<Vec<SuggestionRow>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_SUGGESTIONS_SQL, ()).await?;
        let mut values = Vec::new();
        while let Some(row) = rows.next().await? {
            values.push(SuggestionRow {
                id: row.get(0)?,
                room: WorkshopRoom::from_db(&row.get::<String>(1)?)?,
                kind: SuggestionKind::from_db(&row.get::<String>(2)?)?,
                evidence: serde_json::from_str(&row.get::<String>(3)?)?,
                payload: row
                    .get::<Option<String>>(4)?
                    .map(|value| RoomPayload::decode(&value))
                    .transpose()?,
                attribution: serde_json::from_str(&row.get::<String>(5)?)?,
                state: SuggestionState::from_db(&row.get::<String>(6)?)?,
                created_at: row.get(7)?,
                objective: row.get(8)?,
            });
        }
        Ok(values)
    }

    async fn list_trials(&self) -> Result<Vec<TrialRow>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_TRIALS_SQL, ()).await?;
        let mut values = Vec::new();
        while let Some(row) = rows.next().await? {
            let payload = RoomPayload::decode(&row.get::<String>(1)?)?;
            values.push(TrialRow {
                id: row.get(0)?,
                room: payload.room(),
                payload,
                payload_version: row.get(2)?,
                source: parse_optional(row.get(3)?)?,
                baseline: parse_optional(row.get(4)?)?,
                flow_id: row.get(5)?,
                execution_id: row.get(6)?,
                status: TrialStatus::from_db(&row.get::<String>(7)?)?,
                flow_outcome: parse_optional(row.get(8)?)?,
                comparison_outcome: parse_optional(row.get(9)?)?,
                result: parse_optional(row.get(10)?)?,
                observed: parse_optional(row.get(11)?)?,
                projected: parse_optional(row.get(12)?)?,
                attribution: parse_optional(row.get(13)?)?,
                created_at: row.get(14)?,
                updated_at: row.get(15)?,
            });
        }
        Ok(values)
    }

    pub(super) async fn list_work(&self, room: Option<WorkshopRoom>) -> Result<Vec<WorkItemRow>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(
                LIST_WORK_SQL,
                (room.map(WorkshopRoom::as_str), room.map(WorkshopRoom::as_str)),
            )
            .await?;
        let mut items = Vec::new();
        while let Some(row) = rows.next().await? {
            items.push((
                row.get::<String>(0)?,
                WorkshopRoom::from_db(&row.get::<String>(1)?)?,
                row.get::<i64>(2)?,
                row.get::<i64>(3)?,
                WorkItemState::from_db(&row.get::<String>(4)?)?,
            ));
        }
        drop(rows);
        let mut values = Vec::new();
        for (id, item_room, current_revision, created_at, state) in items {
            let mut revisions = connection.query(LIST_REVISIONS_SQL, (id.as_str(),)).await?;
            let mut revision_rows = Vec::new();
            while let Some(revision) = revisions.next().await? {
                revision_rows.push(WorkRevision {
                    id: revision.get(0)?,
                    work_item_id: revision.get(1)?,
                    revision: revision.get(2)?,
                    payload: RoomPayload::decode(&revision.get::<String>(3)?)?,
                    payload_version: revision.get(4)?,
                    trial_id: revision.get(5)?,
                    created_at: revision.get(6)?,
                });
            }
            values.push(WorkItemRow {
                id,
                room: item_room,
                current_revision,
                created_at,
                state,
                revisions: revision_rows,
            });
        }
        Ok(values)
    }

    pub(super) async fn list_links(
        &self,
        project_id: Option<&str>,
        room: Option<WorkshopRoom>,
    ) -> Result<Vec<LinkRow>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(
                LIST_LINKS_SQL,
                (
                    project_id,
                    project_id,
                    room.map(WorkshopRoom::as_str),
                    room.map(WorkshopRoom::as_str),
                ),
            )
            .await?;
        let mut values = Vec::new();
        while let Some(row) = rows.next().await? {
            let reason: Option<String> = row.get(7)?;
            let parsed = reason
                .as_deref()
                .and_then(|value| serde_json::from_str::<Value>(value).ok());
            values.push(LinkRow {
                id: row.get(0)?,
                work_item_id: row.get(1)?,
                project_id: row.get(2)?,
                mode: LinkMode::from_db(&row.get::<String>(3)?)?,
                last_applied_revision: row.get(4)?,
                current_revision: row.get(5)?,
                pending_revision: row.get(6)?,
                pending_reason: parsed
                    .as_ref()
                    .and_then(|value| value.get("code"))
                    .and_then(|value| serde_json::from_value(value.clone()).ok())
                    .or_else(|| {
                        parsed
                            .as_ref()
                            .and_then(|value| value.get("text"))
                            .and_then(Value::as_str)
                            .map(|text| super::types::ApplyFailureReason::Legacy(text.to_owned()))
                    })
                    .or_else(|| reason.map(super::types::ApplyFailureReason::Legacy)),
                pending_reason_code: parsed
                    .as_ref()
                    .and_then(|value| value.get("code"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                journal_step: row.get(8)?,
                journal: parse_optional(row.get(9)?)?,
                target: parse_optional(row.get(10)?)?,
                created_at: row.get(11)?,
                updated_at: row.get(12)?,
                detached: row.get::<i64>(13)? != 0,
            });
        }
        Ok(values)
    }

    async fn list_researchers(&self) -> Result<Vec<ResearcherRow>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_RESEARCHERS_SQL, ()).await?;
        let mut values = Vec::new();
        while let Some(row) = rows.next().await? {
            values.push(ResearcherRow {
                room: WorkshopRoom::from_db(&row.get::<String>(0)?)?,
                project_id: row.get(1)?,
            });
        }
        Ok(values)
    }
}

fn parse_optional<T: DeserializeOwned>(value: Option<String>) -> Result<Option<T>, WorkshopError> {
    value
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(Into::into)
}

pub(super) async fn run_actor(mut actor: Actor) {
    let mut reconciled = false;
    let mut terrain_sweep = interval(Duration::from_secs(10));
    loop {
        tokio::select! {
            _ = terrain_sweep.tick() => {
                let result = async {
                    let database = open_local_db(&actor.config_dir).await?;
                    let connection = connect_database(&database).await?;
                    reconcile(&connection, actor.trial_runtime.as_ref(), &actor.broadcasts).await
                }.await;
                if let Err(error) = result {
                    tracing::warn!(%error, "Workshop delegated trial reconciliation failed");
                }
            }
            request = actor.requests.recv() => {
                let Some(request) = request else { break };
                if !reconciled {
                    reconciled = true;
                    if let Err(error) = actor.reconcile_trials().await {
                        tracing::warn!(%error, "Workshop trial reconciliation failed");
                    }
                    if let Err(error) = actor.resume_links().await {
                        tracing::warn!(%error, "Workshop link reconciliation failed");
                    }
                }
                let _ = request.reply_to.send(actor.handle_message(request.payload).await);
            }
            event = actor.observer_events.recv() => match event {
                Some(ObserverEvent::Terminal(snapshot)) => {
                    if let Err(error) = actor.record_terminal(snapshot).await {
                        tracing::warn!(%error, "Workshop terminal observer failed");
                    }
                }
                Some(ObserverEvent::Reconcile) => {
                    if let Err(error) = actor.reconcile_trials().await {
                        tracing::warn!(%error, "Workshop trial reconciliation failed");
                    }
                }
                None => break,
            }
        }
    }
}

#[cfg(test)]
mod tests;
