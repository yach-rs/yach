use crate::app::ProfileRoots;
use crate::gate::GateSudoService;
use crate::project::ProjectSudoService;
use crate::tasks::TaskSudoService;
use aves::bus::{BusRpcContext, EventBus};
use aves::flow::NodeRegistrationSupply;
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use corv::{DebateNodeLifecycleService, DebateOperatorService, DiscussIdentityService, DiscussStreamingService};
use tokio::sync::mpsc;

use crate::utils::events::YachBroadcast;
use crate::utils::session_enqueue::SessionEnqueueHandle;

use super::actor::{Actor, run_actor};
use super::domain::{TicketDomain, TicketGeneratedHandler, TicketSudoService, TicketSudoServiceImpl};
use super::messages::{TicketBroadcast, TicketRequest};

pub(super) struct ServiceReaders {
    pub(super) gate: ServiceReader<dyn GateSudoService>,
    pub(super) discuss: ServiceReader<dyn DiscussStreamingService>,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
    pub(super) documents: Option<ServiceReader<dyn crate::documents::DocumentsSudoService>>,
    pub(super) tasks: Option<ServiceReader<dyn TaskSudoService>>,
}

pub(super) struct DiscussServices {
    pub(super) identity: ServiceReader<dyn DiscussIdentityService>,
    pub(super) debate_lifecycle: ServiceReader<dyn DebateNodeLifecycleService>,
    pub(super) debate_operator: ServiceReader<dyn DebateOperatorService>,
    pub(super) enqueue: SessionEnqueueHandle,
}

pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    roots: ProfileRoots,
    bus_context: BusRpcContext,
    publisher: ServicePublisher<dyn TicketSudoService>,
    registrations: NodeRegistrationSupply,
    discuss_services: DiscussServices,
    readers: ServiceReaders,
) -> TicketGeneratedHandler<YachBroadcast, TicketBroadcast> {
    let config_dir = roots.data_dir().to_path_buf();
    let flow_events = bus.subscribe();
    let gate_events = bus.subscribe();
    let channels = bus.register::<TicketDomain, TicketRequest, TicketBroadcast>();
    let (requests, requests_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (forwarded, forwarded_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (broadcasts, broadcasts_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = TicketSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let (sequence_tx, sequence_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let periodic = sequence_tx.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(super::engine::LANDING_RETRY_DELAY).await;
            if periodic
                .send(super::completion::SequenceEvent::Reconcile)
                .await
                .is_err()
            {
                break;
            }
        }
    });
    tokio::spawn(super::completion::listen(
        config_dir.clone(),
        bus_context.clone(),
        flow_events,
        sequence_tx.clone(),
    ));
    tokio::spawn(super::decisions::listen(gate_events, sequence_tx.clone()));
    registrations.push(super::interactive_node::registration(
        service.clone(),
        readers.project.clone(),
    ));
    registrations.push(super::debate_node::registration(
        readers.gate.clone(),
        discuss_services.debate_lifecycle,
        discuss_services.debate_operator,
    ));
    registrations.push(super::merge_back_node::registration(
        config_dir.clone(),
        bus_context.clone(),
        readers.discuss.clone(),
        discuss_services.enqueue.clone(),
        broadcasts.clone(),
    ));
    tokio::spawn(super::build_attribution::forward(
        channels.requests_rx,
        forwarded,
        requests.clone(),
        discuss_services.identity,
        readers.project.clone(),
        config_dir.clone(),
        bus_context.clone(),
    ));
    tokio::spawn(run_actor(
        Actor::new(
            roots,
            bus_context,
            requests_rx,
            broadcasts,
            readers,
            service.clone(),
            (sequence_tx, sequence_rx),
        )
        .with_session_enqueue(discuss_services.enqueue),
    ));
    assert!(publisher.publish(service).is_ok(), "Ticket service must publish once.");
    TicketGeneratedHandler::new(
        forwarded_rx,
        requests,
        channels.broadcasts_tx,
        broadcasts_rx,
        service_rx,
    )
}
