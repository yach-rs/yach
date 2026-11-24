use aves::machine::MachineStatus;
use serde::{Deserialize, Serialize};

use crate::enclave::RootStatus;
use crate::gate::{ApprovalBasis, DecisionKind, DecisionSigner};
use crate::project::RecordColumns;
use crate::project::{ProjectDirtyCount, ProjectGitHistory, ProjectRefComparison, ProjectTaskView};
use crate::ticket::{StageReceipts, TicketReadView};

/// A declared ownership area; no user identity is inferred from its owners.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasOwnershipArea {
    pub pattern: String,
    pub owners: Vec<String>,
    pub user_matches: Option<bool>,
}

/// Availability of the project's ownership declarations.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectCanvasOwnershipStatus {
    Missing,
    ReadFailed,
    Present,
}

/// A document from the configured vault, which is not filtered by project.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasDocument {
    pub backend_id: String,
    pub path: String,
    pub title: String,
    pub tags: Vec<String>,
    pub updated_at: Option<String>,
}

/// Bounded, vault-wide Knowledge results.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasKnowledge {
    pub documents: Vec<ProjectCanvasDocument>,
    pub possibly_truncated: bool,
    #[serde(default)]
    pub status: ProjectCanvasKnowledgeStatus,
    #[serde(default)]
    pub error_kind: Option<ProjectCanvasKnowledgeErrorKind>,
}

/// Whether the vault-wide list was read successfully.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectCanvasKnowledgeStatus {
    Available,
    #[default]
    Unavailable,
}

/// Failure category without exposing service error details.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectCanvasKnowledgeErrorKind {
    OperationUnavailable,
    Dispatch,
    InvalidResponse,
}

/// Readiness evidence, without implying that deferred capabilities are configured.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectCanvasAvailability {
    Available,
    Invalid,
    NotChosen,
    Unavailable,
}

/// Publishing configuration facts, not proof of network authentication.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasPusher {
    pub name: String,
    pub provider: String,
    pub credential: ProjectCanvasCredentialState,
    pub granted: Option<bool>,
    pub origin_matches: Option<bool>,
    pub unavailable: Option<ProjectCanvasPusherUnavailable>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectCanvasCredentialState {
    NotRequired,
    Missing,
    Present,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectCanvasPusherUnavailable {
    SharingNotEnabled,
}

/// A failed or inconsistent Publishing read is distinct from an empty inventory.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasPushers {
    pub status: ProjectCanvasAvailability,
    pub profiles: Vec<ProjectCanvasPusher>,
}

/// Project checks on this machine; publishing is not required for local work.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasReadiness {
    pub project_root: ProjectCanvasAvailability,
    pub comparison_base: ProjectCanvasAvailability,
    pub machine: ProjectCanvasAvailability,
    pub network: ProjectCanvasAvailability,
    pub pusher: ProjectCanvasAvailability,
    pub pushers: ProjectCanvasPushers,
}

/// A controlled identity; absent user data is not fabricated.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasActors {
    pub user: Option<ProjectCanvasUser>,
    pub sonya: Option<ProjectCanvasAgent>,
    pub pushers: ProjectCanvasAvailability,
    pub pusher_profiles: ProjectCanvasPushers,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasUser {
    pub display_name: Option<String>,
    pub avatar_letter: Option<String>,
    pub identity_collected: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasAgent {
    pub id: String,
    pub name: String,
}

/// Comparison for a stage ref actually recorded by Ticket.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasTicketRef {
    pub ticket_id: String,
    pub stage_number: u32,
    pub ref_name: String,
    pub comparison: Option<ProjectRefComparison>,
}

/// An admitted machine; admission does not establish current reachability.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasPeer {
    pub machine_key: String,
    pub liveness: ProjectCanvasAvailability,
}

/// A stage's explicit machine, or the ticket's local default when absent.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasStagePlacement {
    pub ticket_id: String,
    pub stage_number: u32,
    pub machine_key: Option<String>,
    pub known_base_commit: Option<String>,
}

