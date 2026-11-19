//! Identity & machines: root custody status, unlock mechanisms and certified keys.
//!
//! Every root action runs on the runtime through the privileged enclave service; the foreground
//! only renders the snapshot and applies typed results back into this retained entity. Initial
//! root creation belongs to first touch, not here.

use std::fmt::Write as _;
use std::future::Future;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Context, Div, Entity, IntoElement, Render, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, WindowExt as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
};
use tokio::{
    runtime::Handle,
    sync::{broadcast, oneshot},
};
use uuid::Uuid;

use aves::auth::AuthSudoService;
use aves::bus::{BusRpcContext, BusSudoService};

use crate::application_ui::components::Button;
use crate::application_ui::labels::identity as labels;
use crate::application_ui::labels::settings as settings_labels;
use crate::application_ui::theme::{mono_text, ticket_heading};
use crate::enclave::{
    AddFidoMechanismInput, AddPasswordMechanismInput, EnclaveManagementService, LockRootInput,
    ReadCertifiedMachinesInput, ReadRootStateInput, ReadSonyaPublicKeyInput, RemoveMechanismInput, RootMechanism,
    RootMechanismKind, RootStatus, RotateRootInput, RotationAction, RotationDecision, SecretString,
    UnlockFidoRootInput, UnlockRootInput,
};
use crate::gate::GateSudoService;
use crate::project::{ListRotationDeliveriesInput, ProjectSudoService};
use crate::user::{GetUserPublicIdentityInput, UserPublicIdentity, dispatch_get_user_public_identity};
use crate::utils::error::YachError;
use crate::utils::events::YachBroadcast;

use super::machines::MachinesView;
use super::types::{Area, action, hint};

pub(super) const AREA: Area = Area::Identity;

/// Public root read model; carries no secret material.
#[derive(Clone)]
struct Snapshot {
    status: RootStatus,
    mechanisms: Vec<RootMechanism>,
}

/// Only a snapshot from the latest successful authoritative read is ever shown as current.
enum Load {
    Loading,
    Failed(String),
    Ready(Snapshot),
}

enum PublicLoad {
    Loading,
    Failed,
    Ready(Box<UserPublicIdentity>, Option<Vec<[u8; 32]>>, Option<[u8; 32]>),
}

pub(super) struct IdentityServices {
    pub(super) service: Arc<dyn EnclaveManagementService>,
    pub(super) gate: Arc<dyn GateSudoService>,
    pub(super) auth: Arc<dyn AuthSudoService>,
    pub(super) bus: Arc<dyn BusSudoService>,
    pub(super) project: Arc<dyn ProjectSudoService>,
}

enum DeliveryLoad {
    Loading,
    Failed,
    Ready(Vec<String>),
}

/// Retained secret-entry fields; masked except the mechanism name.
#[derive(Clone)]
struct Inputs {
    unlock: Entity<InputState>,
    label: Entity<InputState>,
    add: Entity<InputState>,
    pin: Entity<InputState>,
}

pub(super) struct IdentityArea {
    runtime: Handle,
    service: Arc<dyn EnclaveManagementService>,
    project: Arc<dyn ProjectSudoService>,
    context: Arc<BusRpcContext>,
    loaded: Load,
    public: PublicLoad,
    public_generation: u64,
    busy: bool,
    restart_required: bool,
    deliveries: DeliveryLoad,
    delivery_generation: u64,
    inputs: Option<Inputs>,
    machines: Entity<MachinesView>,
}

