use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Context, Entity, IntoElement, Render, Subscription, Window, div, px, rems};
use gpui_kit::component::{
    ActiveTheme as _,
    button::ButtonVariants as _,
    input::{Input, InputEvent, InputState},
};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use aves::bus::BusRpcContext;
use aves::config::{ConfigError, SaveConfigSectionInput, dispatch_save_config_section};
use aves::flow::FlowSettings;

use crate::application_ui::{components::Button, labels::settings as labels};
use crate::config_ui::edit::{
    ApplyBehavior, CommitTrigger, EditFeedback, EditSnapshot, LiveEditController, SaveFuture, read_section,
};
use crate::utils::error::YachError;

use super::types::{Area, AreaView};

pub(super) const AREA: Area = Area::Flow;

const SECTION: &str = "flow";

enum LoadState {
    Loading,
    Failed(Arc<YachError>),
    Ready,
}

/// Retained editor for Flow's completed-run retention setting.
struct FlowArea {
    load: LoadState,
    edits: Option<Arc<LiveEditController<u32>>>,
    state: Option<watch::Receiver<EditSnapshot<u32>>>,
    input: Option<Entity<InputState>>,
    _input_subscription: Option<Subscription>,
    invalid_input: bool,
}

impl FlowArea {
    fn new(runtime: &Handle, context: BusRpcContext, cx: &mut Context<Self>) -> Self {
        let (loaded_tx, loaded_rx) = oneshot::channel();
        let runtime = runtime.clone();
        runtime.spawn(async move {
            let result = read_section::<FlowSettings>(&context, SECTION).await;
            let _ = loaded_tx.send((context, result));
        });

        cx.spawn(async move |weak, app| {
            if let Ok((context, result)) = loaded_rx.await {
                let _ = weak.update(app, |this, cx| {
                    match result {
                        Ok(config) => this.start_editing(&runtime, context, config, cx),
                        Err(error) => this.load = LoadState::Failed(Arc::new(error)),
                    }
                    cx.notify();
                });
            }
        })
        .detach();

        Self {
            load: LoadState::Loading,
            edits: None,
            state: None,
            input: None,
            _input_subscription: None,
            invalid_input: false,
        }
    }

    fn start_editing(
        &mut self,
        runtime: &Handle,
        context: BusRpcContext,
        config: FlowSettings,
        cx: &mut Context<Self>,
    ) {
        let (effective_tx, mut effective_rx) = watch::channel(None);
        let save_context = Arc::new(context);
        let edits = Arc::new(LiveEditController::new(
            runtime,
            config.retention_completed_runs,
            CommitTrigger::Blur,
            ApplyBehavior::Live,
            move |retention_completed_runs| {
                let effective_tx = effective_tx.clone();
                let save_context = Arc::clone(&save_context);
                Box::pin(async move {
                    let value = serde_json::to_value(FlowSettings {
                        retention_completed_runs,
                    })
                    .map_err(ConfigError::from)
                    .map_err(YachError::from)?;
                    dispatch_save_config_section(
                        &save_context,
                        SaveConfigSectionInput {
                            section: SECTION.to_owned(),
                            value,
                        },
                    )
                    .await?;
                    // Config returns success only after the Flow section's owner hook accepts it.
                    effective_tx.send_replace(Some(retention_completed_runs));
                    Ok(())
                }) as SaveFuture
            },
        ));
        let mut state = edits.subscribe();
        cx.spawn(async move |weak, app| {
            loop {
                tokio::select! {
                    changed = state.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let _ = weak.update(app, |_, cx| cx.notify());
                    }
                    changed = effective_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        if let Some(value) = *effective_rx.borrow_and_update() {
                            let _ = weak.update(app, |this, cx| {
                                if let Some(edits) = &this.edits {
                                    edits.external_update(value);
                                }
                                cx.notify();
                            });
                        }
                    }
                }
            }
        })
        .detach();
        self.state = Some(edits.subscribe());
        self.edits = Some(edits);
        self.load = LoadState::Ready;
    }

    fn ensure_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<InputState>> {
        if self.input.is_none() {
            let initial = self.state.as_ref()?.borrow().persisted.to_string();
            let input = cx.new(|cx| {
                let mut state =
                    InputState::new(window, cx).validate(|value, _| value.bytes().all(|byte| byte.is_ascii_digit()));
                state.set_value(initial, window, cx);
                state
            });
            let subscription = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::Change) {
                    let value = input.read(cx).value();
                    let parsed = value.parse::<u32>();
                    this.invalid_input = parsed.is_err();
                    if matches!(event, InputEvent::Blur) {
                        match parsed {
                            Ok(value) => {
                                if let Some(edits) = &this.edits {
                                    edits.on_blur(value);
                                }
                            }
                            Err(_) => {
                                if let Some(edits) = &this.edits {
                                    edits.invalid();
                                }
                            }
                        }
                    }
                    cx.notify();
                }
            });
            self.input = Some(input);
            self._input_subscription = Some(subscription);
        }
        self.input.clone()
    }

    fn retry(&self) {
        if let Some(edits) = &self.edits {
            edits.retry();
        }
    }
}

