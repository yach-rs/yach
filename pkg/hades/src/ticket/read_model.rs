use std::collections::BTreeMap;
use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowExecutionStatus};
use aves::utils::database::connect_database;
use futures_util::future::{try_join_all, try_join3};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::gate::{
    DecisionKind, GateDecision, GateEvaluation, GateIdentity, GatePolicySelection, GateProgress, GateSudoService,
    GateVote, ListDecisionsInput, OpeningBasis, ReadGateProgressInput, StageRunBasis, VoteDecision,
    dispatch_read_gate_progress,
};
use crate::project::canvas::{
    CanvasBuiltins, CanvasCommit, CanvasController, CanvasDecision, CanvasDisplayLevel, CanvasGate, CanvasGateState,
    CanvasLanding, CanvasReview, CanvasRule, CanvasSelection, CanvasSession, CanvasStage, CanvasStageStatus,
    CanvasSurface, CanvasTicket, CanvasVote,
};
use crate::project::{
    CapturedCanvasScripts, GetProjectInput, ListProjectSlotDefinitionsInput, ProjectCanvasScripts, ProjectLandingState,
    ProjectSudoService, ReadCurrentScriptsInput, ReadDelegationReviewInput, ReadLandingColumnsInput,
    ReadStageLandingInput, RecordColumns, dispatch_get_project, dispatch_list_project_slot_definitions,
};
use crate::publishing::{ItemResult, ListOutcomesInput, OperationRecord, OperationStatus, dispatch_list_outcomes};

use super::record_levels::{self, RecordDisplayLevel, TicketRecordView};
use super::session::{SessionDriver, SessionStore};
use super::types::{
    ApprovalBehavior, ChildSource, CurrentFactText, EntryStatus, InstructionState, LandingNote, LaunchFailure,
    MergeBackState, SequenceDefinition, StageLandingState, StageTakeoffRecord, Ticket, TicketEntry, TicketError,
    TicketHistoryRecord, TicketId,
};
use crate::utils::database::open_local_db;

/// The kind of current fact; waiting for work is never a user decision.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CurrentFactKind {
    ActiveWork,
    Waiting,
    DecisionDue,
    Failure,
    Closed,
}

/// A complete phrase with a machine-readable classification.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CurrentFact {
    pub kind: CurrentFactKind,
    pub text: CurrentFactText,
    #[serde(default)]
    pub instruction_uncertain: bool,
}

/// A stage's policy and durable decision history.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateReadView {
    pub rule: GatePolicySelection,
    /// Original selector text for a historical shape, not a live policy.
    #[serde(default)]
    pub historical_rule: Option<String>,
    pub state: Option<GateEvaluation>,
    pub history: Vec<GateDecision>,
    #[serde(default)]
    pub progress: Option<GateProgress>,
    #[serde(default)]
    pub rule_progress: Vec<RuleProgressView>,
    #[serde(default)]
    pub reviews: Vec<ReviewStatusView>,
    #[serde(default)]
    pub reconciliation: Option<ReconciliationView>,
    pub flow_completed: bool,
    pub flow_failed: bool,
    #[serde(default)]
    pub approvable_now: bool,
}

impl GateReadView {
    /// A failed run remains in history but stops blocking the phase once its gate opens.
    pub fn unresolved_flow_failure(&self) -> bool {
        self.flow_failed
            && self.state != Some(GateEvaluation::Open)
            && !self
                .history
                .iter()
                .any(|decision| matches!(decision.kind, DecisionKind::Decline | DecisionKind::Override))
    }
}

/// Additional reachability facts for a rule in the gate progress evidence.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleProgressView {
    pub role_id: String,
    #[serde(default)]
    pub remaining_possible: u64,
    #[serde(default)]
    pub unattainable: bool,
}

/// The type of durable review dispatch.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReviewPurpose {
    Agent,
    Human,
}

/// Durable state of a review attempt.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReviewStatus {
    Pending,
    Launched,
    Answered,
    Expired,
    Superseded,
    Failed,
    LaunchUnknown,
    CompletedWithoutVote,
    Quiescing,
    Closed,
}

/// Latest dispatch attempt and the identity's latest persisted vote.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewStatusView {
    pub purpose: ReviewPurpose,
    pub member_key: String,
    pub identity: GateIdentity,
    pub attempt_number: u32,
    pub status: ReviewStatus,
    pub latest_vote: Option<GateVote>,
}

/// Durable reconciliation brief delivery state.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReconciliationStatus {
    Ready,
    Claimed,
    Sent,
}

/// A reconciliation brief's delivery fact.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReconciliationView {
    pub status: ReconciliationStatus,
}

/// Ticket progress and record availability for a dashboard or project list.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketReadView {
    pub ticket: Ticket,
    /// Execution-free stage outcomes imported from another machine.
    #[serde(default)]
    pub history: Option<TicketHistoryRecord>,
    pub project_name: String,
    pub gates: Vec<Option<GateReadView>>,
    pub current_fact: CurrentFact,
    pub record: TicketRecordView,
    /// Where each phase runs, so lists never need a full detail read per ticket for it.
    #[serde(default)]
    pub placements: Vec<StagePlacementView>,
}

/// One phase's durable placement: its explicit machine, or the local default when absent.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StagePlacementView {
    pub stage_number: u32,
    #[schemars(with = "Option<String>")]
    pub machine: Option<MachineIssuerId>,
    pub known_base_commit: Option<String>,
    /// The recorded takeoff source, when one has been selected.
    #[serde(default)]
    pub takeoff: Option<StageTakeoffRecord>,
}

async fn read_takeoff(
    config_dir: &Path,
    ticket_id: &TicketId,
    stage_number: u32,
) -> Result<Option<StageTakeoffRecord>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    super::queries::get_takeoff(&connection, ticket_id, stage_number).await
}

/// Additional facts resolved independently for each durable stage.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketStageDetail {
    pub stage_number: u32,
    #[serde(default)]
    pub delegation_id: Option<Uuid>,
    #[serde(default)]
    pub delegation_phase: Option<crate::project::delegation::DelegationPhase>,
    #[serde(default)]
    pub review_available: Option<bool>,
    /// Explicit target, or the ticket's local default when absent.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub placement_machine: Option<MachineIssuerId>,
    /// Committed base declared when this placement was selected, if any.
    #[serde(default)]
    pub known_base_commit: Option<String>,
    pub approval_behavior: Option<ApprovalBehavior>,
    pub flow_name: Option<String>,
    pub actor: Option<String>,
    pub session_id: Option<corv::DiscussSessionId>,
    pub session_state: Option<super::types::InteractiveSessionState>,
    pub controller: Option<SessionDriver>,
    pub capabilities: Option<Vec<String>>,
    pub landing: Option<StageLandingState>,
    pub blocked_reason: Option<LandingNote>,
    /// Durable return attempt state, absent before an attempt is recorded.
    #[serde(default)]
    pub merge_back_state: Option<MergeBackState>,
    /// Identity of the recorded return attempt.
    #[serde(default)]
    pub merge_back_attempt_id: Option<Uuid>,
    /// Interactive recovery chat owned by this return attempt, if opened.
    #[serde(default)]
    pub merge_back_session_id: Option<corv::DiscussSessionId>,
    #[serde(default)]
    pub merge_back_automated_session_id: Option<corv::DiscussSessionId>,
    /// The recorded destination decision, if one has been made.
    #[serde(default)]
    pub merge_back_destination: Option<String>,
    /// A destination remains replaceable until its worktree is pinned.
    #[serde(default)]
    pub merge_back_destination_replaceable: bool,
    #[serde(default)]
    pub merge_back_returned_commit: Option<String>,
    #[serde(default)]
    pub merge_back_refusal_reason: Option<String>,
    /// An unresolved return fences subsequent work and closure.
    #[serde(default)]
    pub merge_back_fenced: bool,
    pub captured: Option<TicketCapturedCanvas>,
    #[serde(default)]
    pub receipts: StageReceipts,
}

