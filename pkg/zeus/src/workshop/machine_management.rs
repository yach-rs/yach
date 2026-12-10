use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    Context, Entity, EventEmitter, Focusable, IntoElement, ObjectFit, Render, Subscription, Task, WeakEntity, Window,
    div, img, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName,
    button::ButtonVariants as _,
    input::{Input, InputState},
};
use tokio::{
    runtime::Handle,
    sync::{broadcast, oneshot, watch::Receiver},
};
use zeroize::Zeroizing;

use aves::auth::{AuthBroadcast, AuthSudoService, MachineIssuerId, PairingInvitation};
use aves::bus::{BusSudoService, SetPeerConnectivityInput};
use aves::machine::MachineStatus;
use aves::messages::{CreateInvitationInput, FirstContactInput};
use hermes::{GlobalUnit, PeerProof};

use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::components::layout::{self, action, hint, settings_section};
use crate::components::{
    bill_art_path,
    machine_row::{stored_machine_status, stored_root_state},
    project_store::ProjectStore,
    qr_code,
};
use crate::labels::identity as identity_labels;
use crate::settings::store::save_machine_name;
use hades::enclave::{
    AddFidoMechanismInput, CreateRootInput, EnclaveManagementService, ProbeSecurityKeyInput, ReadRootStateInput,
    RootStatus, SecretString, SecurityKeyStatus,
};
use hades::project::{
    ConfirmConnectionInput, ConnectionIntent, ListMachineRemovalsInput, ProjectBroadcast, ProjectSudoService,
    RemovalStatus, StagePairingAdoptionInput, StartMachineRemovalInput,
};
use hades::user::BillScene;
use hades::utils::events::YachBroadcast;
use {crate::components::Button, crate::components::WindowExt as _, crate::labels::machines as labels};

