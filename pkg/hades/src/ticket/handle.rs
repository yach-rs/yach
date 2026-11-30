use crate::app::ProfileRoots;
use crate::gate::GateSudoService;
use crate::project::ProjectSudoService;
use aves::auth::AuthProjection;
use aves::bus::{BusRpcContext, EventBus};
use aves::flow::NodeRegistrationSupply;
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use corv::{DiscussIdentityService, DiscussStreamingService, ResolveSessionIdentityInput};
use tokio::sync::mpsc;

use crate::utils::events::YachBroadcast;

use super::actor::{Actor, run_actor};
use super::domain::{TicketDomain, TicketGeneratedHandler, TicketSudoService, TicketSudoServiceImpl};
use super::messages::{TicketBroadcast, TicketRequest, TicketRequestPayload};
use super::types::TicketError;

async fn forward_commit_messages(
    mut incoming: mpsc::Receiver<(TicketRequest, AuthProjection)>,
    forwarded: mpsc::Sender<(TicketRequest, AuthProjection)>,
    actor: mpsc::Sender<TicketRequest>,
    identity: ServiceReader<dyn DiscussIdentityService>,
) {
    while let Some((request, projection)) = incoming.recv().await {
        let TicketRequest { payload, reply_to } = request;
        match payload {
            TicketRequestPayload::RecordPreparedCommitMessage {
                ticket_id,
                stage_number,
                message,
            } => {
                let identity = identity.clone();
                let actor = actor.clone();
                tokio::spawn(async move {
                    let result = async {
                        let service = identity.get().ok_or(TicketError::CallerUnverified)?;
                        let resolved = service
                            .resolve_session_identity(ResolveSessionIdentityInput {
                                issuer: projection.issuer,
                                subject: projection.sub,
                            })
                            .await
                            .map_err(|_| TicketError::CallerUnverified)?;
                        let node_execution_id = resolved
                            .node_execution_id
                            .ok_or(TicketError::CallerUnverified)?;
                        Ok::<_, TicketError>(TicketRequestPayload::AttributedPreparedCommitMessage {
                            ticket_id,
                            stage_number,
                            message,
                            node_execution_id,
                        })
                    }
                    .await;
                    match result {
                        Ok(payload) => {
                            if let Err(error) = actor.send(TicketRequest { payload, reply_to }).await {
                                let _ = error.0.reply_to.send(Err(TicketError::CallerUnverified));
                            }
                        }
                        Err(error) => {
                            let _ = reply_to.send(Err(error));
                        }
                    }
                });
            }
            payload => {
                if let Err(error) = forwarded
                    .send((TicketRequest { payload, reply_to }, projection))
                    .await
                {
                    let _ = error.0.0.reply_to.send(Err(TicketError::CallerUnverified));
                }
            }
        }
    }
}

pub(super) struct ServiceReaders {
    pub(super) gate: ServiceReader<dyn GateSudoService>,
    pub(super) discuss: ServiceReader<dyn DiscussStreamingService>,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
}

pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    roots: ProfileRoots,
    bus_context: BusRpcContext,
    publisher: ServicePublisher<dyn TicketSudoService>,
    registrations: NodeRegistrationSupply,
    identity: ServiceReader<dyn DiscussIdentityService>,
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
    registrations.push(super::merge_back_node::registration(
        config_dir.clone(),
        bus_context.clone(),
        readers.discuss.clone(),
    ));
    let (commit_forwarded, commit_forwarded_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    tokio::spawn(forward_commit_messages(
        channels.requests_rx,
        commit_forwarded,
        requests.clone(),
        identity.clone(),
    ));
    tokio::spawn(super::build_attribution::forward(
        commit_forwarded_rx,
        forwarded,
        requests.clone(),
        identity,
        readers.project.clone(),
        config_dir.clone(),
        bus_context.clone(),
    ));
    tokio::spawn(run_actor(Actor::new(
        roots,
        bus_context,
        requests_rx,
        broadcasts,
        readers,
        service.clone(),
        (sequence_tx, sequence_rx),
    )));
    assert!(publisher.publish(service).is_ok(), "Ticket service must publish once.");
    TicketGeneratedHandler::new(
        forwarded_rx,
        requests,
        channels.broadcasts_tx,
        broadcasts_rx,
        service_rx,
    )
}
