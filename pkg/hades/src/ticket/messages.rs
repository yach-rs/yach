use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowId, NodeExecutionId};
use corv::{DiscussError, DiscussSessionId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::gate::StageRunBasis;
use crate::workshop::BuildStep;

use super::build_attribution::BuildAttribution;
use super::capabilities::{CapabilitySubject, FlowPermissionGrant, PermissionRule, PermissionSet};
use super::capture::TicketLandingCapture;
use super::domain::TicketDomain;
use super::join_results::JoinOutcome;
use super::my_work::MyWorkCaller;
use super::read_model::{TicketDetail, TicketReadView};
use super::record_levels::TicketRecordView;
use super::session::{SessionDriver, SessionStageResolution};
use super::types::{
    BuildGrant, BuildResult, BuildRun, InteractiveConfig, MyWork, PublicationContext, SequenceDefinition,
    StageIdentity, StageLaunch, Ticket, TicketError, TicketId, TicketState,
};

/// One upcoming definition and the stage identity it retains, if any.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct UpcomingStageEntry {
    #[serde(default)]
    pub origin: Option<u32>,
    #[serde(flatten)]
    pub definition: SequenceDefinition,
}

/// A ticket request delivered to the owning actor.
pub struct TicketRequest {
    pub payload: TicketRequestPayload,
    pub reply_to: oneshot::Sender<Result<TicketResponse, TicketError>>,
}

