//! Starts the phone: boot, pairing, connectivity proof and host selection around Uranus's views.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use aves::auth::MachineIssuerId;
use aves::config::{
    ConfigError, GetConfigSectionInput, SaveConfigSectionInput, dispatch_get_config_section,
    dispatch_save_config_section,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use hades::utils::pair::{read_paired_host, write_paired_host};
use hermes::PipeBridge;
use slint::{Rgba8Pixel, SharedPixelBuffer, Weak};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinHandle, JoinSet};
use uranus::{
    ComponentHandle, Interaction, MobileApp, MobilePreferences, PickFailed, PickedImage, Platform, Screen,
    restore_mobile_preferences, set_screen,
};

use super::bridges::{self, ScanOutcome};
use super::labels;
use super::pairing::{LivePairing, PairingFailure, PairingFlow, PairingServices, PairingState};
use super::proof::{self, ProofEvent};
use super::{MOBILE_PREFERENCES_SECTION, MobileSession};

enum Action {
    Scan,
    Cancel,
    Retry,
    SwitchHost(String),
    RefreshFacts,
    SaveMobilePreferences(MobilePreferences),
    /// The proven pipe dropped; prove the host again behind the open views.
    Reconnect,
    ResumeAdoption(MachineIssuerId, u64),
}

#[derive(Debug, PartialEq, Eq)]
enum PairingNext {
    Cancel,
    Continue,
    Wait,
    Depart,
    Fail,
}

fn pairing_next(state: &PairingState, cancelled: bool, attempts: usize) -> PairingNext {
    if cancelled {
        return PairingNext::Cancel;
    }
    match state {
        PairingState::Confirmed { error: None, .. } | PairingState::Pinned { error: None, .. } => PairingNext::Continue,
        PairingState::Pinned {
            error: Some(PairingFailure::Adoption(_)),
            ..
        } if attempts < 24 => PairingNext::Wait,
        PairingState::AdoptionStaged => PairingNext::Depart,
        _ => PairingNext::Fail,
    }
}

struct PairingSteps<S = LivePairing> {
    flow: Option<PairingFlow<S>>,
    step: Option<JoinHandle<PairingFlow<S>>>,
    attempts: usize,
    retry_detail: Option<String>,
    cancellation: Arc<AtomicBool>,
}

impl<S: PairingServices + Send + 'static> PairingSteps<S> {
    fn new() -> Self {
        Self {
            flow: None,
            step: None,
            attempts: 0,
            retry_detail: None,
            cancellation: Arc::new(AtomicBool::new(false)),
        }
    }

    fn launch(&mut self, mut flow: PairingFlow<S>, delay: Duration, reset: bool) {
        if reset {
            self.attempts = 0;
            self.retry_detail = None;
            self.cancellation.store(false, Ordering::SeqCst);
        }
        let cancellation = Arc::clone(&self.cancellation);
        self.step = Some(tokio::spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            if !cancellation.load(Ordering::SeqCst) {
                flow.confirm_or_retry().await;
            }
            flow
        }));
    }

    fn start(&mut self) {
        if self.step.is_none() {
            if let Some(flow) = self.flow.take() {
                self.launch(flow, Duration::ZERO, true);
            }
        }
    }

    fn cancel(&mut self) {
        self.cancellation.store(true, Ordering::SeqCst);
        if let Some(flow) = self.flow.as_mut() {
            flow.cancel();
        }
        self.flow = None;
    }

    fn settled(&mut self, result: Result<PairingFlow<S>, JoinError>) -> PairingNext {
        self.step = None;
        let Ok(mut flow) = result else {
            return PairingNext::Fail;
        };
        let next = pairing_next(flow.state(), self.cancellation.load(Ordering::SeqCst), self.attempts);
        match next {
            PairingNext::Cancel => {
                flow.cancel();
                self.flow = Some(flow);
            }
            PairingNext::Continue => self.launch(flow, Duration::ZERO, false),
            PairingNext::Wait => {
                self.attempts += 1;
                self.retry_detail = flow.failure().map(PairingFailure::message);
                self.launch(flow, Duration::from_secs(5), false);
            }
            PairingNext::Fail => self.flow = Some(flow),
            PairingNext::Depart => {}
        }
        next
    }
}

