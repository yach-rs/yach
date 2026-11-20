use std::future::Future;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Context, Entity, IntoElement, Render, Task, WeakEntity, Window, div, px, rems};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
};
use tokio::{
    runtime::Handle,
    sync::{broadcast, oneshot},
};

use aves::auth::{AuthSudoService, MachineIssuerId, PairingInvitation};
use aves::bus::{BusRpcContext, BusSudoService, SetPeerConnectivityInput};
use aves::machine::messages::{
    ReadMachineStatusInput, RenameMachineInput, dispatch_read_machine_status, dispatch_rename_machine,
};
use aves::machine::{MachineStatus, OnlineState};
use aves::messages::{CreateInvitationInput, FirstContactInput, ListPairingCandidatesInput};

use super::identity::IdentityArea;
use super::types::{action, hint};
use crate::application_ui::labels::identity as identity_labels;
use crate::application_ui::theme::{mono_text, ticket_heading};
use crate::application_ui::{components::Button, labels::machines as labels};
use crate::enclave::{EnclaveManagementService, ReadRootStateInput, RootStatus};
use crate::project::{
    ConfirmConnectionInput, ConnectionIntent, ListMachineRemovalsInput, ProjectBroadcast, ProjectSudoService,
    RemovalStatus, StagePairingAdoptionInput, StartMachineRemovalInput,
};
use crate::utils::events::YachBroadcast;

enum PairState {
    Idle,
    Busy,
    Invitation {
        invitation: PairingInvitation,
        existing: Vec<MachineIssuerId>,
    },
    Candidate {
        peer: MachineIssuerId,
        require_root: bool,
    },
    Complete,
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

/// Result of the most recent local rename.
enum RenameState {
    Idle,
    Saving,
    Saved,
    Failed(String),
}

pub(super) struct MachineServices {
    pub(super) enclave: Arc<dyn EnclaveManagementService>,
    pub(super) auth: Arc<dyn AuthSudoService>,
    pub(super) bus: Arc<dyn BusSudoService>,
    pub(super) project: Arc<dyn ProjectSudoService>,
}

/// Settings view listing this machine and its admitted peers, with local rename.
pub(super) struct MachinesView {
    runtime: Handle,
    context: Arc<BusRpcContext>,
    status: StatusState,
    rename: RenameState,
    input: Option<Entity<InputState>>,
    invitation_input: Option<Entity<InputState>>,
    enclave: Arc<dyn EnclaveManagementService>,
    auth: Arc<dyn AuthSudoService>,
    bus: Arc<dyn BusSudoService>,
    project: Arc<dyn ProjectSudoService>,
    pairing: PairState,
    removals: Vec<RemovalStatus>,
    identity: WeakEntity<IdentityArea>,
    invite_allowed: bool,
    invite_generation: u64,
    load_generation: u64,
    _broadcast_watch: Task<()>,
}

impl MachinesView {
    pub(super) fn new(
        runtime: &Handle,
        context: BusRpcContext,
        services: MachineServices,
        mut broadcasts: broadcast::Receiver<YachBroadcast>,
        identity: WeakEntity<IdentityArea>,
        cx: &mut Context<Self>,
    ) -> Self {
        let MachineServices {
            enclave,
            auth,
            bus,
            project,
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
        let mut view = Self {
            runtime: runtime.clone(),
            context: Arc::new(context),
            status: StatusState::Loading,
            rename: RenameState::Idle,
            input: None,
            invitation_input: None,
            enclave,
            auth,
            bus,
            project,
            pairing: PairState::Idle,
            removals: Vec::new(),
            identity,
            invite_allowed: false,
            invite_generation: 0,
            load_generation: 0,
            _broadcast_watch: watch,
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
                    Ok(Ok(state)) => state,
                    Ok(Err(error)) => PairState::Failed(error),
                    Err(_) => PairState::Failed(labels::OPERATION_INTERRUPTED.to_owned()),
                };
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
                let invitation = auth
                    .create_invitation(CreateInvitationInput { ttl_seconds: 15 * 60 })
                    .await
                    .map_err(|e| e.to_string())?
                    .invitation;
                Ok(PairState::Invitation { invitation, existing })
            },
            cx,
        );
    }

