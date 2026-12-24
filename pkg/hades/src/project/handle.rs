use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::app::{PeerInputsSlot, ProfileRoots};
use crate::coordination::YachCoordinationSudoService;
use crate::enclave::{EnclaveBroadcast, EnclaveManagementService, EnclaveRootSigningService, ReadRotationBundleInput};
use crate::gate::GateSudoService;
use crate::publishing::PublishingSharedRecordsService;
use crate::ticket::TicketSudoService;
use crate::utils::database::open_local_db;
use crate::utils::events::YachBroadcast;
use aves::auth::{AuthProjection, AuthSudoService, PairingOwner};
use aves::bus::{BusRpcContext, EventBus};
use aves::config::BootDirectories;
use aves::coordination::{CoordinationBroadcast, DomainId};
use aves::flow::{FlowBroadcast, FlowTriggerSourceService};
use aves::machine::MachinePeerServices;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::{ConstructionFacade, ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use aves::utils::database::connect_database;
use corv::{DiscussIdentityService, DiscussStreamingService};
use jj_lib::settings::UserSettings;
use tyto::{HooksManagementService, MessagingRoutineService};

use super::actor::{Actor, run_actor};
use super::delegation::client::DelegationPeer;
use super::domain::{ProjectDomain, ProjectGeneratedHandler, ProjectSudoService, ProjectSudoServiceImpl};
use super::messages::{ProjectBroadcast, ProjectRequest, ProjectRequestPayload};
use super::routine_source_announce::RoutineSourceServices;
use super::session_messaging::SessionMessaging;
use super::sonya_session::{SonyaScope, scope_for_session};
use super::types::ProjectError;
use super::workspace::{YachWorkspaceHook, run_landing_worker_with_results};
use crate::user::{
    ClearFirstTouchProjectFailureInput, GetUserStateInput, RecordFirstTouchProjectFailureInput, UserSudoService,
    dispatch_get_user_state,
};
use crate::utils::session_attribution::resolve_verified_identity;
use crate::utils::session_enqueue::SessionEnqueueHandle;

const LIST_TASK_PROJECTS_SQL: &str = include_str!("queries/list_routine_projects.sql");

/// Only the active application Sonya's first-touch import updates the failure record.
pub(super) fn import_failure_update(app_sonya: bool, finished: bool, error: Option<String>) -> Option<Option<String>> {
    (app_sonya && !finished).then_some(error)
}

async fn forward_project_requests(
    mut requests: mpsc::Receiver<(ProjectRequest, AuthProjection)>,
    forwarded: mpsc::Sender<(ProjectRequest, AuthProjection)>,
    actor: mpsc::Sender<ProjectRequest>,
    started: watch::Sender<bool>,
    mut source_workers: RoutineSourceWorkers,
    messaging: SessionMessaging,
    user: ServiceReader<dyn UserSudoService>,
) {
    while let Some((request, projection)) = requests.recv().await {
        let ProjectRequest { payload, reply_to } = request;
        match payload {
            ProjectRequestPayload::CreateProject { root_path } => {
                let messaging = messaging.clone();
                let user = user.clone();
                let forwarded = forwarded.clone();
                tokio::spawn(async move {
                    let verified = resolve_verified_identity(projection.clone(), &messaging.identity).await;
                    let app_sonya = match verified {
                        Ok(identity) if identity.agent_name == "chief-of-staff" => matches!(
                            scope_for_session(&messaging.config_dir, identity.session_id).await,
                            Ok(Some(SonyaScope::Application))
                        ),
                        _ => false,
                    };
                    let (tx, rx) = oneshot::channel();
                    if forwarded
                        .send((
                            ProjectRequest {
                                payload: ProjectRequestPayload::CreateProject {
                                    root_path: root_path.clone(),
                                },
                                reply_to: tx,
                            },
                            projection,
                        ))
                        .await
                        .is_err()
                    {
                        let _ = reply_to.send(Err(ProjectError::ChannelSend));
                        return;
                    }
                    let result = rx.await.unwrap_or(Err(ProjectError::ChannelReceive));
                    if app_sonya
                        && let Ok(state) = dispatch_get_user_state(&messaging.context, GetUserStateInput {}).await
                        && let Some(user) = user.get()
                    {
                        match import_failure_update(
                            app_sonya,
                            state.state.first_touch.finished,
                            result.as_ref().err().map(ToString::to_string),
                        ) {
                            Some(None) => {
                                let _ = user
                                    .clear_first_touch_project_failure(ClearFirstTouchProjectFailureInput {})
                                    .await;
                            }
                            Some(Some(error)) => {
                                let _ = user
                                    .record_first_touch_project_failure(RecordFirstTouchProjectFailureInput {
                                        path: root_path,
                                        error,
                                    })
                                    .await;
                            }
                            None => {}
                        }
                    }
                    let _ = reply_to.send(result);
                });
            }
            ProjectRequestPayload::QueueSessionMessage { text, destination } => {
                let payload = ProjectRequestPayload::AttributedQueueSessionMessage {
                    issuer: projection.issuer.clone(),
                    subject: projection.sub.clone(),
                    text,
                    destination,
                };
                let messaging = messaging.clone();
                tokio::spawn(async move {
                    let result = messaging.handle(projection, payload).await;
                    let _ = reply_to.send(Ok(super::messages::ProjectResponse::SessionMessageResult { result }));
                });
            }
            ProjectRequestPayload::StartRuntime => {
                started.send_replace(true);
                let _ = reply_to.send(Ok(super::messages::ProjectResponse::RuntimeStarted));
            }
            ProjectRequestPayload::StopRuntime => {
                source_workers.stop().await;
                let _ = reply_to.send(Ok(super::messages::ProjectResponse::RuntimeStopped));
            }
            ProjectRequestPayload::RespondToSharingInvitation {
                notice_key,
                expected_revision,
                response,
            } => {
                let request = ProjectRequest {
                    payload: ProjectRequestPayload::AttributedSharingResponse {
                        issuer: projection.issuer,
                        notice_key,
                        expected_revision,
                        response,
                    },
                    reply_to,
                };
                if let Err(error) = actor.send(request).await {
                    let _ = error.0.reply_to.send(Err(ProjectError::ChannelSend));
                }
            }
            payload => {
                if let Err(error) = forwarded
                    .send((ProjectRequest { payload, reply_to }, projection))
                    .await
                {
                    let _ = error.0.0.reply_to.send(Err(ProjectError::ChannelSend));
                }
            }
        }
    }
}

/// Runs `work` once the runtime has started the domain; it never runs if the domain is torn down first.
fn after_start(mut started: watch::Receiver<bool>, work: impl Future<Output = ()> + Send + 'static) {
    tokio::spawn(async move {
        if started.wait_for(|started| *started).await.is_ok() {
            work.await;
        }
    });
}

/// Retries remote build recovery while the Project actor remains alive.
fn schedule_remote_build_recovery(
    started: watch::Receiver<bool>,
    recovery: Actor,
    lifetime: mpsc::WeakSender<ProjectRequest>,
    recovery_boot: i64,
) {
    after_start(started, async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        let mut last_sweep = None;
        let mut startup_done = false;
        loop {
            interval.tick().await;
            if lifetime.upgrade().is_none() {
                break;
            }
            if !startup_done {
                match recovery.recover_startup_orphans(recovery_boot).await {
                    Ok(()) => startup_done = true,
                    Err(error) => {
                        tracing::warn!(%error, "remote build startup recovery deferred");
                        continue;
                    }
                }
            }
            if let Err(error) = recovery.run_recovery().await {
                tracing::warn!(%error, "remote build recovery deferred");
            }
            if last_sweep.is_none_or(|at: Instant| at.elapsed() >= std::time::Duration::from_secs(3600)) {
                if let Err(error) = recovery.sweep_executor().await {
                    tracing::warn!(%error, "remote build executor sweep deferred");
                } else {
                    last_sweep = Some(Instant::now());
                }
            }
        }
    });
}

