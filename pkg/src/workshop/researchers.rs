use std::path::{Path, PathBuf};

use async_trait::async_trait;
use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use corv::{DiscussSessionId, SessionLaunchConfig};

use crate::project::{
    EnsureResearcherProjectInput, ProjectSudoService, ensure_researcher_session, ensure_sonya_project,
    project_sonya_provider,
};
use crate::ticket::ProjectId;
use crate::utils::database::open_local_db;
use crate::utils::error::YachError;

use super::types::{WorkshopError, WorkshopRoom};

const GET_RESEARCHER: &str = include_str!("queries/get_researcher_project.sql");
const SAVE_RESEARCHER: &str = include_str!("queries/save_researcher_project.sql");

pub(super) struct SessionSpec<'a> {
    pub room: WorkshopRoom,
    pub project_id: &'a str,
    pub provider: &'a str,
}

pub(super) fn session_error(error: YachError) -> WorkshopError {
    match error {
        YachError::Discuss(source) => WorkshopError::ResearcherDiscussUnavailable(source),
        _ => WorkshopError::ResearcherUnavailable,
    }
}

#[async_trait]
pub(super) trait ResearcherSessions: Send + Sync {
    async fn ensure_project(&self, room: WorkshopRoom) -> Result<ProjectId, WorkshopError>;
    async fn sonya_provider(&self) -> Result<Option<String>, WorkshopError>;
    async fn start_session(
        &self,
        spec: SessionSpec<'_>,
        launch_config: &SessionLaunchConfig,
    ) -> Result<DiscussSessionId, WorkshopError>;
}

pub(super) struct BusResearcherSessions {
    config_dir: PathBuf,
    context: BusRpcContext,
    project: ServiceReader<dyn ProjectSudoService>,
}

impl BusResearcherSessions {
    pub(super) fn new(
        config_dir: PathBuf,
        context: BusRpcContext,
        project: ServiceReader<dyn ProjectSudoService>,
    ) -> Self {
        Self {
            config_dir,
            context,
            project,
        }
    }
}

#[async_trait]
impl ResearcherSessions for BusResearcherSessions {
    async fn ensure_project(&self, room: WorkshopRoom) -> Result<ProjectId, WorkshopError> {
        self.project
            .get()
            .ok_or(WorkshopError::ResearcherUnavailable)?
            .ensure_researcher_project(EnsureResearcherProjectInput { room })
            .await
            .map(|output| ProjectId(output.project.id))
            .map_err(|_| WorkshopError::ResearcherUnavailable)
    }

    async fn sonya_provider(&self) -> Result<Option<String>, WorkshopError> {
        let sonya = ensure_sonya_project(&self.config_dir)
            .await
            .map_err(|_| WorkshopError::ResearcherUnavailable)?;
        project_sonya_provider(&self.config_dir, &sonya.id)
            .await
            .map_err(|_| WorkshopError::ResearcherUnavailable)
    }

    async fn start_session(
        &self,
        spec: SessionSpec<'_>,
        launch_config: &SessionLaunchConfig,
    ) -> Result<DiscussSessionId, WorkshopError> {
        ensure_researcher_session(
            &self.config_dir,
            &self.context,
            spec.room,
            spec.project_id,
            spec.provider,
            launch_config,
        )
        .await
        .map_err(session_error)
    }
}

#[derive(Clone, Copy)]
pub(super) struct ResearcherSpec {
    pub agent_id: &'static str,
}

pub(super) const fn spec(room: WorkshopRoom) -> ResearcherSpec {
    match room {
        WorkshopRoom::Stages => ResearcherSpec {
            agent_id: "stage-researcher",
        },
        WorkshopRoom::Tasks => ResearcherSpec {
            agent_id: "task-researcher",
        },
        WorkshopRoom::Publication => ResearcherSpec {
            agent_id: "publication-researcher",
        },
        WorkshopRoom::Context => ResearcherSpec {
            agent_id: "context-researcher",
        },
        WorkshopRoom::Terrain => ResearcherSpec {
            agent_id: "terrain-researcher",
        },
    }
}

pub(super) async fn registered_project(config_dir: &Path, room: WorkshopRoom) -> Result<Option<String>, WorkshopError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(GET_RESEARCHER, (room.as_str(),)).await?;
    rows.next()
        .await?
        .map(|row| row.get(0).map_err(Into::into))
        .transpose()
}

pub(super) async fn persist_project(
    config_dir: &Path,
    room: WorkshopRoom,
    project_id: &str,
) -> Result<(), WorkshopError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(SAVE_RESEARCHER, (room.as_str(), project_id))
        .await?;
    Ok(())
}