/// Binds the views through Uranus, installs the lifecycle callbacks and runs the controller.
pub(super) fn start(app: &MobileApp, session: MobileSession, runtime: &Handle) -> JoinHandle<()> {
    uranus::install_fonts();
    let interaction = Interaction::new(runtime.clone());
    let (tx, rx) = mpsc::unbounded_channel();
    let send = tx.clone();
    let reconnect = tx.clone();
    let preferences = tx.clone();
    let context = session.context.clone();
    interaction.bind(
        app,
        Platform {
            reconnect_host: Rc::new(move || {
                let _ = reconnect.send(Action::Reconnect);
            }),
            refresh_facts: Rc::new(move || {
                let _ = send.send(Action::RefreshFacts);
            }),
            pick_image: Arc::new(move || match bridges::pick_image(context.clone()) {
                Ok(picked) => Ok(picked.map(|picked| PickedImage {
                    thumbnail: attachment_thumbnail(&picked.bytes),
                    name: picked.name,
                    image: corv::DiscussImageAttachment {
                        mime_type: picked.mime,
                        data: STANDARD.encode(picked.bytes),
                    },
                })),
                Err(_) => Err(PickFailed),
            }),
            #[cfg(target_os = "android")]
            notifications: Some(super::notifications::controls(session.context.clone())),
            #[cfg(target_os = "ios")]
            notifications: None,
            save_mobile_preferences: Rc::new(move |settings| {
                let _ = preferences.send(Action::SaveMobilePreferences(settings));
            }),
        },
    );
    #[cfg(target_os = "android")]
    super::notifications::bind_open(app, interaction.clone());
    let send = tx.clone();
    app.on_scan(move || {
        let _ = send.send(Action::Scan);
    });
    let send = tx.clone();
    app.on_cancel(move || {
        let _ = send.send(Action::Cancel);
    });
    let send = tx.clone();
    app.on_retry(move || {
        let _ = send.send(Action::Retry);
    });
    let send = tx.clone();
    app.on_me_retry_host(move || {
        let _ = send.send(Action::Retry);
    });
    let send = tx.clone();
    app.on_me_switch_host(move |host| {
        let _ = send.send(Action::SwitchHost(host.to_string()));
    });
    runtime.spawn(run(session, app.as_weak(), rx, tx, interaction))
}

fn attachment_thumbnail(bytes: &[u8]) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(96, 96).into_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(
        image.as_raw(),
        image.width(),
        image.height(),
    ))
}

fn scan_message(ui: &Weak<MobileApp>, message: impl Into<String> + Send + 'static) {
    let message: String = message.into();
    let _ = ui.upgrade_in_event_loop(move |app| {
        app.set_scan_error(message.into());
        set_screen(&app, Screen::Scan);
    });
}

fn failure(ui: &Weak<MobileApp>, message: impl Into<String> + Send + 'static) {
    let message: String = message.into();
    let _ = ui.upgrade_in_event_loop(move |app| {
        app.set_failure_message(message.into());
        set_screen(&app, Screen::Failure);
    });
}

fn proof_event(ui: &Weak<MobileApp>, event: ProofEvent, generation: Arc<AtomicU64>, current: u64) {
    let _ = ui.upgrade_in_event_loop(move |app| {
        if generation.load(Ordering::SeqCst) != current {
            return;
        }
        match event {
            ProofEvent::CheckingBus => {
                app.set_progress_message(labels::CHECKING_BUS.into());
                set_screen(&app, Screen::Proof);
            }
            ProofEvent::WaitingForHostConfirmation => {
                app.set_fill(0.5);
                app.set_failure_message("".into());
                set_screen(&app, Screen::WaitingForHost);
            }
            ProofEvent::AdoptionRequired(_) | ProofEvent::Succeeded => {}
            ProofEvent::WaitingForPipe => {
                app.set_progress_message(labels::WAITING_PIPE.into());
                set_screen(&app, Screen::Proof);
            }
            ProofEvent::Failed(error) => {
                tracing::warn!(?error, "Mobile proof failed");
                app.set_failure_message(labels::PROOF_FAILED.into());
                set_screen(&app, Screen::Failure);
            }
        }
    });
}

