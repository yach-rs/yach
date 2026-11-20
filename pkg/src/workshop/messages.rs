use aves::bus::BusRpcContext;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::domain::WorkshopDomain;
// --- bill evidence (subtask 14) ---
use super::bill_evidence::RoomBillEvidence;
use super::records::FinishedProjectWork;
use super::types::{
    Attribution, IntentRow, LinkRow, ReadinessReport, ResearcherRow, ResearcherSession, RoomPayload, SuggestionRow,
    TrialBaseline, TrialRow, TrialSource, WorkItemRow, WorkshopError,
};
use super::types::{ComparisonOutcome, EvidenceReference, SuggestionKind};
use crate::user::WorkshopRoom;
use serde_json::Value;
// --- terrain apply (subtask 12) ---
use super::types::LinkedPlacement;
// --- project patch (subtask 13) ---
use super::types::{ProjectPatch, ProjectPatchRow, ProjectPatchStatus};
use crate::ticket::TicketId;
// --- publication apply (subtask 10) ---
use crate::ticket::PublicationPin;
// --- context delivery (subtask 11) ---
use super::types::{LinkedContextSkill, LinkedContextTeam};

pub struct WorkshopRequest {
    pub payload: WorkshopRequestPayload,
    pub reply_to: oneshot::Sender<Result<WorkshopResponse, WorkshopError>>,
}

