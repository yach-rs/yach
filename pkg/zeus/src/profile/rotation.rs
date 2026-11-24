use std::sync::Arc;

use gpui::prelude::*;
use gpui::{Context, Entity, EventEmitter, IntoElement, Render, Window, div, px};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use tokio::{runtime::Handle, sync::oneshot};

use crate::labels::{identity as identity_labels, profile as labels};
use hades::enclave::{EnclaveManagementService, RootMechanism, RootStatus, RotateRootInput};
use {crate::components::Button, crate::components::RotationChanged, crate::components::RotationDecisions};

/// Signals that root rotation completed and the owning profile should refresh.
pub(super) struct RotationCompleted;

/// Returns the concise reason rotation cannot currently be opened.
pub(super) fn rotation_availability(
    status: RootStatus,
    mechanisms: &[RootMechanism],
    busy: bool,
) -> Result<(), &'static str> {
    if busy {
        return Err(labels::ROTATION_BUSY_UNAVAILABLE);
    }
    if !matches!(status, RootStatus::Unlocked { .. }) {
        return Err(labels::ROTATION_LOCKED_UNAVAILABLE);
    }
    if mechanisms.is_empty() {
        return Err(labels::ROTATION_NO_WRAPPINGS_UNAVAILABLE);
    }
    Ok(())
}

/// Opens the profile rotation dialog when the current root snapshot permits it.
pub(super) fn open_rotation_dialog<T: 'static>(
    status: RootStatus,
    mechanisms: Vec<RootMechanism>,
    busy: bool,
    service: Arc<dyn EnclaveManagementService>,
    runtime: Handle,
    window: &mut Window,
    cx: &mut Context<T>,
) -> Result<Entity<RotationDialog>, &'static str> {
    rotation_availability(status, &mechanisms, busy)?;
    if window.has_active_dialog(cx) {
        return Err(labels::ROTATION_BUSY_UNAVAILABLE);
    }
    let decisions = cx.new(|cx| RotationDecisions::new(mechanisms, window, cx));
    let subscription = cx.subscribe(&decisions, |_, _, _: &RotationChanged, cx| cx.notify());
    let dialog = cx.new(|_| RotationDialog {
        decisions,
        _decisions_subscription: subscription,
        service,
        runtime,
        busy: false,
        error: None,
        completed: false,
    });
    let dialog_for_box = dialog.clone();
    window.open_dialog(cx, move |dialog_box, _, _| {
        dialog_box
            .title(labels::ROTATION_TITLE)
            .centered()
            .child(dialog_for_box.clone())
    });
    Ok(dialog)
}

pub(super) struct RotationDialog {
    decisions: Entity<RotationDecisions>,
    _decisions_subscription: gpui::Subscription,
    service: Arc<dyn EnclaveManagementService>,
    runtime: Handle,
    busy: bool,
    error: Option<String>,
    completed: bool,
}

impl EventEmitter<RotationCompleted> for RotationDialog {}

impl RotationDialog {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.decisions.update(cx, |body, cx| body.clear(window, cx));
        window.close_dialog(cx);
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.decisions.read(cx).has_zero_retained() {
            return;
        }
        let decisions = self
            .decisions
            .update(cx, |body, cx| body.take_decisions(window, cx));
        self.busy = true;
        self.error = None;
        let service = Arc::clone(&self.service);
        let (reply, outcome) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = reply.send(service.rotate_root(RotateRootInput { decisions }).await);
        });
        cx.spawn(async move |weak, app| {
            let result = outcome.await;
            let _ = weak.update(app, |dialog, cx| {
                dialog.busy = false;
                match result {
                    Ok(Ok(_)) => {
                        dialog.completed = true;
                        cx.emit(RotationCompleted);
                    }
                    Ok(Err(error)) => dialog.error = Some(error.to_string()),
                    Err(_) => dialog.error = Some(identity_labels::OPERATION_INTERRUPTED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for RotationDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.completed {
            return div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(identity_labels::ROTATE_RESTART_REQUIRED)
                .child(
                    Button::new("profile-rotation-exit")
                        .label(identity_labels::ROTATE_EXIT)
                        .on_click(|_, _, cx| cx.quit()),
                );
        }
        let steps = [
            labels::ROTATION_STEP_1,
            labels::ROTATION_STEP_2,
            labels::ROTATION_STEP_3,
            labels::ROTATION_STEP_4,
            labels::ROTATION_STEP_5,
            labels::ROTATION_STEP_6,
        ];
        let mut body = div().flex().flex_col().gap(px(12.0));
        for (index, step) in steps.into_iter().enumerate() {
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child((index + 1).to_string())
                    .child(". ")
                    .child(step),
            );
        }
        body = body
            .child(labels::ROTATION_UNLOCK_NOTE)
            .child(labels::ROTATION_RESTART_NOTE)
            .child(labels::ROTATION_CONFIRM_NOTE)
            .child(self.decisions.clone());
        if let Some(error) = &self.error {
            body = body.child(error.clone());
        }
        body.child(
            div()
                .flex()
                .flex_row()
                .justify_end()
                .gap(px(8.0))
                .child(
                    Button::new("profile-rotation-cancel")
                        .outline()
                        .label(labels::CANCEL)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                )
                .child(
                    Button::new("profile-rotation-confirm")
                        .primary()
                        .label(labels::ROTATE_ROOT_KEY)
                        .disabled(self.busy || self.decisions.read(cx).has_zero_retained())
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                ),
        )
    }
}
