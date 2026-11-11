use std::path::PathBuf;

use tokio::sync::mpsc;

use crate::application_ui::labels::project as labels;
use crate::ticket::TicketSudoService;
use aves::bus::{BusRpcContext, EventBus};
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use jj_lib::settings::UserSettings;

use super::actor::{Actor, run_actor};
use super::domain::{ProjectDomain, ProjectGeneratedHandler, ProjectSudoService, ProjectSudoServiceImpl};
use super::messages::{ProjectBroadcast, ProjectRequest};

/// Registers Project's bus marker and starts its single record-owning actor.
pub(super) async fn new<Root>(
    bus: &mut EventBus<Root>,
    config_dir: PathBuf,
    settings: UserSettings,
    service_publisher: ServicePublisher<dyn ProjectSudoService>,
    tickets: ServiceReader<dyn TicketSudoService>,
    context: BusRpcContext,
) -> ProjectGeneratedHandler<Root, ProjectBroadcast>
where
    Root: Clone + Send + 'static,
    ProjectBroadcast: Into<Root> + Clone + Send + 'static,
{
    let channels = bus.register::<ProjectDomain, ProjectRequest, ProjectBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (actor_broadcast_tx, actor_broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = ProjectSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);

    tokio::spawn(run_actor(Actor::new(
        config_dir,
        settings,
        actor_tasks_rx,
        actor_broadcast_tx,
        tickets,
        context,
    )));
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
