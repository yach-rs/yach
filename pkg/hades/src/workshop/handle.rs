use aves::bus::BusRpcContext;
use aves::bus::EventBus;
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use std::sync::Arc;
use tokio::sync::mpsc;

use super::actor::{Actor, run_actor};
use super::domain::{WorkshopDomain, WorkshopGeneratedHandler, WorkshopServices, WorkshopSudoServiceImpl};
use super::messages::{WorkshopBroadcast, WorkshopRequest};
use super::policy_port::WorkshopPolicyPort;
use super::types::StageNodeKinds;
use crate::app::ProfileRoots;
use crate::utils::events::YachBroadcast;
use crate::utils::session_enqueue::SessionEnqueueHandle;

pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    roots: ProfileRoots,
    bus_context: BusRpcContext,
    services: WorkshopServices,
    stage_node_kinds: StageNodeKinds,
    enqueue: SessionEnqueueHandle,
) -> WorkshopGeneratedHandler<YachBroadcast, WorkshopBroadcast> {
    let WorkshopServices {
        user,
        project,
        identity,
        publisher,
        policy_port,
    } = services;
    let flow_events = bus.subscribe();
    let mut discuss_events = bus.subscribe();
    let channels = bus.register::<WorkshopDomain, WorkshopRequest, WorkshopBroadcast>();
    let (actor_requests, receiver) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (forwarded_requests, forwarded_receiver) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (broadcasts, broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (events_tx, events_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (direct_wake, direct_wakes) = mpsc::channel(1);
    tokio::spawn(super::direct_briefs::run_delivery(
        roots.data_dir().to_path_buf(),
        bus_context.clone(),
        enqueue,
        direct_wakes,
    ));
    let (service, service_rx) = WorkshopSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    assert!(
        publisher.publish(service).is_ok(),
        "{}",
        "Workshop service could not be published"
    );
    assert!(
        policy_port
            .publish(Arc::new(WorkshopPolicyPort::new(
                roots.data_dir().to_path_buf(),
                bus_context.clone(),
            )))
            .is_ok(),
        "Workshop policy port could not be published"
    );
    tokio::spawn(super::observer::listen(flow_events, events_tx.clone()));
    let actor = Actor::new(
        roots.clone(),
        bus_context,
        receiver,
        broadcasts,
        user,
        project,
        events_rx,
    )
    .with_stage_node_kinds(stage_node_kinds)
    .with_direct_wake(direct_wake.clone());
    tokio::spawn(run_actor(actor));
    let wake_requests = direct_wake.downgrade();
    drop(direct_wake);
    tokio::spawn(async move {
        loop {
            match discuss_events.recv().await {
                Ok(YachBroadcast::Discuss(corv::DiscussBroadcast::SessionReady { .. })) => {
                    let Some(wake) = wake_requests.upgrade() else { break };
                    let _ = wake.try_send(());
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let Some(wake) = wake_requests.upgrade() else { break };
                    let _ = wake.try_send(());
                }
                _ => {}
            }
        }
    });
    tokio::spawn(super::forwarder::forward(
        roots.data_dir().to_path_buf(),
        channels.requests_rx,
        forwarded_requests,
        actor_requests.clone(),
        identity,
    ));
    WorkshopGeneratedHandler::new(
        forwarded_receiver,
        actor_requests,
        channels.broadcasts_tx,
        broadcast_rx,
        service_rx,
    )
}
