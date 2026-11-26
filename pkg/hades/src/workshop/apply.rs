//! Dispatch for applying accepted Workshop revisions to projects.

use std::path::Path;

use async_trait::async_trait;
use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;
use thiserror::Error;

use crate::project::ProjectSudoService;
use crate::tasks::TaskError;
use crate::user::WorkshopRoom;

use super::apply_builds::BuildValidationError;
pub(super) use super::types::AppliedTarget;
use super::types::{LinkRow, WorkRevision};

/// Services available to the room-specific application implementation.
pub(super) struct ApplyContext<'a> {
    pub(super) config_dir: &'a Path,
    pub(super) bus_context: &'a BusRpcContext,
    pub(super) project: &'a ServiceReader<dyn ProjectSudoService>,
}

#[derive(Debug, Error)]
pub(super) enum ApplyFailure {
    #[error(transparent)]
    InvalidBuild(#[from] BuildValidationError),
    #[error("This room keeps no library work")]
    NoLibraryWork,
    // --- stages apply (subtask 08) ---
    #[error("The phase definition is invalid")]
    InvalidStage,
    #[error("The selected gate policy is unavailable for this project")]
    InvalidGate,
    #[error("Project permission sets could not be read")]
    PermissionReadFailed,
    #[error("A selected permission set is unavailable for this project")]
    UnknownPermissionSet,
    #[error("Workshop response could not be received")]
    TaskEligibilityReadFailed(#[source] TaskError),
    #[error("This phase set's task schemas are not attached to this project")]
    TaskSchemasUnattached,
    // --- terrain apply (subtask 12) ---
    #[error("Workshop input is invalid")]
    InvalidTerrain,
    #[error("Machine is not admitted or is unavailable")]
    MachineNotAdmitted,
    // --- publication apply (subtask 10) ---
    #[error("Workshop input is invalid")]
    InvalidPublication,
    #[error("A publication profile with this name already exists")]
    PublicationNameTaken,
    #[error("The publication profile could not be applied")]
    PublicationUnavailable,
    // --- tasks apply (subtask 09) ---
    #[error("Workshop input is invalid")]
    InvalidTask,
    #[error("Task unavailable")]
    TaskUnavailable,
    #[error("Revision not applied")]
    TaskRevisionNotApplied,
    #[error("Task is not owned by this machine")]
    TaskNotOwnerLocal,
    #[error("Task handoff is in progress")]
    TaskHandoffInProgress,
}

#[async_trait]
pub(super) trait RoomApplier: Send + Sync {
    async fn apply(
        &self,
        ctx: &ApplyContext<'_>,
        link: &LinkRow,
        revision: &WorkRevision,
    ) -> Result<AppliedTarget, ApplyFailure>;
}

pub(super) fn applier(room: WorkshopRoom) -> &'static dyn RoomApplier {
    match room {
        WorkshopRoom::Stages => &super::apply_stages::StagesApplier,
        WorkshopRoom::Tasks => &super::apply_tasks::TasksApplier,
        WorkshopRoom::Build => &super::apply_builds::BuildApplier,
        WorkshopRoom::Publication => &super::apply_publication::PublicationApplier,
        WorkshopRoom::Context => &NoLibraryApplier,
        WorkshopRoom::Terrain => &super::apply_terrain::TerrainApplier,
    }
}

/// Context keeps no library work, so nothing of it can be applied to a project.
struct NoLibraryApplier;

#[async_trait]
impl RoomApplier for NoLibraryApplier {
    async fn apply(&self, _: &ApplyContext<'_>, _: &LinkRow, _: &WorkRevision) -> Result<AppliedTarget, ApplyFailure> {
        Err(ApplyFailure::NoLibraryWork)
    }
}