impl IdentityArea {
    fn new(
        runtime: &Handle,
        context: BusRpcContext,
        services: IdentityServices,
        broadcasts: broadcast::Receiver<YachBroadcast>,
        cx: &mut Context<Self>,
    ) -> Self {
        let IdentityServices {
            service,
            gate,
            auth,
            bus,
            project,
        } = services;
        let parent = cx.entity().downgrade();
        let machines = cx.new(|cx| {
            MachinesView::new(
                runtime,
                context.clone(),
                super::machines::MachineServices {
                    enclave: Arc::clone(&service),
                    auth,
                    bus,
                    project: Arc::clone(&project),
                },
                broadcasts,
                parent,
                cx,
            )
        });
        drop(gate);
        Self {
            runtime: runtime.clone(),
            service,
            project,
            context: Arc::new(context),
            loaded: Load::Loading,
            public: PublicLoad::Loading,
            public_generation: 0,
            busy: false,
            restart_required: false,
            deliveries: DeliveryLoad::Loading,
            delivery_generation: 0,
            inputs: None,
            machines,
        }
    }

    /// Re-reads the root record and mechanism list off the foreground executor.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.refresh_public(cx);
        self.refresh_deliveries(cx);
        self.machines
            .update(cx, |machines, cx| machines.refresh_invite(cx));
        let service = Arc::clone(&self.service);
        self.run(async move { read_snapshot(&*service).await }, cx);
    }

    fn refresh_deliveries(&mut self, cx: &mut Context<Self>) {
        self.delivery_generation = self.delivery_generation.wrapping_add(1);
        let generation = self.delivery_generation;
        self.deliveries = DeliveryLoad::Loading;
        let project = Arc::clone(&self.project);
        let (reply, outcome) = oneshot::channel();
        self.runtime.spawn(async move {
            let result = project
                .list_rotation_deliveries(ListRotationDeliveriesInput {})
                .await;
            let _ = reply.send(result);
        });
        cx.spawn(async move |weak, app| {
            let result = outcome.await;
            let _ = weak.update(app, |this, cx| {
                if this.delivery_generation != generation {
                    return;
                }
                this.deliveries = match result {
                    Ok(Ok(output)) => DeliveryLoad::Ready(output.pending_peers),
                    _ => DeliveryLoad::Failed,
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rotate(&mut self, decisions: Vec<RotationDecision>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.loaded = Load::Loading;
        let service = Arc::clone(&self.service);
        let (reply, outcome) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = reply.send(service.rotate_root(RotateRootInput { decisions }).await);
        });
        cx.spawn(async move |weak, app| {
            let result = outcome.await;
            let _ = weak.update(app, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.restart_required = true;
                        this.refresh_deliveries(cx);
                    }
                    Ok(Err(error)) => {
                        this.busy = false;
                        this.loaded = Load::Failed(error.to_string());
                    }
                    Err(_) => {
                        this.busy = false;
                        this.loaded = Load::Failed(labels::OPERATION_INTERRUPTED.to_owned());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn refresh_public(&mut self, cx: &mut Context<Self>) {
        self.public_generation = self.public_generation.wrapping_add(1);
        let generation = self.public_generation;
        self.public = PublicLoad::Loading;
        let context = Arc::clone(&self.context);
        let service = Arc::clone(&self.service);
        let (reply, outcome) = oneshot::channel();
        self.runtime.spawn(async move {
            let result = match dispatch_get_user_public_identity(&context, GetUserPublicIdentityInput {}).await {
                Ok(output) => {
                    let identity = output.identity;
                    let certificates = if let Some(expected_user) = identity.user_id {
                        service
                            .read_certified_machines(ReadCertifiedMachinesInput { expected_user })
                            .await
                            .ok()
                            .map(|result| {
                                result
                                    .bindings
                                    .into_iter()
                                    .map(|binding| binding.body.machine_key.0)
                                    .collect()
                            })
                    } else {
                        None
                    };
                    let sonya = service
                        .read_sonya_public_key(ReadSonyaPublicKeyInput {})
                        .await
                        .ok()
                        .map(|result| result.public_key.0);
                    Some((identity, certificates, sonya))
                }
                Err(_) => None,
            };
            let _ = reply.send(result);
        });
        cx.spawn(async move |weak, app| {
            let result = outcome.await;
            let _ = weak.update(app, |this, cx| {
                if this.public_generation != generation {
                    return;
                }
                this.public = match result {
                    Ok(Some((identity, certificates, sonya))) => {
                        PublicLoad::Ready(Box::new(identity), certificates, sonya)
                    }
                    _ => PublicLoad::Failed,
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_inputs(window, cx);
        self.refresh(cx);
    }

    pub(super) fn clear_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(inputs) = &self.inputs {
            clear_secrets(inputs, window, cx);
        }
    }

    fn lock(&mut self, cx: &mut Context<Self>) {
        let service = Arc::clone(&self.service);
        self.run(
            async move {
                service.lock_root(LockRootInput {}).await?;
                read_snapshot(&*service).await
            },
            cx,
        );
    }

    fn unlock(&mut self, mechanism_id: Uuid, passphrase: SecretString, cx: &mut Context<Self>) {
        let service = Arc::clone(&self.service);
        self.run(
            async move {
                service
                    .unlock_root(UnlockRootInput {
                        mechanism_id,
                        passphrase,
                    })
                    .await?;
                read_snapshot(&*service).await
            },
            cx,
        );
    }

    fn unlock_fido(&mut self, mechanism_id: Uuid, pin: Option<SecretString>, cx: &mut Context<Self>) {
        let service = Arc::clone(&self.service);
        self.run(
            async move {
                service
                    .unlock_fido_root(UnlockFidoRootInput { mechanism_id, pin })
                    .await?;
                read_snapshot(&*service).await
            },
            cx,
        );
    }

    fn add_fido(&mut self, label: String, pin: Option<SecretString>, cx: &mut Context<Self>) {
        let service = Arc::clone(&self.service);
        self.run(
            async move {
                service
                    .add_fido_mechanism(AddFidoMechanismInput { label, pin })
                    .await?;
                read_snapshot(&*service).await
            },
            cx,
        );
    }

    /// Adds a passphrase mechanism; on a plaintext root this is the migration to encrypted storage.
    fn add_mechanism(&mut self, label: String, passphrase: SecretString, cx: &mut Context<Self>) {
        let service = Arc::clone(&self.service);
        self.run(
            async move {
                service
                    .add_password_mechanism(AddPasswordMechanismInput { label, passphrase })
                    .await?;
                read_snapshot(&*service).await
            },
            cx,
        );
    }

    fn remove(&mut self, mechanism_id: Uuid, cx: &mut Context<Self>) {
        let service = Arc::clone(&self.service);
        self.run(
            async move {
                service
                    .remove_mechanism(RemoveMechanismInput { mechanism_id })
                    .await?;
                read_snapshot(&*service).await
            },
            cx,
        );
    }

    /// Runs one enclave operation on the runtime and applies its typed result on the foreground.
    fn run(
        &mut self,
        operation: impl Future<Output = Result<Snapshot, YachError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.loaded = Load::Loading;
        let (reply, outcome) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = reply.send(operation.await);
        });
        cx.spawn(async move |weak, app| {
            let result = outcome.await;
            let _ = weak.update(app, |this, cx| {
                this.busy = false;
                match result {
                    Ok(result) => this.finish(result),
                    Err(_) => this.loaded = Load::Failed(labels::OPERATION_INTERRUPTED.to_owned()),
                }
                this.machines
                    .update(cx, |machines, cx| machines.refresh_invite(cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Any failed operation or read drops the prior snapshot, so stale Unlocked or Locked state is
    /// never presented as current or actionable. Retry performs a fresh authoritative read.
    fn finish(&mut self, result: Result<Snapshot, YachError>) {
        self.loaded = match result {
            Ok(snapshot) => Load::Ready(snapshot),
            Err(error) => Load::Failed(error.to_string()),
        };
    }

    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Inputs {
        if let Some(inputs) = &self.inputs {
            return inputs.clone();
        }
        let mut field = |masked: bool| cx.new(|cx| InputState::new(window, cx).masked(masked));
        let inputs = Inputs {
            unlock: field(true),
            label: field(false),
            add: field(true),
            pin: field(true),
        };
        self.inputs = Some(inputs.clone());
        inputs
    }

    fn ready(&self, snapshot: &Snapshot, inputs: &Inputs, cx: &mut Context<Self>) -> Div {
        let busy = self.busy;
        let column = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(self.key_row(snapshot, cx));
        match snapshot.status {
            RootStatus::Rootless => column.child(hint(labels::ROOTLESS_ACTIONS, cx)),
            _ => column.child(self.mechanisms_block(snapshot, inputs, busy, cx)),
        }
    }

    fn public_identity(&self, cx: &mut Context<Self>) -> Div {
        let row = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(ticket_heading(labels::PUBLIC_IDENTITY));
        match &self.public {
            PublicLoad::Loading => row.child(hint(labels::LOADING, cx)),
            PublicLoad::Failed => row.child(labels::PUBLIC_IDENTITY_UNAVAILABLE).child(action(
                Button::new("identity-public-retry")
                    .text()
                    .label(settings_labels::RETRY)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_public(cx))),
            )),
            PublicLoad::Ready(identity, certificates, sonya) => {
                let mut row = row.child(
                    identity
                        .display_name
                        .clone()
                        .unwrap_or_else(|| labels::PUBLIC_NAME_MISSING.to_owned()),
                );
                row = match certificates {
                    Some(keys) if keys.is_empty() => row.child(hint(labels::NO_CERTIFIED_KEYS, cx)),
                    Some(keys) => row
                        .child(hint(labels::CERTIFIED_KEYS, cx).mt(px(8.0)))
                        .children(keys.iter().map(fingerprint)),
                    None => row.child(hint(labels::CERTIFIED_KEYS_UNAVAILABLE, cx)),
                };
                match sonya {
                    Some(key) => row
                        .child(hint(labels::SONYA_KEY, cx).mt(px(8.0)))
                        .child(fingerprint(key)),
                    None => row.child(hint(labels::SONYA_KEY_UNAVAILABLE, cx)),
                }
            }
        }
    }

    fn failed(error: &str, busy: bool, cx: &mut Context<Self>) -> Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(labels::UNAVAILABLE)
            .child(labels::LOAD_FAILED)
            .child(error.to_owned())
            .child(action(
                Button::new("identity-retry")
                    .text()
                    .label(settings_labels::RETRY)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            ))
    }

    /// Opens the user-controlled rotation dialog only for a ready local root.
    pub(super) fn open_rotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Load::Ready(snapshot) = &self.loaded else {
            return;
        };
        if self.busy
            || !matches!(snapshot.status, RootStatus::Unlocked { .. })
            || snapshot.mechanisms.is_empty()
            || window.has_active_dialog(cx)
        {
            return;
        }
        let rows = snapshot
            .mechanisms
            .iter()
            .map(|mechanism| RotationRow {
                mechanism: mechanism.clone(),
                input: cx.new(|cx| InputState::new(window, cx).masked(true)),
                remove: false,
            })
            .collect();
        let parent = cx.entity();
        let dialog = cx.new(|_| RotationDialog { parent, rows });
        window.open_dialog(cx, move |dialog_box, _, _| {
            dialog_box
                .title(labels::ROTATE)
                .centered()
                .child(dialog.clone())
        });
    }

    fn key_row(&self, snapshot: &Snapshot, cx: &mut Context<Self>) -> Div {
        let status = snapshot.status;
        let (state, key) = match status {
            RootStatus::Rootless => (labels::ROOTLESS_BODY, None),
            RootStatus::Plaintext { public_key } => (labels::STATE_PLAINTEXT, Some(public_key)),
            RootStatus::Locked { public_key } => (labels::STATE_LOCKED, Some(public_key)),
            RootStatus::Unlocked { public_key } => (labels::STATE_UNLOCKED, Some(public_key)),
        };
        let mut row = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(ticket_heading(labels::KEY_TITLE))
            .child(state);
        if let Some(key) = key {
            row = row.child(fingerprint(&key));
        }
        if matches!(status, RootStatus::Unlocked { .. }) && !snapshot.mechanisms.is_empty() {
            row.child(action(
                Button::new("identity-rotate")
                    .outline()
                    .label(labels::ROTATE)
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.open_rotation(window, cx))),
            ))
        } else if key.is_some() {
            row.child(disabled_action(
                "identity-rotate",
                labels::ROTATE,
                labels::ROTATE_LOCKED,
            ))
        } else {
            row
        }
    }

    fn mechanisms_block(&self, snapshot: &Snapshot, inputs: &Inputs, busy: bool, cx: &mut Context<Self>) -> Div {
        let status = snapshot.status;
        let mut block = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(ticket_heading(labels::MECHANISMS_TITLE));
        if snapshot.mechanisms.is_empty() {
            block = block.child(hint(labels::NO_MECHANISMS, cx));
        }
        if snapshot.mechanisms.len() == 1 {
            block = block
                .child(labels::ONE_MECHANISM_WARNING)
                .child(labels::LAST_MECHANISM_WARNING);
        }
        if matches!(status, RootStatus::Locked { .. })
            && snapshot
                .mechanisms
                .iter()
                .any(|m| m.kind == RootMechanismKind::Password)
        {
            block = block
                .child(labels::PASSPHRASE)
                .child(Input::new(&inputs.unlock).disabled(busy));
        }
        if matches!(status, RootStatus::Locked { .. })
            && snapshot
                .mechanisms
                .iter()
                .any(|m| m.kind == RootMechanismKind::Fido2)
        {
            block = block
                .child(labels::FIDO_PIN)
                .child(Input::new(&inputs.pin).disabled(busy));
        }
        block = block.child(self.mechanism_rows(snapshot, inputs, busy, cx));
        let lock_inputs = inputs.clone();
        match status {
            RootStatus::Unlocked { .. } => block
                .child(action(
                    Button::new("identity-lock")
                        .outline()
                        .label(labels::LOCK)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            clear_secrets(&lock_inputs, window, cx);
                            this.lock(cx);
                        })),
                ))
                .child(Self::add_block(inputs, busy, cx)),
            RootStatus::Plaintext { .. } => block.child(Self::add_block(inputs, busy, cx)),
            RootStatus::Locked { .. } => block.child(labels::UNLOCK_NEEDED),
            RootStatus::Rootless => block,
        }
    }

    fn mechanism_rows(&self, snapshot: &Snapshot, inputs: &Inputs, busy: bool, cx: &mut Context<Self>) -> Div {
        let mut rows = div().w_full().flex().flex_col().gap(px(8.0));
        for (index, mechanism) in snapshot.mechanisms.iter().enumerate() {
            let id = mechanism.id;
            let action = match snapshot.status {
                RootStatus::Locked { .. } => {
                    let passphrase = inputs.unlock.clone();
                    let pin = inputs.pin.clone();
                    let fields = inputs.clone();
                    let kind = mechanism.kind;
                    Button::new(("identity-unlock", index))
                        .text()
                        .label(labels::UNLOCK)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| match kind {
                            RootMechanismKind::Password => {
                                let text = SecretString(take_text(&passphrase, window, cx));
                                clear_secrets(&fields, window, cx);
                                this.unlock(id, text, cx);
                            }
                            RootMechanismKind::Fido2 => {
                                let value = take_text(&pin, window, cx);
                                clear_secrets(&fields, window, cx);
                                this.unlock_fido(id, optional_secret(value), cx);
                            }
                        }))
                        .into_any_element()
                }
                RootStatus::Unlocked { .. } => {
                    let fields = inputs.clone();
                    Button::new(("identity-remove", index))
                        .text()
                        .label(labels::REMOVE)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            clear_secrets(&fields, window, cx);
                            this.remove(id, cx);
                        }))
                        .into_any_element()
                }
                RootStatus::Rootless | RootStatus::Plaintext { .. } => div().into_any_element(),
            };
            rows = rows.child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(mechanism.label.clone())
                    .child(match mechanism.kind {
                        RootMechanismKind::Password => labels::PASSWORD_KIND,
                        RootMechanismKind::Fido2 => labels::FIDO_KIND,
                    })
                    .child(action),
            );
        }
        rows
    }

    fn add_block(inputs: &Inputs, busy: bool, cx: &mut Context<Self>) -> Div {
        let name = inputs.label.clone();
        let secret = inputs.add.clone();
        let fido_name = inputs.label.clone();
        let pin = inputs.pin.clone();
        let password_fields = inputs.clone();
        let fido_fields = inputs.clone();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(labels::MECHANISM_NAME)
            .child(Input::new(&inputs.label).disabled(busy))
            .child(labels::PASSPHRASE)
            .child(Input::new(&inputs.add).disabled(busy))
            .child(action(
                Button::new("identity-add")
                    .outline()
                    .label(labels::ADD_PASSPHRASE)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let label = take_text(&name, window, cx);
                        let passphrase = SecretString(take_text(&secret, window, cx));
                        clear_secrets(&password_fields, window, cx);
                        this.add_mechanism(label, passphrase, cx);
                    })),
            ))
            .child(hint(labels::FIDO_HINT, cx).mt(px(8.0)))
            .child(labels::FIDO_PIN)
            .child(Input::new(&inputs.pin).disabled(busy))
            .child(action(
                Button::new("identity-add-fido")
                    .outline()
                    .label(labels::ADD_FIDO)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let label = take_text(&fido_name, window, cx);
                        let value = take_text(&pin, window, cx);
                        clear_secrets(&fido_fields, window, cx);
                        this.add_fido(label, optional_secret(value), cx);
                    })),
            ))
    }
}

