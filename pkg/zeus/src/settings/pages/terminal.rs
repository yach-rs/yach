use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Context, Entity, IntoElement, Render, Subscription, Window, div, px, rems};
use gpui_kit::component::{
    ActiveTheme as _,
    button::ButtonVariants as _,
    input::{Input, InputEvent, InputState},
    select::{SearchableVec, Select, SelectEvent, SelectState},
    switch::Switch,
};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use aves::bus::BusRpcContext;

use crate::settings::edit::{
    ApplyBehavior, CommitTrigger, EditFeedback, EditSnapshot, LiveEditController, read_section, save_section,
};
use crate::settings::store::TerminalSettings;
use hades::utils::error::YachError;
use {crate::application::available_families, crate::components::Button, crate::labels::settings as labels};

use super::types::{Area, AreaView, action, hint, preference_row};

pub(super) const AREA: Area = Area::Terminal;

const CONTROL_WIDTH: f32 = 320.0;

const SECTION: &str = "terminal";
type FontSelect = SelectState<SearchableVec<String>>;

enum LoadState {
    Loading,
    Failed(Arc<YachError>),
    Ready,
}

struct TerminalArea {
    load: LoadState,
    edits: Option<Arc<LiveEditController<TerminalSettings>>>,
    state: Option<watch::Receiver<EditSnapshot<TerminalSettings>>>,
    draft: TerminalSettings,
    shell_input: Option<Entity<InputState>>,
    command_input: Option<Entity<InputState>>,
    size_input: Option<Entity<InputState>>,
    font_select: Option<Entity<FontSelect>>,
    size_invalid: bool,
    _shell_subscription: Option<Subscription>,
    _command_subscription: Option<Subscription>,
    _size_subscription: Option<Subscription>,
    _font_subscription: Option<Subscription>,
}

