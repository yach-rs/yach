use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, IntoElement, Render, Subscription, Task, Window, div, px, rems};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _,
    button::ButtonVariants as _,
    input::{Input, InputEvent, InputState},
    select::{Select, SelectEvent, SelectItem, SelectState},
};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use aves::bus::BusRpcContext;

use crate::application_runtime::{
    AssistantColorization, AssistantLineBreaks, AssistantReadingSettings, AssistantTextAlignment, AssistantTypography,
    save_assistant_reading_settings,
};
use crate::application_ui::{TYPOGRAPHY_PAIRINGS, TypographyPairing, components::Button, labels::chat as labels};

type TypographySelect = SelectState<Vec<TypographyChoice>>;

#[derive(Clone, Copy)]
struct TypographyChoice {
    value: AssistantTypography,
    pairing: &'static TypographyPairing,
}

impl SelectItem for TypographyChoice {
    type Value = AssistantTypography;

    fn title(&self) -> gpui::SharedString {
        self.pairing.label.into()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScaleField {
    Text,
    Table,
    Header,
    Width,
    LineHeight,
}

impl ScaleField {
    const ALL: [Self; 5] = [Self::Text, Self::Table, Self::Header, Self::Width, Self::LineHeight];

    fn label(self) -> &'static str {
        match self {
            Self::Text => labels::READING_TEXT_SCALE,
            Self::Table => labels::READING_TABLE_SCALE,
            Self::Header => labels::READING_HEADER_SCALE,
            Self::Width => labels::READING_CONTENT_WIDTH,
            Self::LineHeight => labels::READING_LINE_HEIGHT,
        }
    }

    fn value(self, settings: &AssistantReadingSettings) -> f32 {
        match self {
            Self::Text => settings.text_scale,
            Self::Table => settings.table_scale,
            Self::Header => settings.header_scale,
            Self::Width => settings.content_width,
            Self::LineHeight => settings.line_height,
        }
    }

    fn set(self, settings: &mut AssistantReadingSettings, value: f32) {
        match self {
            Self::Text => settings.text_scale = value,
            Self::Table => settings.table_scale = value,
            Self::Header => settings.header_scale = value,
            Self::Width => settings.content_width = value,
            Self::LineHeight => settings.line_height = value,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveState {
    Idle,
    Saving,
    Saved,
    Failed,
}

/// Retained assistant-only controls backed by the registered Config section and watch.
pub(super) struct AssistantReadingView {
    runtime: Handle,
    context: BusRpcContext,
    settings: AssistantReadingSettings,
    persisted: AssistantReadingSettings,
    save_state: SaveState,
    failed_attempt: Option<AssistantReadingSettings>,
    invalid_scale: Option<ScaleField>,
    active_scale: Option<ScaleField>,
    inputs: Vec<Entity<InputState>>,
    _input_subscriptions: Vec<Subscription>,
    typography_select: Option<Entity<TypographySelect>>,
    _typography_subscription: Option<Subscription>,
    selected_typography: Option<AssistantTypography>,
    _settings_watch: Task<()>,
}

impl AssistantReadingView {
    pub(super) fn new(
        runtime: Handle,
        context: BusRpcContext,
        mut settings_watch: watch::Receiver<AssistantReadingSettings>,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = settings_watch.borrow_and_update().clone();
        let settings_task = cx.spawn(async move |weak, app| {
            while settings_watch.changed().await.is_ok() {
                let updated = settings_watch.borrow_and_update().clone();
                if weak
                    .update(app, |this, cx| {
                        this.receive_config_update(updated, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            runtime,
            context,
            settings: initial.clone(),
            persisted: initial,
            save_state: SaveState::Idle,
            failed_attempt: None,
            invalid_scale: None,
            active_scale: None,
            inputs: Vec::with_capacity(ScaleField::ALL.len()),
            _input_subscriptions: Vec::with_capacity(ScaleField::ALL.len()),
            typography_select: None,
            _typography_subscription: None,
            selected_typography: None,
            _settings_watch: settings_task,
        }
    }

    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while self.inputs.len() < ScaleField::ALL.len() {
            let field = ScaleField::ALL[self.inputs.len()];
            let initial = percent_value(field.value(&self.settings));
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).validate(|value, _| valid_scale_prefix(value));
                state.set_value(initial, window, cx);
                state
            });
            let subscription = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::Change | InputEvent::Blur) {
                    return;
                }
                let parsed = parse_scale(&input.read(cx).value());
                this.invalid_scale = parsed.is_none().then_some(field);
                if matches!(event, InputEvent::Change) {
                    this.active_scale = Some(field);
                } else {
                    this.active_scale = None;
                    if let Some(value) = parsed {
                        let mut next = this.settings.clone();
                        field.set(&mut next, value);
                        this.save(next, cx);
                    }
                }
                cx.notify();
            });
            self.inputs.push(input);
            self._input_subscriptions.push(subscription);
        }
    }

    fn ensure_typography_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.typography_select.is_some() {
            return;
        }
        let choices = TYPOGRAPHY_PAIRINGS
            .iter()
            .filter_map(|pairing| {
                AssistantTypography::from_pairing_id(pairing.id).map(|value| TypographyChoice { value, pairing })
            })
            .collect();
        let state = cx.new(|cx| SelectState::new(choices, None, window, cx));
        let selected = self.settings.typography;
        state.update(cx, |state, cx| state.set_selected_value(&selected, window, cx));
        self._typography_subscription = Some(cx.subscribe(&state, |this, _, event: &SelectEvent<_>, cx| {
            if let SelectEvent::Confirm(Some(value)) = event {
                this.selected_typography = Some(*value);
                let mut next = this.settings.clone();
                next.typography = *value;
                this.save(next, cx);
            }
        }));
        self.selected_typography = Some(selected);
        self.typography_select = Some(state);
    }

    fn sync_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_scale.is_none() {
            for (field, input) in ScaleField::ALL.into_iter().zip(&self.inputs) {
                if self.invalid_scale == Some(field) {
                    continue;
                }
                let value = percent_value(field.value(&self.settings));
                if input.read(cx).value() != value {
                    input.update(cx, |state, cx| state.set_value(value, window, cx));
                }
            }
        }
        if self.selected_typography != Some(self.settings.typography)
            && let Some(select) = &self.typography_select
        {
            let selected = self.settings.typography;
            select.update(cx, |state, cx| state.set_selected_value(&selected, window, cx));
            self.selected_typography = Some(selected);
        }
    }