/// Claims the phone's one-time celebration independently of the selected host.
fn claim_celebration(data_dir: &Path) -> bool {
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(data_dir.join("pairing-celebration-shown"))
    {
        Ok(_) => true,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
        Err(error) => {
            tracing::warn!(%error, "Could not record mobile pairing celebration");
            false
        }
    }
}

fn start_proof(
    tasks: &mut JoinSet<()>,
    session: MobileSession,
    ui: Weak<MobileApp>,
    pipe: Arc<PipeBridge>,
    tx: mpsc::UnboundedSender<Action>,
    generation: &Arc<AtomicU64>,
    state: &hermes::HostSelection,
    client: Option<&hermes::PipeClient>,
    quiet: bool,
) {
    tasks.abort_all();
    while tasks.try_join_next().is_some() {}
    let current = generation.fetch_add(1, Ordering::SeqCst) + 1;
    let generation = Arc::clone(generation);
    let state = state.clone();
    let client = client.cloned();
    let snapshot = state.snapshot();
    let selection = snapshot
        .selected_host
        .map(|host| (snapshot.generation, host.id));
    if quiet && let Some((selected, host)) = &selection {
        state.set_connection(*selected, host, hermes::ConnectionPhase::CheckingBus);
    }
    tasks.spawn(async move {
        let (Some(backend), Some(data_dir)) = (session.backend().await, session.data_dir().await) else {
            if quiet {
                if let Some((selected, host)) = &selection {
                    state.set_connection(*selected, host, hermes::ConnectionPhase::Failed);
                }
            } else {
                failure(&ui, labels::PROOF_FAILED);
            }
            return;
        };
        let mut delay = Duration::from_secs(2);
        loop {
            let mut unavailable = false;
            let mut proved = false;
            proof::prove(&backend, &data_dir, &pipe, |event| {
                if generation.load(Ordering::SeqCst) != current {
                    return;
                }
                match event {
                    ProofEvent::AdoptionRequired(host) => {
                        let _ = tx.send(Action::ResumeAdoption(host, current));
                    }
                    ProofEvent::Succeeded => proved = true,
                    event => {
                        unavailable = matches!(&event, ProofEvent::Failed(proof::ProofFailure::Unavailable));
                        if let Some((selected_generation, host)) = &selection {
                            let phase = match &event {
                                ProofEvent::CheckingBus => hermes::ConnectionPhase::CheckingBus,
                                ProofEvent::WaitingForHostConfirmation => hermes::ConnectionPhase::WaitingForHost,
                                ProofEvent::WaitingForPipe => hermes::ConnectionPhase::WaitingForPipe,
                                ProofEvent::Failed(proof::ProofFailure::Unavailable) => {
                                    hermes::ConnectionPhase::TransportUnavailable
                                }
                                ProofEvent::Failed(_) => hermes::ConnectionPhase::Failed,
                                ProofEvent::AdoptionRequired(_) | ProofEvent::Succeeded => unreachable!(),
                            };
                            if !state.set_connection(*selected_generation, host, phase) {
                                return;
                            }
                        }
                        // An automatic reconnect must not replace the open workspace.
                        if !quiet {
                            proof_event(&ui, event, Arc::clone(&generation), current)
                        } else if let ProofEvent::Failed(error) = event {
                            tracing::warn!(?error, "Mobile reconnect proof failed");
                        }
                    }
                }
            })
            .await;
            if generation.load(Ordering::SeqCst) != current || (!proved && !unavailable) {
                return;
            }
            let connected = proved
                && match (&client, &selection) {
                    (Some(client), Some((selected, host))) => client.confirm_proof(*selected, host).await,
                    _ => false,
                };
            if !connected {
                if let Some((selected, host)) = &selection {
                    state.set_connection(*selected, host, hermes::ConnectionPhase::TransportUnavailable);
                }
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(30));
                continue;
            }
            if !quiet && generation.load(Ordering::SeqCst) == current {
                let celebrate = claim_celebration(&data_dir);
                let _ = ui.upgrade_in_event_loop(move |app| {
                    if generation.load(Ordering::SeqCst) == current {
                        if celebrate {
                            set_screen(&app, Screen::Celebration);
                        } else {
                            app.invoke_enter_workspace();
                        }
                    }
                });
            }
            break;
        }
    });
}