impl TerminalArea {
    fn new(runtime: &Handle, context: BusRpcContext, cx: &mut Context<Self>) -> Self {
        let (loaded_tx, loaded_rx) = oneshot::channel();
        let load_runtime = runtime.clone();
        let load_context = context.clone();
        load_runtime.spawn(async move {
            let _ = loaded_tx.send(read_section::<TerminalSettings>(&load_context, SECTION).await);
        });
        let edit_runtime = runtime.clone();
        let edit_context = context.clone();
        cx.spawn(async move |weak, app| {
            if let Ok(result) = loaded_rx.await {
                let _ = weak.update(app, |this, cx| {
                    match result {
                        Ok(settings) => this.start_editing(&edit_runtime, edit_context, settings, cx),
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
            draft: TerminalSettings::default(),
            shell_input: None,
            command_input: None,
            size_input: None,
            font_select: None,
            size_invalid: false,
            _shell_subscription: None,
            _command_subscription: None,
            _size_subscription: None,
            _font_subscription: None,
        }
    }

    fn start_editing(
        &mut self,
        runtime: &Handle,
        context: BusRpcContext,
        initial: TerminalSettings,
        cx: &mut Context<Self>,
    ) {
        self.draft = initial.clone();
        let edits = Arc::new(LiveEditController::new(
            runtime,
            initial,
            CommitTrigger::Blur,
            ApplyBehavior::Live,
            move |next| save_section(context.clone(), SECTION, next),
        ));
        let mut state_updates = edits.subscribe();
        cx.spawn(async move |weak, app| {
            while state_updates.changed().await.is_ok() {
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();
        self.state = Some(edits.subscribe());
        self.edits = Some(edits);
        self.load = LoadState::Ready;
    }

    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.as_ref().map(|state| state.borrow().clone()) else {
            return;
        };
        if self.shell_input.is_none() {
            let (input, subscription) = Self::create_input(window, cx, snapshot.persisted.shell, Self::set_shell);
            self.shell_input = Some(input);
            self._shell_subscription = Some(subscription);
        }
        if self.command_input.is_none() {
            let (input, subscription) = Self::create_input(
                window,
                cx,
                snapshot.persisted.initial_command,
                Self::set_initial_command,
            );
            self.command_input = Some(input);
            self._command_subscription = Some(subscription);
        }
        if self.size_input.is_none() {
            let (input, subscription) = Self::create_input(
                window,
                cx,
                snapshot
                    .persisted
                    .font_size
                    .map_or_else(String::new, |size| size.to_string()),
                Self::set_font_size,
            );
            self.size_input = Some(input);
            self._size_subscription = Some(subscription);
        }
        if self.font_select.is_none() {
            self.create_font_select(snapshot.persisted.font_family.as_ref(), window, cx);
        }
    }

    fn create_font_select(&mut self, saved: Option<&String>, window: &mut Window, cx: &mut Context<Self>) {
        let mut families = available_families(cx);
        families.sort_unstable();
        families.dedup();
        let select = cx.new(|cx| FontSelect::new(SearchableVec::new(families), None, window, cx));
        if let Some(saved) = saved {
            select.update(cx, |state, cx| state.set_selected_value(saved, window, cx));
        }
        self._font_subscription = Some(cx.subscribe(&select, |this, _, event: &SelectEvent<_>, cx| {
            let SelectEvent::Confirm(family) = event;
            this.edit(|next| next.font_family.clone_from(family));
            cx.notify();
        }));
        self.font_select = Some(select);
    }

    fn create_input(
        window: &mut Window,
        cx: &mut Context<Self>,
        initial: String,
        set_value: fn(&mut Self, String),
    ) -> (Entity<InputState>, Subscription) {
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state
        });
        let subscription = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Blur) {
                set_value(this, input.read(cx).value().trim().to_owned());
                cx.notify();
            }
        });
        (input, subscription)
    }

    fn edit(&mut self, apply: impl FnOnce(&mut TerminalSettings)) {
        if let Some(edits) = &self.edits {
            if let Some(state) = &self.state {
                let snapshot = state.borrow();
                if snapshot.feedback == EditFeedback::Failed {
                    self.draft = snapshot.persisted.clone();
                }
            }
            apply(&mut self.draft);
            edits.on_blur(self.draft.clone());
        }
    }

    fn set_shell(&mut self, value: String) {
        self.edit(|settings| settings.shell = value);
    }

    fn set_initial_command(&mut self, value: String) {
        self.edit(|settings| settings.initial_command = value);
    }

    fn set_font_size(&mut self, value: String) {
        let size = value
            .parse::<u16>()
            .ok()
            .filter(|size| (1..=256).contains(size));
        self.size_invalid = !value.is_empty() && size.is_none();
        if !self.size_invalid {
            self.edit(|settings| settings.font_size = size);
        }
    }

    fn text_field(
        input: &Entity<InputState>,
        label: &'static str,
        hint_text: &'static str,
        cx: &App,
    ) -> impl IntoElement {
        preference_row(
            label,
            Some(hint_text),
            Input::new(input)
                .aria_label(label)
                .min_h(px(32.0))
                .rounded(px(2.0))
                .w(px(CONTROL_WIDTH)),
            cx,
        )
    }

    fn feedback(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(snapshot) = self.state.as_ref().map(|state| state.borrow().clone()) else {
            return div();
        };
        let message = match snapshot.feedback {
            EditFeedback::Pending => Some(labels::PENDING.to_owned()),
            EditFeedback::AppliedLive | EditFeedback::AwaitingRuntime | EditFeedback::SavedButNotReapplied => {
                Some(labels::SAVED.to_owned())
            }
            EditFeedback::Failed => snapshot.failure.as_ref().map(ToString::to_string),
            EditFeedback::Idle => None,
        };
        let retry = snapshot.feedback == EditFeedback::Failed;
        div()
            .when_some(message, |row, message| row.child(hint(message, cx)))
            .when(retry, |row| {
                row.child(action(
                    Button::new("settings-terminal-retry")
                        .text()
                        .label(labels::RETRY)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(edits) = &this.edits {
                                edits.retry();
                            }
                            cx.notify();
                        })),
                ))
            })
    }
}

