//! Pure, backend-owned contract for agent-authored ticket canvases.

mod blocks;
mod builtins;
mod check;
mod engine;
mod version;

pub use blocks::CanvasErrorReason;
pub use blocks::{
    AccordionSection, CanvasBlock, CanvasError, CanvasErrorKind, CanvasValidationError, CommandCall, CommandScope,
    CommitItem, DiagramEdge, DiagramNode, DrawingElement, GraphCommit, GraphDirection, GraphLanding, GraphSummary,
    StatusKind, project_change_map,
};
pub use builtins::{
    CanvasBuiltins, CanvasCommit, CanvasController, CanvasDecision, CanvasDisplayLevel, CanvasGate, CanvasGateState,
    CanvasLanding, CanvasReview, CanvasRule, CanvasSelection, CanvasSelectionKind, CanvasSession, CanvasSlotValue,
    CanvasStage, CanvasStageStatus, CanvasSurface, CanvasTicket, CanvasVote,
};
pub use builtins::{
    ProjectCanvasActors, ProjectCanvasAgent, ProjectCanvasAvailability, ProjectCanvasCredentialState,
    ProjectCanvasDelivery, ProjectCanvasPeer, ProjectCanvasPusher, ProjectCanvasPusherUnavailable,
    ProjectCanvasPushers, ProjectCanvasReadiness, ProjectCanvasStagePlacement, ProjectCanvasTicketRef,
    ProjectCanvasUser,
};
pub use builtins::{
    ProjectCanvasContext, ProjectCanvasDocument, ProjectCanvasKnowledge, ProjectCanvasOwnershipArea,
    ProjectCanvasOwnershipStatus,
};
pub use builtins::{ProjectCanvasKnowledgeErrorKind, ProjectCanvasKnowledgeStatus};
pub(crate) use check::{CanvasCheckContext, check_script_set};
pub use engine::{CanvasEngine, evaluate_script};
pub(crate) use version::{CURRENT_CANVAS_VERSION, CanvasScript, CanvasScriptSet, upgrade_script_set};