struct RotationRow {
    mechanism: RootMechanism,
    input: Entity<InputState>,
    remove: bool,
}

struct RotationDialog {
    parent: Entity<IdentityArea>,
    rows: Vec<RotationRow>,
}

impl RotationDialog {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for row in &self.rows {
            drop(SecretString(take_text(&row.input, window, cx)));
        }
        window.close_dialog(cx);
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let decisions = self
            .rows
            .iter()
            .map(|row| {
                let value = take_text(&row.input, window, cx);
                let action = if row.remove {
                    drop(SecretString(value));
                    RotationAction::Remove
                } else {
                    match row.mechanism.kind {
                        RootMechanismKind::Password => RotationAction::UpdatePassword(SecretString(value)),
                        RootMechanismKind::Fido2 => RotationAction::UpdateFido {
                            pin: optional_secret(value),
                        },
                    }
                };
                RotationDecision {
                    mechanism_id: row.mechanism.id,
                    action,
                }
            })
            .collect();
        self.parent
            .update(cx, |parent, cx| parent.rotate(decisions, cx));
        window.close_dialog(cx);
    }
}

impl Render for RotationDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(labels::ROTATE_EXPLANATION);
        for (index, row) in self.rows.iter().enumerate() {
            let mut item = div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(row.mechanism.label.clone());
            if !row.remove {
                item = item
                    .child(match row.mechanism.kind {
                        RootMechanismKind::Password => labels::PASSPHRASE,
                        RootMechanismKind::Fido2 => labels::FIDO_PIN,
                    })
                    .child(Input::new(&row.input));
            }
            item = item.child(action(
                Button::new(("rotation-choice", index))
                    .text()
                    .label(if row.remove {
                        labels::ROTATE_UPDATE
                    } else {
                        labels::ROTATE_REMOVE
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let row = &mut this.rows[index];
                        row.remove = !row.remove;
                        if row.remove {
                            drop(SecretString(take_text(&row.input, window, cx)));
                        }
                        cx.notify();
                    })),
            ));
            body = body.child(item);
        }
        body.child(
            div()
                .flex()
                .flex_row()
                .justify_end()
                .gap(px(8.0))
                .child(
                    Button::new("rotation-cancel")
                        .outline()
                        .label(labels::ROTATE_CANCEL)
                        .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                )
                .child(
                    Button::new("rotation-confirm")
                        .primary()
                        .label(labels::ROTATE_CONFIRM)
                        .disabled(self.rows.iter().all(|row| row.remove))
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                ),
        )
    }
}