#[aves::bus_requests(marker = WorkshopDomain, context = BusRpcContext, root_error = WorkshopError, domain_error = WorkshopError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WorkshopRequestPayload {
    #[operation(name = "listWorkshopIntents", kind = "query", response = IntentsListedOutput, response_variant = "IntentsListed")]
    ListWorkshopIntents,
    #[privileged(reason = "Only the user may start a Workshop intent")]
    #[serde(skip)]
    #[operation(name = "startWorkshopIntent", kind = "mutation", response = IntentStartedOutput, response_variant = "IntentStarted")]
    StartIntent { room: WorkshopRoom, objective: String },
    // --- bill evidence (subtask 14) ---
    #[operation(name = "submitRoomBillEvidence", kind = "mutation", response = RoomBillEvidenceSubmittedOutput, response_variant = "RoomBillEvidenceSubmitted")]
    SubmitRoomBillEvidence {
        room: WorkshopRoom,
        reason: String,
        evidence: RoomBillEvidence,
    },
    // --- submissions (subtask 04) ---
    #[privileged(reason = "Only the user may start a suggested intent")]
    #[serde(skip)]
    #[operation(name = "startSuggestedIntent", kind = "mutation", response = IntentStartedOutput, response_variant = "IntentStarted")]
    StartSuggestedIntent { suggestion_id: String },
    #[privileged(reason = "Only the user may dismiss a suggested tweak")]
    #[serde(skip)]
    #[operation(name = "dismissSuggestion", kind = "mutation", response = SuggestionDismissedOutput, response_variant = "SuggestionDismissed")]
    DismissSuggestion { suggestion_id: String },
    #[operation(name = "submitWorkshopSuggestion", kind = "mutation", response = SuggestionSubmittedOutput, response_variant = "SuggestionSubmitted")]
    SubmitWorkshopSuggestion {
        room: WorkshopRoom,
        kind: SuggestionKind,
        objective: String,
        evidence: Vec<EvidenceReference>,
        payload: Option<RoomPayload>,
    },
    #[operation(name = "proposeWorkshopTrial", kind = "mutation", response = TrialProposedOutput, response_variant = "TrialProposed")]
    ProposeWorkshopTrial {
        intent_id: String,
        payload: RoomPayload,
        source: TrialSource,
        baseline: Option<TrialBaseline>,
    },
    #[operation(name = "recordWorkshopTrialComparison", kind = "mutation", response = TrialComparisonRecordedOutput, response_variant = "TrialComparisonRecorded")]
    RecordWorkshopTrialComparison {
        trial_id: Uuid,
        outcome: ComparisonOutcome,
        observed: Value,
        projected: Option<Value>,
    },
    #[operation(name = "checkWorkshopReadiness", kind = "mutation", response = ReadinessCheckedOutput, response_variant = "ReadinessChecked")]
    CheckWorkshopReadiness {
        intent_id: String,
        payload: RoomPayload,
        source: Option<TrialSource>,
        baseline: Option<TrialBaseline>,
    },
    #[operation(name = "listWorkshopSuggestions", kind = "query", response = SuggestionsListedOutput, response_variant = "SuggestionsListed")]
    ListWorkshopSuggestions,
    #[operation(name = "listWorkshopTrials", kind = "query", response = TrialsListedOutput, response_variant = "TrialsListed")]
    ListWorkshopTrials { intent_id: Option<String> },
    #[privileged(reason = "Only the user may run a Workshop trial")]
    #[serde(skip)]
    #[operation(name = "runWorkshopTrial", kind = "mutation", response = TrialStartedOutput, response_variant = "TrialStarted")]
    RunTrial { trial_id: Uuid },
    // --- acceptance (subtask 07) ---
    #[privileged(reason = "Only the user may accept Workshop work")]
    #[serde(skip)]
    #[operation(name = "acceptWorkshopTrial", kind = "mutation", response = WorkAcceptedOutput, response_variant = "WorkAccepted")]
    AcceptWorkshopTrial { trial_id: Uuid, work_item_id: Option<Uuid> },
    // --- project patch (subtask 13) ---
    #[operation(name = "proposeProjectPatch", kind = "mutation", response = ProjectPatchProposedOutput, response_variant = "ProjectPatchProposed")]
    ProposeProjectPatch {
        room: WorkshopRoom,
        patch: ProjectPatch,
        rationale: String,
        intent_id: Option<Uuid>,
    },
    #[operation(name = "listWorkshopProjectPatches", kind = "query", response = ProjectPatchesListedOutput, response_variant = "ProjectPatchesListed")]
    ListWorkshopProjectPatches {
        project_id: Option<String>,
        status: Option<ProjectPatchStatus>,
    },
    #[privileged(reason = "Only the user may apply a project-owned fix")]
    #[serde(skip)]
    #[operation(name = "approveProjectPatch", kind = "mutation", response = ProjectPatchAppliedOutput, response_variant = "ProjectPatchApplied")]
    ApproveProjectPatch { patch_id: Uuid },
    #[privileged(reason = "Only the user may dismiss a project-owned fix")]
    #[serde(skip)]
    #[operation(name = "dismissProjectPatch", kind = "mutation", response = ProjectPatchDismissedOutput, response_variant = "ProjectPatchDismissed")]
    DismissProjectPatch { patch_id: Uuid },
    // --- links (subtask 07) ---
    #[privileged(reason = "Only the user may link Workshop work")]
    #[serde(skip)]
    #[operation(name = "linkWorkshopWork", kind = "mutation", response = WorkLinkedOutput, response_variant = "WorkLinked")]
    LinkWork {
        work_item_id: Uuid,
        project_id: String,
        revision: i64,
    },
    #[privileged(reason = "Only the user may copy Workshop work")]
    #[serde(skip)]
    #[operation(name = "copyWorkshopWork", kind = "mutation", response = WorkLinkedOutput, response_variant = "WorkLinked")]
    CopyWork {
        work_item_id: Uuid,
        project_id: String,
        revision: i64,
    },
    #[privileged(reason = "Only the user may unlink Workshop work")]
    #[serde(skip)]
    #[operation(name = "unlinkWorkshopWork", kind = "mutation", response = WorkLinkedOutput, response_variant = "WorkLinked")]
    UnlinkWork { link_id: Uuid },
    #[privileged(reason = "Only the user may switch Workshop work")]
    #[serde(skip)]
    #[operation(name = "switchWorkshopWork", kind = "mutation", response = WorkLinkedOutput, response_variant = "WorkLinked")]
    SwitchWork {
        link_id: Uuid,
        work_item_id: Uuid,
        revision: i64,
    },
    #[operation(name = "listWorkshopWork", kind = "query", response = WorkListedOutput, response_variant = "WorkListed")]
    ListWorkshopWork { room: Option<WorkshopRoom> },
    #[operation(name = "listWorkshopFinishedWork", kind = "query", response = FinishedWorkListedOutput, response_variant = "FinishedWorkListed")]
    ListWorkshopFinishedWork { project_id: Option<String> },
    #[operation(name = "listWorkshopLinks", kind = "query", response = LinksListedOutput, response_variant = "LinksListed")]
    ListWorkshopLinks {
        project_id: Option<String>,
        room: Option<WorkshopRoom>,
    },
    // --- stages apply (subtask 08) ---
    #[operation(name = "listLinkedStageDefinitions", kind = "query", response = LinkedStageDefinitionsListedOutput, response_variant = "LinkedStageDefinitionsListed")]
    ListLinkedStageDefinitions { project_id: String },
    // --- context delivery (subtask 11) ---
    #[operation(name = "getLinkedContextTeam", kind = "mutation", response = LinkedContextTeamFoundOutput, response_variant = "LinkedContextTeamFound")]
    GetLinkedContextTeam { project_id: String, base_leader_id: String },
    #[privileged(reason = "Flow records the Context revisions used by a stage launch")]
    #[serde(skip)]
    #[operation(name = "recordContextLaunch", kind = "mutation", response = ContextLaunchRecordedOutput, response_variant = "ContextLaunchRecorded")]
    RecordContextLaunch {
        project_id: String,
        flow_id: aves::flow::FlowId,
        execution_id: aves::flow::FlowExecutionId,
        ticket_id: TicketId,
        stage: u32,
        uses: Vec<LinkedContextSkill>,
    },
    #[privileged(reason = "Flow associates its reserved session with Context launch evidence")]
    #[serde(skip)]
    #[operation(name = "recordContextLaunchSession", kind = "mutation", response = ContextLaunchSessionRecordedOutput, response_variant = "ContextLaunchSessionRecorded")]
    RecordContextLaunchSession {
        project_id: String,
        flow_id: aves::flow::FlowId,
        execution_id: aves::flow::FlowExecutionId,
        session_id: corv::DiscussSessionId,
    },
    #[privileged(reason = "Flow materializes frozen Context for delegated stage execution")]
    #[serde(skip)]
    #[operation(name = "materializeDelegatedContext", kind = "mutation", response = DelegatedContextMaterializedOutput, response_variant = "DelegatedContextMaterialized")]
    MaterializeDelegatedContext {
        project_id: String,
        context: crate::project::delegation::DelegatedContext,
        flow_id: aves::flow::FlowId,
        execution_id: aves::flow::FlowExecutionId,
        ticket_id: TicketId,
        stage: u32,
    },
    // --- publication apply (subtask 10) ---
    #[operation(name = "getLinkedPublicationPin", kind = "query", response = LinkedPublicationPinFoundOutput, response_variant = "LinkedPublicationPinFound")]
    GetLinkedPublicationPin { project_id: String },
    // --- terrain apply (subtask 12) ---
    #[operation(name = "getLinkedPlacement", kind = "query", response = LinkedPlacementFoundOutput, response_variant = "LinkedPlacementFound")]
    GetLinkedPlacement { project_id: String },
    #[privileged(reason = "Only the user may confirm a suggested stage placement")]
    #[serde(skip)]
    #[operation(name = "applyLinkedPlacement", kind = "mutation", response = LinkedPlacementAppliedOutput, response_variant = "LinkedPlacementApplied")]
    ApplyLinkedPlacement {
        project_id: String,
        ticket_id: TicketId,
        stage: u32,
    },
    #[operation(name = "listWorkshopResearchers", kind = "query", response = ResearchersListedOutput, response_variant = "ResearchersListed")]
    ListWorkshopResearchers,
    #[operation(name = "openResearcherSession", kind = "mutation", response = ResearcherSessionOpenedOutput, response_variant = "ResearcherSessionOpened")]
    OpenResearcherSession { room: WorkshopRoom },
    #[serde(skip)]
    AttributedSubmission {
        payload: Box<WorkshopRequestPayload>,
        attribution: Attribution,
    },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::LinkedContextTeam;
    use super::LinkedPlacement;
    use super::ProjectPatchRow;
    use super::PublicationPin;
    use super::{
        FinishedProjectWork, IntentRow, LinkRow, ReadinessReport, ResearcherRow, ResearcherSession, SuggestionRow,
        TrialRow, WorkItemRow,
    };
    use crate::ticket::StageDefinition;
    use serde::{Deserialize, Serialize};
    use uuid::Uuid;
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum WorkshopResponse {
        IntentsListed { intents: Vec<IntentRow> },
        IntentStarted { intent: IntentRow },
        // --- bill evidence (subtask 14) ---
        RoomBillEvidenceSubmitted { evidence_id: Uuid },
        // --- submissions (subtask 04) ---
        SuggestionSubmitted { suggestion: SuggestionRow },
        SuggestionDismissed { suggestion_id: String },
        TrialProposed { trial: TrialRow },
        TrialComparisonRecorded { trial: TrialRow },
        ReadinessChecked { report: ReadinessReport },
        SuggestionsListed { suggestions: Vec<SuggestionRow> },
        TrialsListed { trials: Vec<TrialRow> },
        TrialStarted { trial: TrialRow },
        // --- acceptance (subtask 07) ---
        WorkAccepted { work_item_id: Uuid, revision: i64 },
        // --- project patch (subtask 13) ---
        ProjectPatchProposed { patch_id: Uuid },
        ProjectPatchesListed { patches: Vec<ProjectPatchRow> },
        ProjectPatchApplied { patch_id: Uuid },
        ProjectPatchDismissed { patch_id: Uuid },
        WorkLinked { link: LinkRow },
        WorkListed { items: Vec<WorkItemRow> },
        FinishedWorkListed { projects: Vec<FinishedProjectWork> },
        LinksListed { links: Vec<LinkRow> },
        // --- stages apply (subtask 08) ---
        LinkedStageDefinitionsListed { definitions: Vec<StageDefinition> },
        // --- context delivery (subtask 11) ---
        LinkedContextTeamFound { team: Option<LinkedContextTeam> },
        ContextLaunchRecorded,
        ContextLaunchSessionRecorded,
        DelegatedContextMaterialized { leader_id: String },
        // --- publication apply (subtask 10) ---
        LinkedPublicationPinFound { pin: Option<PublicationPin> },
        // --- terrain apply (subtask 12) ---
        LinkedPlacementFound { placement: Option<LinkedPlacement> },
        LinkedPlacementApplied,
        ResearchersListed { researchers: Vec<ResearcherRow> },
        ResearcherSessionOpened { session: ResearcherSession },
        IntentsChanged,
        TrialsChanged,
        WorkChanged,
        LinksChanged,
        SuggestionsChanged,
    }
}
pub use responses::{
    ContextLaunchRecordedOutput, ContextLaunchSessionRecordedOutput, DelegatedContextMaterializedOutput,
    FinishedWorkListedOutput, IntentStartedOutput, IntentsListedOutput, LinkedContextTeamFoundOutput,
    LinkedPlacementAppliedOutput, LinkedPlacementFoundOutput, LinkedPublicationPinFoundOutput,
    LinkedStageDefinitionsListedOutput, LinksListedOutput, ProjectPatchAppliedOutput, ProjectPatchDismissedOutput,
    ProjectPatchProposedOutput, ProjectPatchesListedOutput, ReadinessCheckedOutput, ResearcherSessionOpenedOutput,
    ResearchersListedOutput, RoomBillEvidenceSubmittedOutput, SuggestionDismissedOutput, SuggestionSubmittedOutput,
    SuggestionsListedOutput, TrialComparisonRecordedOutput, TrialProposedOutput, TrialStartedOutput,
    TrialsListedOutput, WorkAcceptedOutput, WorkLinkedOutput, WorkListedOutput, WorkshopResponse,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum WorkshopBroadcast {
    Intents,
    Trials,
    Work,
    Links,
    Suggestions,
}
