use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, IntoElement, Render, Subscription, Task, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _,
    button::{ButtonGroup, ButtonVariants as _},
    select::{Select, SelectEvent, SelectItem, SelectState},
    slider::{Slider, SliderEvent, SliderState},
};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use aves::bus::BusRpcContext;

use {
    crate::application::TYPOGRAPHY_PAIRINGS, crate::application::TypographyPairing,
    crate::application::theme::ticket_heading, crate::components::Button, crate::labels::chat as labels,
};
use {
    crate::settings::store::AssistantColorization, crate::settings::store::AssistantDisplayPreference,
    crate::settings::store::AssistantLineBreaks, crate::settings::store::AssistantReadingSettings,
    crate::settings::store::AssistantTextAlignment, crate::settings::store::AssistantTypography,
    crate::settings::store::save_assistant_reading_settings,
};

type TypographySelect = SelectState<Vec<TypographyChoice>>;

#[derive(Clone, Copy)]
enum DisplayField {
    ToolCalls,
    Subagents,
    Thinking,
}

impl DisplayField {
    const ALL: [Self; 3] = [Self::ToolCalls, Self::Subagents, Self::Thinking];

    fn value(self, settings: &AssistantReadingSettings) -> AssistantDisplayPreference {
        match self {
            Self::ToolCalls => settings.tool_calls,
            Self::Subagents => settings.subagents,
            Self::Thinking => settings.thinking,
        }
    }

