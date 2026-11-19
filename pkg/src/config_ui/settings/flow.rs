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

use crate::application_runtime::{RECORD_RETENTION_SECTION, RecordRetentionSettings, load_record_retention};
use crate::application_ui::{components::Button, labels::settings as labels};
use crate::config_ui::edit::{
    ApplyBehavior, CommitTrigger, EditFeedback, EditSnapshot, LiveEditController, SaveFuture, read_section,
};
use crate::utils::error::YachError;

use super::types::{Area, AreaView, action, hint};

pub(super) const AREA: Area = Area::Flow;

const SECTION: &str = "flow";

/// The two retained whole-number retention settings shown in the Flow area.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Retention {
    /// Flow's completed-run count; its save also updates the live Flow owner value.
    Completed,
    /// The independent discarded-record Config section; success means persisted.
    Discarded,
}

#[derive(Clone, Copy)]
struct RetentionText {
    title: &'static str,
    unit: &'static str,
    loading: &'static str,
    load_failed: &'static str,
    invalid: &'static str,
    retry_id: &'static str,
}

impl Retention {
    fn text(self) -> RetentionText {
        match self {
            Self::Completed => RetentionText {
                title: labels::COMPLETED_RUN_RETENTION,
                unit: labels::COMPLETED_RUN_RETENTION_UNIT,
                loading: labels::FLOW_CONFIG_LOADING,
                load_failed: labels::FLOW_CONFIG_LOAD_FAILED,
                invalid: labels::FLOW_RETENTION_INVALID,
                retry_id: "settings-flow-retention-retry",
            },
            Self::Discarded => RetentionText {
                title: labels::DISCARDED_RECORD_RETENTION,
                unit: labels::DISCARDED_RECORD_RETENTION_UNIT,
                loading: labels::RECORD_RETENTION_LOADING,
                load_failed: labels::RECORD_RETENTION_LOAD_FAILED,
                invalid: labels::RECORD_RETENTION_INVALID,
                retry_id: "settings-record-retention-retry",
            },
        }
    }

    async fn load(self, context: &BusRpcContext) -> Result<u32, YachError> {
        match self {
            Self::Completed => Ok(read_section::<FlowSettings>(context, SECTION)
                .await?
                .retention_completed_runs),
            Self::Discarded => Ok(load_record_retention(context)
                .await?
                .discarded_record_retention_days),
        }
    }

    async fn save(self, context: &BusRpcContext, days: u32) -> Result<(), YachError> {
        let (section, value) = match self {
            Self::Completed => (
                SECTION,
                serde_json::to_value(FlowSettings {
                    retention_completed_runs: days,
                }),
            ),
            Self::Discarded => (
                RECORD_RETENTION_SECTION,
                serde_json::to_value(RecordRetentionSettings {
                    discarded_record_retention_days: days,
                }),
            ),
        };
        dispatch_save_config_section(
            context,
            SaveConfigSectionInput {
                section: section.to_owned(),
                value: value.map_err(ConfigError::from)?,
            },
        )
        .await?;
        Ok(())
    }

    fn feedback_text(self, feedback: EditFeedback, failure: Option<&YachError>) -> Option<String> {
        match (self, feedback) {
            (_, EditFeedback::Pending) => Some(labels::PENDING.to_owned()),
            (_, EditFeedback::AppliedLive) => Some(labels::SAVED.to_owned()),
            (Self::Completed, EditFeedback::AwaitingRuntime) => Some(labels::FLOW_RETENTION_APPLY_PENDING.to_owned()),
            // The write succeeded, so the value is persisted even before a live owner confirms it.
            (Self::Discarded, EditFeedback::AwaitingRuntime) => Some(labels::SAVED.to_owned()),
            (Self::Completed, EditFeedback::SavedButNotReapplied) => {
                failure.map(|error| labels::flow_owner_update_failed(&error.to_string()))
            }
            (Self::Completed, EditFeedback::Failed) => {
                failure.map(|error| labels::flow_retention_save_failed(&error.to_string()))
            }
            (Self::Discarded, EditFeedback::SavedButNotReapplied | EditFeedback::Failed) => {
                failure.map(|error| labels::record_retention_save_failed(&error.to_string()))
            }
            (_, EditFeedback::Idle) => None,
        }
    }
}

enum LoadState {
    Loading,
    Failed(Arc<YachError>),
    Ready,
}

/// One retained numeric field; each instance owns its own load state, controller and input.
struct RetentionField {
    which: Retention,
    load: LoadState,
    edits: Option<Arc<LiveEditController<u32>>>,
    state: Option<watch::Receiver<EditSnapshot<u32>>>,
    input: Option<Entity<InputState>>,
    _input_subscription: Option<Subscription>,
    invalid_input: bool,
}

