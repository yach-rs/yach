mod actor;
mod actor_dispatch;
mod agent_project;
mod blame;
mod branches;
mod build_remote;
mod canvas_context;
mod change_publish;
mod delegation_ops;
mod doc_inspector;
mod instructions;
mod local_binding;
mod machine_ops;
mod member_work;
mod move_here;
mod my_day_routine;
mod profile_history_transfer;
mod profile_settings_transfer;
mod profile_transfer;
mod project_crud;
pub use profile_transfer::{
    ProfileImportEntry, ProfileImportFailure, ProfileImportKind, ProfileImportNote, ProfileImportOutcome,
    ProfileImportSummary,
};
mod promotion;
mod prompts;
mod session_messaging;
pub(crate) mod share_coverage;
mod sharing_invitation_ops;
mod sharing_member_ops;
mod sharing_recovery;
mod sharing_response_ops;
mod sharing_work;
mod sonya_session;
mod ticket_order;
pub use agent_project::ensure_sonya_project;
pub use my_day_routine::ensure_my_day_task;
pub(crate) use sonya_session::scope_for_session;
pub use sonya_session::{EnsureMode, SonyaScope};
pub use sonya_session::{
    bootstrap_nudges, ensure_researcher_session, list_builtin_agent_sessions, project_sonya_provider,
    switch_agent_provider,
};
pub mod canvas;
pub mod delegation;
mod domain;
mod handle;
pub(crate) mod knowledge_summary;
#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod message_responses;
mod messages;
mod received_changes;
mod received_reviews;
mod records;
mod remote_build;
mod remote_changes;
mod remote_records;
mod removal;
mod repository_tree;
mod shared_records;
pub use messages::{
    AcceptReceivedReviewFilesInput, AddReceivedReviewNoteInput, ReadReceivedReviewInput,
    ReceivedReviewFilesAcceptedOutput, ReceivedReviewNoteAddedOutput, ReceivedReviewReadOutput,
    ReceivedReviewRegistrationRetriedOutput, ReceivedReviewSubmittedOutput, RetryReceivedReviewRegistrationInput,
    SubmitReceivedReviewInput,
};
pub use received_changes::ReceivedChange;
pub use received_reviews::{
    ReceivedFileDiff, ReceivedFileReview, ReceivedFileSection, ReceivedFileSectionContent, ReceivedPathEntry,
    ReceivedReviewAcceptance, ReceivedReviewAnchor, ReceivedReviewDraft, ReceivedReviewNote, ReceivedReviewRead,
    ReceivedReviewRegistration, ReceivedReviewRegistrationOutcome, ReceivedReviewRegistrationState, ReceivedReviewSeen,
    ReceivedReviewSide, ReceivedReviewWriteOutcome, received_change_paths, received_file_diff,
};
pub use shared_records::{ReceivedAttestation, ReceivedCacheState, ReceivedStory, ReceivedStoryNotice};
mod rotation_delivery;
pub use removal::RemovalStatus;
mod schema_history;
#[cfg(any(test, feature = "test-support"))]
pub use messages::{ProjectRequest, ProjectRequestPayload, ProjectResponse};
pub(crate) use schema_history::{ProjectSchemaSnapshot, read_active_schema_snapshot};
mod routine_events;
mod routine_handoff;
mod routine_revision;
mod routine_source_activation;
mod routine_source_announce;
mod routine_source_decision;
mod routine_source_discovery;
mod routine_source_dispatch;
mod routine_source_fire;
mod routine_source_registrations;
mod routine_sources;
mod routines;
mod scripts;
mod settings_ops;
mod stage_review;
pub(crate) mod transfer;
mod types;
mod vaults;
mod workbooks;
pub(crate) mod workspace;
mod workspace_ops;
pub use records::{ExecutionDisposition, ProjectExecutionRecord, PublicationAttestation, PublicationSnapshot};
pub use routine_sources::{
    AnnounceRoutineSourceAction, DiscoveredRoutineSource, RoutineMessageSummary, RoutinePullRequestSummary,
    RoutineSourceAcknowledgement, RoutineSourceAdmissionReason, RoutineSourceAnnounceOutcome,
    RoutineSourceAnnounceRefusal, RoutineSourceDiscovery, RoutineSourceFireOutcome, RoutineSourceKind,
    RoutineSourcePair, RoutineSourcePulse, RoutineSourceSelector, RoutineSourceSummary, RoutineTaskActivationState,
};
pub use types::{
    LiveReviewBasis, ReviewBasis, ReviewBasisState, ReviewBasisUnavailable, ReviewCommitPair, ReviewDiffLine,
    ReviewDiffLineKind, ReviewDiffOutcome, ReviewDiffSection, ReviewEntryKind, ReviewEntryState, ReviewFileDiff,
    ReviewHunk, ReviewLandingDelta, ReviewPathDelta, ReviewRecordedLanding, ReviewSectionEvidence, ReviewTaskLink,
};
pub use workspace::{ProjectBranch, ProjectDirtyCount, ProjectGitHistory, ProjectHistoryCommit, ProjectRefComparison};
pub use workspace::{RecordColumnError, RecordColumns};