/// Delivery evidence currently available from project readiness.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasDelivery {
    pub network: ProjectCanvasAvailability,
    pub pusher: ProjectCanvasAvailability,
}

/// Project facts assembled outside the Project actor for one canvas evaluation.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCanvasContext {
    pub project_id: String,
    pub project_name: String,
    pub tickets: Vec<TicketReadView>,
    pub tasks: Vec<ProjectTaskView>,
    pub history: ProjectGitHistory,
    pub user_copy: ProjectRefComparison,
    pub dirty_count: ProjectDirtyCount,
    pub fields: std::collections::BTreeMap<String, serde_json::Value>,
    pub knowledge: ProjectCanvasKnowledge,
    pub ownership: Vec<ProjectCanvasOwnershipArea>,
    pub ownership_status: ProjectCanvasOwnershipStatus,
    pub readiness: ProjectCanvasReadiness,
    /// Public machine status read for this evaluation; `None` when the read failed.
    pub machine_status: Option<MachineStatus>,
    /// Root custody state read for this evaluation; `None` when the enclave is absent or the read failed.
    pub root_status: Option<RootStatus>,
    /// None means the Machine read failed, not that no peers are admitted.
    #[serde(default)]
    pub peers: Option<Vec<ProjectCanvasPeer>>,
    /// None means at least one ticket's placement facts could not be read.
    #[serde(default)]
    pub stage_placements: Option<Vec<ProjectCanvasStagePlacement>>,
    #[serde(default)]
    pub delivery: Option<ProjectCanvasDelivery>,
    /// Only the user's root public key; root custody is separately reported by root_status.
    #[serde(default)]
    pub known_user_key: Option<[u8; 32]>,
    pub actors: ProjectCanvasActors,
    pub ticket_refs: Vec<ProjectCanvasTicketRef>,
    pub ticket_refs_truncated: bool,
}

impl ProjectCanvasContext {
    /// Convert only this project context; ticket canvas built-ins remain independent.
    pub(crate) fn to_rhai(&self) -> Result<rhai::Dynamic, serde_json::Error> {
        serde_json::to_value(self).map(|value| json_to_dynamic(&value))
    }
}

