//! Shared file reading settings.

use gpui::prelude::*;
use gpui::{Anchor, AnyElement, Context, Entity, Render, Subscription, Task, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _,
    button::{ButtonGroup, ButtonVariants as _},
    popover::Popover,
    slider::{Slider, SliderEvent, SliderState},
};
use std::rc::Rc;
use tokio::{sync::watch, task::JoinHandle};

use crate::application::theme::ticket_heading;
use crate::components::Button;
use crate::labels::files_reading as labels;
use crate::settings::store::ReaderSettings;

pub(crate) type SaveReaderSettings = Rc<dyn Fn(ReaderSettings) -> JoinHandle<Result<(), ()>>>;

pub(crate) struct ReadingSettingsInputs {
    pub(crate) watch: watch::Receiver<ReaderSettings>,
    pub(crate) save: SaveReaderSettings,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum ReaderKind {
    Markdown,
    Source,
}

#[derive(Clone)]
pub(crate) enum BlameAvailability {
    Available,
    Unavailable(String),
}

/// Retained settings button and scope-specific writer for a file reader.
pub(crate) struct ReadingSettings {
    save_settings: SaveReaderSettings,
    kind: ReaderKind,
    blame: BlameAvailability,
    open: bool,
    settings: ReaderSettings,
    persisted: ReaderSettings,
    saving: bool,
    pending: Option<ReaderSettings>,
    failed: Option<ReaderSettings>,
    width: Entity<SliderState>,
    _width_subscription: Subscription,
    _watch: Task<()>,
}

impl ReadingSettings {
    pub(crate) fn new(
        inputs: ReadingSettingsInputs,
        kind: ReaderKind,
        blame: BlameAvailability,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut watch = inputs.watch;
        let initial = watch.borrow_and_update().clone();
        let width = cx.new(|_| {
            SliderState::new()
                .min(5.0)
                .max(100.0)
                .step(5.0)
                .default_value(f32::from(initial.content_width_percent))
        });
        let width_subscription = cx.subscribe(&width, |this: &mut Self, _, event: &SliderEvent, cx| {
            let SliderEvent::Change(value) = event else { return };
            let mut next = this.settings.clone();
            next.content_width_percent = value.end().round().clamp(5.0, 100.0) as u8;
            this.save(next, cx);
        });
        let watch_task = cx.spawn(async move |weak, app| {
            while watch.changed().await.is_ok() {
                let settings = watch.borrow_and_update().clone();
                if weak
                    .update(app, |this, cx| {
                        this.persisted = settings.clone();
                        if !this.saving {
                            this.settings = settings;
                            this.failed = None;
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            save_settings: inputs.save,
            kind,
            blame,
            open: false,
            settings: initial.clone(),
            persisted: initial,
            saving: false,
            pending: None,
            failed: None,
            width,
            _width_subscription: width_subscription,
            _watch: watch_task,
        }
    }

    /// Current displayed settings, including a pending user change.
    pub(crate) fn settings(&self) -> &ReaderSettings {
        &self.settings
    }

    /// Updates the controls when the reader opens a different kind of file.
    pub(crate) fn set_reader(&mut self, kind: ReaderKind, blame: BlameAvailability, cx: &mut Context<Self>) {
        self.kind = kind;
        self.blame = blame;
        cx.notify();
    }

    fn save(&mut self, next: ReaderSettings, cx: &mut Context<Self>) {
        if self.settings == next {
            return;
        }
        self.settings = next.clone();
        if self.saving {
            self.pending = Some(next);
            cx.notify();
            return;
        }
        self.saving = true;
        self.failed = None;
        let task = (self.save_settings)(next.clone());
        cx.spawn(async move |weak, app| {
            let succeeded = matches!(task.await, Ok(Ok(())));
            let _ = weak.update(app, |this, cx| this.finish_save(next, succeeded, cx));
        })
        .detach();
        cx.notify();
    }

    fn finish_save(&mut self, attempted: ReaderSettings, succeeded: bool, cx: &mut Context<Self>) {
        self.saving = false;
        if succeeded {
            self.persisted = attempted.clone();
            self.settings = attempted;
            if let Some(next) = self.pending.take() {
                cx.notify();
                self.save(next, cx);
                return;
            }
        } else {
            self.failed = Some(self.pending.take().unwrap_or(attempted));
            self.settings = self.persisted.clone();
        }
        cx.notify();
    }

    fn display_row(&self, blame: bool, cx: &mut Context<Self>) -> AnyElement {
        let (id, label, selected) = if blame {
            ("reader-blame", labels::BLAME, self.settings.show_blame)
        } else {
            ("reader-lines", labels::LINE_NUMBERS, self.settings.show_line_numbers)
        };
        let unavailable = blame && matches!(self.blame, BlameAvailability::Unavailable(_));
        let mut group = ButtonGroup::new(id).w_full().disabled(unavailable);
        for (index, (text, active)) in [(labels::SHOW, selected), (labels::HIDE, !selected)]
            .into_iter()
            .enumerate()
        {
            let button = Button::new((id, index))
                .label(text)
                .flex_1()
                .selected(active);
            group = group.child(if active { button.primary() } else { button.outline() });
        }
        let group = group.on_click(cx.listener(move |this, clicked: &Vec<usize>, _, cx| {
            if let Some(index) = clicked.first() {
                let mut next = this.settings.clone();
                if blame {
                    next.show_blame = *index == 0;
                } else {
                    next.show_line_numbers = *index == 0;
                }
                this.save(next, cx);
            }
        }));
        let mut row = div().w_full().flex().flex_col().gap_1().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(120.0)).flex_shrink_0().child(label))
                .child(div().flex_1().child(group)),
        );
        if let (true, BlameAvailability::Unavailable(reason)) = (blame, &self.blame) {
            row = row.child(
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(reason.clone()),
            );
        }
        row.into_any_element()
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let shown = f32::from(self.settings.content_width_percent);
        if (self.width.read(cx).value().end() - shown).abs() > 0.01 {
            self.width
                .update(cx, |slider, cx| slider.set_value(shown, window, cx));
        }
        let mut content = div()
            .w(px(408.0))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap_3()
            .child(ticket_heading(labels::READING_SETTINGS));
        if self.kind == ReaderKind::Source {
            content = content
                .child(ticket_heading(labels::DISPLAY))
                .child(self.display_row(false, cx))
                .child(self.display_row(true, cx));
        }
        content = content.child(ticket_heading(labels::LAYOUT)).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(120.0))
                        .flex_shrink_0()
                        .child(labels::CONTENT_WIDTH),
                )
                .child(
                    Slider::new(&self.width)
                        .accessibility_label(labels::CONTENT_WIDTH)
                        .flex_1(),
                )
                .child(
                    div()
                        .w(px(44.0))
                        .text_right()
                        .text_color(cx.theme().muted_foreground)
                        .child([self.settings.content_width_percent.to_string(), "%".to_owned()].concat()),
                ),
        );
        if self.failed.is_some() {
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(labels::SETTINGS_SAVE_FAILED),
                    )
                    .child(
                        Button::new("reader-settings-retry")
                            .text()
                            .label(labels::RETRY)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(next) = this.failed.clone() {
                                    this.save(next, cx);
                                }
                            })),
                    ),
            );
        }
        content.into_any_element()
    }
}

impl Render for ReadingSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();
        let on_open = weak.clone();
        Popover::new("reader-settings-menu")
            .anchor(Anchor::TopRight)
            .open(self.open)
            .on_open_change(move |open, _, cx| {
                let _ = on_open.update(cx, |this, cx| {
                    this.open = *open;
                    cx.notify();
                });
            })
            .trigger(
                Button::new("reader-settings-toggle")
                    .outline()
                    .icon(IconName::BookOpen)
                    .accessibility_label(labels::READING_SETTINGS)
                    .tooltip(labels::READING_SETTINGS)
                    .selected(self.open),
            )
            .content(move |_, window, cx| {
                weak.update(cx, |this, cx| this.content(window, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
    }
}
