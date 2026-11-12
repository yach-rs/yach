use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{broadcast, mpsc};

use crate::application_ui::labels::project as labels;
use crate::gate::GateSudoService;
use crate::ticket::TicketSudoService;
use crate::utils::database::open_local_db;
use crate::utils::events::YachBroadcast;
use aves::bus::EventBus;
use aves::config::ConfigDirectory;
use aves::flow::FlowBroadcast;
use aves::runtime::{ConstructionFacade, ServicePublisher};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use aves::utils::database::connect_database;
use jj_lib::settings::UserSettings;

use super::actor::{Actor, run_actor};
use super::domain::{ProjectDomain, ProjectGeneratedHandler, ProjectSudoService, ProjectSudoServiceImpl};
use super::messages::{ProjectBroadcast, ProjectRequest};
use super::types::ProjectError;
use super::workspace::YachWorkspaceHook;

const LIST_TASK_PROJECTS_SQL: &str = include_str!("queries/list_task_projects.sql");

/// Registers Project's bus marker and starts its single record-owning actor.
pub(super) async fn new(
    facade: &mut ConstructionFacade<'_, EventBus<YachBroadcast>>,
) -> ProjectGeneratedHandler<YachBroadcast, ProjectBroadcast>
where
    ProjectBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
{
    let config_dir = facade
        .input::<ConfigDirectory>()
        .expect(labels::PROJECT_CONFIG_DIRECTORY_REQUIRED)
        .0
        .clone();
    let settings = facade
        .input::<UserSettings>()
        .expect(labels::PROJECT_WORKSPACE_SETTINGS_REQUIRED)
        .clone();
    let service_publisher: ServicePublisher<dyn ProjectSudoService> = facade.publisher();
    let tickets = facade.reader::<dyn TicketSudoService>();
    let gate = facade.reader::<dyn GateSudoService>();
    let hook = facade.input::<Arc<YachWorkspaceHook>>().cloned();
    if let Some(hook) = &hook {
        hook.set_ticket_reader(tickets.clone());
    }
    let context = facade.root_context().clone();
    let flow_events = facade.bus_mut().subscribe();
    let channels = facade
        .bus_mut()
        .register::<ProjectDomain, ProjectRequest, ProjectBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (actor_broadcast_tx, actor_broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    tokio::spawn(refresh_scheduled_projects(
        config_dir.clone(),
        flow_events,
        actor_broadcast_tx.clone(),
    ));
    if let Some(hook) = hook {
        hook.set_project_broadcasts(actor_broadcast_tx.clone());
    }
    let (service, service_rx) = ProjectSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);

    tokio::spawn(run_actor(
        Actor::new(
            config_dir,
            settings,
            actor_tasks_rx,
            actor_broadcast_tx,
            tickets,
            context,
        )
        .with_gate(gate),
    ));
    assert!(
        service_publisher.publish(service).is_ok(),
        "{}",
        labels::PROJECT_SERVICE_PUBLISH_FAILED
    );

    ProjectGeneratedHandler::new(
        channels.requests_rx,
        actor_tasks,
        channels.broadcasts_tx,
        actor_broadcast_rx,
        service_rx,
    )
}

/// Refreshes scheduled projects whenever Flow moves a trigger cursor; lag falls back to the same refresh.
async fn refresh_scheduled_projects(
    config_dir: PathBuf,
    mut broadcasts: broadcast::Receiver<YachBroadcast>,
    sender: mpsc::Sender<ProjectBroadcast>,
) {
    loop {
        match broadcasts.recv().await {
            Ok(YachBroadcast::Flow(FlowBroadcast::TriggersChanged)) => {}
            Ok(_) => continue,
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                tracing::warn!(
                    skipped,
                    "Project schedule listener lagged; refreshing scheduled projects"
                );
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
        // One refresh covers every cursor move already queued behind this one.
        while broadcasts.try_recv().is_ok() {}
        if !notify_scheduled_projects(&config_dir, &sender).await {
            break;
        }
    }
}

/// Returns false only when the project broadcast receiver has closed.
pub(super) async fn notify_scheduled_projects(config_dir: &Path, sender: &mpsc::Sender<ProjectBroadcast>) -> bool {
    let project_ids = match scheduled_project_ids(config_dir).await {
        Ok(ids) => ids,
        Err(error) => {
            tracing::error!(%error, "Project schedule refresh lookup failed");
            return true;
        }
    };
    for project_id in project_ids {
        if sender
            .send(ProjectBroadcast::ProjectChanged { project_id })
            .await
            .is_err()
        {
            return false;
        }
    }
    true
}

async fn scheduled_project_ids(config_dir: &Path) -> Result<Vec<String>, ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(LIST_TASK_PROJECTS_SQL, ()).await?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next().await? {
        ids.push(row.get(0)?);
    }
    Ok(ids)
}
