mod actor;
// --- bill evidence (subtask 14) ---
mod bill_evidence;
mod bill_verify;
// --- project patch (subtask 13) ---
mod project_patch;
// --- acceptance (subtask 07) ---
mod accept;
// --- links (subtask 07) ---
mod apply;
mod apply_context;
mod apply_publication;
mod apply_stages;
mod apply_tasks;
mod links;
// --- context delivery (subtask 11) ---
mod apply_terrain;
mod context_materialize;
mod intents;
// --- submissions (subtask 04) ---
mod domain;
mod forwarder;
mod handle;
mod messages;
mod readiness;
mod records;
mod researchers;
mod submissions;
mod trials;
mod types;
// --- context trial (subtask 06) ---
mod observer;
mod trials_context;
mod trials_publication;
mod trials_terrain;

pub(crate) use context_materialize::{
    ContextSkillFile, TeamEntry, compose_context_skill_ids, read_context_skill, read_context_teams,
};
pub(crate) use domain::{WorkshopDomain, WorkshopSudoService};
pub(crate) use messages::DismissSuggestionInput;
pub(crate) use messages::{CopyWorkInput, LinkWorkInput, ListWorkshopLinksInput, dispatch_list_workshop_links};
pub(crate) use messages::{
    GetLinkedPublicationPinInput, ListLinkedStageDefinitionsInput, dispatch_get_linked_publication_pin,
    dispatch_list_linked_stage_definitions,
};
pub(crate) use messages::{
    ListWorkshopFinishedWorkInput, ListWorkshopIntentsInput, ListWorkshopResearchersInput,
    ListWorkshopSuggestionsInput, ListWorkshopTrialsInput, ListWorkshopWorkInput, StartIntentInput,
    StartSuggestedIntentInput, dispatch_list_workshop_finished_work, dispatch_list_workshop_intents,
    dispatch_list_workshop_researchers, dispatch_list_workshop_suggestions, dispatch_list_workshop_trials,
    dispatch_list_workshop_work,
};
pub(crate) use messages::{OpenResearcherSessionInput, dispatch_open_researcher_session};
pub(crate) use messages::{WorkshopBroadcast, workshop_operation_descriptors_with_root_error};
// --- context delivery (subtask 11) ---
pub(crate) use messages::{AcceptWorkshopTrialInput, RunTrialInput, SwitchWorkInput, UnlinkWorkInput};
pub(crate) use messages::{CheckWorkshopReadinessInput, dispatch_check_workshop_readiness};
pub(crate) use messages::{GetLinkedContextTeamInput, dispatch_get_linked_context_team};
pub(crate) use messages::{
    MaterializeDelegatedContextInput, RecordContextLaunchInput, RecordContextLaunchSessionInput,
};
// --- project patch (subtask 13) ---
pub(crate) use messages::{
    ApproveProjectPatchInput, DismissProjectPatchInput, ListWorkshopProjectPatchesInput,
    dispatch_list_workshop_project_patches,
};
pub(crate) use trials::trial_supports_acceptance;
pub(crate) use types::{
    AppliedTarget, ComparisonOutcome, ContextPayload, EvidenceReference, IntentRow, IntentState, LinkMode, LinkRow,
    LinkedContextTeam, MissingInput, ProjectPatchRow, ProjectPatchStatus, ROOM_PAYLOAD_VERSION, ReadinessCheck,
    ReadinessReport, ResearcherRow, RoomPayload, SuggestionKind, SuggestionRow, SuggestionState, TerrainScope,
    TrialRow, TrialStatus, WorkItemRow, WorkshopError,
};