    fn receive_config_update(&mut self, settings: AssistantReadingSettings, cx: &mut Context<Self>) {
        self.persisted = settings.clone();
        if self.save_state != SaveState::Saving {
            self.settings = settings;
            self.save_state = SaveState::Idle;
            self.failed_attempt = None;
        }
        cx.notify();
    }

    fn save(&mut self, next: AssistantReadingSettings, cx: &mut Context<Self>) {
        if self.save_state == SaveState::Saving || self.settings == next {
            return;
        }
        self.settings = next.clone();
        self.invalid_scale = None;
        self.failed_attempt = None;
        self.save_state = SaveState::Saving;

        let context = self.context.clone();
        let runtime = self.runtime.clone();
        let save_snapshot = next.clone();
        let (result_tx, result_rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = result_tx.send(save_assistant_reading_settings(&context, &save_snapshot).await);
        });
        cx.spawn(async move |weak, app| {
            let succeeded = matches!(result_rx.await, Ok(Ok(())));
            let _ = weak.update(app, |this, cx| {
                this.finish_save(next, succeeded, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_save(&mut self, attempted: AssistantReadingSettings, succeeded: bool, cx: &mut Context<Self>) {
        if succeeded {
            self.persisted = attempted.clone();
            self.settings = attempted;
            self.failed_attempt = None;
            self.save_state = SaveState::Saved;
        } else {
            self.settings = self.persisted.clone();
            self.failed_attempt = Some(attempted);
            self.save_state = SaveState::Failed;
        }
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some(attempted) = self.failed_attempt.clone() {
            self.save(attempted, cx);
        }
    }

    fn colorization_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colorization = self.settings.colorization;
        let saving = self.save_state == SaveState::Saving;
        self.row(
            labels::READING_COLORIZATION,
            div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(
                    Button::new("chat-reading-color")
                        .label(labels::READING_COLOR)
                        .selected(colorization == AssistantColorization::Color)
                        .disabled(saving)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let mut next = this.settings.clone();
                            next.colorization = AssistantColorization::Color;
                            this.save(next, cx);
                        })),
                )
                .child(
                    Button::new("chat-reading-mono")
                        .label(labels::READING_MONO)
                        .selected(colorization == AssistantColorization::Mono)
                        .disabled(saving)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let mut next = this.settings.clone();
                            next.colorization = AssistantColorization::Mono;
                            this.save(next, cx);
                        })),
                ),
        )
    }

    fn alignment_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let alignment = self.settings.alignment;
        let saving = self.save_state == SaveState::Saving;
        self.row(
            labels::READING_ALIGNMENT,
            div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(
                    Button::new("chat-reading-left")
                        .label(labels::READING_ALIGNMENT_LEFT)
                        .selected(alignment == AssistantTextAlignment::Left)
                        .disabled(saving)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let mut next = this.settings.clone();
                            next.alignment = AssistantTextAlignment::Left;
                            this.save(next, cx);
                        })),
                )
                .child(
                    Button::new("chat-reading-justified")
                        .label(labels::READING_ALIGNMENT_JUSTIFIED)
                        .selected(alignment == AssistantTextAlignment::Justified)
                        .disabled(saving)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let mut next = this.settings.clone();
                            next.alignment = AssistantTextAlignment::Justified;
                            this.save(next, cx);
                        })),
                ),
        )
    }

    fn line_breaks_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let line_breaks = self.settings.line_breaks;
        let saving = self.save_state == SaveState::Saving;
        self.row(
            labels::READING_LINE_BREAKS,
            div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(
                    Button::new("chat-reading-standard-breaks")
                        .label(labels::READING_LINE_BREAKS_STANDARD)
                        .selected(line_breaks == AssistantLineBreaks::Standard)
                        .disabled(saving)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let mut next = this.settings.clone();
                            next.line_breaks = AssistantLineBreaks::Standard;
                            this.save(next, cx);
                        })),
                )
                .child(
                    Button::new("chat-reading-preserve-breaks")
                        .label(labels::READING_LINE_BREAKS_PRESERVE)
                        .selected(line_breaks == AssistantLineBreaks::Preserve)
                        .disabled(saving)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let mut next = this.settings.clone();
                            next.line_breaks = AssistantLineBreaks::Preserve;
                            this.save(next, cx);
                        })),
                ),
        )
    }

    fn render_scale_row(&self, field: ScaleField, input: &Entity<InputState>, cx: &Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(field.label())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Input::new(input)
                            .aria_label(field.label())
                            .w(px(92.0))
                            .disabled(self.save_state == SaveState::Saving),
                    )
                    .child(
                        div()
                            .text_size(rems(0.875))
                            .text_color(cx.theme().muted_foreground)
                            .child("%"),
                    ),
            )
    }

    fn status(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let message = if self.invalid_scale.is_some() {
            Some(labels::READING_INVALID_SCALE)
        } else {
            match self.save_state {
                SaveState::Idle => None,
                SaveState::Saving => Some(labels::READING_SAVE_PENDING),
                SaveState::Saved => Some(labels::READING_SAVED),
                SaveState::Failed => Some(labels::READING_SAVE_FAILED),
            }
        }?;
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(rems(0.875))
                        .text_color(cx.theme().muted_foreground)
                        .child(message),
                )
                .when(self.save_state == SaveState::Failed, |row| {
                    row.child(
                        Button::new("chat-reading-retry")
                            .text()
                            .label(labels::READING_RETRY)
                            .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    )
                }),
        )
    }
}