enum PairState {
    Idle,
    Busy,
    Invitation {
        invitation: PairingInvitation,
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
    enclave: Arc<dyn EnclaveManagementService>,
    auth: Arc<dyn AuthSudoService>,
    bus: Arc<dyn BusSudoService>,
    project: Arc<dyn ProjectSudoService>,
    pairing: PairState,
    removing_machine: bool,
    /// One name field per paired machine, by its key.
    name_inputs: HashMap<String, Entity<InputState>>,
    name_error: Option<String>,
    celebrated_peer: Option<MachineIssuerId>,
    previous_proof: Option<PeerProof>,
    peer_proof: Receiver<Option<PeerProof>>,
    removals: Vec<RemovalStatus>,
    invite_allowed: bool,
    /// What the root needs, from the same read that decides `invite_allowed`; nothing when it is protected.
    protection: Option<&'static str>,
    /// Whether the last root read found no root on this machine; offers Generate identity root.
    rootless: bool,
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
                    Ok(YachBroadcast::Auth(AuthBroadcast::PairingCandidateAdded { invitation, peer })) => {
                        if weak
                            .update(app, |view, cx| {
                                if matches!(&view.pairing, PairState::Invitation { invitation: shown, .. }
                                if shown.fingerprint() == invitation)
                                {
                                    view.pairing = PairState::Candidate {
                                        peer,
                                        require_root: true,
                                    };
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(YachBroadcast::Project(ProjectBroadcast::MachineRemovalCompleted { .. }))
                    | Err(broadcast::error::RecvError::Lagged(_)) => {
                        if weak
                            .update(app, |this, cx| {
                                // Removals are held under the Machine unit, which a Project broadcast doesn't mark.
                                this.domains.store.invalidate_global(GlobalUnit::Machine);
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
            enclave,
            auth,
            bus,
            project,
            pairing: PairState::Idle,
            removing_machine: false,
            name_inputs: HashMap::new(),
            name_error: None,
            celebrated_peer: None,
            previous_proof: None,
            peer_proof,
            removals: Vec::new(),
            invite_allowed: false,
            protection: Some(labels::PROTECTION_UNKNOWN),
            rootless: false,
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
                    this.domains.store.invalidate_global(GlobalUnit::Machine);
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
                let expires = Instant::now() + Duration::from_secs(15 * 60);
                let invitation = auth
                    .create_invitation(CreateInvitationInput { ttl_seconds: 15 * 60 })
                    .await
                    .map_err(|e| e.to_string())?
                    .invitation;
                Ok(PairState::Invitation { invitation, expires })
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
                    .first_contact(FirstContactInput {
                        invitation,
                        wait_for_confirmation: false,
                    })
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
        // The root is read through the store; the shown state stays until it answers, so nothing flashes.
        let domains = self.domains.clone();
        let task = self.runtime.spawn(async move {
            match stored_root_state(&domains).await {
                Ok((status, mechanisms)) => match status {
                    RootStatus::Unlocked { .. } if !mechanisms.is_empty() => (true, None, false),
                    RootStatus::Unlocked { .. } | RootStatus::Plaintext { .. } => {
                        (false, Some(labels::PLAINTEXT_ROOT_GUIDANCE), false)
                    }
                    RootStatus::Locked { .. } => (false, Some(labels::ROOT_LOCKED), false),
                    RootStatus::Rootless => (false, Some(labels::ROOTLESS), true),
                },
                Err(_) => (false, Some(labels::PROTECTION_UNKNOWN), false),
            }
        });
        cx.spawn(async move |weak, cx| {
            let (allowed, protection, rootless) =
                task.await
                    .unwrap_or((false, Some(labels::PROTECTION_UNKNOWN), false));
            let _ = weak.update(cx, |view, cx| {
                if view.invite_generation == generation {
                    view.invite_allowed = allowed;
                    view.protection = protection;
                    view.rootless = rootless;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Opens the protected-root dialog, warning that a second identity can corrupt sharing.
    fn open_generate_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let owner = cx.weak_entity();
        let enclave = Arc::clone(&self.enclave);
        let runtime = self.runtime.clone();
        let body = cx.new(|cx| GenerateRoot {
            owner,
            enclave,
            runtime,
            fido: false,
            key: KeyCheck::Unchecked,
            passphrase: cx.new(|cx| InputState::new(window, cx).masked(true)),
            confirm: cx.new(|cx| InputState::new(window, cx).masked(true)),
            pin: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(labels::GENERATE_ROOT_PIN)
            }),
            busy: false,
            error: None,
        });
        let weak = body.downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title(labels::GENERATE_ROOT)
                .w(px(520.0))
                .overlay_closable(false)
                .on_cancel(move |_, _, cx| weak.read_with(cx, |body, _| !body.busy).unwrap_or(true))
                .child(body.clone())
        });
    }

    /// Reads the machine status on Tokio and applies it on the foreground executor.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        // The shown status stays until the store answers, so a machine change never flashes the page.
        let (tx, rx) = oneshot::channel();
        let domains = self.domains.clone();
        let project = Arc::clone(&self.project);
        self.runtime.spawn(async move {
            let result = async {
                let status = stored_machine_status(&domains)
                    .await
                    .map_err(|()| labels::LOAD_FAILED.to_owned())?;
                let removals = domains
                    .store
                    .query_global(GlobalUnit::Machine, "removals", |_| async move {
                        project
                            .list_machine_removals(ListMachineRemovalsInput {})
                            .await
                    })
                    .await
                    .map_err(|error| error.to_string())?
                    .removals
                    .clone();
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
        self.removing_machine = true;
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

    /// Saves the name the user gave a paired machine; the rest of Yach shows it in place of the key.
    fn name_machine(&mut self, key: String, name: String, cx: &mut Context<Self>) {
        let edited = key.clone();
        let requests = self.domains.requests.clone();
        let task = self.runtime.spawn(async move {
            save_machine_name(&requests, &key, &name)
                .await
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.name_error = match result {
                    Ok(Ok(())) => {
                        view.name_inputs.remove(&edited);
                        None
                    }
                    Ok(Err(error)) => Some(labels::rename_failed(&error)),
                    Err(_) => Some(labels::OPERATION_INTERRUPTED.to_owned()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn render_peers(&mut self, status: &MachineStatus, _window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let peers = &status.peers.admitted_remote_machines;
        let mut list = div().w_full().flex().flex_col().gap(px(8.0));
        if peers.is_empty() {
            list = list.child(hint(labels::NO_PEERS, cx));
        } else {
            for (index, key) in peers.iter().enumerate() {
                let issuer = key.parse::<MachineIssuerId>().ok();
                let given = self
                    .domains
                    .machine_names
                    .borrow()
                    .name(key)
                    .map(str::to_owned);
                let field = self.name_inputs.get(key).cloned();
                let named = key.clone();
                let identity = if let Some(input) = &field {
                    Input::new(input)
                        .aria_label(labels::NAME)
                        .w(px(220.0))
                        .into_any_element()
                } else {
                    div()
                        .min_w_0()
                        .truncate()
                        .child(mono_text(given.clone().unwrap_or_else(|| key.to_uppercase())))
                        .into_any_element()
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(identity)
                        .child(
                            Button::new(("settings-machines-name", index))
                                .outline()
                                .label(if field.is_some() {
                                    labels::SAVE_NAME
                                } else {
                                    labels::RENAME
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(field) = &field {
                                        let name = field.read(cx).value().trim().to_owned();
                                        this.name_machine(named.clone(), name, cx);
                                    } else {
                                        let input = cx.new(|cx| {
                                            let mut state = InputState::new(window, cx).placeholder(labels::PEER_NAME);
                                            if let Some(name) = &given {
                                                state.set_value(name.clone(), window, cx);
                                            }
                                            state
                                        });
                                        window.focus(&input.read(cx).focus_handle(cx), cx);
                                        this.name_inputs.insert(named.clone(), input);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new(("settings-machines-remove", index))
                                .outline()
                                .label(labels::REMOVE)
                                .disabled(issuer.is_none())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(issuer) = &issuer {
                                        this.remove_machine(issuer.clone(), cx);
                                    }
                                })),
                        ),
                );
            }
        }
        for removal in &self.removals {
            let mut row = div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(mono_text(removal_machine_label(&removal.machine_id))),
                )
                .child(if removal.state == "removed" {
                    labels::REMOVED
                } else {
                    labels::REMOVING
                });
            if !removal.pending_peers.is_empty() {
                row = row.child(labels::PENDING_PEERS);
                for peer in &removal.pending_peers {
                    row = row.child(mono_text(peer.to_uppercase()));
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
        list.children(self.name_error.clone().map(|error| hint(error, cx)))
            .child(self.render_pairing(cx))
    }

    fn open_pairing(&mut self, title: &'static str, incoming: bool, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) || matches!(self.pairing, PairState::Busy) {
            return;
        }
        self.removing_machine = false;
        let owner = cx.entity();
        let dialog = cx.new(|cx| PairingDialog {
            owner: owner.downgrade(),
            invitation: incoming.then(|| cx.new(|cx| InputState::new(window, cx))),
            _watch: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        if incoming {
            self.pairing = PairState::Idle;
        } else {
            self.invite(cx);
        }
        window.open_dialog(cx, move |dialog_box, window, _| {
            dialog_box
                .title(title)
                .centered()
                .w((window.viewport_size().width - px(48.0)).min(px(460.0)))
                .child(dialog.clone())
        });
    }

    fn render_pairing(&self, cx: &mut Context<Self>) -> gpui::Div {
        let busy = matches!(self.pairing, PairState::Busy);
        let mut panel = div().w_full().flex().flex_col().gap(px(8.0)).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("settings-machines-pair")
                        .outline()
                        .icon(IconName::Cpu)
                        .label(labels::PAIR)
                        .disabled(busy || !self.invite_allowed)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_pairing(labels::PAIR, false, window, cx)),
                        ),
                )
                .child(
                    Button::new("settings-machines-accept")
                        .outline()
                        .label(labels::ACCEPT)
                        .disabled(busy)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_pairing(labels::ACCEPT, true, window, cx)),
                        ),
                ),
        );
        if self.removing_machine {
            panel = match &self.pairing {
                PairState::Busy => panel.child(layout::loading_line(labels::PAIRING_BUSY, cx)),
                PairState::RemovalStarted => panel.child(labels::REMOVAL_STARTED),
                PairState::Failed(error) => panel.child(div().text_color(cx.theme().danger).child(error.clone())),
                _ => panel,
            };
        }
        panel
    }
}

struct PairingDialog {
    owner: WeakEntity<MachinesView>,
    invitation: Option<Entity<InputState>>,
    _watch: Subscription,
}

/// A removal names its machine as stored bytes; they are shown as the same uppercase hex as machine keys.
fn removal_machine_label(machine_id: &str) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    match serde_json::from_str::<Vec<u8>>(machine_id) {
        Ok(bytes) => bytes
            .iter()
            .flat_map(|byte| [DIGITS[usize::from(byte >> 4)], DIGITS[usize::from(byte & 15)]])
            .map(char::from)
            .collect(),
        Err(_) => machine_id.to_uppercase(),
    }
}

impl Render for PairingDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = div().w_full().flex().flex_col().gap_3();
        let Some(owner) = self.owner.upgrade() else {
            return panel;
        };
        let view = owner.read(cx);
        let panel = match &view.pairing {
            PairState::Idle => panel,
            PairState::Busy => panel.child(layout::loading_line(labels::PAIRING_BUSY, cx)),
            PairState::Failed(error) => panel.child(div().text_color(cx.theme().danger).child(error.clone())),
            PairState::Complete { peer } => {
                if view.celebrated_peer.as_ref() == Some(peer) {
                    panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                img(bill_art_path(BillScene::Pairing))
                                    .size(px(120.0))
                                    .object_fit(ObjectFit::Contain),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(labels::MOBILE_CONNECTED)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(mono_text(peer.to_string().to_uppercase())),
                                    ),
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
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this
                                .owner
                                .update(cx, |view, cx| view.retry_adoption(peer.clone(), cx));
                        })),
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
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this
                                .owner
                                .update(cx, |view, cx| view.trust(peer.clone(), require_root, cx));
                        })),
                )
            }
            PairState::Invitation { invitation, .. } => {
                let text = invitation.to_string();
                let visual = match qr_code(&text, px(5.0)) {
                    Ok(qr) => div().flex_shrink_0().child(qr),
                    Err(_) => div().child(labels::QR_FAILED),
                };
                panel
                    .items_center()
                    .child(labels::PAIRING_SCAN_WAIT)
                    .child(visual)
                    .child(hint(labels::INVITATION_SECRET_WARNING, cx))
                    .child(
                        Button::new("pairing-copy-invitation")
                            .outline()
                            .label(labels::COPY_INVITATION)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))
                            }),
                    )
            }
            PairState::Candidate { peer, require_root } => {
                let peer = peer.clone();
                let require_root = *require_root;
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .pt_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(if require_root {
                                    labels::INVITATION_ACCEPTED
                                } else {
                                    labels::AUTHENTICATED_PEER
                                })
                                .child(
                                    div()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(mono_text(peer.to_string().to_uppercase())),
                                ),
                        )
                        .child(
                            div().flex_shrink_0().child(
                                Button::new("settings-machines-confirm-trust")
                                    .primary()
                                    .label(labels::CONFIRM_TRUST)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this
                                            .owner
                                            .update(cx, |view, cx| view.trust(peer.clone(), require_root, cx));
                                    })),
                            ),
                        ),
                )
            }
        };
        if let Some(input) = self.invitation.clone()
            && matches!(owner.read(cx).pairing, PairState::Idle | PairState::Failed(_))
        {
            return panel
                .child(hint(labels::ACCEPT_WARNING, cx))
                .child(Input::new(&input).aria_label(labels::INVITATION))
                .child(action(
                    Button::new("pairing-accept-code")
                        .primary()
                        .label(labels::ACCEPT)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let text = input.read(cx).value().to_string();
                            input.update(cx, |state, cx| state.set_value(String::new(), window, cx));
                            let _ = this.owner.update(cx, |view, cx| view.accept(text, cx));
                        })),
                ));
        }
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
                let peers = self.render_peers(&status, window, cx);
                // Always shown, so the way to the identity keys stays visible once the root is protected.
                let protection = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .children(self.protection.map(|needed| hint(needed, cx)))
                    .when(self.rootless, |section| {
                        section.child(action(
                            Button::new("workshop-generate-root")
                                .outline()
                                .label(labels::GENERATE_ROOT)
                                .on_click(cx.listener(|view, _, window, cx| view.open_generate_root(window, cx))),
                        ))
                    })
                    .when(!self.rootless, |section| {
                        section.child(action(
                            Button::new("workshop-identity-keys")
                                .outline()
                                .label(identity_labels::OPEN_KEYS)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenIdentityKeys))),
                        ))
                    });
                return div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(settings_section(labels::PROTECTION, None, protection, cx))
                    .child(
                        div()
                            .w_full()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(settings_section(labels::PAIRED, None, peers, cx)),
                    );
            }
        };
        div()
            .w_full()
            .child(settings_section(labels::TITLE, None, body, cx))
    }
}