async fn boot(
    session: &MobileSession,
    ui: &Weak<MobileApp>,
    tasks: &mut JoinSet<()>,
    listeners: &mut JoinSet<()>,
    tx: &mpsc::UnboundedSender<Action>,
    generation: &Arc<AtomicU64>,
    interaction: &Interaction,
) -> Option<(Arc<PipeBridge>, Option<hermes::PipeClient>)> {
    let state = interaction.state();
    listeners.shutdown().await;
    if session.start().await.is_err() {
        return None;
    }
    let (Some(backend), Some(data_dir)) = (session.backend().await, session.data_dir().await) else {
        failure(ui, labels::PROOF_FAILED);
        return None;
    };
    let requests = backend.harness_connection().bus_requests;
    let input = GetConfigSectionInput {
        section: MOBILE_PREFERENCES_SECTION.into(),
    };
    match dispatch_get_config_section(&requests, input).await {
        Ok(output) => match serde_json::from_value::<MobilePreferences>(output.value) {
            Ok(saved) => {
                let _ = ui.upgrade_in_event_loop(move |app| restore_mobile_preferences(&app, saved));
            }
            Err(error) => tracing::warn!(%error, "Invalid mobile viewing preferences"),
        },
        Err(error) => tracing::warn!(%error, "Could not load mobile viewing preferences"),
    }
    let Some(machine) = backend.machine_peer_services() else {
        failure(ui, labels::PROOF_FAILED);
        return None;
    };
    let pipe = Arc::new(PipeBridge::new(&machine));
    let client = backend
        .pairing_owner()
        .map(|owner| {
            hermes::PipeClient::new(
                state.clone(),
                (*pipe).clone(),
                machine,
                owner,
                backend.auth_sudo_service(),
                backend.harness_connection().bus_requests,
            )
        })
        .filter(|client| client.install_consumer().is_ok());
    if let Some(client) = client.clone() {
        #[cfg(target_os = "android")]
        listeners.spawn(super::notifications::run(
            session.context.clone(),
            state.clone(),
            client.clone(),
        ));
        let (tx, mut losses) = (tx.clone(), client.subscribe_losses());
        listeners.spawn(async move {
            while client.next_loss(&mut losses).await {
                let _ = tx.send(Action::Reconnect);
            }
        });
    }
    match read_paired_host(&data_dir) {
        Ok(Some(host)) => {
            state.select_host(hermes::SelectedHost {
                display_name: host.to_string(),
                id: host,
            });
            list_hosts(&backend, interaction).await;
            // A saved host resumes after restart without scanning. Aves starts with peering off.
            if let Err(error) = backend
                .bus_sudo_service()
                .set_peer_connectivity(aves::bus::SetPeerConnectivityInput { enabled: true })
                .await
            {
                failure(ui, labels::pairing_step_failed(labels::STEP_CONNECTIVITY, &error));
                return None;
            }
            start_proof(
                tasks,
                session.clone(),
                ui.clone(),
                Arc::clone(&pipe),
                tx.clone(),
                generation,
                state,
                client.as_ref(),
                false,
            );
        }
        Ok(None) => {
            list_hosts(&backend, interaction).await;
            scan_message(ui, "");
        }
        Err(_) => failure(ui, labels::PROOF_FAILED),
    }
    Some((pipe, client))
}

/// Hands the views the machines this phone may select as its host: the admitted peers
/// that pass the same admission check a proof does.
async fn list_hosts(backend: &hades::app::YachBackend, interaction: &Interaction) {
    let context = backend.harness_connection().bus_requests;
    let Ok(machine) = dispatch_read_machine_status(&context, ReadMachineStatusInput {}).await else {
        return;
    };
    let mut hosts = Vec::new();
    for id in machine.status.peers.admitted_remote_machines {
        let Ok(parsed) = id.parse::<MachineIssuerId>() else {
            continue;
        };
        if matches!(proof::admission(backend, &parsed).await, proof::Admission::Admitted) {
            hosts.push(id);
        }
    }
    interaction.set_hosts(hosts);
}

