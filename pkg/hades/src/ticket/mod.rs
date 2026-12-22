mod actor;
pub(crate) mod approve;
mod archive;
pub(crate) mod archive_artifact;
pub use archive_artifact::collaborator::{
    CollaboratorArtifact, CollaboratorDocument, CollaboratorFile, CollaboratorPatches, CollaboratorTask,
    CollaboratorTree,
};
mod archived;
mod arrangement;
mod build_attribution;
mod build_grants;
mod build_remote;
mod build_runs;
mod build_store;
mod build_targeting;
mod capture;
mod collaborator_share;
mod completion;
pub(crate) mod compose;
mod debate;
pub(crate) mod debate_node;
mod debate_outcome;
mod decisions;
mod domain;
mod engine;
pub mod file_review;
mod files;
mod handle;
mod history_export;
mod history_import;
mod interactive_node;
mod join_results;
mod launch;
mod merge_back_compose;
mod merge_back_node;
mod merge_back_terminal;
mod messages;
mod my_allocation;
mod my_work;
mod placement;
#[expect(
    clippy::disallowed_macros,
    reason = "Agent prompts are model input, not interface text"
)]
mod prompts;
mod queries;
mod read_model;
mod reconcile;
mod record_levels;
mod review;
mod session;
mod settle;
mod shape;
mod storage_error;
mod tags;
mod types;
mod values;

pub use types::{HELLO_WORLD_CREATION_KEY, hello_world_ready};

pub use build_grants::BuildGrantDeny;
pub use build_targeting::{
    AdmissionVerdict, BuildChoice, BuildDefault, BuildDispatchRole, BuildOmission, BuildOutputChannel,
    BuildOutputFrame, BuildOutputLengths, BuildTarget, BuildTargeting, RemoteBuildFinish, RemoteBuildPhase,
    recorded_log_paths,
};
pub(crate) use compose::configure_graph_agents;
#[cfg(feature = "qa")]
pub use compose::single_node as qa_single_node;
pub use compose::{InstructionEligibility, instruction_eligibility, interactive_child};
pub use file_review::{
    FileReviewAcceptance, FileReviewAnchor, FileReviewBatch, FileReviewBatchFile, FileReviewCoverage, FileReviewDraft,
    FileReviewEvidence, FileReviewNote, FileReviewNoteDraft, FileReviewNotePlacement, FileReviewSide, FileReviewState,
    FileReviewUnit, FileReviewVerdict, FileReviewWriteOutcome, SubmittedFileReview,
};
pub use file_review::{FileReviewTaskTitle, LOCAL_USER_KEY, TicketFileReviewAggregate};
pub use files::{TicketFileEntry, TicketFileNote, TicketFileNoteKind, TicketFileState, TicketFilesAggregate};
pub use messages::AuthorizeRemoteBuildInput;
pub use messages::CancelBuildRunInput;
pub use messages::{
    AppendRemoteBuildOutputInput, BuildAdmissionConfirmedOutput, BuildAllowedMachineClearedOutput,
    BuildAllowedMachineSetOutput, BuildDefaultClearedOutput, BuildDefaultReadOutput, BuildDefaultSetOutput,
    BuildTargetingListedOutput, ClaimRemoteBuildRunInput, ClearBuildAllowedMachineInput, ClearBuildDefaultInput,
    ConfirmBuildAdmissionInput, FallbackBuildAsUserInput, FinishRemoteBuildInput, ListBuildTargetingInput,
    MarkRemoteBuildUnknownInput, PrepareRemoteExecutionInput, ReadBuildDefaultInput, RemoteBuildFactsUpdatedOutput,
    RemoteBuildFinishedOutput, RemoteBuildOutputAppendedOutput, RemoteBuildRunClaimedOutput,
    RemoteBuildUnknownMarkedOutput, SetBuildAllowedMachineInput, SetBuildDefaultInput, UpdateRemoteBuildFactsInput,
    dispatch_list_build_targeting, dispatch_read_build_default,
};
pub use messages::{
    BuildGrantsListedOutput, ClearBuildGrantInput, ListBuildGrantsInput, SetBuildGrantInput, dispatch_list_build_grants,
};
pub use messages::{
    BuildRunReadOutput, ListBuildRunsInput, ListRunningBuildsInput, ReadBuildRunInput, RunBuildAsUserInput,
    RunningBuildsListedOutput,
};
pub use messages::{CreateTicketInput, dispatch_create_ticket};
pub use messages::{ExportTicketHistoryInput, TicketHistoryExportedOutput, dispatch_export_ticket_history};
pub use messages::{
    GetTicketHistoryInput, ImportTicketHistoryInput, TicketHistoryFoundOutput, TicketHistoryImportedOutput,
    dispatch_get_ticket_history,
};
pub use messages::{
    JustDoItCreatedOutput, StageLaunchedOutput, TicketCreatedOutput, TicketDetailFoundOutput, TicketFoundOutput,
    TicketRenamedOutput, TicketViewsListedOutput, TicketsListedOutput,
};
pub use messages::{ListTicketsInput, dispatch_list_tickets};
pub use messages::{RefreshStageBaseInput, dispatch_refresh_stage_base};
pub use messages::{RenameStageInput, dispatch_rename_stage};
pub use messages::{ResolveSessionStageInput, SessionStageResolvedOutput, dispatch_resolve_session_stage};
pub(crate) use read_model::StageReceipts;
pub use read_model::{TicketCanvasScripts, archived_detail};
pub use types::BuildGrant;
pub(crate) use types::BuildNameMatch;
pub use types::{
    ArchivedBuild, ArchivedChat, ArchivedChatEvent, ArchivedChatEventKind, ArchivedDocument, ArchivedDocumentVersion,
    ArchivedField, ArchivedGalleryImage, ArchivedLogAvailability, ArchivedProvenance, ArchivedReceipt, ArchivedReopen,
    ArchivedReview, ArchivedShape, ArchivedStagePlan, ArchivedTask, ArchivedTicketDetail, ArchivedTicketRead,
    ArchivedTicketSummary,
};
pub use types::{BuildFailure, BuildRun, BuildRunState, DEFAULT_BUILD_LOG_DIR, build_log_paths};
pub use types::{
    CloseReason, CurrentFactText, LandingNote, LaunchFailure, RecordNote, ReopenReason, ReopenSource,
    StageLandingState, TicketSessionIdentity,
};
pub(crate) use values::canvas_fields;