pub use canvas::CanvasErrorReason;
pub use delegation::{DelegationError, client::DelegationClientError, launch::ReceiverPreparationError};
pub use domain::{ProjectDomain, ProjectSudoService};
pub(crate) use messages::PublishCollaboratorChangeInput;
pub(crate) use messages::PurgePreservedSourceInput;
pub(crate) use messages::RegisterPrivateArchiveInput;
pub use messages::{
    EnsureSonyaScopeSessionInput, GetSonyaScopeForSessionInput, ListResearcherSessionsInput,
    ListSonyaScopeSessionsInput, ResearcherSession, SonyaScopeSession, dispatch_ensure_sonya_scope_session,
    dispatch_get_sonya_scope_for_session, dispatch_list_researcher_sessions, dispatch_list_sonya_scope_sessions,
};
pub use messages::{HelloWorldPreparedOutput, PrepareHelloWorldInput, dispatch_prepare_hello_world};
pub use messages::{
    ListProjectTicketsInput, ProjectFoundOutput, ProjectTasksListedOutput, ProjectTicketsListedOutput,
    ProjectsListedOutput, ResearcherSessionsListedOutput, SonyaScopeForSessionFoundOutput,
    SonyaScopeSessionEnsuredOutput, SonyaScopeSessionsListedOutput, WorkbooksListedOutput,
};
pub use messages::{ReadPublicationContextInput, ReadPublicationRecordsInput};
pub use messages::{ReadReviewBasisInput, ReadReviewFileDiffInput, ReviewBasisReadOutput, ReviewFileDiffReadOutput};
pub use profile_history_transfer::{
    ProjectDecision, ProjectImportEntry, ProjectImportOutcome, ProjectMapping, TicketImportCounts,
};
pub use remote_build::BuildTargetMachine;
pub use remote_build::{
    AdmissionHandoff, AdmissionRecord, AdmissionState, BuildRequester, CancelAnswer, Confirmation, RemoteBuildState,
    RemoteDelegation, RemoteOutcome, RemoteReportNotice, RemoteRole,
};
pub use transfer::{FetchError, TransferError};
pub use types::KnownTransferProject;
pub use workspace::WorkspaceError;
#[cfg(any(test, feature = "test-support"))]
type TestService = std::sync::Arc<dyn ProjectSudoService>;

#[cfg(any(test, feature = "test-support"))]
pub fn unavailable_test_service() -> TestService {
    let (service, receiver) = domain::ProjectSudoServiceImpl::channel(1);
    drop(receiver);
    service
}

/// A live service channel for recording privileged requests in isolated tests.
#[cfg(test)]
pub(super) fn recording_test_service() -> (TestService, tokio::sync::mpsc::Receiver<ProjectRequest>) {
    let (service, receiver) = domain::ProjectSudoServiceImpl::channel(8);
    (service, receiver)
}

