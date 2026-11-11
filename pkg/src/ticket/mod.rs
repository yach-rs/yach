mod actor;
mod approve;
mod capture;
mod completion;
mod compose;
mod decisions;
mod engine;
mod opening_effect;
mod opening_effects;
mod read_model;
mod reconcile;
mod record_levels;
mod settle;
mod shape;
mod values;
pub(crate) use values::canvas_fields;
mod capabilities;
mod domain;
mod handle;
mod interactive_node;
mod launch;
mod messages;
mod session;
mod storage_error;
// Compatibility fixtures preserve pre-dissolution assertions; they are never runtime services.
#[cfg(test)]
mod legacy_completion_tests;
#[cfg(test)]
mod legacy_composition_tests;
#[cfg(test)]
mod legacy_test_service;
#[cfg(test)]
use legacy_test_service::ReadinessService;
#[cfg(test)]
use storage_error::TicketStorageError as ReadinessError;
mod join_results;
mod types;

pub use domain::{TicketDomain, TicketSudoService};
pub use messages::{GetJoinOutcomeInput, HandOverSessionInput, TakeBackSessionInput};
pub use messages::{GetSessionDriverInput, dispatch_get_session_driver};
pub use messages::{GetTicketInput, dispatch_get_ticket};
pub use messages::{ListProjectTicketIdsInput, TicketBroadcast, ticket_operation_descriptors_with_root_error};
#[cfg(test)]
pub(super) type TicketRequest = messages::TicketRequest;
#[cfg(test)]
pub(super) type TicketRequestPayload = messages::TicketRequestPayload;
#[cfg(test)]
pub(super) type TicketResponse = messages::TicketResponse;
#[cfg(test)]
type TestService = std::sync::Arc<dyn TicketSudoService>;

#[cfg(test)]
pub(super) fn unavailable_test_service() -> TestService {
    let (service, receiver) = domain::TicketSudoServiceImpl::channel(1);
    drop(receiver);
    service
}
pub use types::{
    ApprovalBehavior, EntryStatus, FinishedStage, ProjectId, SequenceDefinition, Ticket, TicketError, TicketId,
    TicketState,
};
pub(crate) const TICKETS_SQL: &str = include_str!("queries/0015_tickets.sql");
pub(crate) const INTERACTIVE_SESSIONS_SQL: &str = include_str!("queries/0016_interactive_sessions.sql");
pub(crate) const STAGE_LAUNCHES_SQL: &str = include_str!("queries/0017_stage_launches.sql");
pub(crate) const SEQUENCE_STATE_SQL: &str = include_str!("queries/0018_sequence_state.sql");
pub(crate) const SETTLE_SQL: &str = include_str!("queries/0019_settle.sql");
pub(crate) const OPENING_EFFECT_SQL: &str = include_str!("queries/0020_opening_effect.sql");
pub(crate) const TICKET_SHAPE_HISTORY_SQL: &str = include_str!("queries/0021_ticket_shape_history.sql");
pub(crate) const SESSION_TRACKER_SQL: &str = include_str!("queries/0003_session_tracker.sql");
pub(crate) const HANDOFF_ATTEMPTS_SQL: &str = include_str!("queries/0023_handoff_attempts.sql");
pub(crate) const PERMISSION_SETS_SQL: &str = include_str!("queries/0002_permission_sets.sql");
pub(crate) const FLOW_COMPLETION_SQL: &str = include_str!("queries/0004_flow_completion.sql");
pub use messages::ApproveStageInput;
pub use messages::CaptureLandingInput;
pub use messages::CaptureTicketValuesInput;
pub use messages::CreateJustDoItInput;
pub use messages::ReconcileSequencesInput;
pub use messages::{GetInteractiveSessionRootInput, RecordInteractiveFailureInput};
pub use messages::{
    GetTicketDetailInput, ListTicketViewsInput, dispatch_get_ticket_detail, dispatch_list_ticket_views,
};
pub use messages::{LaunchCurrentStageInput, dispatch_launch_current_stage};
pub(crate) use read_model::TicketCanvasScripts;
pub use read_model::{CurrentFactKind, TicketDetail, TicketReadView};
pub use record_levels::RecordDisplayLevel;
pub use session::SessionDriver;
pub use storage_error::TicketStorageError;
pub(crate) const TICKET_VALUES_SQL: &str = include_str!("queries/0022_ticket_values.sql");
#[cfg(test)]
use capabilities::CapabilityStore;
pub(crate) use capabilities::{CAPABILITIES_SECTION, CapabilitySettings};
