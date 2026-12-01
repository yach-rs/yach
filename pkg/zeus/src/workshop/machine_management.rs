use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Context, Entity, EventEmitter, IntoElement, ObjectFit, Render, Subscription, Task, Window, div, img, px};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
};
use tokio::{
    runtime::Handle,
    sync::{broadcast, oneshot, watch::Receiver},
};

use aves::auth::{AuthSudoService, MachineIssuerId, PairingInvitation};
use aves::bus::{BusSudoService, SetPeerConnectivityInput};
use aves::machine::MachineStatus;
use aves::messages::{CreateInvitationInput, FirstContactInput, ListPairingCandidatesInput};
use hermes::{GlobalUnit, PeerProof};

use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::components::layout::{action, hint, settings_section};
use crate::components::{bill_art_path, machine_row::stored_machine_status, project_store::ProjectStore, qr_code};
use crate::labels::identity as identity_labels;
use hades::enclave::{EnclaveManagementService, ReadRootStateInput, RootStatus};
use hades::project::{
    ConfirmConnectionInput, ConnectionIntent, ListMachineRemovalsInput, ProjectBroadcast, ProjectSudoService,
    RemovalStatus, StagePairingAdoptionInput, StartMachineRemovalInput,
};
use hades::user::BillScene;
use hades::utils::events::YachBroadcast;
use {crate::components::Button, crate::labels::machines as labels};

enum PairState {
    Idle,
    Busy,
    Invitation {
        invitation: PairingInvitation,
        existing: Vec<MachineIssuerId>,
        expires: Instant,
    },
    Candidate {
        peer: MachineIssuerId,
        require_root: bool,
    },
    Complete {
        peer: MachineIssuerId,
    },
    RemovalStarted,
    RestartRequired,
    AdoptionFailed {
        peer: MachineIssuerId,
        error: String,
    },
    ConfirmationFailed {
        peer: MachineIssuerId,
        require_root: bool,
        error: String,
    },
    Failed(String),
}

/// Status of the last machine read. A failed read never shows previous facts as current.
enum StatusState {
    Loading,
    Ready(MachineStatus),
    Failed(String),
}

pub(super) struct OpenIdentityKeys;

pub(super) struct MachineServices {
    pub(super) enclave: Arc<dyn EnclaveManagementService>,
    pub(super) auth: Arc<dyn AuthSudoService>,
    pub(super) bus: Arc<dyn BusSudoService>,
    pub(super) project: Arc<dyn ProjectSudoService>,
    pub(super) peer_proof: Receiver<Option<PeerProof>>,
}

/// Workshop view for pairing and removing admitted machines.
pub(super) struct MachinesView {
    runtime: Handle,
    domains: DomainServices,
    status: StatusState,
    invitation_input: Option<Entity<InputState>>,
    enclave: Arc<dyn EnclaveManagementService>,
    auth: Arc<dyn AuthSudoService>,
    bus: Arc<dyn BusSudoService>,
    project: Arc<dyn ProjectSudoService>,
    pairing: PairState,
    celebrated_peer: Option<MachineIssuerId>,
    previous_proof: Option<PeerProof>,
    peer_proof: Receiver<Option<PeerProof>>,
    removals: Vec<RemovalStatus>,
    invite_allowed: bool,
    invite_generation: u64,
    load_generation: u64,
    _broadcast_watch: Task<()>,
    _proof_watch: Task<()>,
    _store_watches: [Option<Subscription>; 2],
}

impl EventEmitter<OpenIdentityKeys> for MachinesView {}

