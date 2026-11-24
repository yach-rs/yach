use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Context, IntoElement, Render, Window, div, px};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _, switch::Switch};
use tokio::{runtime::Handle, sync::watch};

use crate::components::Button;
use crate::labels::notifications as notification_labels;
use crate::labels::settings as labels;
use crate::settings::edit::{ApplyBehavior, CommitTrigger, EditFeedback, EditSnapshot, LiveEditController, SaveFuture};

use super::types::{Area, AreaView, action, hint};

pub(super) const AREA: Area = Area::Desktop;

/// Retained Desktop preferences, synchronized with the runtime's notification watch.
pub(super) struct DesktopArea {
    edits: Arc<LiveEditController<bool>>,
    state: watch::Receiver<EditSnapshot<bool>>,
}

impl DesktopArea {
    /// Creates the area and keeps external tray/config updates flowing into the edit controller.
    pub(super) fn new(
        runtime: &Handle,
        initial: bool,
        mut enabled: watch::Receiver<bool>,
        save: impl Fn(bool) -> SaveFuture + Send + Sync + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let edits = Arc::new(LiveEditController::new(
            runtime,
            initial,
            CommitTrigger::Change,
            ApplyBehavior::Live,
            save,
        ));
        let state = edits.subscribe();
        let external_edits = Arc::clone(&edits);
        cx.spawn(async move |weak, app| {
            while enabled.changed().await.is_ok() {
                let value = *enabled.borrow_and_update();
                external_edits.external_update(value);
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();
        Self { edits, state }
    }

    fn retry(&self) {
        self.edits.retry();
    }
}

impl Render for DesktopArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.state.borrow().clone();
        let requested = if snapshot.feedback == EditFeedback::Failed {
            snapshot.persisted
        } else {
            snapshot.attempted.unwrap_or(snapshot.persisted)
        };
        let feedback = match snapshot.feedback {
            EditFeedback::Pending | EditFeedback::AwaitingRuntime => Some(labels::PENDING),
            EditFeedback::Failed => Some(labels::NOTIFICATIONS_SAVE_FAILED),
            EditFeedback::AppliedLive => Some(labels::SAVED),
            _ => None,
        };
        let retry = matches!(snapshot.feedback, EditFeedback::Failed);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .pb(px(12.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(24.0))
                    .child(
                        div()
                            .w(px(320.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(notification_labels::SETTINGS_MASTER)
                            .child(hint(notification_labels::SETTINGS_MASTER_HINT, cx)),
                    )
                    .child(
                        Switch::new("settings-desktop-notifications")
                            .checked(requested)
                            .label(notification_labels::SETTINGS_ENABLED)
                            .accessibility_label(notification_labels::SETTINGS_MASTER)
                            .on_change(cx.listener(|this, value: &bool, _, cx| {
                                this.edits.on_change(*value);
                                cx.notify();
                            })),
                    ),
            )
            .when_some(feedback, |row, text| row.child(hint(text, cx)))
            .when(retry, |row| {
                row.child(action(
                    Button::new("settings-desktop-notifications-retry")
                        .text()
                        .label(labels::RETRY)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.retry();
                            cx.notify();
                        })),
                ))
            })
    }
}

pub(super) fn view(
    cx: &mut App,
    runtime: &Handle,
    initial: bool,
    enabled: watch::Receiver<bool>,
    save: impl Fn(bool) -> SaveFuture + Send + Sync + 'static,
) -> AreaView {
    cx.new(|cx| DesktopArea::new(runtime, initial, enabled, save, cx))
        .into()
}