impl Render for TerminalArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.load {
            LoadState::Loading => {
                return div()
                    .w_full()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::TERMINAL_CONFIG_LOADING);
            }
            LoadState::Failed(error) => {
                return div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(labels::TERMINAL_CONFIG_LOAD_FAILED)
                    .child(error.to_string());
            }
            LoadState::Ready => {}
        }
        self.ensure_inputs(window, cx);
        let (Some(shell), Some(command), Some(size), Some(font)) = (
            &self.shell_input,
            &self.command_input,
            &self.size_input,
            &self.font_select,
        ) else {
            return div().w_full();
        };
        let snapshot = self.state.as_ref().map(|state| state.borrow().clone());
        let shown = snapshot
            .map(|snapshot| {
                if snapshot.feedback == EditFeedback::Failed {
                    snapshot.persisted
                } else {
                    snapshot.attempted.unwrap_or(snapshot.persisted)
                }
            })
            .unwrap_or_else(|| self.draft.clone());
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(preference_row(
                labels::TERMINAL_SHOW_STATUS_BAR,
                Some(labels::TERMINAL_SHOW_STATUS_BAR_HINT),
                Switch::new("settings-terminal-status-bar")
                    .checked(shown.show_status_bar)
                    .accessibility_label(labels::TERMINAL_SHOW_STATUS_BAR)
                    .on_change(cx.listener(|this, value: &bool, _, cx| {
                        this.edit(|settings| settings.show_status_bar = *value);
                        cx.notify();
                    })),
                cx,
            ))
            .child(preference_row(
                labels::TERMINAL_ALLOW_MENU,
                Some(labels::TERMINAL_ALLOW_MENU_HINT),
                Switch::new("settings-terminal-menu")
                    .checked(shown.allow_menu_flyover)
                    .accessibility_label(labels::TERMINAL_ALLOW_MENU)
                    .on_change(cx.listener(|this, value: &bool, _, cx| {
                        this.edit(|settings| settings.allow_menu_flyover = *value);
                        cx.notify();
                    })),
                cx,
            ))
            .child(preference_row(
                labels::TERMINAL_ALLOW_MY_DAY,
                Some(labels::TERMINAL_ALLOW_MY_DAY_HINT),
                Switch::new("settings-terminal-my-day")
                    .checked(shown.allow_my_day_flyover)
                    .accessibility_label(labels::TERMINAL_ALLOW_MY_DAY)
                    .on_change(cx.listener(|this, value: &bool, _, cx| {
                        this.edit(|settings| settings.allow_my_day_flyover = *value);
                        cx.notify();
                    })),
                cx,
            ))
            .child(Self::text_field(
                shell,
                labels::TERMINAL_SHELL_LABEL,
                labels::TERMINAL_SHELL_HINT,
                cx,
            ))
            .child(Self::text_field(
                command,
                labels::TERMINAL_INITIAL_COMMAND_LABEL,
                labels::TERMINAL_INITIAL_COMMAND_HINT,
                cx,
            ))
            .child(preference_row(
                labels::TERMINAL_FONT_FAMILY,
                None,
                div().w(px(CONTROL_WIDTH)).child(
                    Select::new(font)
                        .id("settings-terminal-font-family")
                        .accessibility_label(labels::TERMINAL_FONT_FAMILY)
                        .placeholder(labels::TERMINAL_FONT_DEFAULT)
                        .cleanable(true)
                        .min_h(px(32.0))
                        .rounded(px(2.0))
                        .bg(cx.theme().muted)
                        .border_1()
                        .border_color(cx.theme().border)
                        .w_full(),
                ),
                cx,
            ))
            .child(Self::text_field(
                size,
                labels::TERMINAL_FONT_SIZE,
                labels::TERMINAL_FONT_SIZE_HINT,
                cx,
            ))
            .when(self.size_invalid, |view| {
                view.child(
                    div()
                        .text_size(rems(0.875))
                        .text_color(cx.theme().danger)
                        .child(labels::TERMINAL_FONT_SIZE_INVALID),
                )
            })
            .child(self.feedback(cx))
            .child(hint(labels::TERMINAL_RESTART_NOTE, cx))
    }
}

/// Creates the Terminal area backed by its typed Config section.
pub(super) fn view(cx: &mut App, runtime: &Handle, context: BusRpcContext) -> AreaView {
    cx.new(|cx| TerminalArea::new(runtime, context, cx)).into()
}