impl Render for FlowArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.load {
            LoadState::Loading => {
                return div()
                    .w_full()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::FLOW_CONFIG_LOADING);
            }
            LoadState::Failed(error) => {
                return div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(labels::FLOW_CONFIG_LOAD_FAILED)
                    .child(error.to_string());
            }
            LoadState::Ready => {}
        }

        let Some(input) = self.ensure_input(window, cx) else {
            return div().w_full();
        };
        let snapshot = self.state.as_ref().map(|state| state.borrow().clone());
        let draft = input.read(cx).value().parse::<u32>().ok();
        let feedback = snapshot.as_ref().and_then(|snapshot| {
            let feedback_matches_draft =
                draft.is_some_and(|value| value == snapshot.persisted || snapshot.attempted == Some(value));
            if self.invalid_input || !feedback_matches_draft {
                return None;
            }
            match snapshot.feedback {
                EditFeedback::Pending => Some(labels::PENDING.to_owned()),
                EditFeedback::AwaitingRuntime => Some(labels::FLOW_RETENTION_APPLY_PENDING.to_owned()),
                EditFeedback::AppliedLive => Some(labels::SAVED.to_owned()),
                EditFeedback::SavedButNotReapplied => snapshot
                    .failure
                    .as_ref()
                    .map(|error| labels::flow_owner_update_failed(&error.to_string())),
                EditFeedback::Failed => snapshot
                    .failure
                    .as_ref()
                    .map(|error| labels::flow_retention_save_failed(&error.to_string())),
                EditFeedback::Idle => None,
            }
        });
        let retry = snapshot.as_ref().is_some_and(|snapshot| {
            !self.invalid_input
                && draft.is_some_and(|value| snapshot.attempted == Some(value))
                && snapshot.feedback == EditFeedback::Failed
        });
        let validation_error = self.invalid_input || draft.is_none();

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .child(labels::COMPLETED_RUN_RETENTION)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Input::new(&input)
                                    .aria_label(labels::COMPLETED_RUN_RETENTION)
                                    .w(px(160.0)),
                            )
                            .child(
                                div()
                                    .text_size(rems(0.875))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(labels::COMPLETED_RUN_RETENTION_UNIT),
                            ),
                    ),
            )
            .when(validation_error, |row| {
                row.child(
                    div()
                        .text_size(rems(0.875))
                        .child(labels::FLOW_RETENTION_INVALID),
                )
            })
            .when_some(feedback, |row, text| {
                row.child(
                    div()
                        .text_size(rems(0.875))
                        .text_color(cx.theme().muted_foreground)
                        .child(text),
                )
            })
            .when(retry, |row| {
                row.child(
                    Button::new("settings-flow-retention-retry")
                        .text()
                        .label(labels::RETRY)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.retry();
                            cx.notify();
                        })),
                )
            })
    }
}

/// Creates a Flow area that reads and saves the owner's typed Config section.
pub(super) fn view(cx: &mut App, runtime: &Handle, context: BusRpcContext) -> AreaView {
    cx.new(|cx| FlowArea::new(runtime, context, cx)).into()
}