async fn run(
    session: MobileSession,
    ui: Weak<MobileApp>,
    mut rx: mpsc::UnboundedReceiver<Action>,
    tx: mpsc::UnboundedSender<Action>,
    interaction: Interaction,
) {
    let state = interaction.state().clone();
    let mut tasks = JoinSet::new();
    let mut listeners = JoinSet::new();
    let generation = Arc::new(AtomicU64::new(0));
    let mut pairing = PairingSteps::new();
    let mut pipe = boot(
        &session,
        &ui,
        &mut tasks,
        &mut listeners,
        &tx,
        &generation,
        &interaction,
    )
    .await;
    interaction.set_client(pipe.as_ref().and_then(|(_, client)| client.clone()));
    loop {
        let action = tokio::select! {
            biased;
            action = rx.recv() => match action { Some(action) => action, None => break },
            result = async { pairing.step.as_mut().expect("step exists").await }, if pairing.step.is_some() => {
                match pairing.settled(result) {
                    PairingNext::Cancel => { pairing.flow = None; }
                    PairingNext::Continue => {}
                    PairingNext::Wait => {
                        let detail = pairing.retry_detail.clone().unwrap_or_default();
                        let _ = ui.upgrade_in_event_loop(move |app| {
                            app.set_failure_message(detail.into());
                            set_screen(&app, Screen::WaitingForHost);
                        });
                    }
                    PairingNext::Depart => {
                        let _ = ui.upgrade_in_event_loop(|app| set_screen(&app, Screen::Restart));
                        generation.fetch_add(1, Ordering::SeqCst);
                        tasks.abort_all();
                        while tasks.join_next().await.is_some() {}
                        pipe = None;
                        interaction.set_client(None);
                        match session.stop().await {
                            Ok(_) => {
                                pipe = boot(&session, &ui, &mut tasks, &mut listeners, &tx, &generation, &interaction).await;
                                interaction.set_client(pipe.as_ref().and_then(|(_, client)| client.clone()));
                            }
                            Err(error) => failure(&ui, labels::pairing_step_failed(labels::STEP_RESTART, &error)),
                        }
                    }
                    PairingNext::Fail => failure(
                        &ui,
                        pairing
                            .flow
                            .as_ref()
                            .and_then(|flow| flow.failure())
                            .map_or_else(|| labels::PAIRING_FAILED.to_owned(), PairingFailure::message),
                    ),
                }
                continue;
            }
        };
        match action {
            Action::Scan => {
                scan_message(&ui, "");
                #[cfg(target_os = "android")]
                let context = session.context.clone();
                #[cfg(target_os = "ios")]
                let context = bridges::ScanContext;
                match bridges::scan(context).await {
                    #[cfg(target_os = "android")]
                    ScanOutcome::Cancelled => scan_message(&ui, ""),
                    ScanOutcome::Unavailable => scan_message(&ui, labels::SCANNER_UNAVAILABLE),
                    #[cfg(target_os = "android")]
                    ScanOutcome::Failed(_) => scan_message(&ui, labels::SCANNER_FAILED),
                    #[cfg(target_os = "android")]
                    ScanOutcome::Text(text) => {
                        let (Some(backend), Some(data_dir)) = (session.backend().await, session.data_dir().await)
                        else {
                            failure(&ui, labels::PAIRING_FAILED);
                            continue;
                        };
                        let mut flow = PairingFlow::new(backend, data_dir);
                        let _ = ui.upgrade_in_event_loop(|app| {
                            app.set_fill(0.0);
                            set_screen(&app, Screen::ConfirmHost);
                        });
                        flow.accept(&text).await;
                        match flow.state() {
                            PairingState::Candidate { .. } => {
                                let _ = ui.upgrade_in_event_loop(|app| {
                                    app.set_fill(0.5);
                                    app.set_failure_message("".into());
                                    set_screen(&app, Screen::WaitingForHost);
                                });
                                pairing.flow = Some(flow);
                                pairing.start();
                            }
                            PairingState::Failed(error) => scan_message(&ui, error.message()),
                            _ => scan_message(&ui, labels::PAIRING_FAILED),
                        }
                    }
                }
            }
            Action::RefreshFacts => {
                if let Some(backend) = session.backend().await {
                    list_hosts(&backend, &interaction).await;
                }
            }
            Action::SaveMobilePreferences(settings) => {
                if let Some(backend) = session.backend().await {
                    let result = async {
                        let value = serde_json::to_value(settings)?;
                        let input = SaveConfigSectionInput {
                            section: MOBILE_PREFERENCES_SECTION.into(),
                            value,
                        };
                        dispatch_save_config_section(&backend.harness_connection().bus_requests, input).await?;
                        Ok::<(), ConfigError>(())
                    }
                    .await;
                    if let Err(error) = result {
                        tracing::warn!(%error, "Could not save mobile viewing preferences");
                    }
                }
            }
            Action::Cancel => {
                generation.fetch_add(1, Ordering::SeqCst);
                tasks.abort_all();
                pairing.cancel();
                scan_message(&ui, "");
            }
            Action::Retry => {
                if pairing.step.is_some() {
                    continue;
                } else if pairing.flow.is_some() {
                    pairing.start();
                } else if let Some((bridge, client)) = &pipe {
                    start_proof(
                        &mut tasks,
                        session.clone(),
                        ui.clone(),
                        Arc::clone(bridge),
                        tx.clone(),
                        &generation,
                        &state,
                        client.as_ref(),
                        false,
                    );
                } else {
                    pipe = boot(
                        &session,
                        &ui,
                        &mut tasks,
                        &mut listeners,
                        &tx,
                        &generation,
                        &interaction,
                    )
                    .await;
                    interaction.set_client(pipe.as_ref().and_then(|(_, client)| client.clone()));
                }
            }
            Action::SwitchHost(host) => {
                let Ok(host) = host.parse::<MachineIssuerId>() else {
                    continue;
                };
                let (Some(backend), Some(data_dir), Some((bridge, client))) =
                    (session.backend().await, session.data_dir().await, &pipe)
                else {
                    continue;
                };
                if !matches!(proof::admission(&backend, &host).await, proof::Admission::Admitted) {
                    continue;
                }
                if write_paired_host(&data_dir, &host).is_err() {
                    continue;
                }
                state.select_host(hermes::SelectedHost {
                    display_name: host.to_string(),
                    id: host,
                });
                list_hosts(&backend, &interaction).await;
                start_proof(
                    &mut tasks,
                    session.clone(),
                    ui.clone(),
                    Arc::clone(bridge),
                    tx.clone(),
                    &generation,
                    &state,
                    client.as_ref(),
                    false,
                );
            }
            Action::Reconnect => {
                if pairing.step.is_none()
                    && pairing.flow.is_none()
                    && let Some((bridge, client)) = &pipe
                {
                    let live = client.as_ref();
                    let (ui, tx) = (ui.clone(), tx.clone());
                    start_proof(
                        &mut tasks,
                        session.clone(),
                        ui,
                        Arc::clone(bridge),
                        tx,
                        &generation,
                        &state,
                        live,
                        true,
                    );
                }
            }
            Action::ResumeAdoption(host, current) => {
                if current == generation.load(Ordering::SeqCst) && pairing.step.is_none() && pairing.flow.is_none() {
                    if let (Some(backend), Some(data_dir)) = (session.backend().await, session.data_dir().await) {
                        pairing.flow = Some(PairingFlow::resume(backend, data_dir, host));
                        pairing.start();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::pairing::PairingServices;
    use super::*;
    use std::io::Error;
    use std::sync::Mutex;
    use tokio::sync::oneshot;

    fn host() -> MachineIssuerId {
        "0000000000000000000000000000000000000000000000000000000000000000"
            .parse()
            .unwrap()
    }

    #[test]
    fn cancellation_wins_after_confirmation_or_adoption_settles() {
        let confirmed = PairingState::Confirmed {
            peer: host(),
            error: None,
        };
        let staged = PairingState::AdoptionStaged;
        assert_eq!(pairing_next(&confirmed, true, 0), PairingNext::Cancel);
        assert_eq!(pairing_next(&staged, true, 0), PairingNext::Cancel);
        assert_eq!(pairing_next(&confirmed, false, 0), PairingNext::Continue);
        assert_eq!(pairing_next(&staged, false, 0), PairingNext::Depart);
    }

    #[test]
    fn adoption_failure_waits_until_budget_is_exhausted() {
        let state = PairingState::Pinned {
            peer: host(),
            error: Some(PairingFailure::Adoption(Error::other("not ready").into())),
        };
        assert_eq!(pairing_next(&state, false, 0), PairingNext::Wait);
        assert_eq!(pairing_next(&state, false, 23), PairingNext::Wait);
        assert_eq!(pairing_next(&state, false, 24), PairingNext::Fail);
    }

    struct HeldConfirmation {
        started: Mutex<Option<oneshot::Sender<()>>>,
        release: Mutex<Option<oneshot::Receiver<()>>>,
        calls: Arc<Mutex<Vec<&'static str>>>,
    }

    impl PairingServices for HeldConfirmation {
        async fn first_contact(&self, _: &str) -> Result<MachineIssuerId, PairingFailure> {
            Ok(host())
        }

        async fn check_root(&self) -> Result<(), PairingFailure> {
            Ok(())
        }

        async fn confirm(&self, _: MachineIssuerId) -> Result<(), PairingFailure> {
            self.calls.lock().unwrap().push("confirm");
            let started = self.started.lock().unwrap().take().unwrap();
            let release = self.release.lock().unwrap().take().unwrap();
            let _ = started.send(());
            release.await.unwrap();
            Ok(())
        }

        fn pin(&self, _: &MachineIssuerId) -> Result<(), PairingFailure> {
            self.calls.lock().unwrap().push("pin");
            Ok(())
        }

        async fn adopt(&self, _: MachineIssuerId) -> Result<(), PairingFailure> {
            self.calls.lock().unwrap().push("adopt");
            Ok(())
        }
    }

    #[tokio::test]
    async fn cancel_during_pending_confirmation_prevents_adoption_and_departure() {
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let services = HeldConfirmation {
            started: Mutex::new(Some(started_tx)),
            release: Mutex::new(Some(release_rx)),
            calls: Arc::clone(&calls),
        };
        let mut pairing = PairingSteps::new();
        pairing.flow = Some(PairingFlow::candidate(services, host()));
        pairing.start();
        started_rx.await.unwrap();
        pairing.cancel();
        release_tx.send(()).unwrap();
        let result = pairing.step.as_mut().unwrap().await;
        assert_eq!(pairing.settled(result), PairingNext::Cancel);
        assert_eq!(*calls.lock().unwrap(), ["confirm"]);
        assert!(matches!(
            pairing.flow.as_ref().unwrap().state(),
            PairingState::Cancelled
        ));
    }

    struct FailedAdoption(Arc<Mutex<Vec<&'static str>>>);

    impl PairingServices for FailedAdoption {
        async fn first_contact(&self, _: &str) -> Result<MachineIssuerId, PairingFailure> {
            Ok(host())
        }
        async fn check_root(&self) -> Result<(), PairingFailure> {
            Ok(())
        }
        async fn confirm(&self, _: MachineIssuerId) -> Result<(), PairingFailure> {
            Ok(())
        }
        fn pin(&self, _: &MachineIssuerId) -> Result<(), PairingFailure> {
            Ok(())
        }
        async fn adopt(&self, _: MachineIssuerId) -> Result<(), PairingFailure> {
            self.0.lock().unwrap().push("adopt");
            Err(PairingFailure::Adoption(Error::other("not ready").into()))
        }
    }

    #[tokio::test]
    async fn cancel_during_adoption_retry_wait_stops_retry() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut pairing = PairingSteps::new();
        pairing.flow = Some(PairingFlow::candidate(FailedAdoption(Arc::clone(&calls)), host()));
        pairing.start();
        for expected in [PairingNext::Continue, PairingNext::Continue, PairingNext::Wait] {
            let result = pairing.step.as_mut().unwrap().await;
            assert_eq!(pairing.settled(result), expected);
        }
        pairing.cancel();
        let result = pairing.step.as_mut().unwrap().await;
        assert_eq!(pairing.settled(result), PairingNext::Cancel);
        assert!(matches!(
            pairing.flow.as_ref().unwrap().state(),
            PairingState::Cancelled
        ));
        assert_eq!(*calls.lock().unwrap(), ["adopt"]);
    }
}
