//! Connects the mobile presentation to pairing and connectivity proof.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use aves::auth::MachineIssuerId;
use hades::utils::pair::read_paired_host;
use hermes::PipeBridge;
use slint::Weak;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinHandle, JoinSet};
use uranus::{ComponentHandle, MobileApp, Screen, set_screen};

use super::MobileSession;
use super::labels;
use super::pairing::{LivePairing, PairingFailure, PairingFlow, PairingServices, PairingState};
use super::proof::{self, ProofEvent};
use super::scanner::{self, ScanOutcome};

enum Action {
    Scan,
    Cancel,
    Retry,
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

/// Installs UI callbacks and runs the controller on the backend runtime.
pub(super) fn start(app: &MobileApp, session: MobileSession, runtime: &Handle) -> JoinHandle<()> {
    let (tx, rx) = mpsc::unbounded_channel();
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
    runtime.spawn(run(session, app.as_weak(), rx, tx))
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

fn proof_event(ui: &Weak<MobileApp>, event: ProofEvent) {
    let _ = ui.upgrade_in_event_loop(move |app| match event {
        ProofEvent::CheckingBus => {
            app.set_progress_message(labels::CHECKING_BUS.into());
            set_screen(&app, Screen::Proof);
        }
        ProofEvent::WaitingForHostConfirmation => {
            app.set_fill(0.5);
            app.set_failure_message("".into());
            set_screen(&app, Screen::WaitingForHost);
        }
        ProofEvent::AdoptionRequired(_) => {}
        ProofEvent::WaitingForPipe => {
            app.set_progress_message(labels::WAITING_PIPE.into());
            set_screen(&app, Screen::Proof);
        }
        ProofEvent::Succeeded => set_screen(&app, Screen::Celebration),
        ProofEvent::Failed(error) => {
            tracing::warn!(?error, "Mobile proof failed");
            app.set_failure_message(labels::PROOF_FAILED.into());
            set_screen(&app, Screen::Failure);
        }
    });
}

fn start_proof(
    tasks: &mut JoinSet<()>,
    session: MobileSession,
    ui: Weak<MobileApp>,
    pipe: Arc<PipeBridge>,
    tx: mpsc::UnboundedSender<Action>,
    generation: &Arc<AtomicU64>,
) {
    tasks.abort_all();
    while tasks.try_join_next().is_some() {}
    let current = generation.fetch_add(1, Ordering::SeqCst) + 1;
    tasks.spawn(async move {
        let (Some(backend), Some(data_dir)) = (session.backend().await, session.data_dir().await) else {
            failure(&ui, labels::PROOF_FAILED);
            return;
        };
        proof::prove(&backend, &data_dir, &pipe, |event| match event {
            ProofEvent::AdoptionRequired(host) => {
                let _ = tx.send(Action::ResumeAdoption(host, current));
            }
            event => proof_event(&ui, event),
        })
        .await;
    });
}

async fn boot(
    session: &MobileSession,
    ui: &Weak<MobileApp>,
    tasks: &mut JoinSet<()>,
    tx: &mpsc::UnboundedSender<Action>,
    generation: &Arc<AtomicU64>,
) -> Option<Arc<PipeBridge>> {
    if session.start().await.is_err() {
        return None;
    }
    let (Some(backend), Some(data_dir)) = (session.backend().await, session.data_dir().await) else {
        failure(ui, labels::PROOF_FAILED);
        return None;
    };
    let Some(machine) = backend.machine_peer_services() else {
        failure(ui, labels::PROOF_FAILED);
        return None;
    };
    let pipe = Arc::new(PipeBridge::new(&machine));
    match read_paired_host(&data_dir) {
        Ok(Some(_)) => {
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
            );
        }
        Ok(None) => scan_message(ui, ""),
        Err(_) => failure(ui, labels::PROOF_FAILED),
    }
    Some(pipe)
}

async fn run(
    session: MobileSession,
    ui: Weak<MobileApp>,
    mut rx: mpsc::UnboundedReceiver<Action>,
    tx: mpsc::UnboundedSender<Action>,
) {
    let mut tasks = JoinSet::new();
    let generation = Arc::new(AtomicU64::new(0));
    let mut pairing = PairingSteps::new();
    let mut pipe = boot(&session, &ui, &mut tasks, &tx, &generation).await;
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
                        match session.stop().await {
                            Ok(_) => pipe = boot(&session, &ui, &mut tasks, &tx, &generation).await,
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
                let context = scanner::ScanContext;
                match scanner::scan(context).await {
                    ScanOutcome::Cancelled => scan_message(&ui, ""),
                    ScanOutcome::Unavailable => scan_message(&ui, labels::SCANNER_UNAVAILABLE),
                    ScanOutcome::Failed(_) => scan_message(&ui, labels::SCANNER_FAILED),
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
                } else if let Some(bridge) = &pipe {
                    start_proof(
                        &mut tasks,
                        session.clone(),
                        ui.clone(),
                        Arc::clone(bridge),
                        tx.clone(),
                        &generation,
                    );
                } else {
                    pipe = boot(&session, &ui, &mut tasks, &tx, &generation).await;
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