/// Reads the public root snapshot through the enclave service.
async fn read_snapshot(service: &dyn EnclaveManagementService) -> Result<Snapshot, YachError> {
    let output = service.read_root_state(ReadRootStateInput {}).await?;
    Ok(Snapshot {
        status: output.status,
        mechanisms: output.mechanisms,
    })
}

/// Copies a field's text for an operation and clears the field so the secret is not left on screen.
fn take_text(input: &Entity<InputState>, window: &mut Window, cx: &mut App) -> String {
    let text = input.read(cx).value().to_string();
    input.update(cx, |state, cx| state.set_value(String::new(), window, cx));
    text
}

fn optional_secret(value: String) -> Option<SecretString> {
    if value.is_empty() {
        None
    } else {
        Some(SecretString(value))
    }
}

fn clear_secrets(inputs: &Inputs, window: &mut Window, cx: &mut App) {
    for input in [&inputs.unlock, &inputs.add, &inputs.pin] {
        drop(SecretString(take_text(input, window, cx)));
    }
}

/// Shows the first eight key bytes as a fingerprint; the full public key is never displayed.
fn fingerprint(key: &[u8; 32]) -> String {
    let mut hex = String::with_capacity(16);
    for byte in &key[..8] {
        let _ = write!(hex, "{byte:02x}");
    }
    labels::key_fingerprint(&hex)
}

