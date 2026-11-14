mod actor;
mod approve;
mod capabilities;
mod capture;
mod completion;
mod compose;
mod decisions;
mod domain;
mod engine;
mod handle;
mod interactive_node;
mod join_results;
mod launch;
mod messages;
mod placement;
mod read_model;
mod reconcile;
mod record_levels;
mod session;
mod session_tooling;
mod settle;
mod shape;
mod storage_error;
mod types;
mod values;

pub(crate) use capabilities::{CAPABILITIES_SECTION, CapabilitySettings, CapabilityStore};
pub(crate) use compose::configure_graph_agents;
pub(crate) use messages::{ListTicketsInput, dispatch_list_tickets};
pub(crate) use messages::{RefreshStageBaseInput, dispatch_refresh_stage_base};
pub(crate) use read_model::{TicketCanvasScripts, archived_detail};
pub(crate) use session_tooling::compose_project_chat_tooling;
pub(crate) use types::StageLandingState;
pub(crate) use values::canvas_fields;

pub use capabilities::CapabilitySubject;
pub use domain::{TicketDomain, TicketSudoService};
pub use messages::{
    ApproveStageInput, CaptureLandingInput, CaptureTicketValuesInput, CreateJustDoItInput,
    GetInteractiveSessionRootInput, GetJoinOutcomeInput, GetSessionDriverInput, GetTicketDetailInput, GetTicketInput,
    HandOverSessionInput, IsJustDoItStageInput, LaunchCurrentStageInput, ListProjectTicketIdsInput,
    ListTicketViewsInput, ReconcileSequencesInput, RecordInteractiveFailureInput, SetStagePlacementInput,
    TakeBackSessionInput, TicketBroadcast, dispatch_create_just_do_it, dispatch_get_session_driver,
    dispatch_get_ticket, dispatch_get_ticket_detail, dispatch_launch_current_stage, dispatch_list_ticket_views,
    dispatch_set_stage_placement, ticket_operation_descriptors_with_root_error,
};
pub use read_model::{CurrentFactKind, TicketDetail, TicketReadView};
pub use record_levels::RecordDisplayLevel;
pub use session::SessionDriver;
pub use storage_error::TicketStorageError;
pub use types::{
    ApprovalBehavior, EntryStatus, FinishedStage, ProjectId, SequenceDefinition, Ticket, TicketError, TicketId,
    TicketState,
};

#[cfg(test)]
mod test_support;
#[cfg(test)]
pub(super) use test_support::{
    TicketRequest, TicketRequestPayload, TicketResponse, test_service_channel, unavailable_test_service,
};