pub use blame::{BlameResult, BlameRun, BlameSource, BlameUnavailableReason, blame};
pub use doc_inspector::{DocClassification, DocInspection, DocReference, ProjectVaultSelection};
pub use instructions::{
    InstructionEntry, InstructionInventory, InstructionKind, ProjectText, RepositoryTextError, TEXT_LIMIT,
    WorkspaceFiles, index_workspace_files, list_workspace_files, read_confined_file, read_provider_image_bytes,
    read_repository_text,
};
pub use messages::BindProjectRootInput;
pub(crate) use messages::CheckRecordDependencyInput;
pub(crate) use messages::EnsureResearcherProjectInput;
pub use messages::HandOffProjectTaskInput;
pub use messages::ImportPairedProfileInput;
pub use messages::LandingOutcome;
pub(crate) use messages::LaunchDelegatedStageInput;
pub(crate) use messages::LaunchDelegatedTrialInput;
pub(crate) use messages::PrepareStageReviewWorkspaceInput;
pub use messages::PromoteVaultNoteInput;
pub use messages::ReadDelegationForFlowInput;
pub(crate) use messages::ReadDelegationReviewInput;
pub(crate) use messages::ReadTicketFileEvidenceInput;
pub use messages::ReplaceMissingResearcherSessionInput;
pub(crate) use messages::ResolveTicketCommitInput;
pub use messages::SetProjectArchivedInput;
pub use messages::StagePairingAdoptionInput;
pub(crate) use messages::{AcknowledgeDelegatedTrialInput, ReadDelegatedTrialInput};
pub(crate) use messages::{
    ApplyDirectMergeInput, CleanupDirectMergeInput, DirectMergeLocation, DirectMergeRefusal, DirectMergeResult,
    PrepareDirectMergeLocationInput, RollbackUnpinnedMergeLocationInput,
};
pub(crate) use messages::{ApplyTaskRevisionInput, RestoreTaskRevisionInput};
pub use messages::{
    ApproveWorkspaceSetupCommandInput, ListWorkspaceSetupInput, WorkspaceSetupListedOutput,
    dispatch_list_workspace_setup,
};
pub use messages::{BuildTargetsListedOutput, ListBuildTargetsInput, dispatch_list_build_targets};
pub use messages::{
    CaptureTaskInput, LandExecutionInput, ReadLandedAttributionInput, ReadLandedFileInput, ReadStageLandingInput,
    ReadWorkLocationInput, SaveWorkspaceIntentInput, SetWorkspaceCancelModeInput,
};
pub use messages::{
    CheckOutBranchInput, CreateBranchInput, DeleteBranchInput, SetBuildLogDirInput, SetComparisonBaseInput,
    SetProjectLogoInput,
};
pub(crate) use messages::{
    CleanupMergeBackInput, PrepareMergeBackWorktreeInput, VerifyMergeBackResultInput, WriteMergeBackResultInput,
};
pub use messages::{CompareProjectUserCopyInput, dispatch_compare_project_user_copy};
pub use messages::{ConfirmConnectionInput, ConnectionIntent};
pub use messages::{
    CreateProjectInput, GetProjectInput, ListProjectsInput, ProjectLogoReadOutput, ReadLogoInput,
    dispatch_create_project, dispatch_get_project, dispatch_list_projects, dispatch_read_logo,
};
pub use messages::{
    DecideSharingMemberInput, InviteSharingMemberInput, ListSharingAcceptancesInput,
    ReadMyCollectiveParticipationInput, RegisterMemberMachineInput, RemoveSharingMemberInput, SetChainPolicyInput,
    SetMemberPowerInput, SetMyValidatorSplitInput, SetShareGrantInput, dispatch_decide_sharing_member,
    dispatch_invite_sharing_member, dispatch_list_sharing_acceptances, dispatch_read_my_collective_participation,
    dispatch_register_member_machine, dispatch_remove_sharing_member, dispatch_set_chain_policy,
    dispatch_set_member_power, dispatch_set_my_validator_split, dispatch_set_share_grant,
};
pub use messages::{
    DeleteReceivedChangeInput, DismissReceivedChangeNoticeInput, ListReceivedChangesInput, OpenReceivedChangeInput,
    ReadReceivedChangeInput, ReceivedChangeDeletedOutput, ReceivedChangeNoticeDismissedOutput,
    ReceivedChangeOpenedOutput, ReceivedChangeReadOutput, ReceivedChangesListedOutput, dispatch_delete_received_change,
    dispatch_dismiss_received_change_notice, dispatch_list_received_changes, dispatch_open_received_change,
    dispatch_read_received_change,
};
pub use messages::{
    DeleteWorkbookInput, ListWorkbooksInput, LocateWorkbookFileInput, ResolveWorkbooksInput, SaveWorkbookInput,
    SetDocumentWorkbooksInput, dispatch_delete_workbook, dispatch_list_workbooks, dispatch_locate_workbook_file,
    dispatch_resolve_workbooks, dispatch_save_workbook, dispatch_set_document_workbooks,
};
pub use messages::{
    DismissReceivedStoryNoticeInput, ListReceivedStoriesInput, ListReceivedStoryNoticesInput, OpenReceivedStoryInput,
    dispatch_dismiss_received_story_notice, dispatch_list_received_stories, dispatch_list_received_story_notices,
    dispatch_open_received_story,
};
pub(crate) use messages::{DispatchRemoteBuildInput, RecordBuildAdmissionInput, RequestRemoteBuildCancelInput};
pub use messages::{
    EnableProjectSharingInput, ReadProjectSharingInput, dispatch_enable_project_sharing, dispatch_read_project_sharing,
};
pub use messages::{GetCommitInstructionsInput, SetCommitInstructionsInput, dispatch_get_commit_instructions};
pub use messages::{GetProjectCanvasContextInput, dispatch_get_project_canvas_context};
pub use messages::{GetProjectVaultInput, SetProjectVaultRootInput, dispatch_get_project_vault};
pub use messages::{
    InspectProjectDocInput, ListProjectInstructionsInput, ReadProjectInstructionInput, dispatch_inspect_project_doc,
    dispatch_list_project_instructions, dispatch_read_project_instruction,
};
pub(crate) use messages::{InterruptDelegatedStageInput, LandDelegatedStageInput};
pub(crate) use messages::{
    LandedReleaseRefusal, LandedReleaseStatus, ReadMergeBackEligibilityInput, ReleaseLandedExecutionInput,
};
pub use messages::{
    ListExecutionRecordsInput, OpenExecutionRecordInput, dispatch_list_execution_records,
    dispatch_open_execution_record,
};
pub(crate) use messages::{ListExecutorDelegationsInput, RequestBuildAuthorizationInput};
pub use messages::{ListMachineRemovalsInput, ListRotationDeliveriesInput, StartMachineRemovalInput};
pub use messages::{ListPairedProjectsInput, PairedProjectsListedOutput};
pub use messages::{
    ListProjectSlotDefinitionsInput, ProjectBroadcast, dispatch_list_project_slot_definitions,
    project_operation_descriptors_with_root_error,
};
pub use messages::{ListProjectTasksInput, dispatch_list_project_routines};
pub use messages::{
    ListProjectTicketOrderInput, SetProjectTicketOrderInput, dispatch_list_project_ticket_order,
    dispatch_set_project_ticket_order,
};
pub use messages::{ListSharingReceiptsInput, dispatch_list_sharing_receipts};
pub use messages::{ReadProjectChecksInput, dispatch_read_project_checks};
pub use messages::{ReadProjectDirtyCountInput, dispatch_read_project_dirty_count};
pub(crate) use messages::{ReadProjectGitHistoryInput, dispatch_read_project_git_history};
pub use messages::{RenameProjectInput, dispatch_rename_project};
pub use messages::{RespondToSharingInvitationInput, dispatch_respond_to_sharing_invitation};
pub use repository_tree::{
    RepositoryEntry, RepositoryEntryKind, RepositoryPathUnavailable, bounded_directory as bounded_repository_directory,
    directory as repository_directory, eligible_file as eligible_repository_file, tree as repository_tree,
};
pub use types::SharingInvitationResponse;
pub use workbooks::{
    ResolvedWorkbooks, Workbook, WorkbookFile, WorkbookFileRef, WorkbookFileRole, WorkbookLevel, WorkbookLocation,
    WorkbookText,
};
pub use workspace::{SetupFile, SetupHook, WorkspaceSetupCommand};
// --- tasks apply (subtask 09) ---
pub use messages::{AttachProjectTaskInput, dispatch_attach_project_routine};
pub use messages::{DiscoverProjectRoutineSourcesInput, dispatch_discover_project_routine_sources};
pub(crate) use messages::{ReadCurrentScriptsInput, ReadLandingColumnsInput};
pub use messages::{ResolveCanvasScriptInput, dispatch_resolve_canvas_script};
pub use scripts::{CanvasTab, ResolvedCanvasScript, ScriptSurface};
pub use scripts::{CanvasTabScripts, CapturedCanvasScripts, ProjectCanvasScripts, ProjectFlyoverSection};
pub use types::FileEvidenceAttempt;
pub(crate) use types::SessionMessageSource;
pub(crate) use types::StageReviewWorkspace;
pub use types::{CaptureCompleter, LandedLineAttribution, LandedSnapshotBinding};
pub use types::{CommitInstructions, Project, ProjectLandingState, ProjectWorkspaceIntent};
pub use types::{
    MemberMachineCertificationState, MemberParticipationStatus, ProjectChecksRead, ProjectMachineKind,
    ProjectMyCollectiveParticipation, ProjectSharingNotice, ProjectSharingState,
};
pub use types::{
    ProjectError, ProjectRecordDependency, ProjectSlotDefinition, ProjectTaskOutcome, ProjectTaskView,
    ProjectTicketCommit, validate_slot_value,
};
pub use types::{ProjectFileNote, ProjectFileNoteReason};
pub(crate) use types::{ProjectFileState, TicketFileEvidence};
pub use types::{
    SessionMessageDestination, SessionMessageOutcome, SessionMessageRefusal, SessionMessageReply, TicketMessageOutcome,
};
pub use types::{SharingReceipt, SharingReceiptPhase, SharingReceiptResponseState};

const CREATE_PROJECT_SQL: &str = include_str!("queries/create_project.sql");
const GET_PROJECT_SQL: &str = include_str!("queries/get_project.sql");
const LIST_PROJECTS_SQL: &str = include_str!("queries/list_projects.sql");
const RENAME_PROJECT_SQL: &str = include_str!("queries/rename_project.sql");