impl Render for AssistantReadingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_inputs(window, cx);
        self.ensure_typography_select(window, cx);
        self.sync_controls(window, cx);
        let Some(typography_select) = &self.typography_select else {
            return div().w_full();
        };
        let mut children: Vec<AnyElement> = vec![
            div()
                .text_size(rems(1.0))
                .child(labels::READING_SETTINGS)
                .into_any_element(),
            div()
                .text_size(rems(0.875))
                .text_color(cx.theme().muted_foreground)
                .child(labels::READING_ASSISTANT_ONLY)
                .into_any_element(),
            self.row(
                labels::READING_TYPOGRAPHY,
                Select::new(typography_select)
                    .id("chat-reading-typography")
                    .accessibility_label(labels::READING_TYPOGRAPHY)
                    .disabled(self.save_state == SaveState::Saving)
                    .min_h(px(32.0))
                    .rounded(px(2.0))
                    .bg(cx.theme().muted)
                    .border_1()
                    .border_color(cx.theme().border)
                    .w(px(190.0)),
            )
            .into_any_element(),
            self.colorization_row(cx).into_any_element(),
        ];
        for (field, input) in ScaleField::ALL.into_iter().zip(&self.inputs) {
            children.push(self.render_scale_row(field, input, cx).into_any_element());
        }
        children.push(self.alignment_row(cx).into_any_element());
        children.push(self.line_breaks_row(cx).into_any_element());
        if let Some(status) = self.status(cx) {
            children.push(status.into_any_element());
        }

        div()
            .w(px(288.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(12.0))
            .bg(cx.theme().muted)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(px(4.0))
            .children(children)
    }
}

impl AssistantReadingView {
    fn row(&self, label: &'static str, control: impl IntoElement) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(label)
            .child(control)
    }
}

fn valid_scale_prefix(value: &str) -> bool {
    let mut decimal_seen = false;
    value.chars().all(|character| match character {
        '.' if !decimal_seen => {
            decimal_seen = true;
            true
        }
        '0'..='9' => true,
        _ => false,
    })
}

fn parse_scale(value: &str) -> Option<f32> {
    let percent = value.parse::<f32>().ok()?;
    (percent.is_finite() && percent > 0.0).then_some(percent / 100.0)
}

fn percent_value(value: f32) -> String {
    (value * 100.0).to_string()
}