/// What the connected security key needs, read before asking for anything.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyCheck {
    Unchecked,
    Checking,
    Found(SecurityKeyStatus),
    Missing,
}

/// Generates a protected identity root on a rootless machine.
struct GenerateRoot {
    owner: WeakEntity<MachinesView>,
    enclave: Arc<dyn EnclaveManagementService>,
    runtime: Handle,
    /// A security key protects the root instead of an app password.
    fido: bool,
    key: KeyCheck,
    passphrase: Entity<InputState>,
    confirm: Entity<InputState>,
    pin: Entity<InputState>,
    busy: bool,
    error: Option<&'static str>,
}

impl GenerateRoot {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.fido {
            self.submit_fido(window, cx);
            return;
        }
        let mut passphrase = Zeroizing::new(self.passphrase.read(cx).value().to_string());
        let confirm = Zeroizing::new(self.confirm.read(cx).value().to_string());
        if passphrase.is_empty() {
            self.error = Some(labels::GENERATE_ROOT_EMPTY);
            cx.notify();
            return;
        }
        if *passphrase != *confirm {
            self.error = Some(labels::GENERATE_ROOT_MISMATCH);
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        let secret = SecretString::new(std::mem::take(&mut *passphrase));
        let enclave = Arc::clone(&self.enclave);
        let task = self.runtime.spawn(async move {
            enclave
                .create_root(CreateRootInput {
                    passphrase: Some(secret),
                })
                .await
        });
        let created = async move {
            matches!(task.await, Ok(Ok(_)))
                .then_some(())
                .ok_or(labels::GENERATE_ROOT_FAILED)
        };
        self.finish(created, window, cx);
    }