pub use domain::{TicketDomain, TicketSudoService};
pub use messages::GetRecordedSessionRootInput;
pub use messages::ListArchivedTicketsInput;
pub use messages::ReadArchivedTicketInput;
pub use messages::ReadPublicationContextInput;
pub use messages::ReadWorkbookMessageInput;
pub use messages::ShareArchivedTicketInput;
pub use messages::{
    AddFileReviewNoteInput, FileReviewWrittenOutput, FileReviewsFoundOutput, MyFileReviewsInput,
    SetFileReviewAcceptanceInput, SubmitFileReviewInput, dispatch_my_file_reviews,
};
pub use messages::{
    AddTicketTagInput, ApproveStageInput, ArchiveTicketInput, CancelTicketInput, CaptureLandingInput,
    CaptureTicketValuesInput, CreateJustDoItInput, CurrentGateTargetInput, GetInteractiveSessionRootInput,
    GetJoinOutcomeInput, GetSessionDriverInput, GetTicketDetailInput, GetTicketInput, HandOverSessionInput,
    IsJustDoItStageInput, LaunchCurrentStageInput, ListArchivedTicketSessionsInput, ListProjectTicketIdsInput,
    ListTicketSessionsInput, ListTicketViewsInput, ReadSessionTicketStateInput, ReconcileSequencesInput,
    RecordInteractiveFailureInput, RemoveTicketTagInput, RenameTicketInput, RequestMessagingApprovalInput,
    RerunMergeBackInput, ResolveMergeBackSessionInput, RetryReviewInput, SetStagePlacementInput,
    SetTakeoffOverrideInput, SetUpcomingStagesInput, TakeBackSessionInput, TicketBroadcast, UpcomingStageEntry,
    dispatch_add_ticket_tag, dispatch_create_just_do_it, dispatch_current_gate_target, dispatch_get_session_driver,
    dispatch_get_ticket, dispatch_get_ticket_detail, dispatch_launch_current_stage,
    dispatch_list_archived_ticket_sessions, dispatch_list_ticket_sessions, dispatch_list_ticket_views,
    dispatch_read_session_ticket_state, dispatch_remove_ticket_tag, dispatch_rename_ticket,
    dispatch_request_messaging_approval, dispatch_retry_review, dispatch_set_stage_placement,
    dispatch_set_upcoming_stages, ticket_operation_descriptors_with_root_error,
};
pub use messages::{ReadTicketFileReviewInput, TicketFileReviewReadOutput};
pub use messages::{ReadTicketFilesInput, TicketFilesReadOutput};
pub use read_model::{
    CurrentFactKind, GateReadView, ReconciliationStatus, ReviewPurpose, ReviewStatus, StagePlacementView, TicketDetail,
    TicketReadView, TicketStageDetail,
};
pub use record_levels::RecordDisplayLevel;
pub use session::{SessionDriver, SessionStageResolution};
pub use storage_error::TicketStorageError;
pub use types::CapabilitySubject;
pub use types::TicketEntry;
pub use types::{
    ApprovalBehavior, ChildSource, CommitPreparation, EntryStatus, FinishedStage, InteractiveConfig,
    InteractiveSessionState, MergeBackConfig, MergeBackState, ProjectId, SequenceDefinition, StageDefinition,
    StageTakeoffRecord, StageWorkspace, Ticket, TicketError, TicketId, TicketState, WorkshopProvenance,
};
pub use types::{NewChatChoice, NewChatLaunch};
pub use types::{
    TicketHistoryDefinitionKind, TicketHistoryImportOutcome, TicketHistoryImportResult, TicketHistoryOutcome,
    TicketHistoryRecord, TicketHistoryRejection, TicketHistoryStage,
};

#[cfg(any(test, feature = "test-support"))]
mod test_support;
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{
    TicketRequest, TicketRequestPayload, TicketResponse, test_service_channel, unavailable_test_service,
};
