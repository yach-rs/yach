use aves::bus::BusRpcContext;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::domain::WorkshopDomain;
// --- bill evidence (subtask 14) ---
use super::bill_evidence::RoomBillEvidence;
use super::permission_store::{PermissionAssignment, PermissionDefinition, PermissionTarget};
use super::records::FinishedProjectWork;
use super::types::{
    Attribution, BuildPayload, LinkRow, LinkedStageSet, ProjectBuild, ReadinessReport, ResearcherRow,
    ResearcherSession, RoomPayload, SetPayload, StageDraftRow, StageGateKind, SuggestionRow, TrialBaseline, TrialRow,
    TrialSource, WorkItemRow, WorkItemState, WorkshopColleague, WorkshopError,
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

pub struct WorkshopRequest {
    pub payload: WorkshopRequestPayload,
    pub reply_to: oneshot::Sender<Result<WorkshopResponse, WorkshopError>>,
}

#[aves::bus_requests(marker = WorkshopDomain, context = BusRpcContext, root_error = WorkshopError, domain_error = WorkshopError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WorkshopRequestPayload {
    /// Store an authenticated colleague's direct brief for another colleague.
    #[privileged(reason = "Only the authenticated Project messaging route may store direct briefs")]
    #[serde(skip)]
    StoreDirectBrief {
        sender: WorkshopColleague,
        target: WorkshopColleague,
        text: String,
    },
    /// Reconcile pending direct briefs after a session is ready or restored.
    #[serde(skip)]
    WakeDirectBriefs { session_id: Option<corv::DiscussSessionId> },
    /// Create a permission set with its first immutable revision.
    #[operation(name = "createWorkshopPermissionSet", kind = "mutation", response = PermissionSetCreatedOutput, response_variant = "PermissionSetCreated")]
    CreateWorkshopPermissionSet {
        name: String,
        harness: String,
        payload: Value,
    },
    /// Save a revision without changing any approved assignment.
    #[operation(name = "saveWorkshopPermissionSetVersion", kind = "mutation", response = PermissionVersionSavedOutput, response_variant = "PermissionVersionSaved")]
    SaveWorkshopPermissionSetVersion {
        set_id: String,
        payload: Value,
        expected_revision: i64,
        harness: Option<String>,
    },
    /// Rename a permission set.
    #[operation(name = "renameWorkshopPermissionSet", kind = "mutation", response = PermissionSetRenamedOutput, response_variant = "PermissionSetRenamed")]
    RenameWorkshopPermissionSet { set_id: String, name: String },
    /// Delete a permission set that no team or agent uses.
    #[operation(name = "deleteWorkshopPermissionSet", kind = "mutation", response = PermissionSetDeletedOutput, response_variant = "PermissionSetDeleted")]
    DeleteWorkshopPermissionSet { set_id: String },
    /// Read definitions, revision histories and approved assignments.
    #[operation(name = "listWorkshopPermissionSets", kind = "query", response = PermissionSetsListedOutput, response_variant = "PermissionSetsListed")]
    ListWorkshopPermissionSets {},
    /// Resolve the applicable pinned policies for a target.
    #[operation(name = "resolveWorkshopPermissionTarget", kind = "query", response = PermissionTargetResolvedOutput, response_variant = "PermissionTargetResolved")]
    ResolveWorkshopPermissionTarget {
        harness: String,
        team_id: Option<String>,
        agent_id: Option<String>,
        project_id: Option<String>,
    },
    /// Approve a set at a target and position.
    #[privileged(reason = "Only the user may approve permission assignments")]
    #[serde(skip)]
    #[operation(name = "attachWorkshopPermissionSet", kind = "mutation", response = PermissionSetAttachedOutput, response_variant = "PermissionSetAttached")]
    AttachWorkshopPermissionSet {
        target: PermissionTarget,
        harness: String,
        set_id: String,
        revision: i64,
        position: i64,
    },
    /// Remove an approved assignment.
    #[privileged(reason = "Only the user may remove permission assignments")]
    #[serde(skip)]
    #[operation(name = "detachWorkshopPermissionSet", kind = "mutation", response = PermissionSetDetachedOutput, response_variant = "PermissionSetDetached")]
    DetachWorkshopPermissionSet { assignment_id: String },
    /// Approve a saved revision for an assignment.
    #[privileged(reason = "Only the user may apply permission revisions")]
    #[serde(skip)]
    #[operation(name = "applyWorkshopPermissionVersion", kind = "mutation", response = PermissionVersionAppliedOutput, response_variant = "PermissionVersionApplied")]
    ApplyWorkshopPermissionVersion { assignment_id: String, revision: i64 },
    /// Reorder all assignments within one target and harness.
    #[privileged(reason = "Only the user may reorder permission assignments")]
    #[serde(skip)]
    #[operation(name = "reorderWorkshopPermissionAssignments", kind = "mutation", response = PermissionAssignmentsReorderedOutput, response_variant = "PermissionAssignmentsReordered")]
    ReorderWorkshopPermissionAssignments { assignment_ids: Vec<String> },
    /// List registered Flow leaf kinds and the available stage gate selection kinds.
    #[operation(name = "listStageBuildingBlocks", kind = "query", response = StageBuildingBlocksListedOutput, response_variant = "StageBuildingBlocksListed")]
    ListStageBuildingBlocks,
    /// Award the calling researcher's room Bill for a meaningful action.
    #[operation(name = "awardResearcherRoomBill", kind = "mutation", response = ResearcherRoomBillAwardedOutput, response_variant = "ResearcherRoomBillAwarded")]
    AwardResearcherRoomBill { room: WorkshopRoom, reason: String },
    // --- bill evidence (subtask 14) ---
    #[operation(name = "submitRoomBillEvidence", kind = "mutation", response = RoomBillEvidenceSubmittedOutput, response_variant = "RoomBillEvidenceSubmitted")]
    SubmitRoomBillEvidence {
        room: WorkshopRoom,
        reason: String,
        evidence: RoomBillEvidence,
    },
    // --- submissions (subtask 04) ---
    #[privileged(reason = "Only the user may dismiss a suggestion")]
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
        payload: RoomPayload,
        source: Option<TrialSource>,
        baseline: Option<TrialBaseline>,
    },
    #[operation(name = "listWorkshopSuggestions", kind = "query", response = SuggestionsListedOutput, response_variant = "SuggestionsListed")]
    ListWorkshopSuggestions,
    #[operation(name = "listWorkshopTrials", kind = "query", response = TrialsListedOutput, response_variant = "TrialsListed")]
    ListWorkshopTrials {},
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
    #[operation(name = "listProjectBuilds", kind = "query", response = ProjectBuildsListedOutput, response_variant = "ProjectBuildsListed")]
    ListProjectBuilds { project_id: String },
    #[operation(name = "saveBuild", kind = "mutation", response = BuildSavedOutput, response_variant = "BuildSaved")]
    SaveBuild {
        work_item_id: Option<Uuid>,
        payload: BuildPayload,
    },
    /// Delete a build, detaching it from every project it is linked to.
    #[operation(name = "deleteBuild", kind = "mutation", response = BuildDeletedOutput, response_variant = "BuildDeleted")]
    DeleteBuild { work_item_id: Uuid },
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
    // --- stage drafts ---
    #[operation(name = "proposeStageDraft", kind = "mutation", response = StageDraftProposedOutput, response_variant = "StageDraftProposed")]
    ProposeStageDraft {
        /// Omit to start a draft; pass the returned id to update it as drafting continues.
        draft_id: Option<Uuid>,
        /// What the user asked for, in their words.
        request: String,
        /// Alternative phase sets or workbooks; every shape in a draft is the same kind.
        shapes: Vec<SetPayload>,
        /// False while still drafting; true once the draft is ready for the user.
        ready: bool,
        /// The saved set this draft revises, if any.
        work_item_id: Option<Uuid>,
    },
    #[operation(name = "listStageDrafts", kind = "query", response = StageDraftsListedOutput, response_variant = "StageDraftsListed")]
    ListStageDrafts,
    /// Save a new set or write the next revision of a saved set.
    #[operation(name = "saveStageSet", kind = "mutation", response = StageSetSavedOutput, response_variant = "StageSetSaved")]
    SaveStageSet {
        /// The draft this save closes, if any.
        draft_id: Option<Uuid>,
        /// The saved set to revise; omit to save a new set.
        work_item_id: Option<Uuid>,
        payload: SetPayload,
        /// Link the saved set to this project as well.
        project_id: Option<String>,
    },
    #[privileged(reason = "Only the user may dismiss a stage draft")]
    #[serde(skip)]
    #[operation(name = "dismissStageDraft", kind = "mutation", response = StageDraftDismissedOutput, response_variant = "StageDraftDismissed")]
    DismissStageDraft { draft_id: Uuid },
    /// Take a saved set out of the library into an open draft of its current revision, detaching its project
    /// links; saving the draft restores the set, dismissing it deletes it.
    #[operation(name = "moveStageSetToDrafts", kind = "mutation", response = StageSetMovedToDraftsOutput, response_variant = "StageSetMovedToDrafts")]
    MoveStageSetToDrafts { work_item_id: Uuid },
    /// Archive a saved set out of view, detaching its project links.
    #[operation(name = "archiveStageSet", kind = "mutation", response = StageSetStateChangedOutput, response_variant = "StageSetStateChanged")]
    ArchiveStageSet { work_item_id: Uuid },
    /// Bring an archived set back into the library; its project links are not restored.
    #[operation(name = "restoreStageSet", kind = "mutation", response = StageSetStateChangedOutput, response_variant = "StageSetStateChanged")]
    RestoreStageSet { work_item_id: Uuid },
    /// The built-in Just do it phase set, created with the chosen harness the first time it is read.
    #[operation(name = "getJustDoItSet", kind = "query", response = JustDoItSetFoundOutput, response_variant = "JustDoItSetFound")]
    GetJustDoItSet,
    /// Set the harness the built-in Just do it phase runs on, as the set's next revision.
    #[operation(name = "setJustDoItProvider", kind = "mutation", response = JustDoItSetFoundOutput, response_variant = "JustDoItSetFound")]
    SetJustDoItProvider { provider: String },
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
    use super::super::permission_sets::PermissionProjectResolution;
    use super::LinkedPlacement;
    use super::ProjectPatchRow;
    use super::{
        FinishedProjectWork, LinkRow, LinkedStageSet, ProjectBuild, ReadinessReport, ResearcherRow, ResearcherSession,
        StageDraftRow, StageGateKind, SuggestionRow, TrialRow, WorkItemRow, WorkItemState,
    };
    use super::{PermissionAssignment, PermissionDefinition};
    use crate::ticket::StageDefinition;
    use corv::PolicyEntry;
    use serde::{Deserialize, Serialize};
    use uuid::Uuid;
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum WorkshopResponse {
        DirectBriefStored {
            brief_id: Uuid,
        },
        DirectBriefsWoken,
        PermissionSetCreated {
            set_id: String,
        },
        PermissionVersionSaved {
            revision: i64,
        },
        PermissionSetRenamed {
            set_id: String,
        },
        PermissionSetDeleted {
            set_id: String,
        },
        PermissionSetsListed {
            definitions: Vec<PermissionDefinition>,
            assignments: Vec<PermissionAssignment>,
        },
        PermissionTargetResolved {
            entries: Vec<PolicyEntry>,
            workspace_entries: Vec<PolicyEntry>,
            project_targets: Vec<PermissionProjectResolution>,
            report_entries: Vec<PolicyEntry>,
        },
        PermissionSetAttached {
            assignment: PermissionAssignment,
        },
        PermissionSetDetached {
            assignment_id: String,
        },
        PermissionVersionApplied {
            assignment_id: String,
            revision: i64,
        },
        PermissionAssignmentsReordered {
            assignment_ids: Vec<String>,
        },
        StageBuildingBlocksListed {
            flow_node_kinds: Vec<String>,
            gate_kinds: Vec<StageGateKind>,
        },
        // --- bill evidence (subtask 14) ---
        RoomBillEvidenceSubmitted {
            evidence_id: Uuid,
        },
        ResearcherRoomBillAwarded,
        // --- submissions (subtask 04) ---
        SuggestionSubmitted {
            suggestion: SuggestionRow,
        },
        SuggestionDismissed {
            suggestion_id: String,
        },
        TrialProposed {
            trial: TrialRow,
        },
        TrialComparisonRecorded {
            trial: TrialRow,
        },
        ReadinessChecked {
            report: ReadinessReport,
        },
        SuggestionsListed {
            suggestions: Vec<SuggestionRow>,
        },
        TrialsListed {
            trials: Vec<TrialRow>,
        },
        TrialStarted {
            trial: TrialRow,
        },
        // --- acceptance (subtask 07) ---
        WorkAccepted {
            work_item_id: Uuid,
            revision: i64,
        },
        // --- project patch (subtask 13) ---
        ProjectPatchProposed {
            patch_id: Uuid,
        },
        ProjectPatchesListed {
            patches: Vec<ProjectPatchRow>,
        },
        ProjectPatchApplied {
            patch_id: Uuid,
        },
        ProjectPatchDismissed {
            patch_id: Uuid,
        },
        WorkLinked {
            link: LinkRow,
        },
        WorkListed {
            items: Vec<WorkItemRow>,
        },
        ProjectBuildsListed {
            builds: Vec<ProjectBuild>,
        },
        BuildSaved {
            work_item_id: Uuid,
            revision: i64,
        },
        BuildDeleted {
            work_item_id: Uuid,
        },
        FinishedWorkListed {
            projects: Vec<FinishedProjectWork>,
        },
        LinksListed {
            links: Vec<LinkRow>,
        },
        // --- stages apply (subtask 08) ---
        LinkedStageDefinitionsListed {
            /// Every linked stage, flattened across sets.
            definitions: Vec<StageDefinition>,
            sets: Vec<LinkedStageSet>,
        },
        // --- terrain apply (subtask 12) ---
        LinkedPlacementFound {
            placement: Option<LinkedPlacement>,
        },
        LinkedPlacementApplied,
        StageDraftProposed {
            draft: StageDraftRow,
        },
        StageDraftsListed {
            drafts: Vec<StageDraftRow>,
        },
        StageSetSaved {
            work_item_id: Uuid,
            revision: i64,
            link: Option<LinkRow>,
        },
        StageDraftDismissed {
            draft_id: Uuid,
        },
        StageSetMovedToDrafts {
            draft: StageDraftRow,
        },
        StageSetStateChanged {
            work_item_id: Uuid,
            state: WorkItemState,
        },
        JustDoItSetFound {
            set: LinkedStageSet,
        },
        ResearchersListed {
            researchers: Vec<ResearcherRow>,
        },
        ResearcherSessionOpened {
            session: ResearcherSession,
        },
        TrialsChanged,
        WorkChanged,
        LinksChanged,
        SuggestionsChanged,
        DraftsChanged,
        PermissionsChanged,
    }
}
pub use responses::{
    BuildDeletedOutput, BuildSavedOutput, DirectBriefStoredOutput, FinishedWorkListedOutput, JustDoItSetFoundOutput,
    LinkedPlacementAppliedOutput, LinkedPlacementFoundOutput, LinkedStageDefinitionsListedOutput, LinksListedOutput,
    PermissionAssignmentsReorderedOutput, PermissionSetAttachedOutput, PermissionSetCreatedOutput,
    PermissionSetDeletedOutput, PermissionSetDetachedOutput, PermissionSetRenamedOutput, PermissionSetsListedOutput,
    PermissionTargetResolvedOutput, PermissionVersionAppliedOutput, PermissionVersionSavedOutput,
    ProjectBuildsListedOutput, ProjectPatchAppliedOutput, ProjectPatchDismissedOutput, ProjectPatchProposedOutput,
    ProjectPatchesListedOutput, ReadinessCheckedOutput, ResearcherRoomBillAwardedOutput, ResearcherSessionOpenedOutput,
    ResearchersListedOutput, RoomBillEvidenceSubmittedOutput, StageBuildingBlocksListedOutput,
    StageDraftDismissedOutput, StageDraftProposedOutput, StageDraftsListedOutput, StageSetMovedToDraftsOutput,
    StageSetSavedOutput, StageSetStateChangedOutput, SuggestionDismissedOutput, SuggestionSubmittedOutput,
    SuggestionsListedOutput, TrialComparisonRecordedOutput, TrialProposedOutput, TrialStartedOutput,
    TrialsListedOutput, WorkAcceptedOutput, WorkLinkedOutput, WorkListedOutput, WorkshopResponse,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum WorkshopBroadcast {
    Permissions,
    Trials,
    Work,
    Links,
    Suggestions,
    Drafts,
}