/// Exact visual context supplied by the target surface.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasSurface {
    Page,
    Flyover,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasDisplayLevel {
    Full,
    Raw,
    GitOnly,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasController {
    Yach,
    Harness,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasStageStatus {
    Upcoming,
    Running,
    Finished,
    Waiting,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasGateState {
    WaitingForWork,
    WaitingForApproval,
    Blocked,
    Open,
    Overridden,
    Declined,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasLanding {
    Landed,
    LandedWithoutWork,
    NotLanded,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasSelectionKind {
    Flow,
    Gate,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasSelection {
    pub stage_number: usize,
    pub kind: CanvasSelectionKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasGate {
    pub rule: String,
    pub state: Option<CanvasGateState>,
    pub history: Vec<CanvasDecision>,
    #[serde(default)]
    pub policy: Option<String>,
    #[serde(default)]
    pub rules: Vec<CanvasRule>,
    #[serde(default)]
    pub votes: Vec<CanvasVote>,
    #[serde(default)]
    pub reviews: Vec<CanvasReview>,
    #[serde(default)]
    pub reconciliation: Option<String>,
    #[serde(default)]
    pub overridden: bool,
    #[serde(default)]
    pub opening_basis: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanvasRule {
    pub role_id: String,
    pub required: u32,
    pub eligible: u64,
    pub yes: u64,
    pub remaining_possible: u64,
    pub unattainable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanvasVote {
    pub vote_id: String,
    pub identity_kind: String,
    pub agent_provider: Option<String>,
    pub agent_name: Option<String>,
    pub decision: String,
    pub reason: Option<String>,
    pub discuss_session_id: Option<String>,
    pub node_execution_id: Option<String>,
    pub recorded_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanvasReview {
    pub purpose: String,
    pub member_key: String,
    pub status: String,
    pub latest_decision: Option<String>,
}

/// A durable decision, independent of its translated display label.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasDecision {
    pub id: String,
    pub kind: DecisionKind,
    pub signer: DecisionSigner,
    pub recorded_at: i64,
    pub basis: Option<ApprovalBasis>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasStage {
    pub stage_number: u32,
    pub flow_name: Option<String>,
    pub status: CanvasStageStatus,
    pub actor: Option<String>,
    pub controller: Option<CanvasController>,
    pub capabilities: Option<Vec<String>>,
    pub session_id: Option<String>,
    pub landing: Option<CanvasLanding>,
    pub blocked_reason: Option<crate::ticket::LandingNote>,
    pub gate: Option<CanvasGate>,
    pub receipts: StageReceipts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasCommit {
    pub id: String,
    pub summary: Option<String>,
    pub has_record: Option<bool>,
}

/// One supplied ticket slot, including the schema used to validate its current value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasSlotValue {
    pub name: String,
    pub schema: serde_json::Value,
    pub value: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasSession {
    pub session_id: String,
    pub controller: CanvasController,
}

/// Typed ticket facts and actual/default slot values for one evaluation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasTicket {
    pub title: Option<String>,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub stages: Option<Vec<CanvasStage>>,
    pub selected: Option<CanvasSelection>,
    pub surface: CanvasSurface,
    pub width: f64,
    pub commits: Option<Vec<CanvasCommit>>,
    pub display_level: CanvasDisplayLevel,
    pub fields: Option<Vec<CanvasSlotValue>>,
    pub raw_files: Option<Vec<RecordColumns>>,
    pub session: Option<CanvasSession>,
}

/// Explicit input to checking or rendering; fields are already selected by the caller.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasBuiltins {
    pub ticket: CanvasTicket,
    #[serde(default)]
    pub project: Option<ProjectCanvasContext>,
    #[serde(default)]
    pub project_only: bool,
}

impl CanvasBuiltins {
    /// Project rendering supplies no ticket facts.
    pub fn for_project(project: ProjectCanvasContext, surface: CanvasSurface, width: f64) -> Self {
        Self {
            project: Some(project),
            project_only: true,
            ticket: CanvasTicket {
                title: None,
                project_id: None,
                project_name: None,
                stages: None,
                selected: None,
                surface,
                width,
                commits: None,
                display_level: CanvasDisplayLevel::Full,
                fields: None,
                raw_files: None,
                session: None,
            },
        }
    }
    /// Declared empty representative facts, not a promise about arbitrary ticket inputs.
    pub fn representative() -> Self {
        Self {
            project: None,
            project_only: false,
            ticket: CanvasTicket {
                title: Some(String::new()),
                project_id: Some(String::new()),
                project_name: Some(String::new()),
                stages: Some(Vec::new()),
                selected: None,
                surface: CanvasSurface::Page,
                width: 1024.0,
                commits: Some(Vec::new()),
                display_level: CanvasDisplayLevel::Full,
                fields: Some(Vec::new()),
                raw_files: None,
                session: None,
            },
        }
    }

    pub(super) fn to_rhai(&self) -> rhai::Dynamic {
        let ticket = &self.ticket;
        let mut root = rhai::Map::new();
        if let Some(value) = &ticket.title {
            root.insert("title".into(), value.clone().into());
        }
        if let Some(value) = &ticket.project_id {
            root.insert("project_id".into(), value.clone().into());
        }
        if let Some(value) = &ticket.project_name {
            root.insert("project_name".into(), value.clone().into());
        }
        if let Some(stages) = &ticket.stages {
            root.insert(
                "stages".into(),
                stages.iter().map(stage_map).collect::<rhai::Array>().into(),
            );
        }
        root.insert(
            "selected".into(),
            ticket
                .selected
                .as_ref()
                .map(selection_map)
                .map(rhai::Dynamic::from)
                .unwrap_or(rhai::Dynamic::UNIT),
        );
        root.insert(
            "surface".into(),
            match ticket.surface {
                CanvasSurface::Page => "page",
                CanvasSurface::Flyover => "flyover",
            }
            .into(),
        );
        root.insert("width".into(), ticket.width.into());
        if let Some(commits) = &ticket.commits {
            root.insert(
                "commits".into(),
                commits
                    .iter()
                    .map(commit_map)
                    .collect::<rhai::Array>()
                    .into(),
            );
        }
        root.insert(
            "display_level".into(),
            match ticket.display_level {
                CanvasDisplayLevel::Full => "full",
                CanvasDisplayLevel::Raw => "raw",
                CanvasDisplayLevel::GitOnly => "git_only",
            }
            .into(),
        );
        if let Some(fields) = &ticket.fields {
            root.insert(
                "fields".into(),
                fields
                    .iter()
                    .map(|slot| (slot.name.clone().into(), json_to_dynamic(&slot.value)))
                    .collect::<rhai::Map>()
                    .into(),
            );
        }
        if let Some(files) = &ticket.raw_files {
            root.insert(
                "raw_files".into(),
                files
                    .iter()
                    .map(raw_file_map)
                    .collect::<rhai::Array>()
                    .into(),
            );
        }
        if ticket.stages.is_some() {
            root.insert("session_available".into(), ticket.session.is_some().into());
        }
        root.into()
    }
}

fn raw_file_map(file: &RecordColumns) -> rhai::Dynamic {
    let mut map = rhai::Map::new();
    map.insert(
        "schema_version".into(),
        file.schema_version
            .clone()
            .map(rhai::Dynamic::from)
            .unwrap_or(rhai::Dynamic::UNIT),
    );
    let columns: rhai::Map = file
        .columns
        .iter()
        .map(|(name, values)| {
            let values: rhai::Array = values
                .iter()
                .map(|value| {
                    value
                        .clone()
                        .map(rhai::Dynamic::from)
                        .unwrap_or(rhai::Dynamic::UNIT)
                })
                .collect();
            (name.clone().into(), values.into())
        })
        .collect();
    map.insert("columns".into(), columns.into());
    map.insert(
        "column_types".into(),
        file.column_types
            .iter()
            .map(|(key, value)| (key.clone().into(), value.clone().into()))
            .collect::<rhai::Map>()
            .into(),
    );
    map.insert(
        "column_errors".into(),
        file.column_errors
            .iter()
            .map(|(key, value)| (key.clone().into(), value.stable_name().into()))
            .collect::<rhai::Map>()
            .into(),
    );
    map.into()
}

fn stage_map(stage: &CanvasStage) -> rhai::Dynamic {
    let mut map = rhai::Map::new();
    map.insert("stage_number".into(), i64::from(stage.stage_number).into());
    if let Some(value) = &stage.flow_name {
        map.insert("flow_name".into(), value.clone().into());
    }
    map.insert("status".into(), stage_status(&stage.status).into());
    let receipts = serde_json::to_value(&stage.receipts).expect("receipt facts serialize");
    map.insert("receipts".into(), json_to_dynamic(&receipts));
    if let Some(value) = &stage.actor {
        map.insert("actor".into(), value.clone().into());
    }
    if let Some(controller) = stage.controller {
        map.insert(
            "controller".into(),
            match controller {
                CanvasController::Yach => "yach",
                CanvasController::Harness => "harness",
            }
            .into(),
        );
    }
    if let Some(capabilities) = &stage.capabilities {
        map.insert(
            "capabilities".into(),
            capabilities
                .iter()
                .cloned()
                .map(Into::into)
                .collect::<rhai::Array>()
                .into(),
        );
    }
    if let Some(session_id) = &stage.session_id {
        map.insert("session_id".into(), session_id.clone().into());
    }
    if let Some(landing) = &stage.landing {
        map.insert(
            "landing".into(),
            match landing {
                CanvasLanding::Landed => "landed",
                CanvasLanding::LandedWithoutWork => "landed_without_work",
                CanvasLanding::NotLanded => "not_landed",
                CanvasLanding::Unavailable => "unavailable",
            }
            .into(),
        );
    }
    if let Some(reason) = &stage.blocked_reason {
        let value = match reason {
            crate::ticket::LandingNote::Lost => "lost",
            crate::ticket::LandingNote::HandoffPending => "handoffPending",
            crate::ticket::LandingNote::Required => "required",
            crate::ticket::LandingNote::LaunchFailed => "launchFailed",
            crate::ticket::LandingNote::External(value) => value,
        };
        map.insert("blocked_reason".into(), value.to_owned().into());
    }
    if let Some(stage_gate) = &stage.gate {
        let mut gate = rhai::Map::new();
        gate.insert("rule".into(), stage_gate.rule.clone().into());
        if let Some(state) = &stage_gate.state {
            gate.insert("state".into(), gate_state(state).into());
        }
        // History exposes decision identities rather than localized display text.
        gate.insert(
            "history".into(),
            stage_gate
                .history
                .iter()
                .map(|decision| {
                    match decision.kind {
                        DecisionKind::Approval => "approval",
                        DecisionKind::Override => "override",
                        DecisionKind::Decline => "decline",
                    }
                    .into()
                })
                .collect::<rhai::Array>()
                .into(),
        );
        gate.insert(
            "decisions".into(),
            stage_gate
                .history
                .iter()
                .map(decision_map)
                .collect::<rhai::Array>()
                .into(),
        );
        let facts = serde_json::json!({
            "policy": stage_gate.policy,
            "rules": stage_gate.rules,
            "votes": stage_gate.votes,
            "reviews": stage_gate.reviews,
            "reconciliation": stage_gate.reconciliation,
            "overridden": stage_gate.overridden,
            "opening_basis": stage_gate.opening_basis,
        });
        if let serde_json::Value::Object(facts) = facts {
            gate.extend(
                facts
                    .iter()
                    .map(|(key, value)| (key.into(), json_to_dynamic(value))),
            );
        }
        map.insert("gate".into(), gate.into());
    }
    map.into()
}

fn decision_map(decision: &CanvasDecision) -> rhai::Dynamic {
    let mut map = rhai::Map::new();
    map.insert("id".into(), decision.id.clone().into());
    map.insert(
        "kind".into(),
        match decision.kind {
            DecisionKind::Approval => "approval",
            DecisionKind::Decline => "decline",
            DecisionKind::Override => "override",
        }
        .into(),
    );
    map.insert(
        "signer".into(),
        match decision.signer {
            DecisionSigner::User => "user",
            DecisionSigner::Agent => "agent",
        }
        .into(),
    );
    map.insert("recorded_at".into(), decision.recorded_at.into());
    let basis = decision
        .basis
        .as_ref()
        .map(|basis| {
            let mut map = rhai::Map::new();
            map.insert("ticket_id".into(), basis.ticket_id.clone().into());
            map.insert("stage_number".into(), i64::from(basis.stage_number).into());
            map.insert("execution_id".into(), basis.execution_id.to_string().into());
            rhai::Dynamic::from(map)
        })
        .unwrap_or(rhai::Dynamic::UNIT);
    map.insert("basis".into(), basis);
    map.into()
}

fn selection_map(selection: &CanvasSelection) -> rhai::Map {
    let mut map = rhai::Map::new();
    map.insert("stage_number".into(), (selection.stage_number as i64).into());
    map.insert(
        "kind".into(),
        match selection.kind {
            CanvasSelectionKind::Flow => "flow",
            CanvasSelectionKind::Gate => "gate",
        }
        .into(),
    );
    map
}

fn commit_map(commit: &CanvasCommit) -> rhai::Dynamic {
    let mut map = rhai::Map::new();
    map.insert("id".into(), commit.id.clone().into());
    if let Some(summary) = &commit.summary {
        map.insert("summary".into(), summary.clone().into());
    }
    if let Some(has_record) = commit.has_record {
        map.insert("has_record".into(), has_record.into());
    }
    map.into()
}

fn json_to_dynamic(value: &serde_json::Value) -> rhai::Dynamic {
    match value {
        serde_json::Value::Null => rhai::Dynamic::UNIT,
        serde_json::Value::Bool(value) => (*value).into(),
        serde_json::Value::Number(value) => value
            .as_i64()
            .map(Into::into)
            .or_else(|| value.as_f64().map(Into::into))
            .unwrap_or(rhai::Dynamic::UNIT),
        serde_json::Value::String(value) => value.clone().into(),
        serde_json::Value::Array(values) => values
            .iter()
            .map(json_to_dynamic)
            .collect::<rhai::Array>()
            .into(),
        serde_json::Value::Object(values) => values
            .iter()
            .map(|(key, value)| (key.into(), json_to_dynamic(value)))
            .collect::<rhai::Map>()
            .into(),
    }
}

fn stage_status(status: &CanvasStageStatus) -> &'static str {
    match status {
        CanvasStageStatus::Upcoming => "upcoming",
        CanvasStageStatus::Running => "running",
        CanvasStageStatus::Finished => "finished",
        CanvasStageStatus::Waiting => "waiting",
        CanvasStageStatus::Failed => "failed",
    }
}

fn gate_state(state: &CanvasGateState) -> &'static str {
    match state {
        CanvasGateState::WaitingForWork => "waiting_for_work",
        CanvasGateState::WaitingForApproval => "waiting_for_approval",
        CanvasGateState::Blocked => "blocked",
        CanvasGateState::Open => "open",
        CanvasGateState::Overridden => "overridden",
        CanvasGateState::Declined => "declined",
    }
}

#[cfg(test)]
mod tests {
    use super::{CanvasBuiltins, ProjectCanvasContext};

    #[test]
    fn stage_receipts_expose_availability_and_per_item_facts() {
        for (status, operations) in [
            ("available", serde_json::json!([])),
            ("unavailable", serde_json::json!([])),
            (
                "available",
                serde_json::json!([{
                    "provider": "git", "destination": "origin", "status": "succeeded",
                    "items": [{"item": "refs/heads/main", "category": "already_current", "object_id": "abc", "summary": null}]
                }]),
            ),
        ] {
            let stage: super::CanvasStage = serde_json::from_value(serde_json::json!({
                "stageNumber": 1, "flowName": null, "status": "finished", "actor": null,
                "controller": null, "capabilities": null, "sessionId": null, "landing": null,
                "blockedReason": null, "gate": null, "receipts": {"status": status, "operations": operations}
            }))
            .unwrap();
            let stage = super::stage_map(&stage).cast::<rhai::Map>();
            let receipts = stage["receipts"].clone().cast::<rhai::Map>();
            assert_eq!(receipts["status"].clone().cast::<String>(), status);
            let operations = receipts["operations"].clone().cast::<rhai::Array>();
            if !operations.is_empty() {
                let operation = operations[0].clone().cast::<rhai::Map>();
                assert_eq!(operation["destination"].clone().cast::<String>(), "origin");
                assert_eq!(operation["status"].clone().cast::<String>(), "succeeded");
                let items = operation["items"].clone().cast::<rhai::Array>();
                let item = items[0].clone().cast::<rhai::Map>();
                assert_eq!(item["category"].clone().cast::<String>(), "already_current");
                assert_eq!(item["object_id"].clone().cast::<String>(), "abc");
                assert!(item["summary"].is_unit());
            }
        }
    }

    fn project_fixture() -> ProjectCanvasContext {
        serde_json::from_value(serde_json::json!({
            "project_id": "p", "project_name": "Project", "tickets": [], "tasks": [],
            "history": {"branch_ref": null, "provenance": "", "head": null, "commits": [],
                "truncated": false, "available": false, "landings": [], "refs_truncated": false},
            "user_copy": "BaseUnavailable", "dirty_count": "Unavailable", "fields": {},
            "knowledge": {"documents": [], "possibly_truncated": false},
            "ownership": [], "ownership_status": "missing",
            "readiness": {"project_root": "available", "comparison_base": "not_chosen",
                "machine": "available", "network": "unavailable", "pusher": "not_chosen",
                "pushers": {"status": "unavailable", "profiles": []}},
            "machine_status": null, "root_status": {"state": "rootless"},
            "peers": [{"machine_key": "peer", "liveness": "unavailable"}],
            "stage_placements": [{"ticket_id": "t", "stage_number": 1,
                "machine_key": null, "known_base_commit": null}],
            "delivery": {"network": "unavailable", "pusher": "not_chosen"},
            "known_user_key": null,
            "actors": {"user": null, "sonya": null, "pushers": "unavailable",
                "pusher_profiles": {"status": "unavailable", "profiles": []}},
            "ticket_refs": [], "ticket_refs_truncated": false
        }))
        .unwrap()
    }

    #[test]
    fn project_rhai_exposes_pusher_facts_and_unavailable_marker() {
        let mut project = project_fixture();
        project.readiness.pushers = serde_json::from_value(serde_json::json!({
            "status": "available", "profiles": [{
                "name": "Release", "provider": "git", "credential": "present",
                "granted": true, "origin_matches": false, "unavailable": null
            }]
        }))
        .unwrap();
        let map = project.to_rhai().unwrap().cast::<rhai::Map>();
        let readiness = map["readiness"].clone().cast::<rhai::Map>();
        let pushers = readiness["pushers"].clone().cast::<rhai::Map>();
        let profiles = pushers["profiles"].clone().cast::<rhai::Array>();
        let profile = profiles[0].clone().cast::<rhai::Map>();
        assert_eq!(profile["credential"].clone().cast::<String>(), "present");
        assert!(profile["granted"].clone().cast::<bool>());
        assert!(!profile["origin_matches"].clone().cast::<bool>());
        let actors = map["actors"].clone().cast::<rhai::Map>();
        let unavailable = actors["pusher_profiles"].clone().cast::<rhai::Map>();
        assert_eq!(unavailable["status"].clone().cast::<String>(), "unavailable");
    }

    #[test]
    fn project_rhai_preserves_unavailable_and_root_custody_facts() {
        let mut project = project_fixture();
        let map = project.to_rhai().unwrap().cast::<rhai::Map>();
        let peers = map["peers"].clone().cast::<rhai::Array>();
        let peer = peers[0].clone().cast::<rhai::Map>();
        assert_eq!(peer["liveness"].clone().cast::<String>(), "unavailable");
        let stages = map["stage_placements"].clone().cast::<rhai::Array>();
        assert!(stages[0].clone().cast::<rhai::Map>()["machine_key"].is_unit());
        assert_eq!(
            map["root_status"].clone().cast::<rhai::Map>()["state"]
                .clone()
                .cast::<String>(),
            "rootless"
        );
        assert!(map["known_user_key"].is_unit());

        project.root_status = Some(crate::enclave::RootStatus::Locked { public_key: [7; 32] });
        project.known_user_key = Some([7; 32]);
        project.peers = None;
        project.stage_placements = None;
        let map = project.to_rhai().unwrap().cast::<rhai::Map>();
        assert_eq!(
            map["root_status"].clone().cast::<rhai::Map>()["state"]
                .clone()
                .cast::<String>(),
            "locked"
        );
        assert_eq!(map["known_user_key"].clone().cast::<rhai::Array>().len(), 32);
        assert!(map["peers"].is_unit());
        assert!(map["stage_placements"].is_unit());
    }

    #[test]
    fn absent_ticket_builtins_are_missing_from_rhai_map() {
        let mut builtins = CanvasBuiltins::representative();
        builtins.ticket.title = None;
        builtins.ticket.fields = None;
        builtins.ticket.stages = None;
        let map = builtins.to_rhai().cast::<rhai::Map>();
        assert!(!map.contains_key("title"));
        assert!(!map.contains_key("fields"));
        assert!(!map.contains_key("stages"));
    }
}