    fn set(self, settings: &mut AssistantReadingSettings, value: AssistantDisplayPreference) {
        match self {
            Self::ToolCalls => settings.tool_calls = value,
            Self::Subagents => settings.subagents = value,
            Self::Thinking => settings.thinking = value,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::ToolCalls => labels::READING_TOOL_CALLS,
            Self::Subagents => labels::READING_SUBAGENTS,
            Self::Thinking => labels::READING_THINKING,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::ToolCalls => "chat-reading-tool-calls",
            Self::Subagents => "chat-reading-subagents",
            Self::Thinking => "chat-reading-thinking",
        }
    }
}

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

    /// Slider range in percent.
    fn range(self) -> (f32, f32) {
        match self {
            Self::Text | Self::Table | Self::Header => (50.0, 200.0),
            Self::Width => (5.0, 100.0),
            Self::LineHeight => (100.0, 250.0),
        }
    }

    /// The saved value as a percentage clamped into the slider's range.
    fn percent(self, settings: &AssistantReadingSettings) -> f32 {
        let value = match self {
            Self::Text => settings.text_scale,
            Self::Table => settings.table_scale,
            Self::Header => settings.header_scale,
            Self::Width => settings.content_width,
            Self::LineHeight => settings.line_height,
        };
        let (min, max) = self.range();
        (value * 100.0).clamp(min, max)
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
    /// Latest value requested while a write was in flight; written when that write finishes.
    pending: Option<AssistantReadingSettings>,
    sliders: Vec<Entity<SliderState>>,
    _slider_subscriptions: Vec<Subscription>,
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
            pending: None,
            sliders: Vec::with_capacity(ScaleField::ALL.len()),
            _slider_subscriptions: Vec::with_capacity(ScaleField::ALL.len()),
            typography_select: None,
            _typography_subscription: None,
            selected_typography: None,
            _settings_watch: settings_task,
        }
    }

    fn ensure_sliders(&mut self, cx: &mut Context<Self>) {
        while self.sliders.len() < ScaleField::ALL.len() {
            let field = ScaleField::ALL[self.sliders.len()];
            let (min, max) = field.range();
            let initial = field.percent(&self.settings);
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(min)
                    .max(max)
                    .step(5.0)
                    .default_value(initial)
            });
            let subscription = cx.subscribe(&slider, move |this, _, event: &SliderEvent, cx| {
                let SliderEvent::Change(value) = event else {
                    return;
                };
                let mut next = this.settings.clone();
                field.set(&mut next, value.end() / 100.0);
                this.save(next, cx);
            });
            self.sliders.push(slider);
            self._slider_subscriptions.push(subscription);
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
        for (field, slider) in ScaleField::ALL.into_iter().zip(&self.sliders) {
            let shown = field.percent(&self.settings);
            if (slider.read(cx).value().end() - shown).abs() > 0.01 {
                slider.update(cx, |state, cx| state.set_value(shown, window, cx));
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

    /// Remembers the width the user dragged the file viewer to, through this view's one serialized writer.
    pub(super) fn set_file_viewer_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let next = AssistantReadingSettings {
            file_viewer_width: width,
            ..self.settings.clone()
        };
        self.save(next, cx);
    }

    /// Applies `next` to the controls at once and persists it; one write is in flight at a time.
    fn save(&mut self, next: AssistantReadingSettings, cx: &mut Context<Self>) {
        if self.settings == next {
            return;
        }
        self.settings = next.clone();
        if self.save_state == SaveState::Saving {
            self.pending = Some(next);
            cx.notify();
            return;
        }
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
            self.failed_attempt = None;
            self.save_state = SaveState::Saved;
            if let Some(newer) = self.pending.take() {
                self.settings = attempted;
                self.save(newer, cx);
                return;
            }
            self.settings = attempted;
        } else {
            self.pending = None;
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

    fn section(&self, label: &'static str, control: impl IntoElement, cx: &Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(control)
    }

    /// A full-width segmented control; `choose` receives the clicked segment index.
    fn segmented<const N: usize>(
        &self,
        id: &'static str,
        segments: [(&'static str, bool); N],
        choose: fn(&mut AssistantReadingSettings, usize),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<N> {
        let saving = self.save_state == SaveState::Saving;
        let mut group = ButtonGroup::new(id).w_full().disabled(saving);
        for (index, (label, selected)) in segments.into_iter().enumerate() {
            let segment = Button::new((id, index))
                .label(label)
                .flex_1()
                .selected(selected);
            group = group.child(if selected { segment.primary() } else { segment.outline() });
        }
        group.on_click(cx.listener(move |this, clicked: &Vec<usize>, _, cx| {
            if let Some(index) = clicked.first() {
                let mut next = this.settings.clone();
                choose(&mut next, *index);
                this.save(next, cx);
            }
        }))
    }

    fn render_scale_row(
        &self,
        field: ScaleField,
        slider: &Entity<SliderState>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .w(px(96.0))
                    .flex_shrink_0()
                    .text_size(px(13.0))
                    .child(field.label()),
            )
            .child(
                Slider::new(slider)
                    .accessibility_label(field.label())
                    .flex_1(),
            )
            .child(
                div()
                    .w(px(44.0))
                    .flex_shrink_0()
                    .text_right()
                    .text_size(px(13.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::percent(field.percent(&self.settings))),
            )
    }

    fn status(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let message = match self.save_state {
            SaveState::Idle => None,
            SaveState::Saving => Some(labels::READING_SAVE_PENDING),
            SaveState::Saved => Some(labels::READING_SAVED),
            SaveState::Failed => Some(labels::READING_SAVE_FAILED),
        }?;
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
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
        self.ensure_sliders(cx);
        self.ensure_typography_select(window, cx);
        self.sync_controls(window, cx);
        let Some(typography_select) = self.typography_select.clone() else {
            return div().w_full();
        };
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let colorization = self.settings.colorization;
        let alignment = self.settings.alignment;
        let line_breaks = self.settings.line_breaks;
        let mut children: Vec<AnyElement> = vec![
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(ticket_heading(labels::READING_SETTINGS))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(labels::READING_SCOPE),
                )
                .into_any_element(),
        ];
        children.push(ticket_heading(labels::READING_DISPLAY).into_any_element());
        for field in DisplayField::ALL {
            let selected = field.value(&self.settings);
            let choose: fn(&mut AssistantReadingSettings, usize) = match field {
                DisplayField::ToolCalls => |settings, index| {
                    DisplayField::ToolCalls.set(settings, display_preference(index));
                },
                DisplayField::Subagents => |settings, index| {
                    DisplayField::Subagents.set(settings, display_preference(index));
                },
                DisplayField::Thinking => |settings, index| {
                    DisplayField::Thinking.set(settings, display_preference(index));
                },
            };
            children.push(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_shrink_0()
                            .text_size(px(13.0))
                            .child(field.label()),
                    )
                    .child(div().flex_1().min_w_0().child(self.segmented(
                        field.id(),
                        [
                            (
                                labels::READING_DISPLAY_DEFAULT,
                                selected == AssistantDisplayPreference::Default,
                            ),
                            (
                                labels::READING_DISPLAY_ALWAYS_SHOW,
                                selected == AssistantDisplayPreference::AlwaysShow,
                            ),
                            (
                                labels::READING_DISPLAY_ALWAYS_HIDE,
                                selected == AssistantDisplayPreference::AlwaysHide,
                            ),
                        ],
                        choose,
                        cx,
                    )))
                    .into_any_element(),
            );
        }
        children.push(
            self.section(
                labels::READING_TYPOGRAPHY,
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        Select::new(&typography_select)
                            .id("chat-reading-typography")
                            .accessibility_label(labels::READING_TYPOGRAPHY)
                            .disabled(self.save_state == SaveState::Saving)
                            .w_full(),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(labels::READING_TYPOGRAPHY_HINT),
                    ),
                cx,
            )
            .into_any_element(),
        );
        children.push(
            self.section(
                labels::READING_COLORIZATION,
                self.segmented(
                    "chat-reading-colorization",
                    [
                        (labels::READING_COLOR, colorization == AssistantColorization::Color),
                        (labels::READING_MONO, colorization == AssistantColorization::Mono),
                    ],
                    |settings, index| {
                        settings.colorization = if index == 0 {
                            AssistantColorization::Color
                        } else {
                            AssistantColorization::Mono
                        };
                    },
                    cx,
                ),
                cx,
            )
            .into_any_element(),
        );
        for (field, slider) in ScaleField::ALL.into_iter().zip(&self.sliders) {
            children.push(self.render_scale_row(field, slider, cx).into_any_element());
        }
        children.push(
            self.section(
                labels::READING_ALIGNMENT,
                self.segmented(
                    "chat-reading-alignment",
                    [
                        (
                            labels::READING_ALIGNMENT_LEFT,
                            alignment == AssistantTextAlignment::Left,
                        ),
                        (
                            labels::READING_ALIGNMENT_JUSTIFIED,
                            alignment == AssistantTextAlignment::Justified,
                        ),
                    ],
                    |settings, index| {
                        settings.alignment = if index == 0 {
                            AssistantTextAlignment::Left
                        } else {
                            AssistantTextAlignment::Justified
                        };
                    },
                    cx,
                ),
                cx,
            )
            .into_any_element(),
        );
        children.push(
            self.section(
                labels::READING_LINE_BREAKS,
                self.segmented(
                    "chat-reading-line-breaks",
                    [
                        (
                            labels::READING_LINE_BREAKS_STANDARD,
                            line_breaks == AssistantLineBreaks::Standard,
                        ),
                        (
                            labels::READING_LINE_BREAKS_PRESERVE,
                            line_breaks == AssistantLineBreaks::Preserve,
                        ),
                    ],
                    |settings, index| {
                        settings.line_breaks = if index == 0 {
                            AssistantLineBreaks::Standard
                        } else {
                            AssistantLineBreaks::Preserve
                        };
                    },
                    cx,
                ),
                cx,
            )
            .into_any_element(),
        );
        if let Some(status) = self.status(cx) {
            children.push(status.into_any_element());
        }
        children.push(div().h(px(1.0)).w_full().bg(border).into_any_element());
        children.push(
            div()
                .text_size(px(12.0))
                .text_color(muted)
                .child(labels::READING_FOOTNOTE)
                .into_any_element(),
        );

        div()
            // Display choices and the longest typography label fit without truncation.
            .w(px(408.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(16.0))
            .children(children)
    }
}

/// Maps a display segment to its persisted preference.
fn display_preference(index: usize) -> AssistantDisplayPreference {
    match index {
        0 => AssistantDisplayPreference::Default,
        1 => AssistantDisplayPreference::AlwaysShow,
        _ => AssistantDisplayPreference::AlwaysHide,
    }
}