impl RetentionField {
    fn new(which: Retention, runtime: &Handle, context: Arc<BusRpcContext>, cx: &mut Context<Self>) -> Self {
        let (loaded_tx, loaded_rx) = oneshot::channel();
        let runtime = runtime.clone();
        let load_context = Arc::clone(&context);
        runtime.spawn(async move {
            let _ = loaded_tx.send(which.load(&load_context).await);
        });

        cx.spawn(async move |weak, app| {
            if let Ok(result) = loaded_rx.await {
                let _ = weak.update(app, |this, cx| {
                    match result {
                        Ok(days) => this.start_editing(which, &runtime, context, days, cx),
                        Err(error) => this.load = LoadState::Failed(Arc::new(error)),
                    }
                    cx.notify();
                });
            }
        })
        .detach();

        Self {
            which,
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
        which: Retention,
        runtime: &Handle,
        save_context: Arc<BusRpcContext>,
        persisted: u32,
        cx: &mut Context<Self>,
    ) {
        // Only Flow's completed-run save feeds the live owner bridge; record success is persistence alone.
        let (effective_tx, effective_rx) = match which {
            Retention::Completed => {
                let (tx, rx) = watch::channel::<Option<u32>>(None);
                (Some(tx), Some(rx))
            }
            Retention::Discarded => (None, None),
        };
        let edits = Arc::new(LiveEditController::new(
            runtime,
            persisted,
            CommitTrigger::Blur,
            ApplyBehavior::Live,
            move |days| {
                let effective_tx = effective_tx.clone();
                let save_context = Arc::clone(&save_context);
                Box::pin(async move {
                    which.save(&save_context, days).await?;
                    // Config returns success only after the Flow section's owner hook accepts it.
                    if let Some(tx) = &effective_tx {
                        tx.send_replace(Some(days));
                    }
                    Ok(())
                }) as SaveFuture
            },
        ));

        let mut state = edits.subscribe();
        cx.spawn(async move |weak, app| {
            while state.changed().await.is_ok() {
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();

        if let Some(mut effective_rx) = effective_rx {
            cx.spawn(async move |weak, app| {
                while effective_rx.changed().await.is_ok() {
                    let value = *effective_rx.borrow_and_update();
                    if let Some(value) = value {
                        let _ = weak.update(app, |this, cx| {
                            if let Some(edits) = &this.edits {
                                edits.external_update(value);
                            }
                            cx.notify();
                        });
                    }
                }
            })
            .detach();
        }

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
                    let parsed = input.read(cx).value().parse::<u32>();
                    this.invalid_input = parsed.is_err();
                    if matches!(event, InputEvent::Blur)
                        && let Some(edits) = &this.edits
                    {
                        match parsed {
                            Ok(value) => edits.on_blur(value),
                            Err(_) => edits.invalid(),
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

impl Render for RetentionField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.which.text();
        match &self.load {
            LoadState::Loading => {
                return div()
                    .w_full()
                    .text_color(cx.theme().muted_foreground)
                    .child(text.loading);
            }
            LoadState::Failed(error) => {
                return div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(text.load_failed)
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
            let matches_draft =
                draft.is_some_and(|value| value == snapshot.persisted || snapshot.attempted == Some(value));
            if self.invalid_input || !matches_draft {
                return None;
            }
            self.which
                .feedback_text(snapshot.feedback, snapshot.failure.as_deref())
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
                    .child(text.title)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(Input::new(&input).aria_label(text.title).w(px(160.0)))
                            .child(
                                div()
                                    .w(px(112.0))
                                    .text_size(rems(0.875))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(text.unit),
                            ),
                    ),
            )
            .when(validation_error, |row| {
                row.child(
                    div()
                        .text_size(rems(0.875))
                        .text_color(cx.theme().danger)
                        .child(text.invalid),
                )
            })
            .when_some(feedback, |row, message| row.child(hint(message, cx)))
            .when(retry, |row| {
                row.child(action(
                    Button::new(text.retry_id)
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

/// Flow area: the completed-run count, then the independent discarded-record retention.
struct FlowArea {
    completed: Entity<RetentionField>,
    discarded: Entity<RetentionField>,
}

impl FlowArea {
    fn new(runtime: &Handle, context: BusRpcContext, cx: &mut Context<Self>) -> Self {
        let context = Arc::new(context);
        let completed = cx.new(|cx| RetentionField::new(Retention::Completed, runtime, Arc::clone(&context), cx));
        let discarded = cx.new(|cx| RetentionField::new(Retention::Discarded, runtime, context, cx));
        Self { completed, discarded }
    }
}

impl Render for FlowArea {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(self.completed.clone())
            .child(self.discarded.clone())
    }
}

/// Creates a Flow area that reads and saves the owner's typed Config sections.
pub(super) fn view(cx: &mut App, runtime: &Handle, context: BusRpcContext) -> AreaView {
    cx.new(|cx| FlowArea::new(runtime, context, cx)).into()
}