    fn check_candidates(&mut self, cx: &mut Context<Self>) {
        let PairState::Invitation { invitation, existing } = &self.pairing else {
            return;
        };
        let invitation = invitation.clone();
        let existing = existing.clone();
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
                        None => PairState::Invitation { invitation, existing },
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
                    Ok(PairState::Complete)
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
    pub(super) fn refresh_invite(&mut self, cx: &mut Context<Self>) {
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
        let context = Arc::clone(&self.context);
        let project = Arc::clone(&self.project);
        self.runtime.spawn(async move {
            let result = async {
                let status = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                    .await
                    .map_err(|error| error.to_string())?
                    .status;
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

    /// Renames this machine locally; on success the status is re-read so the shown name is the stored one.
    fn save_name(&mut self, name: String, cx: &mut Context<Self>) {
        self.rename = RenameState::Saving;
        let (tx, rx) = oneshot::channel();
        let context = Arc::clone(&self.context);
        self.runtime.spawn(async move {
            let result = dispatch_rename_machine(&context, RenameMachineInput { name })
                .await
                .map(|_| ())
                .map_err(|error| error.to_string());
            let _ = tx.send(result);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await;
            let _ = weak.update(app, |this, cx| {
                match result {
                    Ok(Ok(())) => {
                        this.rename = RenameState::Saved;
                        this.load(cx);
                    }
                    Ok(Err(error)) => this.rename = RenameState::Failed(error),
                    Err(_) => this.rename = RenameState::Failed(labels::OPERATION_INTERRUPTED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Creates the rename input once, seeded with the current machine name.
    fn ensure_input(&mut self, initial: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(input) = &self.input {
            return input.clone();
        }
        let initial = initial.to_owned();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state
        });
        self.input = Some(input.clone());
        input
    }

    fn render_local(status: &MachineStatus, cx: &App) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(hint(labels::THIS_MACHINE, cx))
            .child(status.inventory.local.name.clone())
            .child(hint(labels::MACHINE_KEY, cx).mt(px(8.0)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(mono_text(status.inventory.local.machine_key.clone())),
            )
            .child(hint(labels::LIVENESS_UNAVAILABLE, cx).mt(px(8.0)))
            .child(hint(labels::ROOT_STATE_UNREPORTED, cx))
    }

    fn render_peers(&mut self, status: &MachineStatus, cx: &mut Context<Self>) -> gpui::Div {
        let peers = &status.peers.admitted_remote_machines;
        let online_note = match status.peers.online {
            OnlineState::Unavailable => labels::LIVENESS_UNAVAILABLE,
        };
        let mut list = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(labels::admitted_count(peers.len()));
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
                        .child(hint(online_note, cx))
                        .child(hint(labels::ROOT_STATE_UNREPORTED, cx))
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
            let identity = self.identity.clone();
            list = list
                .child(identity_labels::REMOVAL_ROTATION_SUGGESTION)
                .child(action(
                    Button::new("settings-removal-rotate")
                        .outline()
                        .label(identity_labels::ROTATE)
                        .disabled(!self.invite_allowed)
                        .on_click(cx.listener(move |_, _, window, cx| {
                            let _ = identity.update(cx, |area, cx| area.open_rotation(window, cx));
                        })),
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
            .child(hint(labels::SAME_USER_PAIRING_INTENT, cx))
            .child(hint(labels::PLAINTEXT_ROOT_GUIDANCE, cx))
            .when(!self.invite_allowed, |panel| {
                panel.child(hint(labels::INVITE_ROOT_REQUIRED, cx))
            })
            .child(action(
                Button::new("settings-machines-pair")
                    .outline()
                    .label(labels::PAIR)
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
            PairState::Complete => panel.child(labels::TRANSPORT_PAIRED),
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
            PairState::Invitation { invitation, .. } => panel
                .child(labels::INVITATION_SECRET_WARNING)
                .child(invitation.to_string())
                .child(
                    Button::new("settings-machines-candidates")
                        .text()
                        .label(labels::CHECK_CANDIDATES)
                        .on_click(cx.listener(|this, _, _, cx| this.check_candidates(cx))),
                ),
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
                // Owned copy so the mutable borrow for the rename input does not overlap the status borrow.
                let status = status.clone();
                let current_name = status.inventory.local.name.clone();
                let input = self.ensure_input(&current_name, window, cx);
                let rename_note = match &self.rename {
                    RenameState::Idle => None,
                    RenameState::Saving => Some(labels::RENAMING.to_owned()),
                    RenameState::Saved => Some(labels::RENAMED.to_owned()),
                    RenameState::Failed(error) => Some(labels::rename_failed(error)),
                };
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(24.0))
                    .child(Self::render_local(&status, cx))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(Input::new(&input).aria_label(labels::NAME).w(px(220.0)))
                            .child(
                                Button::new("settings-machines-rename")
                                    .outline()
                                    .label(labels::RENAME)
                                    .disabled(matches!(self.rename, RenameState::Saving))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let name = this
                                            .input
                                            .as_ref()
                                            .map(|input| input.read(cx).value().trim().to_owned())
                                            .unwrap_or_default();
                                        if name.is_empty() {
                                            this.rename = RenameState::Failed(labels::RENAME_EMPTY.to_owned());
                                            cx.notify();
                                        } else {
                                            this.save_name(name, cx);
                                        }
                                    })),
                            ),
                    )
                    .when_some(rename_note, |column, note| {
                        column.child(
                            div()
                                .text_size(rems(0.875))
                                .text_color(cx.theme().muted_foreground)
                                .child(note),
                        )
                    })
                    .child(self.render_peers(&status, cx))
                    .child(self.render_pairing(window, cx))
            }
        };

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(ticket_heading(labels::TITLE))
            .child(body)
    }
}