/// Starts source intake and independently retries durable source work.
struct RoutineSourceWorkers {
    stop: watch::Sender<bool>,
    dispatcher: Option<tokio::task::JoinHandle<()>>,
    retry: Option<tokio::task::JoinHandle<()>>,
}

impl RoutineSourceWorkers {
    async fn stop(&mut self) {
        self.stop.send_replace(true);
        if let Some(dispatcher) = self.dispatcher.take() {
            let _ = dispatcher.await;
        }
        if let Some(retry) = self.retry.take() {
            let _ = retry.await;
        }
    }
}

fn schedule_routine_sources(started: watch::Receiver<bool>, services: RoutineSourceServices) -> RoutineSourceWorkers {
    let (stop, mut dispatcher_stop) = watch::channel(false);
    let mut retry_stop = stop.subscribe();
    let dispatcher = services.clone();
    let mut dispatcher_started = started.clone();
    let dispatcher = tokio::spawn(async move {
        let ready = tokio::select! {
            biased;
            _ = dispatcher_stop.wait_for(|stopped| *stopped) => false,
            ready = async {
                if dispatcher_started.wait_for(|started| *started).await.is_err() {
                    return false;
                }
                if let Err(error) =
                    super::routine_source_registrations::reconcile_routine_source_availability(&dispatcher).await
                {
                    tracing::warn!(%error, "routine source availability reconciliation deferred");
                }
                if let Err(error) =
                    super::routine_source_registrations::rebuild_routine_source_registrations(&dispatcher).await
                {
                    tracing::warn!(%error, "routine source registration rebuild deferred");
                }
                true
            } => ready,
        };
        if ready {
            super::routine_source_dispatch::run_dispatcher(dispatcher, dispatcher_stop).await;
        }
    });
    let mut started = started;
    let retry = tokio::spawn(async move {
        tokio::select! {
            biased;
            _ = retry_stop.wait_for(|stopped| *stopped) => {},
            _ = async {
                if started.wait_for(|started| *started).await.is_err() {
                    return;
                }
                let mut retry = tokio::time::interval(std::time::Duration::from_secs(30));
                retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    retry.tick().await;
                    if let Err(error) = super::routine_source_activation::retry_routine_source_retirements(&services).await {
                        tracing::warn!(%error, "routine source retirement deferred");
                    }
                    if let Err(error) = super::routine_source_dispatch::retry_pending_routine_source_work(&services).await {
                        tracing::warn!(%error, "routine source work deferred");
                    }
                    if let Err(error) =
                        super::routine_source_registrations::reconcile_routine_source_availability(&services).await
                    {
                        tracing::warn!(%error, "routine source availability reconciliation deferred");
                    }
                    if let Err(error) =
                        super::routine_source_registrations::rebuild_routine_source_registrations(&services).await
                    {
                        tracing::warn!(%error, "routine source registration rebuild deferred");
                    }
                }
            } => {},
        }
    });
    RoutineSourceWorkers {
        stop,
        dispatcher: Some(dispatcher),
        retry: Some(retry),
    }
}