    /// Reads what the connected key needs, so the dialog asks for a PIN only when the key has one.
    fn check_key(&mut self, cx: &mut Context<Self>) {
        self.key = KeyCheck::Checking;
        self.error = None;
        let enclave = Arc::clone(&self.enclave);
        let task = self
            .runtime
            .spawn(async move { enclave.probe_security_key(ProbeSecurityKeyInput {}).await });
        cx.spawn(async move |weak, cx| {
            let found = match task.await {
                Ok(Ok(output)) => KeyCheck::Found(output.status),
                _ => KeyCheck::Missing,
            };
            let _ = weak.update(cx, |body, cx| {
                body.key = found;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Creates the root, then at once moves it under the security key, which Yach's enclave supports from plaintext.
    fn submit_fido(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pin = match self.key {
            KeyCheck::Found(SecurityKeyStatus::Ready) => None,
            KeyCheck::Found(SecurityKeyStatus::PinRequired) => {
                let mut pin = Zeroizing::new(self.pin.read(cx).value().to_string());
                if pin.is_empty() {
                    self.error = Some(labels::GENERATE_ROOT_PIN_EMPTY);
                    cx.notify();
                    return;
                }
                Some(SecretString::new(std::mem::take(&mut *pin)))
            }
            _ => return,
        };
        let label = labels::GENERATE_ROOT_SECURITY_KEY.to_owned();
        self.busy = true;
        self.error = None;
        let enclave = Arc::clone(&self.enclave);
        let task = self.runtime.spawn(async move {
            enclave
                .create_root(CreateRootInput { passphrase: None })
                .await
                .map_err(|_| labels::GENERATE_ROOT_FAILED)?;
            enclave
                .add_fido_mechanism(AddFidoMechanismInput { label, pin })
                .await
                .map(|_| ())
                .map_err(|_| labels::GENERATE_ROOT_KEY_FAILED)
        });
        let created = async move { task.await.unwrap_or(Err(labels::GENERATE_ROOT_FAILED)) };
        self.finish(created, window, cx);
    }

    /// Closes on success and refreshes the owner; a failure stays in the dialog. The owner refreshes either way,
    /// since a security key failure leaves a root that is created but still unprotected.
    fn finish(
        &mut self,
        created: impl std::future::Future<Output = Result<(), &'static str>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = window.window_handle();
        cx.spawn(async move |weak, cx| {
            let created = created.await;
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = weak.update(cx, |body, cx| {
                    body.busy = false;
                    let _ = body.owner.update(cx, |view, cx| view.refresh_invite(cx));
                    match created {
                        Ok(()) => window.close_dialog(cx),
                        Err(error) => body.error = Some(error),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for GenerateRoot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .text_color(cx.theme().warning)
                    .child(labels::GENERATE_ROOT_WARNING),
            )
            .child(crate::components::library::segmented(
                "generate-root-protection",
                [labels::GENERATE_ROOT_PASSWORD, labels::GENERATE_ROOT_SECURITY_KEY].map(gpui::SharedString::from),
                Some(usize::from(self.fido)),
                self.busy,
                cx.listener(|body, chosen: &usize, _, cx| {
                    body.fido = *chosen == 1;
                    body.error = None;
                    if body.fido && body.key != KeyCheck::Checking {
                        body.check_key(cx);
                    }
                    cx.notify();
                }),
            ))
            .when(!self.fido, |body| {
                body.child(hint(labels::GENERATE_ROOT_PROTECTION, cx))
                    .child(Input::new(&self.passphrase).disabled(self.busy))
                    .child(Input::new(&self.confirm).disabled(self.busy))
            })
            .when(self.fido && self.busy, |body| {
                body.child(layout::loading_line(labels::GENERATE_ROOT_TOUCH, cx))
            })
            .when(self.fido && !self.busy, |body| match self.key {
                KeyCheck::Unchecked | KeyCheck::Checking => {
                    body.child(layout::loading_line(labels::GENERATE_ROOT_CHECKING_KEY, cx))
                }
                KeyCheck::Found(SecurityKeyStatus::Ready) => body.child(hint(labels::GENERATE_ROOT_KEY_READY, cx)),
                KeyCheck::Found(SecurityKeyStatus::PinRequired) => body
                    .child(hint(labels::GENERATE_ROOT_KEY_PIN, cx))
                    .child(Input::new(&self.pin)),
                KeyCheck::Found(SecurityKeyStatus::PinNotSet) | KeyCheck::Missing => body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_color(cx.theme().danger)
                                .child(if self.key == KeyCheck::Missing {
                                    labels::GENERATE_ROOT_KEY_MISSING
                                } else {
                                    labels::GENERATE_ROOT_KEY_NO_PIN
                                }),
                        )
                        .child(
                            Button::new("generate-root-recheck")
                                .outline()
                                .label(labels::GENERATE_ROOT_RECHECK)
                                .on_click(cx.listener(|body, _, _, cx| body.check_key(cx))),
                        ),
                ),
            })
            .children(
                self.error
                    .map(|error| div().text_color(cx.theme().danger).child(error)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("generate-root-cancel")
                            .outline()
                            .label(labels::GENERATE_ROOT_CANCEL)
                            .disabled(self.busy)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("generate-root-confirm")
                            .primary()
                            .label(labels::GENERATE_ROOT)
                            .disabled(
                                self.busy
                                    || (self.fido
                                        && !matches!(
                                            self.key,
                                            KeyCheck::Found(SecurityKeyStatus::Ready | SecurityKeyStatus::PinRequired)
                                        )),
                            )
                            .on_click(cx.listener(|body, _, window, cx| body.submit(window, cx))),
                    ),
            )
    }
}