#[derive(Default)]
struct MergeBackFacts {
    state: Option<MergeBackState>,
    attempt_id: Option<Uuid>,
    session_id: Option<corv::DiscussSessionId>,
    automated_session_id: Option<corv::DiscussSessionId>,
    destination: Option<String>,
    replaceable: bool,
    returned_commit: Option<String>,
    refusal_reason: Option<String>,
    fenced: bool,
}

async fn read_merge_back_facts(
    config_dir: &Path,
    ticket_id: &TicketId,
    entry: &TicketEntry,
) -> Result<MergeBackFacts, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut facts = MergeBackFacts {
        replaceable: matches!(&entry.definition, SequenceDefinition::Stage { stage }
            if stage.merge_back.as_ref().is_some_and(|config| config.enabled)
                && !entry.definition.user_workspace()),
        ..MergeBackFacts::default()
    };
    if let Some(record) = super::queries::get_merge_back(&connection, ticket_id, entry.stage_number).await? {
        facts.state = Some(record.state);
        facts.attempt_id = Some(record.attempt_id);
        facts.automated_session_id = record.automated_session_id;
        facts.session_id = record.session_id;
        facts.destination = record.destination;
        facts.replaceable = !record.destination_pinned;
        facts.refusal_reason = record
            .refusal_reason
            .map(|reason| reason.display().to_owned());
        facts.returned_commit = record.returned_commit;
        facts.fenced = record.state != MergeBackState::Returned;
    }
    if let Some(approval) = super::queries::get_approval(&connection, ticket_id, entry.stage_number).await?
        && facts.state.is_none()
    {
        facts.destination = approval.destination_override;
    }
    Ok(facts)
}

/// Availability of publication outcomes for a stage execution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StageReceiptsStatus {
    Available,
    #[default]
    Unavailable,
}

/// Publication outcomes; unavailable is distinct from an empty successful read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct StageReceipts {
    pub status: StageReceiptsStatus,
    pub operations: Vec<StageReceipt>,
}

/// One destination's publication outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct StageReceipt {
    pub provider: String,
    pub destination: String,
    pub status: OperationStatus,
    pub items: Vec<ItemResult>,
}

fn stage_receipts(operations: Option<&[OperationRecord]>, execution: Option<FlowExecutionId>) -> StageReceipts {
    let Some(execution) = execution else {
        return StageReceipts {
            status: StageReceiptsStatus::Available,
            operations: Vec::new(),
        };
    };
    let Some(operations) = operations else {
        return StageReceipts::default();
    };
    StageReceipts {
        status: StageReceiptsStatus::Available,
        operations: operations
            .iter()
            .filter(|operation| operation.flow_execution_id == execution)
            .map(|operation| StageReceipt {
                provider: operation.provider.clone(),
                destination: operation.destination.clone(),
                status: operation.status,
                items: operation
                    .result
                    .as_ref()
                    .map(|result| result.items.clone())
                    .unwrap_or_default(),
            })
            .collect(),
    }
}

/// One verified commit and, when determinable, whether its landing record exists.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketCommitDetail {
    pub id: String,
    pub has_record: Option<bool>,
}

/// A ticket detail response; view context is deliberately not persisted here.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketDetail {
    #[serde(default)]
    pub archived: bool,
    /// Revision to capture with an editable stage draft; absent for archived snapshots.
    #[serde(default)]
    pub next_shape_revision: Option<i64>,
    pub view: TicketReadView,
    pub stages: Option<Vec<TicketStageDetail>>,
    pub commits: Vec<TicketCommitDetail>,
    pub current_fields: Option<Vec<TicketField>>,
    pub current_scripts: Option<ProjectCanvasScripts>,
}

/// A value together with the project's schema used for canvas validation.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketField {
    pub name: String,
    pub schema: serde_json::Value,
    pub value: serde_json::Value,
}

/// The exact canvas inputs captured in a version-5 landing, including no script.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketCapturedCanvas {
    /// Frozen Project schema revision, unavailable in older records.
    #[serde(default)]
    pub schema_version_id: Option<u64>,
    pub schemas: BTreeMap<String, serde_json::Value>,
    pub fields: Vec<TicketField>,
    pub scripts: Option<CapturedCanvasScripts>,
}