/// Captures optional peer inputs without assuming the Machine service is installed.
pub(super) fn delegation_peer(facade: &mut ConstructionFacade<'_, EventBus<YachBroadcast>>) -> Option<DelegationPeer> {
    let pairing_owner = facade.input::<PairingOwner>().cloned();
    let machine = facade.input::<MachinePeerServices>().cloned();
    if let (Some(slot), Some(machine), Some(pairing)) = (
        facade.input::<PeerInputsSlot>(),
        machine.as_ref(),
        pairing_owner.as_ref(),
    ) {
        let _ = slot.0.set((machine.clone(), pairing.clone()));
    }
    let auth = facade.reader::<dyn AuthSudoService>();
    DelegationPeer::new(pairing_owner, machine, auth)
}

/// Registers Project's bus marker and starts its single record-owning actor.
pub(super) async fn new(
    facade: &mut ConstructionFacade<'_, EventBus<YachBroadcast>>,
) -> ProjectGeneratedHandler<YachBroadcast, ProjectBroadcast>
where
    ProjectBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
{
    let boot = facade
        .reader::<BootDirectories>()
        .get()
        .expect("Config boot directories must be published");
    let roots = ProfileRoots::new(boot.data_dir.clone(), boot.cache_dir.clone());
    let config_dir = boot.data_dir.clone();
    let settings = facade
        .input::<UserSettings>()
        .expect("Project workspace settings must be supplied")
        .clone();
    let service_publisher: ServicePublisher<dyn ProjectSudoService> = facade.publisher();
    let tickets = facade.reader::<dyn TicketSudoService>();
    let discuss = facade.reader::<dyn DiscussStreamingService>();
    let gate = facade.reader::<dyn GateSudoService>();
    let enclave = facade.reader::<dyn EnclaveManagementService>();
    let root_signing = facade.reader::<dyn EnclaveRootSigningService>();
    let machine_signing = facade.reader::<dyn YachCoordinationSudoService>();
    let auth = facade.reader::<dyn AuthSudoService>();
    let peer = delegation_peer(facade);
    let machine_peer = facade.input::<MachinePeerServices>().cloned();
    let hook = facade.input::<Arc<YachWorkspaceHook>>().cloned();
    let context = facade.root_context().clone();
    let routine_services = RoutineSourceServices {
        config_dir: config_dir.clone(),
        context: context.clone(),
        peer: peer.clone(),
        hooks: facade.reader::<dyn HooksManagementService>(),
        messaging: facade.reader::<dyn MessagingRoutineService>(),
        flow_triggers: facade.reader::<dyn FlowTriggerSourceService>(),
    };
    let messaging = SessionMessaging {
        identity: facade.reader::<dyn DiscussIdentityService>(),
        context: context.clone(),
        config_dir: config_dir.clone(),
        workshop: Some(facade.reader::<dyn crate::workshop::WorkshopSudoService>()),
        enqueue: facade
            .input::<SessionEnqueueHandle>()
            .cloned()
            .unwrap_or_default(),
    };
    let user = facade.reader::<dyn UserSudoService>();
    if let Some(hook) = &hook {
        hook.set_ticket_reader(tickets.clone());
        hook.set_execution_chain(context.clone(), machine_signing.clone(), enclave.clone());
    }
    // Startup work sends on the bus, so it waits for `start`, when every domain is registered.
    let (started_tx, started) = watch::channel(false);
    let source_workers = schedule_routine_sources(started.clone(), routine_services.clone());
    after_start(
        started.clone(),
        super::delegation::results::recover(config_dir.clone(), context.clone(), peer.clone()),
    );
    after_start(
        started.clone(),
        super::shared_records::reconcile(config_dir.clone(), context.clone(), peer.clone()),
    );
    {
        let config = config_dir.clone();
        let bus = context.clone();
        let enclave = enclave.clone();
        let machine_signing = machine_signing.clone();
        let peer = peer.clone();
        let routine_services = routine_services.clone();
        after_start(started.clone(), async move {
            // Peer dial timeouts must not hold the workspace landing or release queue.
            let mut retry = tokio::time::interval(std::time::Duration::from_secs(30));
            retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                retry.tick().await;
                if let Err(error) =
                    super::removal::recover(&config, &bus, &enclave, &machine_signing, peer.as_ref()).await
                {
                    tracing::warn!(%error, cause = ?error, "machine removal recovery deferred");
                }
                if let Err(error) =
                    super::rotation_delivery::retry_pending(&config, &bus, &machine_signing, peer.as_ref()).await
                {
                    tracing::warn!(%error, "certificate rotation delivery deferred");
                }
                if let Err(error) = super::routine_handoff::retry_pending(&routine_services).await {
                    tracing::warn!(%error, "task handoff recovery deferred");
                }
            }
        });
    }
    let flow_events = facade.bus_mut().subscribe();
    let rotation_events = facade.bus_mut().subscribe();
    let sharing_events = facade.bus_mut().subscribe();
    let change_events = facade.bus_mut().subscribe();
    let routine_events = facade.bus_mut().subscribe();
    let routine_source = facade.reader::<dyn FlowTriggerSourceService>();
    after_start(
        started.clone(),
        super::routine_events::run(routine_events, routine_source, context.clone()),
    );
    after_start(
        started.clone(),
        reconcile_rotations(config_dir.clone(), context.clone(), enclave.clone(), rotation_events),
    );
    let channels = facade
        .bus_mut()
        .register::<ProjectDomain, ProjectRequest, ProjectBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (forwarded_requests, forwarded_requests_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    tokio::spawn(forward_project_requests(
        channels.requests_rx,
        forwarded_requests,
        actor_tasks.clone(),
        started_tx,
        source_workers,
        messaging,
        user,
    ));
    let (actor_broadcast_tx, actor_broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    after_start(
        started.clone(),
        discover_shared_stories(
            config_dir.clone(),
            context.clone(),
            sharing_events,
            actor_broadcast_tx.clone(),
        ),
    );
    tokio::spawn(refresh_scheduled_projects(
        config_dir.clone(),
        flow_events,
        actor_broadcast_tx.clone(),
    ));
    let (landing_tx, landing_rx) = mpsc::unbounded_channel::<crate::project::workspace::LandingWork>();
    after_start(
        started.clone(),
        wake_change_registrations(change_events, landing_tx.downgrade()),
    );
    let (disable_tx, disable_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let landing_for_actor = landing_tx.clone();
    match hook.clone() {
        Some(hook) => {
            hook.set_project_broadcasts(actor_broadcast_tx.clone());
            hook.set_landing_handoff(landing_tx.clone());
            hook.set_task_fence(context.clone(), disable_tx);
            after_start(
                started.clone(),
                run_landing_worker_with_results(
                    hook,
                    landing_rx,
                    landing_tx.downgrade(),
                    disable_rx,
                    context.clone(),
                    config_dir.clone(),
                ),
            );
        }
        None => {
            tokio::spawn(refuse_landing_handoffs(landing_rx));
        }
    }
    let (service, service_rx) = ProjectSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);

    let actor = Actor::new(
        roots.clone(),
        settings.clone(),
        actor_tasks_rx,
        actor_broadcast_tx.clone(),
        tickets.clone(),
        context.clone(),
    )
    .with_user(facade.reader::<dyn crate::user::UserSudoService>())
    .with_gate(gate)
    .with_discuss(discuss)
    .with_enclave(enclave)
    .with_root_signing(root_signing)
    .with_machine_signing(machine_signing)
    .with_auth(auth)
    .with_delegation_peer(peer.clone())
    .with_routine_sources(
        routine_services.hooks.clone(),
        routine_services.messaging.clone(),
        routine_services.flow_triggers.clone(),
    )
    .with_machine_peer(machine_peer)
    .with_workspace_hook(hook)
    .with_publishing_shared_records(facade.reader::<dyn PublishingSharedRecordsService>())
    .with_landing(landing_for_actor);
    let (_unused_sender, recovery_requests) = mpsc::channel(1);
    let mut recovery = Actor::new(roots, settings, recovery_requests, actor_broadcast_tx, tickets, context)
        .with_delegation_peer(peer)
        .with_routine_sources(
            routine_services.hooks,
            routine_services.messaging,
            routine_services.flow_triggers,
        );
    recovery.remote_owners = actor.remote_owners.clone();
    recovery.local_outcome_watchers = actor.local_outcome_watchers.clone();
    let report_owner = Actor::report_owner(&config_dir);
    let lifetime = actor_tasks.downgrade();
    let recovery_boot = chrono::Utc::now().timestamp();
    schedule_remote_build_recovery(started.clone(), recovery, lifetime, recovery_boot);
    tokio::spawn(async move {
        let _report_owner = report_owner;
        run_actor(actor).await;
    });
    assert!(
        service_publisher.publish(service).is_ok(),
        "Project sudo service must publish once"
    );

    ProjectGeneratedHandler::new(
        forwarded_requests_rx,
        actor_tasks,
        channels.broadcasts_tx,
        actor_broadcast_rx,
        service_rx,
    )
}

async fn wake_change_registrations(
    mut events: broadcast::Receiver<YachBroadcast>,
    sender: mpsc::WeakUnboundedSender<crate::project::workspace::LandingWork>,
) {
    loop {
        match events.recv().await {
            Ok(YachBroadcast::User(crate::user::UserBroadcast::StateChanged))
            | Ok(YachBroadcast::Coordination(CoordinationBroadcast::ChainAdvanced { .. }))
            | Err(broadcast::error::RecvError::Lagged(_)) => {
                let Some(sender) = sender.upgrade() else { break };
                let _ = sender.send(crate::project::workspace::LandingWork::ReconcileChanges);
            }
            Err(broadcast::error::RecvError::Closed) => break,
            _ => {}
        }
    }
}

/// Refreshes received story notices on startup and committed chain changes.
async fn discover_shared_stories(
    config: PathBuf,
    context: BusRpcContext,
    mut events: broadcast::Receiver<YachBroadcast>,
    sender: mpsc::Sender<ProjectBroadcast>,
) {
    let mut domain: Option<DomainId> = None;
    loop {
        if let Err(error) = super::shared_records::discover_received(&config, &context, domain, &sender).await {
            tracing::warn!(%error, "shared story discovery deferred");
        }
        loop {
            match events.recv().await {
                Ok(YachBroadcast::Coordination(CoordinationBroadcast::ChainAdvanced { domain: changed, .. })) => {
                    domain = Some(changed);
                    break;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    domain = None;
                    break;
                }
                Err(broadcast::error::RecvError::Closed) => return,
                Ok(_) => {}
            }
        }
    }
}

/// Reconciles at startup, on custody changes or lag, and after transient failures.
async fn reconcile_rotations(
    config: PathBuf,
    context: BusRpcContext,
    enclave: ServiceReader<dyn EnclaveManagementService>,
    mut events: broadcast::Receiver<YachBroadcast>,
) {
    let mut retry = tokio::time::interval(std::time::Duration::from_secs(30));
    loop {
        tokio::select! {
            _ = retry.tick() => {},
            event = events.recv() => match event {
                Ok(YachBroadcast::Enclave(EnclaveBroadcast::RootStateChanged { .. }))
                | Err(broadcast::error::RecvError::Lagged(_)) => {},
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
        let started = Instant::now();
        if let Err(error) = enqueue_rotation(&config, &context, &enclave).await {
            tracing::warn!(%error, "certificate rotation enqueue deferred");
        }
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            "Project rotation enqueue check finished"
        );
    }
}

async fn enqueue_rotation(
    config: &Path,
    context: &BusRpcContext,
    enclave: &ServiceReader<dyn EnclaveManagementService>,
) -> Result<(), ProjectError> {
    let service = enclave.get().ok_or(ProjectError::PairingFailed)?;
    let Some(bundle) = service
        .read_rotation_bundle(ReadRotationBundleInput {})
        .await
        .map_err(|_| ProjectError::PairingFailed)?
        .bundle
    else {
        return Ok(());
    };
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::PairingFailed)?
        .status;
    let local = status.transport_identity.to_string();
    let peers: Vec<String> = status
        .peers
        .admitted_remote_machines
        .into_iter()
        .filter(|peer| peer != &local)
        .collect();
    super::rotation_delivery::enqueue_bundle(config, &bundle, &peers).await
}

/// Refuses landing handoffs when no workspace hook exists; a refusal is never reported as success.
async fn refuse_landing_handoffs(mut requests: mpsc::UnboundedReceiver<crate::project::workspace::LandingWork>) {
    while let Some(request) = requests.recv().await {
        let crate::project::workspace::LandingWork::Landing(request) = request else {
            continue;
        };
        tracing::debug!(
            execution_id = %request.execution_id,
            decision = ?request.decision,
            "landing handoff refused until the landing ceremony is available"
        );
        let _ = request.reply.send(Err(
            crate::project::workspace::WorkspaceError::LandingHandoffUnavailable,
        ));
    }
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