/// Public ticket creation and read operations.
#[aves::bus_requests(marker = TicketDomain, context = BusRpcContext, root_error = TicketError, domain_error = TicketError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TicketRequestPayload {
    #[operation(name = "createTicket", kind = "mutation", response = TicketCreatedOutput, response_variant = "TicketCreated")]
    CreateTicket {
        project_id: String,
        title: String,
        entries: Vec<SequenceDefinition>,
        #[serde(default)]
        creation_key: Option<String>,
        #[serde(default)]
        work_instruction: Option<String>,
    },
    #[operation(name = "createJustDoIt", kind = "mutation", response = JustDoItCreatedOutput, response_variant = "JustDoItCreated")]
    /// Create a ticket from the built-in Just do it phase set, with the typed text as its work instruction.
    CreateJustDoIt {
        project_id: String,
        title: String,
        #[serde(default)]
        creation_key: Option<String>,
        #[serde(default)]
        work_instruction: Option<String>,
    },
    /// A Just do it creation after its phases were read from the built-in set, off the mailbox.
    #[serde(skip)]
    CreateResolvedJustDoIt {
        project_id: String,
        title: String,
        entries: Vec<SequenceDefinition>,
        creation_key: Option<String>,
        work_instruction: Option<String>,
    },
    #[operation(name = "setUpcomingStages", kind = "mutation", response = UpcomingStagesSetOutput, response_variant = "UpcomingStagesSet")]
    SetUpcomingStages {
        ticket_id: TicketId,
        from_stage: u32,
        entries: Vec<UpcomingStageEntry>,
        /// The next_shape_revision value read with the draft.
        #[serde(default)]
        expected_revision: Option<i64>,
    },
    #[operation(name = "setStagePlacement", kind = "mutation", response = StagePlacementSetOutput, response_variant = "StagePlacementSet")]
    SetStagePlacement {
        ticket_id: TicketId,
        stage_number: u32,
        machine: Option<MachineIssuerId>,
    },
    #[operation(name = "renameTicket", kind = "mutation", response = TicketRenamedOutput, response_variant = "TicketRenamed")]
    RenameTicket { ticket_id: TicketId, title: String },
    #[operation(name = "renameStage", kind = "mutation", response = StageRenamedOutput, response_variant = "StageRenamed")]
    RenameStage {
        ticket_id: TicketId,
        stage_number: u32,
        name: String,
    },
    #[operation(name = "refreshStageBase", kind = "mutation", response = StageBaseRefreshedOutput, response_variant = "StageBaseRefreshed")]
    RefreshStageBase { ticket_id: TicketId, stage_number: u32 },
    /// Record the source branch for an unstarted isolated stage.
    #[privileged(reason = "Only the user may select a takeoff override")]
    #[serde(skip)]
    SetTakeoffOverride {
        ticket_id: TicketId,
        stage_number: u32,
        branch: String,
    },
    /// Resolve the interactive session for the current merge-back attempt.
    #[privileged(reason = "Only the user may resolve a merge-back session")]
    #[serde(skip)]
    ResolveMergeBackSession {
        ticket_id: TicketId,
        stage_number: u32,
        attempt_id: Uuid,
        returned_commit: String,
    },
    /// Retry a failed merge-back, optionally selecting another unpinned destination.
    #[privileged(reason = "Only the user may rerun merge-back")]
    #[serde(skip)]
    RerunMergeBack {
        ticket_id: TicketId,
        stage_number: u32,
        destination: Option<String>,
    },
    /// Record a message prepared by the attributed stage session.
    #[operation(name = "recordPreparedCommitMessage", kind = "mutation", response = PreparedCommitMessageRecordedOutput, response_variant = "PreparedCommitMessageRecorded")]
    RecordPreparedCommitMessage {
        ticket_id: TicketId,
        stage_number: u32,
        message: String,
    },
    /// Internal request bound to a verified preparation session.
    #[serde(skip)]
    AttributedPreparedCommitMessage {
        ticket_id: TicketId,
        stage_number: u32,
        message: String,
        node_execution_id: NodeExecutionId,
    },
    #[operation(name = "retryReview", kind = "mutation", response = ReviewRetriedOutput, response_variant = "ReviewRetried")]
    RetryReview {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        member_key: String,
    },
    #[operation(name = "requestMessagingApproval", kind = "mutation", response = MessagingApprovalRequestedOutput, response_variant = "MessagingApprovalRequested")]
    RequestMessagingApproval {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        connection_id: String,
        provider: String,
        destination: String,
        duration_seconds: u64,
    },
    #[operation(name = "getTicket", kind = "query", response = TicketFoundOutput, response_variant = "TicketFound")]
    GetTicket { ticket_id: TicketId },
    #[operation(name = "currentGateTarget", kind = "query", response = CurrentGateTargetReadOutput, response_variant = "CurrentGateTargetRead")]
    CurrentGateTarget { ticket_id: TicketId },
    #[operation(name = "getTicketRecord", kind = "query", response = TicketRecordFoundOutput, response_variant = "TicketRecordFound")]
    GetTicketRecord { ticket_id: TicketId },
    #[operation(name = "listTickets", kind = "query", response = TicketsListedOutput, response_variant = "TicketsListed")]
    ListTickets { project_id: Option<String> },
    #[operation(name = "listTicketViews", kind = "query", response = TicketViewsListedOutput, response_variant = "TicketViewsListed")]
    ListTicketViews { project_id: Option<String> },
    #[operation(name = "getTicketDetail", kind = "query", response = TicketDetailFoundOutput, response_variant = "TicketDetailFound")]
    GetTicketDetail { ticket_id: TicketId },
    #[operation(name = "upsertTicketValue", kind = "mutation", response = TicketValueUpsertedOutput, response_variant = "TicketValueUpserted")]
    UpsertTicketValue {
        ticket_id: TicketId,
        name: String,
        value: Value,
    },
    /// Add a tag to a ticket; an existing tag is unchanged.
    #[operation(name = "addTicketTag", kind = "mutation", response = TicketTagAddedOutput, response_variant = "TicketTagAdded")]
    AddTicketTag { ticket_id: TicketId, tag: String },
    #[privileged(reason = "Project captures durable ticket values for landing and canvas checks")]
    #[serde(skip)]
    CaptureTicketValues { ticket_id: TicketId },
    #[privileged(reason = "Project captures a child landing through the Ticket owner")]
    #[serde(skip)]
    CaptureLanding {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Publishing verifies the actual ticket publication execution")]
    #[serde(skip)]
    ReadPublicationContext {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[operation(name = "launchCurrentStage", kind = "mutation", response = StageLaunchedOutput, response_variant = "StageLaunched")]
    LaunchCurrentStage { ticket_id: TicketId },
    #[privileged(reason = "Startup safely recovers an absent child execution")]
    #[serde(skip)]
    RecoverMissingStage {
        ticket_id: TicketId,
        stage_number: u32,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Only the user may approve completed ticket work")]
    #[serde(skip)]
    ApproveStage {
        ticket_id: TicketId,
        stage_number: u32,
        run: StageRunBasis,
        #[serde(default)]
        destination_override: Option<String>,
        #[serde(default)]
        prepared_message_edit: Option<String>,
    },
    #[privileged(reason = "Only the user may authorize a build for a phase")]
    #[serde(skip)]
    SetBuildGrant {
        project_id: String,
        set_work_item_id: Uuid,
        phase_flow_id: FlowId,
        build_id: Uuid,
    },
    #[privileged(reason = "Only the user may revoke a phase build authorization")]
    #[serde(skip)]
    ClearBuildGrant {
        project_id: String,
        set_work_item_id: Uuid,
        phase_flow_id: FlowId,
        build_id: Uuid,
    },
    #[privileged(reason = "Only the user may run a build without a phase grant")]
    #[serde(skip)]
    RunBuildAsUser { ticket_id: TicketId, build_id: Uuid },
    #[privileged(reason = "Project authorizes the assigned executor's current stage build")]
    #[serde(skip)]
    AuthorizeRemoteBuild {
        delegation_id: Uuid,
        execution_id: FlowExecutionId,
        build_id: Option<Uuid>,
        build_name: Option<String>,
    },
    /// Run an approved build in the caller's current phase. Supply exactly one of buildId or exact buildName.
    #[operation(name = "runBuild", kind = "mutation", response = BuildStartedOutput, response_variant = "BuildStarted")]
    RunBuild {
        build_id: Option<Uuid>,
        build_name: Option<String>,
    },
    /// An internal request bound to a verified caller.
    #[serde(skip)]
    AttributedRunBuild {
        build_id: Option<Uuid>,
        build_name: Option<String>,
        attribution: BuildAttribution,
    },
    /// Execute an authorized build in the verified local executor workspace.
    #[serde(skip)]
    ExecutorRunBuild {
        session_id: DiscussSessionId,
        build_id: Uuid,
        build_name: String,
        steps: Vec<BuildStep>,
        workspace: PathBuf,
        log_dir: Option<String>,
    },
    /// Wait for one of your phase's build runs to finish, up to 150 seconds. Returns its state, exit code, failure
    /// category and the paths of its stdout and stderr logs, never their content; call again while it is running.
    #[operation(name = "awaitBuildResult", kind = "query", response = BuildResultAwaitedOutput, response_variant = "BuildResultAwaited")]
    AwaitBuildResult { run_id: Uuid },
    /// An internal request bound to a verified caller's phase.
    #[serde(skip)]
    AttributedAwaitBuildResult {
        run_id: Uuid,
        ticket_id: TicketId,
        stage_number: u32,
    },
    #[privileged(reason = "Only the user may read private build output")]
    #[serde(skip)]
    ListBuildRuns { ticket_id: TicketId },
    #[privileged(reason = "Running build attribution is private session data")]
    #[serde(skip)]
    ListRunningBuilds,
    #[privileged(reason = "Only the user may read private build output")]
    #[serde(skip)]
    ReadBuildRun { run_id: Uuid },
    /// Call this first: your project, ticket and phase, the folder you work in and the builds you may run,
    /// resolved from your verified identity. Sessions outside a ticket phase learn what kind of session they are.
    #[operation(name = "myWork", kind = "query", response = MyWorkFoundOutput, response_variant = "MyWorkFound")]
    MyWork,
    /// An internal request bound to a verified caller.
    #[serde(skip)]
    AttributedMyWork { caller: MyWorkCaller },
    #[operation(name = "listBuildGrants", kind = "query", response = BuildGrantsListedOutput, response_variant = "BuildGrantsListed")]
    ListBuildGrants { project_id: String },
    #[privileged(reason = "Only the user may cancel a ticket's remaining work")]
    #[serde(skip)]
    CancelTicket { ticket_id: TicketId },
    #[privileged(reason = "Only the user may cancel a ticket's remaining work")]
    #[serde(skip)]
    ArchiveTicket { ticket_id: TicketId },
    #[privileged(reason = "Startup reconciles durable ticket execution state")]
    #[serde(skip)]
    ReconcileSequences,
    #[operation(name = "getSessionDriver", kind = "query", response = SessionDriverFoundOutput, response_variant = "SessionDriverFound")]
    GetSessionDriver { session_id: DiscussSessionId },
    #[operation(name = "resolveSessionStage", kind = "query", response = SessionStageResolvedOutput, response_variant = "SessionStageResolved")]
    ResolveSessionStage { session_id: DiscussSessionId },
    #[operation(name = "readSessionTicketState", kind = "query", response = SessionTicketStateReadOutput, response_variant = "SessionTicketStateRead")]
    ReadSessionTicketState { session_id: DiscussSessionId },
    #[operation(name = "listArchivedTicketSessions", kind = "query", response = ArchivedTicketSessionsListedOutput, response_variant = "ArchivedTicketSessionsListed")]
    ListArchivedTicketSessions,
    /// Every chat that belongs to one ticket: its Sonya, stage, interrupted, review and delegated sessions.
    #[operation(name = "listTicketSessions", kind = "query", response = TicketSessionsListedOutput, response_variant = "TicketSessionsListed")]
    ListTicketSessions { ticket_id: TicketId },
    #[operation(name = "listPermissionSets", kind = "query", response = PermissionSetsListedOutput, response_variant = "PermissionSetsListed")]
    ListPermissionSets,
    #[operation(name = "addPermissionSet", kind = "mutation", response = PermissionSetAddedOutput, response_variant = "PermissionSetAdded")]
    AddPermissionSet { id: String, name: String },
    #[operation(name = "setPermissionRules", kind = "mutation", response = PermissionRulesSetOutput, response_variant = "PermissionRulesSet")]
    SetPermissionRules {
        project_id: Option<String>,
        id: String,
        rules: Vec<PermissionRule>,
    },
    #[operation(name = "setCapabilityReferences", kind = "mutation", response = CapabilityReferencesSetOutput, response_variant = "CapabilityReferencesSet")]
    SetCapabilityReferences {
        project_id: String,
        set_id: String,
        references: Vec<String>,
    },
    #[operation(name = "setGlobalCapabilityReferences", kind = "mutation", response = GlobalCapabilityReferencesSetOutput, response_variant = "GlobalCapabilityReferencesSet")]
    SetGlobalCapabilityReferences { set_id: String, references: Vec<String> },
    #[operation(name = "setCapabilityAssignment", kind = "mutation", response = CapabilityAssignmentSetOutput, response_variant = "CapabilityAssignmentSet")]
    SetCapabilityAssignment {
        project_id: String,
        subject: CapabilitySubject,
        set_ids: Vec<String>,
    },
    #[operation(name = "resolveCapabilityAssignment", kind = "query", response = CapabilityAssignmentResolvedOutput, response_variant = "CapabilityAssignmentResolved")]
    ResolveCapabilityAssignment {
        project_id: String,
        subject: CapabilitySubject,
    },
    #[operation(name = "setFlowPermissionGrant", kind = "mutation", response = FlowPermissionGrantSetOutput, response_variant = "FlowPermissionGrantSet")]
    SetFlowPermissionGrant {
        flow_id: FlowId,
        permission_set_id: String,
        granted: bool,
    },
    #[operation(name = "grantPermissionSetToFlow", kind = "mutation", response = FlowPermissionGrantedOutput, response_variant = "FlowPermissionGranted")]
    GrantPermissionSetToFlow { flow_id: FlowId, permission_set_id: String },
    #[operation(name = "withholdPermissionSetFromFlow", kind = "mutation", response = FlowPermissionWithheldOutput, response_variant = "FlowPermissionWithheld")]
    WithholdPermissionSetFromFlow { flow_id: FlowId, permission_set_id: String },
    #[operation(name = "listFlowPermissionGrants", kind = "query", response = FlowPermissionGrantsListedOutput, response_variant = "FlowPermissionGrantsListed")]
    ListFlowPermissionGrants { flow_id: FlowId },
    #[operation(name = "resolveProjectCapabilities", kind = "query", response = ProjectCapabilitiesResolvedOutput, response_variant = "ProjectCapabilitiesResolved")]
    ResolveProjectCapabilities { project_id: String },
    #[privileged(reason = "Ticket attaches resolved capabilities when composing a child flow")]
    #[serde(skip)]
    AttachProjectCapabilities {
        project_id: String,
        flow_id: FlowId,
        permission_set_ids: Vec<String>,
    },
    #[privileged(reason = "Only the user may hand session control to a harness")]
    #[serde(skip)]
    HandOverSession { session_id: DiscussSessionId },
    #[privileged(reason = "Only the user may bring session control back to Yach")]
    #[serde(skip)]
    TakeBackSession { session_id: DiscussSessionId },
    #[privileged(reason = "Join outcomes record internal session continuity evidence")]
    #[serde(skip)]
    RecordJoinOutcome { outcome: JoinOutcome },
    #[privileged(reason = "Join outcomes are internal session continuity evidence")]
    #[serde(skip)]
    GetJoinOutcome { session_id: DiscussSessionId },
    #[privileged(reason = "Project reads its ticket identities from the Ticket owner")]
    #[serde(skip)]
    ListProjectTicketIds { project_id: String },
    #[privileged(reason = "User verifies the durable Just-do-it stage marker")]
    #[serde(skip)]
    IsJustDoItStage { ticket_id: TicketId, stage_number: u32 },
    #[privileged(reason = "Only Flow may start an interactive stage session")]
    #[serde(skip)]
    StartInteractiveSession {
        stage: StageIdentity,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        config: InteractiveConfig,
        execution_root: PathBuf,
        leader_override: Option<String>,
    },
    #[privileged(reason = "Only Flow may tick an interactive stage session")]
    #[serde(skip)]
    TickInteractiveSession {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Only Flow may cancel an interactive stage session")]
    #[serde(skip)]
    CancelInteractiveSession {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "The Discuss stream reports terminal session failures internally")]
    #[serde(skip)]
    RecordInteractiveFailure {
        session_id: DiscussSessionId,
        error: DiscussError,
    },
    #[privileged(reason = "Ticket session reconnect uses its recorded execution directory")]
    #[serde(skip)]
    GetInteractiveSessionRoot { session_id: DiscussSessionId },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{
        BTreeMap, BuildGrant, BuildResult, BuildRun, BuildStep, DiscussSessionId, FlowPermissionGrant, JoinOutcome,
        MyWork, PathBuf, PermissionSet, PublicationContext, SessionDriver, SessionStageResolution, StageLaunch, Ticket,
        TicketDetail, TicketId, TicketLandingCapture, TicketReadView, TicketRecordView, TicketState, Uuid, Value,
    };
    use serde::{Deserialize, Serialize};

    /// Responses from the ticket actor.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum TicketResponse {
        TakeoffOverrideSet,
        MergeBackSessionResolved,
        MergeBackRerun,
        PreparedCommitMessageRecorded,
        PublicationContextRead {
            context: PublicationContext,
        },
        TicketCreated {
            ticket: Ticket,
        },
        JustDoItCreated {
            ticket: Ticket,
        },
        UpcomingStagesSet {
            ticket: Ticket,
        },
        TicketFound {
            ticket: Ticket,
        },
        CurrentGateTargetRead {
            stage_number: Option<u32>,
        },
        TicketRecordFound {
            record: TicketRecordView,
        },
        TicketsListed {
            tickets: Vec<Ticket>,
        },
        TicketViewsListed {
            tickets: Vec<TicketReadView>,
        },
        TicketDetailFound {
            detail: TicketDetail,
        },
        TicketValueUpserted,
        TicketTagAdded,
        StagePlacementSet,
        StageRenamed,
        TicketRenamed {
            ticket: Ticket,
        },
        StageBaseRefreshed,
        ReviewRetried {
            attempt_number: u32,
        },
        MessagingApprovalRequested {
            request_id: String,
            attempt_number: u32,
            status: String,
        },
        TicketValuesCaptured {
            values: BTreeMap<String, Value>,
        },
        LandingCaptured {
            capture: Option<TicketLandingCapture>,
        },
        StageLaunched {
            launch: StageLaunch,
        },
        StageApproved,
        BuildGrantSet,
        BuildGrantCleared,
        BuildGrantsListed {
            grants: Vec<BuildGrant>,
        },
        BuildRunsListed {
            runs: Vec<BuildRun>,
        },
        RunningBuildsListed {
            sessions: Vec<Option<DiscussSessionId>>,
        },
        BuildRunRead {
            run: BuildRun,
        },
        BuildStarted {
            run: BuildRun,
        },
        MyWorkFound {
            work: MyWork,
        },
        BuildResultAwaited {
            result: BuildResult,
        },
        RemoteBuildAuthorized {
            build_id: Uuid,
            build_name: String,
            steps: Vec<BuildStep>,
        },
        TicketCancellationRequested {
            ticket: Ticket,
        },
        TicketArchiveRequested {
            ticket_id: TicketId,
            pending: bool,
        },
        SequencesReconciled,
        ProjectTicketIdsListed {
            ticket_ids: Vec<String>,
        },
        JustDoItStageChecked {
            marked: bool,
        },
        SessionDriverFound {
            driver: SessionDriver,
        },
        SessionStageResolved {
            resolution: SessionStageResolution,
        },
        SessionTicketStateRead {
            state: Option<TicketState>,
        },
        ArchivedTicketSessionsListed {
            session_ids: Vec<DiscussSessionId>,
        },
        TicketSessionsListed {
            session_ids: Vec<DiscussSessionId>,
        },
        PermissionSetsListed {
            permission_sets: Vec<PermissionSet>,
            references: std::collections::BTreeMap<String, Vec<String>>,
        },
        PermissionSetAdded {
            permission_set: PermissionSet,
        },
        PermissionRulesSet {
            permission_set: PermissionSet,
        },
        CapabilityReferencesSet,
        GlobalCapabilityReferencesSet,
        CapabilityAssignmentSet,
        CapabilityAssignmentResolved {
            permission_sets: Vec<PermissionSet>,
            direct_set_ids: Vec<String>,
        },
        FlowPermissionGrantSet {
            grant: FlowPermissionGrant,
        },
        FlowPermissionGranted {
            grant: FlowPermissionGrant,
        },
        FlowPermissionWithheld {
            grant: FlowPermissionGrant,
        },
        FlowPermissionGrantsListed {
            grants: Vec<FlowPermissionGrant>,
        },
        ProjectCapabilitiesResolved {
            permission_sets: Vec<PermissionSet>,
        },
        ProjectCapabilitiesAttached {
            grants: Vec<FlowPermissionGrant>,
        },
        SessionHandedOver,
        SessionTakenBack,
        JoinOutcomeRecorded,
        JoinOutcomeFound {
            outcome: Option<JoinOutcome>,
        },
        InteractiveSessionStarted {
            session_id: DiscussSessionId,
        },
        InteractiveSessionTicked {
            decision: Option<crate::gate::DecisionKind>,
        },
        InteractiveSessionCancelled,
        InteractiveFailureRecorded,
        InteractiveSessionRootFound {
            execution_root: Option<PathBuf>,
        },
    }
}

pub use responses::{
    ArchivedTicketSessionsListedOutput, BuildGrantClearedOutput, BuildGrantSetOutput, BuildGrantsListedOutput,
    BuildResultAwaitedOutput, BuildRunReadOutput, BuildRunsListedOutput, BuildStartedOutput,
    CapabilityAssignmentResolvedOutput, CapabilityAssignmentSetOutput, CapabilityReferencesSetOutput,
    CurrentGateTargetReadOutput, FlowPermissionGrantSetOutput, FlowPermissionGrantedOutput,
    FlowPermissionGrantsListedOutput, FlowPermissionWithheldOutput, GlobalCapabilityReferencesSetOutput,
    InteractiveFailureRecordedOutput, InteractiveSessionCancelledOutput, InteractiveSessionRootFoundOutput,
    InteractiveSessionStartedOutput, InteractiveSessionTickedOutput, JoinOutcomeFoundOutput, JoinOutcomeRecordedOutput,
    JustDoItCreatedOutput, JustDoItStageCheckedOutput, LandingCapturedOutput, MergeBackRerunOutput,
    MergeBackSessionResolvedOutput, MessagingApprovalRequestedOutput, MyWorkFoundOutput, PermissionRulesSetOutput,
    PermissionSetAddedOutput, PermissionSetsListedOutput, PreparedCommitMessageRecordedOutput,
    ProjectCapabilitiesAttachedOutput, ProjectCapabilitiesResolvedOutput, ProjectTicketIdsListedOutput,
    PublicationContextReadOutput, RemoteBuildAuthorizedOutput, ReviewRetriedOutput, SequencesReconciledOutput,
    RunningBuildsListedOutput, SessionDriverFoundOutput, SessionHandedOverOutput, SessionStageResolvedOutput, SessionTakenBackOutput,
    SessionTicketStateReadOutput, StageApprovedOutput, StageBaseRefreshedOutput, StageLaunchedOutput,
    StagePlacementSetOutput, StageRenamedOutput, TakeoffOverrideSetOutput, TicketArchiveRequestedOutput,
    TicketCancellationRequestedOutput, TicketCreatedOutput, TicketDetailFoundOutput, TicketFoundOutput,
    TicketRecordFoundOutput, TicketRenamedOutput, TicketResponse, TicketSessionsListedOutput, TicketTagAddedOutput,
    TicketValueUpsertedOutput, TicketValuesCapturedOutput, TicketViewsListedOutput, TicketsListedOutput,
    UpcomingStagesSetOutput,
};

/// Changes to ticket records.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TicketBroadcast {
    TicketCreated {
        ticket_id: TicketId,
        project_id: String,
    },
    /// Durable ticket data changed; consumers should reread the ticket projection.
    TicketChanged {
        ticket_id: TicketId,
    },
    /// A local build run's recorded state or output changed.
    BuildRunChanged {
        ticket_id: Option<TicketId>,
        run_id: Uuid,
    },
    /// A session's control or continuity evidence changed.
    SessionChanged {
        session_id: DiscussSessionId,
    },
    /// A flow's capability grants changed.
    FlowCapabilitiesChanged {
        flow_id: FlowId,
    },
    /// User-wide capability definitions changed.
    GlobalCapabilitiesChanged,
}