/// Distinguishes a known lack of scripts from an unavailable historical capture.
pub enum TicketCanvasScripts<'a> {
    Current(Option<&'a ProjectCanvasScripts>),
    Captured(Option<&'a CapturedCanvasScripts>),
    RawCapture(Box<Option<CapturedCanvasScripts>>),
    Unavailable,
}

impl TicketDetail {
    fn canvas_stages(&self) -> Option<Vec<CanvasStage>> {
        self.stages.as_ref().and_then(|details| {
            let entries = &self.view.ticket.entries;
            if details.len() != entries.len()
                || self.view.gates.len() != entries.len()
                || details
                    .iter()
                    .zip(entries)
                    .any(|(detail, entry)| detail.stage_number != entry.stage_number)
            {
                return None;
            }
            Some(
                details
                    .iter()
                    .zip(entries)
                    .zip(&self.view.gates)
                    .map(|((detail, entry), gate)| {
                        let gate = gate.as_ref();
                        let status = Self::canvas_stage_status(entry, gate);
                        let canvas_gate = gate.map(|gate| {
                            let state = match gate.history.last().map(|decision| decision.kind) {
                                Some(DecisionKind::Decline) => Some(CanvasGateState::Declined),
                                Some(DecisionKind::Override) => Some(CanvasGateState::Overridden),
                                _ => gate.state.map(|state| match state {
                                    GateEvaluation::Open => CanvasGateState::Open,
                                    GateEvaluation::WaitingForWork => CanvasGateState::WaitingForWork,
                                    GateEvaluation::WaitingForApproval => CanvasGateState::WaitingForApproval,
                                    GateEvaluation::Blocked => CanvasGateState::Blocked,
                                }),
                            };
                            CanvasGate {
                                rule: gate
                                    .historical_rule
                                    .clone()
                                    .unwrap_or_else(|| match &gate.rule {
                                        GatePolicySelection::UserOpen => "user_open".to_owned(),
                                        GatePolicySelection::Quorum { policy_id, .. } => {
                                            ["quorum:", policy_id].concat()
                                        }
                                    }),
                                state,
                                history: gate
                                    .history
                                    .iter()
                                    .map(|decision| CanvasDecision {
                                        id: decision.id.clone(),
                                        kind: decision.kind,
                                        signer: decision.signer,
                                        recorded_at: decision.recorded_at,
                                        basis: decision.basis.clone(),
                                    })
                                    .collect(),
                                policy: gate.historical_rule.is_none().then(|| match &gate.rule {
                                    GatePolicySelection::UserOpen => "user_open".to_owned(),
                                    GatePolicySelection::Quorum { policy_id, .. } => policy_id.clone(),
                                }),
                                rules: gate
                                    .progress
                                    .as_ref()
                                    .map(|progress| {
                                        progress
                                            .rules
                                            .iter()
                                            .map(|rule| {
                                                let reach = gate
                                                    .rule_progress
                                                    .iter()
                                                    .find(|reach| reach.role_id == rule.role_id);
                                                CanvasRule {
                                                    role_id: rule.role_id.clone(),
                                                    required: rule.required_approvals,
                                                    eligible: rule.eligible,
                                                    yes: rule.yes,
                                                    remaining_possible: reach
                                                        .map_or(0, |reach| reach.remaining_possible),
                                                    unattainable: reach.is_some_and(|reach| reach.unattainable),
                                                }
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default(),
                                votes: gate
                                    .progress
                                    .as_ref()
                                    .map(|progress| {
                                        progress
                                            .votes
                                            .iter()
                                            .map(|vote| {
                                                let (identity_kind, agent_provider, agent_name) = match &vote.identity {
                                                    GateIdentity::User => ("user", None, None),
                                                    GateIdentity::Agent { provider, name } => {
                                                        ("agent", Some(provider.clone()), Some(name.clone()))
                                                    }
                                                };
                                                CanvasVote {
                                                    vote_id: vote.vote_id.clone(),
                                                    identity_kind: identity_kind.to_owned(),
                                                    agent_provider,
                                                    agent_name,
                                                    decision: match vote.decision {
                                                        VoteDecision::Yes => "yes",
                                                        VoteDecision::No => "no",
                                                    }
                                                    .to_owned(),
                                                    reason: vote.reason.clone(),
                                                    discuss_session_id: vote.discuss_session_id.clone(),
                                                    node_execution_id: vote.node_execution_id.clone(),
                                                    recorded_at: vote.recorded_at,
                                                }
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default(),
                                reviews: gate
                                    .reviews
                                    .iter()
                                    .map(|review| CanvasReview {
                                        purpose: match review.purpose {
                                            ReviewPurpose::Agent => "agent",
                                            ReviewPurpose::Human => "human",
                                        }
                                        .to_owned(),
                                        member_key: review.member_key.clone(),
                                        status: match review.status {
                                            ReviewStatus::Pending => "pending",
                                            ReviewStatus::Launched => "launched",
                                            ReviewStatus::Answered => "answered",
                                            ReviewStatus::Expired => "expired",
                                            ReviewStatus::Superseded => "superseded",
                                            ReviewStatus::Failed => "failed",
                                            ReviewStatus::LaunchUnknown => "launch_unknown",
                                            ReviewStatus::CompletedWithoutVote => "completed_without_vote",
                                            ReviewStatus::Quiescing => "quiescing",
                                            ReviewStatus::Closed => "closed",
                                        }
                                        .to_owned(),
                                        latest_decision: review.latest_vote.as_ref().map(|vote| {
                                            match vote.decision {
                                                VoteDecision::Yes => "yes",
                                                VoteDecision::No => "no",
                                            }
                                            .to_owned()
                                        }),
                                    })
                                    .collect(),
                                reconciliation: gate.reconciliation.as_ref().map(|reconciliation| {
                                    match reconciliation.status {
                                        ReconciliationStatus::Ready => "ready",
                                        ReconciliationStatus::Claimed => "claimed",
                                        ReconciliationStatus::Sent => "sent",
                                    }
                                    .to_owned()
                                }),
                                overridden: gate
                                    .history
                                    .iter()
                                    .any(|decision| decision.kind == DecisionKind::Override),
                                opening_basis: gate
                                    .progress
                                    .as_ref()
                                    .and_then(|progress| progress.opening.as_ref())
                                    .map(|opening| {
                                        match &opening.basis {
                                            OpeningBasis::Quorum => "quorum",
                                            OpeningBasis::Override => "override",
                                            OpeningBasis::UserOpen => "user_open",
                                            OpeningBasis::Historical => "historical",
                                        }
                                        .to_owned()
                                    }),
                            }
                        });
                        CanvasStage {
                            stage_number: detail.stage_number,
                            flow_name: detail.flow_name.clone(),
                            status,
                            actor: detail.actor.clone(),
                            controller: detail.controller.map(canvas_controller),
                            capabilities: detail.capabilities.clone(),
                            session_id: detail.session_id.map(|id| id.to_string()),
                            landing: detail.landing.as_ref().map(|landing| match landing {
                                StageLandingState::Landed { has_work: true, .. } => CanvasLanding::Landed,
                                StageLandingState::Landed { has_work: false, .. } => CanvasLanding::LandedWithoutWork,
                                StageLandingState::NotLanded { .. } => CanvasLanding::NotLanded,
                                StageLandingState::Unavailable => CanvasLanding::Unavailable,
                            }),
                            blocked_reason: detail.blocked_reason.clone(),
                            gate: canvas_gate,
                            receipts: detail.receipts.clone(),
                        }
                    })
                    .collect(),
            )
        })
    }

    /// Each entry's number, step name and status from the live sequence; available whatever the record level.
    pub fn stage_outline(&self) -> Vec<(u32, String, CanvasStageStatus)> {
        self.view
            .ticket
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let gate = self.view.gates.get(index).and_then(Option::as_ref);
                (
                    entry.stage_number,
                    entry.definition.step_name(entry.stage_number),
                    Self::canvas_stage_status(entry, gate),
                )
            })
            .collect()
    }

    fn canvas_stage_status(entry: &TicketEntry, gate: Option<&GateReadView>) -> CanvasStageStatus {
        match entry.status {
            EntryStatus::Upcoming => CanvasStageStatus::Upcoming,
            EntryStatus::Running if gate.is_some_and(GateReadView::unresolved_flow_failure) => {
                CanvasStageStatus::Failed
            }
            EntryStatus::Running if gate.is_some_and(|gate| gate.flow_completed) => CanvasStageStatus::Waiting,
            EntryStatus::Running => CanvasStageStatus::Running,
            EntryStatus::Finished { .. } => CanvasStageStatus::Finished,
            EntryStatus::LaunchFailed => CanvasStageStatus::Failed,
            EntryStatus::NeverStartedDeclined | EntryStatus::NeverStartedCancelled => CanvasStageStatus::Waiting,
        }
    }

    /// Supply the current surface context without writing it into the ticket record.
    pub fn canvas_builtins(
        &self,
        surface: CanvasSurface,
        width: f64,
        selected: Option<CanvasSelection>,
    ) -> CanvasBuiltins {
        let full = matches!(self.view.record.level, RecordDisplayLevel::Full);
        let stages = self.canvas_stages();
        let selected_stage = selected
            .as_ref()
            .map(|selection| selection.stage_number)
            .unwrap_or(self.view.ticket.current_stage as usize);
        let session = if full {
            self.view
                .ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number as usize == selected_stage)
                .and_then(|entry| {
                    if !matches!(entry.session_state, Some(super::types::InteractiveSessionState::Ready)) {
                        return None;
                    }
                    let detail = self
                        .stages
                        .as_ref()?
                        .iter()
                        .find(|stage| stage.stage_number == entry.stage_number)?;
                    Some(CanvasSession {
                        session_id: detail.session_id?.to_string(),
                        controller: canvas_controller(detail.controller?),
                    })
                })
        } else {
            None
        };
        let fields = self.selected_fields(selected.as_ref()).map(|fields| {
            fields
                .iter()
                .map(|field| crate::project::canvas::CanvasSlotValue {
                    name: field.name.clone(),
                    schema: field.schema.clone(),
                    value: field.value.clone(),
                })
                .collect()
        });
        CanvasBuiltins {
            project: None,
            project_only: false,
            ticket: CanvasTicket {
                title: full.then(|| self.view.ticket.title.clone()),
                project_id: full.then(|| self.view.ticket.project_id.0.clone()),
                project_name: full.then(|| self.view.project_name.clone()),
                stages,
                selected,
                surface,
                width,
                commits: Some(
                    self.commits
                        .iter()
                        .map(|commit| CanvasCommit {
                            id: commit.id.clone(),
                            summary: None,
                            has_record: commit.has_record,
                        })
                        .collect(),
                ),
                display_level: match self.view.record.level {
                    RecordDisplayLevel::Full => CanvasDisplayLevel::Full,
                    RecordDisplayLevel::Raw => CanvasDisplayLevel::Raw,
                    RecordDisplayLevel::GitOnly => CanvasDisplayLevel::GitOnly,
                },
                fields,
                raw_files: matches!(self.view.record.level, RecordDisplayLevel::Raw)
                    .then(|| self.view.record.files.clone()),
                session,
            },
        }
    }

    /// Select current or captured scripts without confusing missing capture with no script.
    pub fn canvas_scripts(&self, selected: Option<&CanvasSelection>) -> TicketCanvasScripts<'_> {
        if self.archived {
            // Ticket artifacts retain fields but do not capture canvas scripts.
            if self.view.record.files.is_empty() {
                return TicketCanvasScripts::Unavailable;
            }
            return match self.historical_stage(selected) {
                Some(Some(stage)) => stage
                    .captured
                    .as_ref()
                    .map_or(TicketCanvasScripts::Unavailable, |capture| {
                        TicketCanvasScripts::Captured(capture.scripts.as_ref())
                    }),
                _ => TicketCanvasScripts::Unavailable,
            };
        }
        if matches!(self.view.record.level, RecordDisplayLevel::GitOnly) {
            return TicketCanvasScripts::Current(self.current_scripts.as_ref());
        }
        if matches!(self.view.record.level, RecordDisplayLevel::Raw) {
            return self.raw_canvas_scripts(selected);
        }
        match self.historical_stage(selected) {
            Some(Some(stage)) => match &stage.captured {
                Some(capture) => TicketCanvasScripts::Captured(capture.scripts.as_ref()),
                None => TicketCanvasScripts::Unavailable,
            },
            Some(None) => TicketCanvasScripts::Current(self.current_scripts.as_ref()),
            None => TicketCanvasScripts::Unavailable,
        }
    }

    fn raw_canvas_scripts(&self, selected: Option<&CanvasSelection>) -> TicketCanvasScripts<'_> {
        let number = selected
            .map(|selection| selection.stage_number)
            .unwrap_or(self.view.ticket.current_stage as usize);
        let record = self
            .view
            .ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number as usize == number)
            .and_then(|entry| Some((entry.child_flow_id?.to_string(), entry.execution_id?.to_string())))
            .and_then(|(flow, execution)| {
                self.view.record.files.iter().find(|record| {
                    let first = |name: &str| {
                        record
                            .columns
                            .get(name)
                            .and_then(|values| values.first())
                            .and_then(Option::as_deref)
                    };
                    first("flow_id") == Some(flow.as_str()) && first("execution_id") == Some(execution.as_str())
                })
            });
        if let Some(scripts) = record.and_then(decode_recorded_scripts) {
            return TicketCanvasScripts::RawCapture(Box::new(scripts));
        }
        TicketCanvasScripts::Current(self.current_scripts.as_ref())
    }

    fn selected_fields(&self, selected: Option<&CanvasSelection>) -> Option<&[TicketField]> {
        match self.historical_stage(selected)? {
            Some(stage) => stage
                .captured
                .as_ref()
                .map(|capture| capture.fields.as_slice()),
            None => self.current_fields.as_deref(),
        }
    }

    fn historical_stage(&self, selected: Option<&CanvasSelection>) -> Option<Option<&TicketStageDetail>> {
        if !matches!(self.view.record.level, RecordDisplayLevel::Full) {
            return None;
        }
        let number = selected
            .map(|selection| selection.stage_number)
            .unwrap_or(self.view.ticket.current_stage as usize);
        let entry = self
            .view
            .ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number as usize == number)?;
        let stage = self
            .stages
            .as_ref()?
            .iter()
            .find(|stage| stage.stage_number == entry.stage_number)?;
        let historical = self.archived
            || matches!(entry.status, EntryStatus::Finished { .. })
            || (entry.execution_id.is_some()
                && (entry.stage_number != self.view.ticket.current_stage
                    || matches!(
                        self.view.ticket.state,
                        super::types::TicketState::Closed { .. } | super::types::TicketState::Cancelling { .. }
                    )));
        Some(if historical { Some(stage) } else { None })
    }
}

fn decode_recorded_scripts(record: &RecordColumns) -> Option<Option<CapturedCanvasScripts>> {
    if !matches!(record.schema_version.as_deref(), Some("5" | "6"))
        || record.column_errors.contains_key("capture_status")
        || record.column_errors.contains_key("canvas_scripts")
    {
        return None;
    }
    let column = |name: &str| record.columns.get(name).and_then(|values| values.first());
    if column("capture_status")?.as_deref() != Some("captured") {
        return None;
    }
    match column("canvas_scripts")? {
        None => Some(None),
        Some(value) => Some(Some(CapturedCanvasScripts::from_recorded(value)?)),
    }
}

fn canvas_controller(driver: SessionDriver) -> CanvasController {
    match driver {
        SessionDriver::Yach => CanvasController::Yach,
        SessionDriver::Harness => CanvasController::Harness,
    }
}

/// Decode complete version-5 or version-6 captures without consulting current schemas.
fn decode_capture(record: &RecordColumns) -> Option<TicketCapturedCanvas> {
    if !matches!(record.schema_version.as_deref(), Some("5" | "6")) || !record.column_errors.is_empty() {
        return None;
    }
    let column = |name: &str| record.columns.get(name).and_then(|values| values.first());
    if column("capture_status")?.as_deref() != Some("captured") {
        return None;
    }
    let schemas: BTreeMap<String, serde_json::Value> = serde_json::from_str(column("slot_schemas")?.as_ref()?).ok()?;
    let values: BTreeMap<String, serde_json::Value> = serde_json::from_str(column("ticket_values")?.as_ref()?).ok()?;
    let scripts = match column("canvas_scripts")? {
        Some(value) => Some(CapturedCanvasScripts::from_recorded(value)?),
        None => None,
    };
    let schema_version_id = match column("project_schema_version") {
        Some(Some(value)) => Some(value.parse().ok()?),
        Some(None) | None => None,
    };
    let fields = values
        .into_iter()
        .map(|(name, value)| {
            Some(TicketField {
                schema: schemas.get(&name)?.clone(),
                name,
                value,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(TicketCapturedCanvas {
        schema_version_id,
        schemas,
        fields,
        scripts,
    })
}

/// Construct the archived canvas from its retained skeleton and captured fields.
pub(super) fn artifact_detail(
    ticket: Ticket,
    project_name: String,
    fields: Vec<TicketField>,
    shape: Option<serde_json::Value>,
) -> TicketDetail {
    let schemas = fields
        .iter()
        .map(|field| (field.name.clone(), field.schema.clone()))
        .collect();
    let capture = TicketCapturedCanvas {
        schema_version_id: None,
        schemas,
        fields,
        scripts: None,
    };
    let gates = ticket
        .entries
        .iter()
        .map(|entry| match &entry.definition {
            SequenceDefinition::Stage { stage } => Some(GateReadView {
                rule: stage.gate.clone(),
                historical_rule: None,
                state: None,
                history: Vec::new(),
                progress: None,
                rule_progress: Vec::new(),
                reviews: Vec::new(),
                reconciliation: None,
                flow_completed: false,
                flow_failed: false,
                approvable_now: false,
            }),
            SequenceDefinition::Publication { .. } => None,
        })
        .collect();
    let stages = ticket
        .entries
        .iter()
        .map(|entry| TicketStageDetail {
            stage_number: entry.stage_number,
            delegation_id: None,
            delegation_phase: None,
            review_available: None,
            placement_machine: None,
            known_base_commit: None,
            approval_behavior: None,
            flow_name: Some(entry.definition.step_name(entry.stage_number)),
            actor: None,
            session_id: None,
            session_state: None,
            controller: None,
            capabilities: None,
            landing: None,
            blocked_reason: None,
            merge_back_state: None,
            merge_back_attempt_id: None,
            merge_back_session_id: None,
            merge_back_automated_session_id: None,
            merge_back_destination: None,
            merge_back_destination_replaceable: false,
            merge_back_returned_commit: None,
            merge_back_refusal_reason: None,
            merge_back_fenced: false,
            captured: Some(capture.clone()),
            receipts: stage_receipts(None, entry.execution_id),
        })
        .collect();
    TicketDetail {
        archived: true,
        next_shape_revision: None,
        view: TicketReadView {
            history: None,
            ticket,
            project_name,
            gates,
            current_fact: CurrentFact {
                kind: CurrentFactKind::Closed,
                text: CurrentFactText::Archived,
                instruction_uncertain: false,
            },
            record: TicketRecordView {
                level: RecordDisplayLevel::Full,
                reason: None,
                shape,
                files: Vec::new(),
                commits: Vec::new(),
                scripts: None,
            },
            placements: Vec::new(),
        },
        stages: Some(stages),
        commits: Vec::new(),
        current_fields: None,
        current_scripts: None,
    }
}

/// Reconstructs only a verified version-6 snapshot, without consulting live Ticket state.
pub fn archived_detail(
    record: RecordColumns,
    project_id: &str,
    project_name: String,
    flow_id: aves::flow::FlowId,
    execution_id: aves::flow::FlowExecutionId,
) -> Option<TicketDetail> {
    if record.schema_version.as_deref() != Some("6") {
        return None;
    }
    let column = |name: &str| match record.columns.get(name)?.as_slice() {
        [Some(value)] if !record.column_errors.contains_key(name) => Some(value.as_str()),
        _ => None,
    };
    if column("schema_version")? != "6"
        || column("flow_id")? != flow_id.to_string()
        || column("execution_id")? != execution_id.to_string()
    {
        return None;
    }
    if column("project_id")? != project_id {
        return None;
    }
    let shape = serde_json::from_str(column("ticket_shape")?).ok()?;
    let (ticket, historical_rules) = super::archived::decode(&shape).ok()?;
    let stage_number: u32 = column("stage_number")?.parse().ok()?;
    if ticket.project_id.0 != project_id || ticket.id.0 != column("ticket_id")? {
        return None;
    }
    let entry = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage_number)?;
    if entry.child_flow_id != Some(flow_id) || entry.execution_id != Some(execution_id) {
        return None;
    }
    let capture = decode_capture(&record)?;
    let stages = ticket
        .entries
        .iter()
        .map(|entry| TicketStageDetail {
            stage_number: entry.stage_number,
            delegation_id: None,
            delegation_phase: None,
            review_available: None,
            placement_machine: None,
            known_base_commit: None,
            approval_behavior: None,
            flow_name: Some(entry.definition.step_name(entry.stage_number)),
            actor: None,
            session_id: None,
            session_state: None,
            controller: None,
            capabilities: None,
            landing: None,
            blocked_reason: None,
            merge_back_state: None,
            merge_back_attempt_id: None,
            merge_back_session_id: None,
            merge_back_automated_session_id: None,
            merge_back_destination: None,
            merge_back_destination_replaceable: false,
            merge_back_returned_commit: None,
            merge_back_refusal_reason: None,
            merge_back_fenced: false,
            captured: (entry.stage_number == stage_number).then(|| capture.clone()),
            receipts: stage_receipts(None, entry.execution_id),
        })
        .collect::<Vec<_>>();
    let gates = ticket
        .entries
        .iter()
        .map(|entry| match &entry.definition {
            SequenceDefinition::Stage { stage } => Some(GateReadView {
                rule: stage.gate.clone(),
                historical_rule: historical_rules
                    .get(&entry.stage_number)
                    .map(|rule| (*rule).to_owned()),
                state: None,
                history: Vec::new(),
                progress: None,
                rule_progress: Vec::new(),
                reviews: Vec::new(),
                reconciliation: None,
                flow_completed: false,
                flow_failed: false,
                approvable_now: false,
            }),
            SequenceDefinition::Publication { .. } => None,
        })
        .collect();
    Some(TicketDetail {
        archived: true,
        next_shape_revision: None,
        view: TicketReadView {
            history: None,
            ticket,
            project_name,
            gates,
            current_fact: CurrentFact {
                kind: CurrentFactKind::Closed,
                text: CurrentFactText::Archived,
                instruction_uncertain: false,
            },
            record: TicketRecordView {
                level: RecordDisplayLevel::Full,
                reason: None,
                shape: Some(shape),
                files: vec![record],
                commits: Vec::new(),
                scripts: None,
            },
            placements: Vec::new(),
        },
        stages: Some(stages),
        commits: Vec::new(),
        current_fields: None,
        current_scripts: None,
    })
}

fn blocked_reason(entry: &TicketEntry, landing: Option<&StageLandingState>) -> Option<LandingNote> {
    if entry.launch_failure == Some(LaunchFailure::LandingLost) {
        return Some(LandingNote::Lost);
    }
    if entry.handoff_pending() {
        return Some(LandingNote::HandoffPending);
    }
    match landing {
        // A phase run in the project folder never lands; there is nothing to wait for.
        Some(StageLandingState::NotLanded { .. }) if entry.definition.user_workspace() => None,
        Some(StageLandingState::NotLanded { reason }) => Some(
            reason
                .clone()
                .map(LandingNote::External)
                .unwrap_or(LandingNote::Required),
        ),
        _ if entry.launch_failure.is_some() => Some(LandingNote::LaunchFailed),
        _ => None,
    }
}

/// Load full detail without holding the Ticket actor across cross-domain calls.
pub(super) async fn detail(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    project: &dyn ProjectSudoService,
    ticket: Ticket,
) -> Result<TicketDetail, TicketError> {
    detail_with_revision(config_dir, context, gate, project, ticket, None).await
}

/// Load detail with the revision captured before its stage shape.
pub(super) async fn detail_with_revision(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    project: &dyn ProjectSudoService,
    ticket: Ticket,
    next_shape_revision: Option<i64>,
) -> Result<TicketDetail, TicketError> {
    let mut view = read(config_dir, context, gate, project, ticket).await?;
    super::arrangement::apply_stage_display_names(config_dir, &mut view.ticket).await?;
    let current_scripts = project
        .read_current_scripts(ReadCurrentScriptsInput {
            project_id: view.ticket.project_id.0.clone(),
        })
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .scripts;
    let mut commits = Vec::new();
    for id in &view.record.commits {
        let mut has_record = None;
        for entry in &view.ticket.entries {
            let effect_matches = entry.landed_commit() == Some(id.as_str());
            if let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id)
                && let Ok(output) = project
                    .read_landing_columns(ReadLandingColumnsInput { flow_id, execution_id })
                    .await
            {
                let work_matches = output
                    .columns
                    .as_ref()
                    .and_then(|columns| columns.columns.get("work_state_id"))
                    .and_then(|values| values.first())
                    .and_then(Option::as_ref)
                    .is_some_and(|work| work == id);
                if effect_matches || work_matches {
                    has_record = Some(output.columns.is_some());
                }
            }
        }
        commits.push(TicketCommitDetail {
            id: id.clone(),
            has_record,
        });
    }
    if !matches!(view.record.level, RecordDisplayLevel::Full) {
        return Ok(TicketDetail {
            archived: false,
            next_shape_revision,
            view,
            stages: None,
            commits,
            current_fields: None,
            current_scripts,
        });
    }
    let definitions = dispatch_list_project_slot_definitions(
        context,
        ListProjectSlotDefinitionsInput {
            project_id: view.ticket.project_id.0.clone(),
        },
    )
    .await
    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
    .definitions;
    let values = super::capture::capture(config_dir, &view.ticket.id).await?;
    let fields = super::values::canvas_fields(&definitions, values)?
        .into_iter()
        .map(|slot| TicketField {
            name: slot.name,
            schema: slot.schema,
            value: slot.value,
        })
        .collect();
    let sessions = SessionStore {
        config_dir: config_dir.to_path_buf(),
    };
    let mut stages = Vec::new();
    let outcomes = if view
        .ticket
        .entries
        .iter()
        .any(|entry| entry.execution_id.is_some())
    {
        dispatch_list_outcomes(
            context,
            ListOutcomesInput {
                ticket_id: view.ticket.id.clone(),
            },
        )
        .await
        .ok()
        .map(|output| output.operations)
    } else {
        None
    };
    for (index, entry) in view.ticket.entries.iter().enumerate() {
        let source = entry.definition.child();
        let flow_name = Some(match source {
            ChildSource::Pinned { definition, .. } => definition.name.clone(),
            _ => entry.definition.step_name(entry.stage_number),
        });
        let actor = match source {
            ChildSource::Agent { config } => Some(config.agent.clone()),
            ChildSource::Interactive { config } => Some(config.provider.clone()),
            ChildSource::Referenced { .. } | ChildSource::Pinned { .. } => None,
        };
        let controller = match entry.session_id {
            Some(id) => Some(sessions.session_driver(id).await?),
            None => None,
        };
        let landing = match (entry.child_flow_id, entry.execution_id) {
            (Some(flow_id), Some(execution_id)) => Some(
                match project
                    .read_stage_landing(ReadStageLandingInput { flow_id, execution_id })
                    .await
                    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
                    .state
                {
                    ProjectLandingState::Landed { landing } => StageLandingState::Landed {
                        record_location: landing.record_location,
                        has_work: landing.work.is_some(),
                        work_commit: landing.work.map(|work| work.state),
                    },
                    ProjectLandingState::NotLanded { reason } => StageLandingState::NotLanded { reason },
                    ProjectLandingState::Unavailable => StageLandingState::Unavailable,
                },
            ),
            _ => None,
        };
        let captured = match (entry.child_flow_id, entry.execution_id) {
            (Some(flow_id), Some(execution_id)) => project
                .read_landing_columns(ReadLandingColumnsInput { flow_id, execution_id })
                .await
                .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
                .columns
                .as_ref()
                .and_then(decode_capture),
            _ => None,
        };
        let landing_block = if entry.status == EntryStatus::Running
            && !view
                .gates
                .get(index)
                .and_then(Option::as_ref)
                .is_some_and(|gate| gate.flow_completed)
        {
            None
        } else {
            landing.as_ref()
        };
        let blocked_reason = blocked_reason(entry, landing_block);
        let approval_behavior = if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
            Some(super::approve::approval_behavior(config_dir, &view.ticket.id, entry.stage_number).await?)
        } else {
            None
        };
        let (placement_machine, known_base_commit) =
            super::placement::read_placement(config_dir, &view.ticket.id, entry.stage_number).await?;
        let delegation_id = super::reconcile::stage_delegation(config_dir, &view.ticket, entry.stage_number).await?;
        let delegation_phase = match delegation_id {
            Some(id) => crate::project::delegation::read(config_dir, id)
                .await
                .map_err(|_| TicketError::LaunchAmbiguous)?
                .map(|record| record.phase),
            None => None,
        };
        let review_available = match delegation_id {
            Some(id) => Some(
                project
                    .read_delegation_review(ReadDelegationReviewInput { delegation_id: id })
                    .await
                    .map(|output| output.available)
                    .unwrap_or(false),
            ),
            None => None,
        };
        let merge_back = read_merge_back_facts(config_dir, &view.ticket.id, entry).await?;
        stages.push(TicketStageDetail {
            stage_number: entry.stage_number,
            delegation_id,
            delegation_phase,
            review_available,
            placement_machine,
            known_base_commit,
            approval_behavior,
            flow_name,
            actor,
            session_id: entry.session_id,
            session_state: entry.session_state,
            controller,
            capabilities: None,
            landing,
            blocked_reason,
            merge_back_state: merge_back.state,
            merge_back_attempt_id: merge_back.attempt_id,
            merge_back_session_id: merge_back.session_id,
            merge_back_automated_session_id: merge_back.automated_session_id,
            merge_back_destination: merge_back.destination,
            merge_back_destination_replaceable: merge_back.replaceable,
            merge_back_returned_commit: merge_back.returned_commit,
            merge_back_refusal_reason: merge_back.refusal_reason,
            merge_back_fenced: merge_back.fenced,
            captured,
            receipts: stage_receipts(outcomes.as_deref(), entry.execution_id),
        });
    }
    Ok(TicketDetail {
        archived: false,
        next_shape_revision,
        view,
        stages: Some(stages),
        commits,
        current_fields: Some(fields),
        current_scripts,
    })
}

/// Compose cross-domain data outside the Ticket actor so Project may call it back.
pub(super) async fn read(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    project: &dyn ProjectSudoService,
    ticket: Ticket,
) -> Result<TicketReadView, TicketError> {
    let project_name = dispatch_get_project(
        context,
        GetProjectInput {
            project_id: ticket.project_id.0.clone(),
        },
    )
    .await
    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
    .project
    .name;
    if let Some(history) = super::history_import::read(config_dir, &ticket.id).await? {
        return Ok(TicketReadView {
            ticket,
            history: Some(history),
            project_name,
            gates: Vec::new(),
            current_fact: CurrentFact {
                kind: CurrentFactKind::Closed,
                text: CurrentFactText::Closed,
                instruction_uncertain: false,
            },
            record: TicketRecordView {
                level: RecordDisplayLevel::GitOnly,
                reason: None,
                shape: None,
                files: Vec::new(),
                commits: Vec::new(),
                scripts: None,
            },
            placements: Vec::new(),
        });
    }
    // The record, every phase's gate facts and the placements are independent reads; run them together.
    let (record, gates, placements) = try_join3(
        record_levels::read(config_dir, project, ticket.clone()),
        try_join_all(
            ticket
                .entries
                .iter()
                .map(|entry| gate_view(config_dir, context, gate, &ticket, entry)),
        ),
        try_join_all(ticket.entries.iter().map(|entry| async {
            let (machine, known_base_commit) =
                super::placement::read_placement(config_dir, &ticket.id, entry.stage_number).await?;
            Ok::<_, TicketError>(StagePlacementView {
                stage_number: entry.stage_number,
                machine,
                known_base_commit,
                takeoff: read_takeoff(config_dir, &ticket.id, entry.stage_number).await?,
            })
        })),
    )
    .await?;
    let mut current_fact = fact(&ticket, &gates);
    if let Some(session_id) = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == ticket.current_stage)
        .and_then(|entry| entry.session_id)
    {
        if super::interactive_node::interactive_instruction_state(config_dir, session_id).await?
            == Some(InstructionState::Unknown)
        {
            current_fact.instruction_uncertain = true;
        }
        // A dropped session is the user's move while the phase is otherwise just working.
        if current_fact.text == CurrentFactText::Working
            && super::interactive_node::interactive_session_failed(config_dir, session_id).await?
        {
            current_fact.kind = CurrentFactKind::DecisionDue;
            current_fact.text = CurrentFactText::SessionDisconnected;
        }
    }
    Ok(TicketReadView {
        history: None,
        ticket,
        project_name,
        gates,
        current_fact,
        record,
        placements,
    })
}

/// One phase's gate facts: its decisions, run completion, progress and reviews.
async fn gate_view(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    ticket: &Ticket,
    entry: &TicketEntry,
) -> Result<Option<GateReadView>, TicketError> {
    let SequenceDefinition::Stage { stage } = &entry.definition else {
        return Ok(None);
    };
    let history = gate
        .list_decisions(ListDecisionsInput {
            ticket_id: ticket.id.0.clone(),
            stage_number: entry.stage_number,
        })
        .await?
        .decisions;
    let completion = match (entry.child_flow_id, entry.execution_id) {
        (Some(flow), Some(execution)) => super::completion::flow_completion(config_dir, execution)
            .await?
            .filter(|completion| completion.flow_id == flow),
        _ => None,
    };
    let flow_completed = completion.is_some();
    let flow_failed = completion.is_some_and(|completion| {
        matches!(
            completion.status,
            FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted
        )
    });
    let approvable_now = match entry.execution_id {
        Some(execution) => {
            super::approve::interactive_approvable(config_dir, ticket, entry.stage_number, execution).await?
        }
        None => false,
    };
    let progress = dispatch_read_gate_progress(
        context,
        ReadGateProgressInput {
            ticket_id: ticket.id.0.clone(),
            stage_number: entry.stage_number,
        },
    )
    .await
    .ok()
    .and_then(|output| output.progress)
    .filter(|progress| {
        let StageRunBasis::Execution { flow_id, execution_id } = progress.run;
        entry.child_flow_id == Some(flow_id) && entry.execution_id == Some(execution_id)
    });
    let state = progress
        .as_ref()
        .map(|progress| progress.evaluation)
        .or_else(|| entry.sequence_state.as_ref().map(|state| state.gate));
    let rule_progress = progress
        .as_ref()
        .map(|progress| {
            progress
                .rules
                .iter()
                .map(|rule| {
                    let remaining_possible = rule.yes.saturating_add(rule.undecided);
                    RuleProgressView {
                        role_id: rule.role_id.clone(),
                        remaining_possible,
                        unattainable: progress.evaluation != GateEvaluation::Open
                            && progress.opening.is_none()
                            && remaining_possible < u64::from(rule.required_approvals),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let (reviews, reconciliation) = match entry.execution_id {
        Some(execution) => {
            super::review::read_status(config_dir, &ticket.id, entry.stage_number, execution, progress.as_ref()).await?
        }
        None => (Vec::new(), None),
    };
    Ok(Some(GateReadView {
        rule: stage.gate.clone(),
        historical_rule: None,
        state,
        history,
        progress,
        rule_progress,
        reviews,
        reconciliation,
        flow_completed,
        flow_failed,
        approvable_now,
    }))
}

fn fact(ticket: &Ticket, gates: &[Option<GateReadView>]) -> CurrentFact {
    // Unapproved workspace setup is the user's move, not a failure.
    if ticket.setup_approval_due() {
        return CurrentFact {
            kind: CurrentFactKind::DecisionDue,
            text: CurrentFactText::SetupApproval,
            instruction_uncertain: false,
        };
    }
    let failure = ticket
        .entries
        .iter()
        .find(|entry| has_failure(entry))
        .map(failure_fact)
        .or_else(|| {
            gates
                .iter()
                .flatten()
                .any(GateReadView::unresolved_flow_failure)
                .then_some(CurrentFactText::WorkFailed)
        });
    let current = ticket
        .entries
        .iter()
        .position(|entry| entry.stage_number == ticket.current_stage);
    let (kind, text) = if let Some(text) = failure {
        (CurrentFactKind::Failure, text)
    } else if matches!(ticket.state, super::types::TicketState::Closed { .. }) {
        (CurrentFactKind::Closed, CurrentFactText::Closed)
    } else if matches!(ticket.state, super::types::TicketState::Cancelling { .. }) {
        (CurrentFactKind::Waiting, CurrentFactText::Cancelling)
    } else if let Some(index) = current {
        let entry = &ticket.entries[index];
        let gate = gates.get(index).and_then(Option::as_ref);
        if gate.is_some_and(|gate| {
            gate.history
                .last()
                .is_some_and(|decision| decision.kind == DecisionKind::Decline)
        }) {
            (CurrentFactKind::Waiting, CurrentFactText::Settling)
        } else if gate.is_some_and(|gate| gate.state == Some(GateEvaluation::Blocked)) {
            (CurrentFactKind::DecisionDue, CurrentFactText::ReviewBlocked)
        } else if gate.is_some_and(|gate| {
            gate.state == Some(GateEvaluation::WaitingForApproval)
                && matches!(gate.rule, GatePolicySelection::Quorum { .. })
        }) {
            // A quorum that can still pass waits on its reviewers, not on the user.
            (CurrentFactKind::Waiting, CurrentFactText::WaitingForReviewers)
        } else if gate.is_some_and(|gate| gate.state == Some(GateEvaluation::WaitingForApproval)) {
            (CurrentFactKind::DecisionDue, CurrentFactText::Approval)
        } else if entry.status == EntryStatus::Running && !gate.is_some_and(|gate| gate.flow_completed) {
            (CurrentFactKind::ActiveWork, CurrentFactText::Working)
        } else {
            (CurrentFactKind::Waiting, CurrentFactText::Waiting)
        }
    } else {
        (CurrentFactKind::Waiting, CurrentFactText::Waiting)
    };
    CurrentFact {
        kind,
        text,
        instruction_uncertain: false,
    }
}

/// One sentence per failure kind, so a lost landing, a phase that won't start and a pending landing differ.
fn failure_fact(entry: &TicketEntry) -> CurrentFactText {
    if entry.launch_failure == Some(LaunchFailure::LandingLost) {
        CurrentFactText::LandingLost
    } else if entry.launch_failure.is_some() || entry.status == EntryStatus::LaunchFailed {
        CurrentFactText::LaunchFailed
    } else {
        CurrentFactText::LandingPending
    }
}

fn has_failure(entry: &TicketEntry) -> bool {
    if entry.launch_failure.is_some() || entry.status == EntryStatus::LaunchFailed {
        return true;
    }
    // A phase run in the project folder never lands, so its missing landing is not a failure.
    if entry.definition.user_workspace() {
        return false;
    }
    entry.handoff_pending()
        || entry.sequence_state.as_ref().is_some_and(|state| {
            state.gate == GateEvaluation::Open && matches!(state.landing, StageLandingState::NotLanded { .. })
        })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use aves::flow::{FlowExecutionId, FlowId};
    use uuid::Uuid;

    use super::super::types::LandingNote;
    use super::{GateReadView, archived_detail, blocked_reason, decode_recorded_scripts, has_failure};
    use crate::gate::{GateEvaluation, GatePolicySelection};
    use crate::project::{CapturedCanvasScripts, RecordColumnError, RecordColumns};
    use crate::ticket::types::{
        ChildSource, EntryStatus, SequenceDefinition, SequenceState, StageLandingState, TicketEntry,
    };

    #[test]
    fn opening_the_gate_resolves_the_phase_failure_without_rewriting_the_run() {
        let mut gate = GateReadView {
            rule: GatePolicySelection::UserOpen,
            historical_rule: None,
            state: Some(GateEvaluation::WaitingForApproval),
            history: Vec::new(),
            progress: None,
            rule_progress: Vec::new(),
            reviews: Vec::new(),
            reconciliation: None,
            flow_completed: true,
            flow_failed: true,
            approvable_now: true,
        };
        assert!(gate.unresolved_flow_failure());
        gate.state = Some(GateEvaluation::Open);
        assert!(!gate.unresolved_flow_failure());
        assert!(gate.flow_failed);
    }

    #[test]
    fn receipt_projection_distinguishes_empty_unavailable_and_matching_execution() {
        let execution = FlowExecutionId(Uuid::new_v4());
        let other = FlowExecutionId(Uuid::new_v4());
        let no_execution = super::stage_receipts(None, None);
        assert_eq!(no_execution.status, super::StageReceiptsStatus::Available);
        assert!(no_execution.operations.is_empty());
        let unavailable = super::stage_receipts(None, Some(execution));
        assert_eq!(unavailable.status, super::StageReceiptsStatus::Unavailable);
        assert!(unavailable.operations.is_empty());
        let empty = super::stage_receipts(Some(&[]), Some(execution));
        assert_eq!(empty.status, super::StageReceiptsStatus::Available);
        assert!(empty.operations.is_empty());
        let record = |id| {
            serde_json::from_value::<crate::publishing::OperationRecord>(serde_json::json!({
            "id": Uuid::new_v4(), "flow_id": FlowId(Uuid::new_v4()), "flow_node_id": "push",
            "flow_execution_id": id, "project_id": null, "ticket_id": null,
            "provider": "git", "destination": "origin", "status": "succeeded",
            "result": {"items": [{"item": "refs/heads/main", "category": "already_current", "object_id": "abc", "summary": null}]},
            "started_at": 1, "finished_at": 2
        })).unwrap()
        };
        let projected = super::stage_receipts(Some(&[record(other), record(execution)]), Some(execution));
        assert_eq!(projected.status, super::StageReceiptsStatus::Available);
        assert_eq!(projected.operations.len(), 1);
        let operation = &projected.operations[0];
        assert_eq!(operation.provider, "git");
        assert_eq!(operation.destination, "origin");
        assert_eq!(
            serde_json::to_value(operation).unwrap()["items"][0]["category"],
            "already_current"
        );
    }

    fn stage_entry(landing: StageLandingState, handoff_pending: bool) -> TicketEntry {
        TicketEntry {
            stage_number: 1,
            definition: SequenceDefinition::Publication {
                child: Box::new(ChildSource::Referenced {
                    flow_id: FlowId(Uuid::nil()),
                }),
                name: None,
            },
            status: EntryStatus::Finished {
                outcome: crate::ticket::types::FinishedStage::Completed,
            },
            child_flow_id: None,
            execution_id: None,
            session_id: None,
            session_state: None,
            launch_failure: None,
            sequence_state: Some(SequenceState {
                landing,
                gate: GateEvaluation::Open,
                handoff_pending,
            }),
            reopen_reason: None,
        }
    }

    #[test]
    fn unconfirmed_landing_handoff_is_visible_as_pending_and_failing() {
        let entry = stage_entry(StageLandingState::Unavailable, true);
        assert_eq!(
            blocked_reason(&entry, Some(&StageLandingState::Unavailable)),
            Some(LandingNote::HandoffPending)
        );
        assert!(has_failure(&entry));
    }

    #[test]
    fn delegation_detail_fields_round_trip_and_default_for_older_records() {
        let old = serde_json::json!({"stage_number":1,"approval_behavior":null,"flow_name":null,"actor":null,"session_id":null,"session_state":null,"controller":null,"capabilities":null,"landing":null,"blocked_reason":null,"captured":null});
        let mut stage: super::TicketStageDetail = serde_json::from_value(old).unwrap();
        assert!(stage.delegation_id.is_none());
        assert!(stage.delegation_phase.is_none());
        assert!(stage.review_available.is_none());
        let id = Uuid::new_v4();
        stage.delegation_id = Some(id);
        stage.delegation_phase = Some(crate::project::delegation::DelegationPhase::Running);
        stage.review_available = Some(false);
        let restored: super::TicketStageDetail = serde_json::from_value(serde_json::to_value(stage).unwrap()).unwrap();
        assert_eq!(restored.delegation_id, Some(id));
        assert_eq!(
            restored.delegation_phase,
            Some(crate::project::delegation::DelegationPhase::Running)
        );
        assert_eq!(restored.review_available, Some(false));
    }

    #[test]
    fn confirmed_landing_shows_its_commit_and_no_blocker() {
        let landed = StageLandingState::Landed {
            record_location: "record".to_owned(),
            has_work: true,
            work_commit: Some("commit-1".to_owned()),
        };
        let entry = stage_entry(landed.clone(), false);
        assert_eq!(entry.landed_commit(), Some("commit-1"));
        assert!(!entry.handoff_pending());
        assert_eq!(blocked_reason(&entry, Some(&landed)), None);
        assert!(!has_failure(&entry));
    }

    #[test]
    fn not_landed_stage_keeps_its_landing_reason() {
        let not_landed = StageLandingState::NotLanded { reason: None };
        let entry = stage_entry(not_landed.clone(), false);
        assert_eq!(entry.landed_commit(), None);
        assert!(has_failure(&entry));
        assert!(blocked_reason(&entry, Some(&not_landed)).is_some());
    }

    #[test]
    fn project_folder_stage_without_a_landing_is_not_a_failure() {
        let mut entry = stage_entry(StageLandingState::NotLanded { reason: None }, false);
        entry.definition = SequenceDefinition::Stage {
            stage: Box::new(crate::ticket::types::StageDefinition {
                name: None,
                child: ChildSource::Referenced {
                    flow_id: FlowId(Uuid::nil()),
                },
                gate: crate::gate::GatePolicySelection::UserOpen,
                task: Default::default(),
                workspace: crate::ticket::types::StageWorkspace::User,
                workbook: None,
                global_workbooks: Vec::new(),
                review_schema_id: None,
                merge_back: None,
                commit_preparation: None,
            }),
        };
        assert!(!has_failure(&entry));
    }

    #[test]
    fn raw_record_preserves_known_no_script_and_rejects_unreadable_capture() {
        let mut record = RecordColumns {
            schema_version: Some("5".into()),
            columns: BTreeMap::from([
                ("capture_status".into(), vec![Some("captured".into())]),
                ("canvas_scripts".into(), vec![None]),
            ]),
            column_types: BTreeMap::new(),
            column_errors: BTreeMap::new(),
        };
        assert!(matches!(decode_recorded_scripts(&record), Some(None)));
        record
            .column_errors
            .insert("canvas_scripts".into(), RecordColumnError::Unsupported);
        assert!(decode_recorded_scripts(&record).is_none());
    }

    fn capture_record(scripts: &str) -> RecordColumns {
        RecordColumns {
            schema_version: Some("5".into()),
            columns: BTreeMap::from([
                ("capture_status".into(), vec![Some("captured".into())]),
                ("canvas_scripts".into(), vec![Some(scripts.into())]),
            ]),
            column_types: BTreeMap::new(),
            column_errors: BTreeMap::new(),
        }
    }

    #[test]
    fn archive_hydrates_only_matching_version_six_snapshot_and_keeps_null_script() {
        let flow = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        let ticket = serde_json::json!({
            "id": "ticket-1", "projectId": "project-1", "title": "Frozen title",
            "state": "active", "currentStage": 1, "entries": [{
                "stageNumber": 1,
                "definition": {"stage": {"stage": {"child": {"referenced": {"flow_id": flow}}, "gate": "flowCompletes", "permissionSetIds": []}}},
                "status": "running", "childFlowId": flow, "executionId": execution, "sessionId": null
            }]
        });
        let mut columns = BTreeMap::new();
        for (name, value) in [
            ("schema_version", "6".to_owned()),
            ("flow_id", flow.to_string()),
            ("execution_id", execution.to_string()),
            ("project_id", "project-1".to_owned()),
            ("ticket_id", "ticket-1".to_owned()),
            ("stage_number", "1".to_owned()),
            ("ticket_shape", ticket.to_string()),
            ("capture_status", "captured".to_owned()),
            ("slot_schemas", "{}".to_owned()),
            ("ticket_values", "{}".to_owned()),
        ] {
            columns.insert(name.to_owned(), vec![Some(value)]);
        }
        columns.insert("canvas_scripts".into(), vec![None]);
        let mut record = RecordColumns {
            schema_version: Some("6".into()),
            columns,
            column_types: BTreeMap::new(),
            column_errors: BTreeMap::new(),
        };
        let detail = archived_detail(record.clone(), "project-1", "Project".into(), flow, execution).unwrap();
        assert!(detail.archived);
        assert_eq!(detail.view.ticket.title, "Frozen title");
        assert!(matches!(
            detail.canvas_scripts(None),
            super::TicketCanvasScripts::Captured(None)
        ));
        let missing = crate::project::canvas::CanvasSelection {
            stage_number: 2,
            kind: crate::project::canvas::CanvasSelectionKind::Flow,
        };
        assert!(matches!(
            detail.canvas_scripts(Some(&missing)),
            super::TicketCanvasScripts::Unavailable
        ));
        assert!(archived_detail(record.clone(), "other", "Other".into(), flow, execution).is_none());
        record.schema_version = Some("5".into());
        assert!(archived_detail(record, "project-1", "Project".into(), flow, execution).is_none());
    }

    #[test]
    fn recorded_captures_decode_under_their_own_version() {
        let tab = serde_json::json!({"page": "canvas([])", "flyover": null});
        let v2 = serde_json::json!({
            "version": 2, "flows": tab, "river": tab, "context": tab, "terrain": tab,
            "projectFlyover": "canvas([])"
        })
        .to_string();
        let Some(Some(CapturedCanvasScripts::V2(archived))) = decode_recorded_scripts(&capture_record(&v2)) else {
            panic!("archived v2 capture must decode as v2");
        };
        assert_eq!(archived.version, 2);
        assert_eq!(archived.terrain.page, "canvas([])");
        assert_eq!(archived.project_flyover.as_deref(), Some("canvas([])"));

        let v3 = serde_json::json!({
            "version": 3, "flows": tab, "river": tab, "context": tab
        })
        .to_string();
        assert!(matches!(
            decode_recorded_scripts(&capture_record(&v3)),
            Some(Some(CapturedCanvasScripts::V3(scripts))) if scripts.version == 3
        ));
    }

    #[test]
    fn unsupported_recorded_versions_stay_unreadable() {
        let tab = serde_json::json!({"page": "canvas([])", "flyover": null});
        for version in [0, 1, 5] {
            let text = serde_json::json!({
                "version": version, "flows": tab, "river": tab, "context": tab
            })
            .to_string();
            assert!(decode_recorded_scripts(&capture_record(&text)).is_none());
        }
    }
}