/// A visible but disabled action with its honest unavailable text.
fn disabled_action(id: &'static str, label: &'static str, unavailable: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(unavailable)
        .child(action(Button::new(id).outline().label(label).disabled(true)))
}

impl Render for IdentityArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inputs = self.ensure_inputs(window, cx);
        let busy = self.busy;
        let content = if self.restart_required {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(labels::ROTATE_RESTART_REQUIRED)
                .child(
                    Button::new("rotation-restart")
                        .label(labels::ROTATE_EXIT)
                        .on_click(cx.listener(|_, _, _, cx| cx.quit())),
                )
                .into_any_element()
        } else {
            match &self.loaded {
                Load::Loading => div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::LOADING)
                    .into_any_element(),
                Load::Failed(error) => Self::failed(error, busy, cx).into_any_element(),
                Load::Ready(snapshot) => self.ready(snapshot, &inputs, cx).into_any_element(),
            }
        };
        let deliveries = match &self.deliveries {
            DeliveryLoad::Loading => hint(labels::ROTATION_DELIVERY_LOADING, cx),
            DeliveryLoad::Failed => div().child(labels::ROTATION_DELIVERY_FAILED),
            DeliveryLoad::Ready(peers) if peers.is_empty() => hint(labels::ROTATION_DELIVERY_NONE, cx),
            DeliveryLoad::Ready(peers) => div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(labels::ROTATION_DELIVERY_PENDING)
                .children(peers.iter().cloned().map(mono_text)),
        };
        let deliveries = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(deliveries)
            .child(
                Button::new("rotation-delivery-refresh")
                    .text()
                    .label(labels::ROTATION_DELIVERY_REFRESH)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_deliveries(cx))),
            );
        if self.restart_required {
            return div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(24.0))
                .child(content)
                .child(deliveries);
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(self.public_identity(cx))
            .child(content)
            .child(deliveries)
            .child(self.machines.clone())
    }
}

/// Constructs the retained identity area and starts its first read on the runtime.
pub(super) fn view(
    cx: &mut App,
    runtime: &Handle,
    context: BusRpcContext,
    services: IdentityServices,
    broadcasts: broadcast::Receiver<YachBroadcast>,
) -> Entity<IdentityArea> {
    let runtime = runtime.clone();
    cx.new(move |cx| {
        let mut area = IdentityArea::new(&runtime, context, services, broadcasts, cx);
        area.refresh(cx);
        area
    })
}
