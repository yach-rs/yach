//! Dispatch for applying accepted Workshop revisions to projects.

use std::path::Path;

use async_trait::async_trait;
use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;

use crate::project::ProjectSudoService;
use crate::user::WorkshopRoom;

pub(super) use super::types::AppliedTarget;
use super::types::{LinkRow, WorkRevision};

/// Services available to the room-specific application implementation.
pub(super) struct ApplyContext<'a> {
    pub(super) config_dir: &'a Path,
    pub(super) bus_context: &'a BusRpcContext,
    pub(super) project: &'a ServiceReader<dyn ProjectSudoService>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ApplyFailure {
    // --- context delivery (subtask 11) ---
    InvalidContext,
    UnknownKnowledge,
    KnowledgeUnavailable,
    ContextUnavailable,
    // --- stages apply (subtask 08) ---
    InvalidStage,
    InvalidGate,
    PermissionReadFailed,
    UnknownPermissionSet,
    // --- terrain apply (subtask 12) ---
    InvalidTerrain,
    MachineNotAdmitted,
    // --- publication apply (subtask 10) ---
    InvalidPublication,
    PublicationNameTaken,
    PublicationUnavailable,
    // --- tasks apply (subtask 09) ---
    InvalidTask,
    TaskUnavailable,
    TaskRevisionNotApplied,
    TaskNotOwnerLocal,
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
        WorkshopRoom::Publication => &super::apply_publication::PublicationApplier,
        WorkshopRoom::Context => &super::apply_context::ContextApplier,
        WorkshopRoom::Terrain => &super::apply_terrain::TerrainApplier,
    }
}