impl MachinesView {
    pub(super) fn new(
        domains: DomainServices,
        services: MachineServices,
        mut broadcasts: broadcast::Receiver<YachBroadcast>,
        cx: &mut Context<Self>,
    ) -> Self {
        let MachineServices {
            enclave,
            auth,
            bus,
            project,
            peer_proof,
        } = services;
        let watch = cx.spawn(async move |weak, app| {
            loop {
                match broadcasts.recv().await {
                    Ok(YachBroadcast::Project(ProjectBroadcast::MachineRemovalCompleted { .. }))
                    | Err(broadcast::error::RecvError::Lagged(_)) => {
                        if weak
                            .update(app, |this, cx| {
                                this.load(cx);
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        let mut proofs = peer_proof.clone();
        let proof_watch = cx.spawn(async move |weak, app| {
            while proofs.changed().await.is_ok() {
                let proof = proofs.borrow_and_update().clone();
                if weak
                    .update(app, |view, cx| {
                        if let (PairState::Complete { peer }, Some(proof)) = (&view.pairing, proof)
                            && *peer == proof.peer
                            && !view
                                .previous_proof
                                .as_ref()
                                .is_some_and(|old| old.attempt == proof.attempt)
                        {
                            view.celebrated_peer = Some(proof.peer);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut view = Self {
            runtime: domains.runtime.clone(),
            domains,
            status: StatusState::Loading,
            invitation_input: None,
            enclave,
            auth,
            bus,
            project,
            pairing: PairState::Idle,
            celebrated_peer: None,
            previous_proof: None,
            peer_proof,
            removals: Vec::new(),
            invite_allowed: false,
            invite_generation: 0,
            load_generation: 0,
            _broadcast_watch: watch,
            _proof_watch: proof_watch,
            _store_watches: [
                ProjectStore::watch_global(GlobalUnit::Machine, cx, Self::load),
                ProjectStore::watch_global(GlobalUnit::Enclave, cx, Self::refresh_invite),
            ],
        };
        view.load(cx);
        view.refresh_invite(cx);
        view
    }

    fn run_pair(
        &mut self,
        operation: impl Future<Output = Result<PairState, String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.pairing = PairState::Busy;
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = tx.send(operation.await);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await;
            let _ = weak.update(app, |this, cx| {
                this.pairing = match result {
                    Ok(Ok(PairState::Invitation { expires, .. })) if Instant::now() >= expires => {
                        PairState::Failed(labels::INVITATION_EXPIRED.to_owned())
                    }
                    Ok(Ok(state)) => state,
                    Ok(Err(error)) => PairState::Failed(error),
                    Err(_) => PairState::Failed(labels::OPERATION_INTERRUPTED.to_owned()),
                };
                if let PairState::Complete { peer } = &this.pairing
                    && this.peer_proof.borrow().as_ref().is_some_and(|proof| {
                        &proof.peer == peer && !this.previous_proof.as_ref().is_some_and(|old| old.attempt == proof.attempt)
                    })
                {
                    this.celebrated_peer = Some(peer.clone());
                }
                if let PairState::Invitation { expires, .. } = &this.pairing {
                    let expires = *expires;
                    let task = this.runtime.spawn(async move {
                        tokio::time::sleep(expires.saturating_duration_since(Instant::now())).await;
                    });
                    cx.spawn(async move |weak, cx| {
                        let _ = task.await;
                        let _ = weak.update(cx, |view, cx| {
                            if matches!(&view.pairing, PairState::Invitation { expires: current, .. } if *current == expires) {
                                view.pairing = PairState::Failed(labels::INVITATION_EXPIRED.to_owned());
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                if matches!(this.pairing, PairState::RestartRequired) {
                    cx.quit();
                }
                if matches!(this.pairing, PairState::RemovalStarted) {
                    this.load(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn invite(&mut self, cx: &mut Context<Self>) {
        self.celebrated_peer = None;
        self.previous_proof = self.peer_proof.borrow().clone();
        let enclave = Arc::clone(&self.enclave);
        let auth = Arc::clone(&self.auth);
        let bus = Arc::clone(&self.bus);
        self.run_pair(
            async move {
                let root = enclave
                    .read_root_state(ReadRootStateInput {})
                    .await
                    .map_err(|e| e.to_string())?;
                if !matches!(root.status, RootStatus::Unlocked { .. }) || root.mechanisms.is_empty() {
                    return Err(labels::INVITE_ROOT_REQUIRED.to_owned());
                }
                bus.set_peer_connectivity(SetPeerConnectivityInput { enabled: true })
                    .await
                    .map_err(|e| e.to_string())?;
                let existing = auth
                    .list_pairing_candidates(ListPairingCandidatesInput {})
                    .await
                    .map_err(|e| e.to_string())?
                    .candidates;
                let expires = Instant::now() + Duration::from_secs(15 * 60);
                let invitation = auth
                    .create_invitation(CreateInvitationInput { ttl_seconds: 15 * 60 })
                    .await
                    .map_err(|e| e.to_string())?
                    .invitation;
                Ok(PairState::Invitation {
                    invitation,
                    existing,
                    expires,
                })
            },
            cx,
        );
    }

    fn check_candidates(&mut self, cx: &mut Context<Self>) {
        let PairState::Invitation {
            invitation,
            existing,
            expires,
        } = &self.pairing
        else {
            return;
        };
        let invitation = invitation.clone();
        let existing = existing.clone();
        let expires = *expires;
        let auth = Arc::clone(&self.auth);
        self.run_pair(
            async move {
                let candidates = auth
                    .list_pairing_candidates(ListPairingCandidatesInput {})
                    .await
                    .map_err(|e| e.to_string())?
                    .candidates;
                Ok(
                    match candidates
                        .into_iter()
                        .find(|candidate| !existing.contains(candidate))
                    {
                        Some(peer) => PairState::Candidate {
                            peer,
                            require_root: true,
                        },
                        None => PairState::Invitation {
                            invitation,
                            existing,
                            expires,
                        },
                    },
                )
            },
            cx,
        );
    }

    fn accept(&mut self, text: String, cx: &mut Context<Self>) {
        let enclave = Arc::clone(&self.enclave);
        let auth = Arc::clone(&self.auth);
        let bus = Arc::clone(&self.bus);
        self.run_pair(
            async move {
                let invitation: PairingInvitation = text
                    .trim()
                    .parse()
                    .map_err(|_| labels::INVALID_INVITATION.to_owned())?;
                let root = enclave
                    .read_root_state(ReadRootStateInput {})
                    .await
                    .map_err(|e| e.to_string())?;
                if matches!(root.status, RootStatus::Plaintext { .. } | RootStatus::Locked { .. }) {
                    return Err(labels::ACCEPT_ROOT_REQUIRED.to_owned());
                }
                bus.set_peer_connectivity(SetPeerConnectivityInput { enabled: true })
                    .await
                    .map_err(|e| e.to_string())?;
                let peer = auth
                    .first_contact(FirstContactInput { invitation })
                    .await
                    .map_err(|e| e.to_string())?
                    .peer;
                Ok(PairState::Candidate {
                    peer,
                    require_root: false,
                })
            },
            cx,
        );
    }

    fn trust(&mut self, peer: MachineIssuerId, require_root: bool, cx: &mut Context<Self>) {
        let enclave = Arc::clone(&self.enclave);
        let project = Arc::clone(&self.project);
        self.run_pair(
            async move {
                let root = enclave
                    .read_root_state(ReadRootStateInput {})
                    .await
                    .map_err(|e| e.to_string())?;
                if (require_root && (!matches!(root.status, RootStatus::Unlocked { .. }) || root.mechanisms.is_empty()))
                    || (!require_root
                        && matches!(root.status, RootStatus::Plaintext { .. } | RootStatus::Locked { .. }))
                {
                    return Err(labels::ACCEPT_ROOT_REQUIRED.to_owned());
                }
                if let Err(error) = project
                    .confirm_connection(ConfirmConnectionInput {
                        peer: peer.clone(),
                        intent: ConnectionIntent::SameUser,
                    })
                    .await
                {
                    return Ok(PairState::ConfirmationFailed {
                        peer,
                        require_root,
                        error: error.to_string(),
                    });
                }
                if require_root {
                    Ok(PairState::Complete { peer })
                } else {
                    Ok(
                        match project
                            .stage_pairing_adoption(StagePairingAdoptionInput {
                                source_machine: peer.clone(),
                            })
                            .await
                        {
                            Ok(_) => PairState::RestartRequired,
                            Err(error) => PairState::AdoptionFailed {
                                peer,
                                error: error.to_string(),
                            },
                        },
                    )
                }
            },
            cx,
        );
    }

    fn retry_adoption(&mut self, peer: MachineIssuerId, cx: &mut Context<Self>) {
        let project = Arc::clone(&self.project);
        self.run_pair(
            async move {
                Ok(
                    match project
                        .stage_pairing_adoption(StagePairingAdoptionInput {
                            source_machine: peer.clone(),
                        })
                        .await
                    {
                        Ok(_) => PairState::RestartRequired,
                        Err(error) => PairState::AdoptionFailed {
                            peer,
                            error: error.to_string(),
                        },
                    },
                )
            },
            cx,
        );
    }

    /// Fail closed until a current root read confirms a protected, unlocked identity.
    fn refresh_invite(&mut self, cx: &mut Context<Self>) {
        self.invite_generation = self.invite_generation.wrapping_add(1);
        let generation = self.invite_generation;
        self.invite_allowed = false;
        let enclave = Arc::clone(&self.enclave);
        let task = self.runtime.spawn(async move {
            enclave
                .read_root_state(ReadRootStateInput {})
                .await
                .ok()
                .is_some_and(|root| matches!(root.status, RootStatus::Unlocked { .. }) && !root.mechanisms.is_empty())
        });
        cx.spawn(async move |weak, cx| {
            let allowed = task.await.unwrap_or(false);
            let _ = weak.update(cx, |view, cx| {
                if view.invite_generation == generation {
                    view.invite_allowed = allowed;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Reads the machine status on Tokio and applies it on the foreground executor.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        self.status = StatusState::Loading;
        let (tx, rx) = oneshot::channel();
        let domains = self.domains.clone();
        let project = Arc::clone(&self.project);
        self.runtime.spawn(async move {
            let result = async {
                let status = stored_machine_status(&domains)
                    .await
                    .map_err(|()| labels::LOAD_FAILED.to_owned())?;
                let removals = project
                    .list_machine_removals(ListMachineRemovalsInput {})
                    .await
                    .map_err(|error| error.to_string())?
                    .removals;
                Ok::<_, String>((status, removals))
            }
            .await;
            let _ = tx.send(result);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await;
            let _ = weak.update(app, |this, cx| {
                if this.load_generation != generation {
                    return;
                }
                this.status = match result {
                    Ok(Ok((status, removals))) => {
                        this.removals = removals;
                        StatusState::Ready(status)
                    }
                    Ok(Err(error)) => StatusState::Failed(error),
                    Err(_) => StatusState::Failed(labels::OPERATION_INTERRUPTED.to_owned()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_machine(&mut self, machine: MachineIssuerId, cx: &mut Context<Self>) {
        let project = Arc::clone(&self.project);
        self.run_pair(
            async move {
                project
                    .start_machine_removal(StartMachineRemovalInput { machine })
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(PairState::RemovalStarted)
            },
            cx,
        );
    }

    fn render_peers(&mut self, status: &MachineStatus, cx: &mut Context<Self>) -> gpui::Div {
        let peers = &status.peers.admitted_remote_machines;
        let mut list = div().w_full().flex().flex_col().gap(px(8.0));
        if peers.is_empty() {
            list = list.child(hint(labels::NO_PEERS, cx));
        } else {
            for (index, key) in peers.iter().enumerate() {
                let issuer = key.parse::<MachineIssuerId>().ok();
                list = list.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().min_w_0().truncate().child(mono_text(key.clone())))
                        .child(action(
                            Button::new(("settings-machines-remove", index))
                                .text()
                                .label(labels::REMOVE)
                                .disabled(issuer.is_none())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(issuer) = &issuer {
                                        this.remove_machine(issuer.clone(), cx);
                                    }
                                })),
                        )),
                );
            }
        }
        for removal in &self.removals {
            let mut row = div()
                .flex()
                .flex_col()
                .child(removal.machine_id.clone())
                .child(if removal.state == "removed" {
                    labels::REMOVED
                } else {
                    labels::REMOVING
                });
            if !removal.pending_peers.is_empty() {
                row = row.child(labels::PENDING_PEERS);
                for peer in &removal.pending_peers {
                    row = row.child(peer.clone());
                }
            }
            list = list.child(row);
        }
        if self
            .removals
            .iter()
            .any(|removal| removal.state == "removed")
        {
            list = list
                .child(identity_labels::REMOVAL_ROTATION_SUGGESTION)
                .child(action(
                    Button::new("settings-removal-rotate")
                        .outline()
                        .label(identity_labels::OPEN_KEYS)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenIdentityKeys))),
                ))
                .when(!self.invite_allowed, |list| {
                    list.child(identity_labels::REMOVAL_ROTATION_UNAVAILABLE)
                });
        }
        list.child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(hint(labels::REMOVAL_WARNING, cx))
                .child(
                    Button::new("settings-removal-refresh")
                        .text()
                        .label(labels::REFRESH)
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                ),
        )
    }

    fn render_pairing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let input = self
            .invitation_input
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx)))
            .clone();
        let busy = matches!(self.pairing, PairState::Busy);
        let mut panel = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(hint(labels::PLAINTEXT_ROOT_GUIDANCE, cx))
            .when(!self.invite_allowed, |panel| {
                panel
                    .child(hint(labels::INVITE_ROOT_REQUIRED, cx))
                    .child(action(
                        Button::new("workshop-pairing-keys")
                            .text()
                            .label(identity_labels::OPEN_KEYS)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenIdentityKeys))),
                    ))
            })
            .child(action(
                Button::new("settings-machines-pair")
                    .outline()
                    .label(labels::PAIR)
                    .disabled(busy || !self.invite_allowed)
                    .on_click(cx.listener(|this, _, _, cx| this.invite(cx))),
            ))
            .child(action(
                Button::new("settings-machines-pair-mobile")
                    .outline()
                    .label(labels::PAIR_MOBILE)
                    .disabled(busy || !self.invite_allowed)
                    .on_click(cx.listener(|this, _, _, cx| this.invite(cx))),
            ))
            .child(hint(labels::ACCEPT_WARNING, cx).mt(px(16.0)))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Input::new(&input)
                            .aria_label(labels::INVITATION)
                            .disabled(busy)
                            .w_full(),
                    )
                    .child(
                        Button::new("settings-machines-accept")
                            .outline()
                            .label(labels::ACCEPT)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let text = input.read(cx).value().to_string();
                                input.update(cx, |state, cx| state.set_value(String::new(), window, cx));
                                this.accept(text, cx);
                            })),
                    ),
            );
        panel = match &self.pairing {
            PairState::Idle => panel,
            PairState::Busy => panel.child(labels::PAIRING_BUSY),
            PairState::Failed(error) => panel.child(error.clone()),
            PairState::Complete { peer } => {
                if self.celebrated_peer.as_ref() == Some(peer) {
                    panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                img(bill_art_path(BillScene::Welcome))
                                    .size(px(120.0))
                                    .object_fit(ObjectFit::Contain),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(labels::MOBILE_CONNECTED)
                                    .child(peer.to_string()),
                            ),
                    )
                } else {
                    panel.child(labels::TRANSPORT_PAIRED)
                }
            }
            PairState::RemovalStarted => panel.child(labels::REMOVAL_STARTED),
            PairState::RestartRequired => panel.child(labels::ADOPTION_RESTART_REQUIRED),
            PairState::AdoptionFailed { peer, error } => {
                let peer = peer.clone();
                panel.child(error.clone()).child(
                    Button::new("settings-machines-retry-adoption")
                        .text()
                        .label(labels::RETRY)
                        .on_click(cx.listener(move |this, _, _, cx| this.retry_adoption(peer.clone(), cx))),
                )
            }
            PairState::ConfirmationFailed {
                peer,
                require_root,
                error,
            } => {
                let peer = peer.clone();
                let require_root = *require_root;
                panel.child(error.clone()).child(
                    Button::new("settings-machines-retry-confirmation")
                        .text()
                        .label(labels::RETRY)
                        .on_click(cx.listener(move |this, _, _, cx| this.trust(peer.clone(), require_root, cx))),
                )
            }
            PairState::Invitation { invitation, .. } => {
                let text = invitation.to_string();
                let visual = match qr_code(&text) {
                    Ok(qr) => div().flex_shrink_0().child(qr),
                    Err(_) => div().child(labels::QR_FAILED),
                };
                panel
                    .child(labels::INVITATION_SECRET_WARNING)
                    .child(
                        div()
                            .flex()
                            .gap(px(16.0))
                            .child(visual)
                            .child(div().min_w_0().child(text)),
                    )
                    .child(
                        Button::new("settings-machines-candidates")
                            .text()
                            .label(labels::CHECK_CANDIDATES)
                            .on_click(cx.listener(|this, _, _, cx| this.check_candidates(cx))),
                    )
            }
            PairState::Candidate { peer, require_root } => {
                let peer = peer.clone();
                let require_root = *require_root;
                panel
                    .child(labels::AUTHENTICATED_PEER)
                    .child(peer.to_string())
                    .child(
                        Button::new("settings-machines-confirm-trust")
                            .text()
                            .label(labels::CONFIRM_TRUST)
                            .on_click(cx.listener(move |this, _, _, cx| this.trust(peer.clone(), require_root, cx))),
                    )
            }
        };
        panel
    }
}

impl Render for MachinesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.status {
            StatusState::Loading => div()
                .w_full()
                .text_color(cx.theme().muted_foreground)
                .child(labels::LOADING),
            StatusState::Failed(error) => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(labels::LOAD_FAILED)
                .child(error.clone())
                .child(
                    Button::new("settings-machines-retry")
                        .text()
                        .label(labels::RETRY)
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                ),
            StatusState::Ready(status) => {
                let status = status.clone();
                let count = labels::admitted_count(status.peers.admitted_remote_machines.len());
                let peers = self.render_peers(&status, cx);
                let pairing = self.render_pairing(window, cx);
                return div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(settings_section(labels::ADMITTED_PEERS, Some(count.into()), peers, cx))
                    .child(
                        div()
                            .w_full()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(settings_section(
                                labels::PAIR,
                                Some(labels::SAME_USER_PAIRING_INTENT.into()),
                                pairing,
                                cx,
                            )),
                    );
            }
        };
        div()
            .w_full()
            .child(settings_section(labels::TITLE, None, body, cx))
    }
}
