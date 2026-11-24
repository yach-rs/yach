use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent, Role, Subscription, Window, div,
    prelude::*, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, FocusTrapElement as _, button::ButtonVariants as _};
use tokio::runtime::Handle;

use aves::bus::BusRpcContext;

use super::editor::{load_overrides, toolbar};
use super::table::{render, search};
use super::types::{BindingDraft, BindingKey, CloseHandler, LoadState};
use {
    crate::application::theme::page_heading, crate::components::Button, crate::components::InputEvent,
    crate::components::InputState, crate::labels::shortcuts as labels,
};

/// The native, retained Keyboard Shortcuts overlay and its local editor state.
pub(crate) struct KeyboardShortcuts {
    close: CloseHandler,
    pub(super) runtime: Handle,
    pub(super) bus: BusRpcContext,
    focus_handle: FocusHandle,
    pub(super) editor_focus: FocusHandle,
    pub(super) search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    pub(super) load_state: LoadState,
    pub(super) selected: Option<BindingKey>,
    pub(super) draft: Option<BindingDraft>,
    pub(super) recording: bool,
    pub(super) recording_subscription: Option<Subscription>,
    pub(super) save_pending: bool,
    pub(super) save_failure: Option<hades::utils::error::YachError>,
    pub(super) save_response_unavailable: bool,
}

impl KeyboardShortcuts {
    /// Creates one retained editor and starts its typed Config read on Tokio.
    pub(crate) fn new(
        runtime: Handle,
        bus: BusRpcContext,
        close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(labels::SEARCH_ACTIONS));
        let focus_handle = search.read(cx).focus_handle(cx).clone();
        let editor_focus = cx.focus_handle();
        let subscriptions = vec![cx.subscribe(&search, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.selected = None;
                cx.notify();
            }
        })];
        let mut view = Self {
            close: Rc::new(close),
            runtime,
            bus,
            focus_handle,
            editor_focus,
            search,
            _subscriptions: subscriptions,
            load_state: LoadState::Loading,
            selected: None,
            draft: None,
            recording: false,
            recording_subscription: None,
            save_pending: false,
            save_failure: None,
            save_response_unavailable: false,
        };
        load_overrides(&mut view, cx);
        view
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        if self.draft.is_some() {
            window.focus(&self.editor_focus, cx);
        } else {
            self.search
                .update(cx, |search, cx| search.focus(window, cx));
        }
    }

    pub(super) fn select_binding(&mut self, key: BindingKey, cx: &mut Context<Self>) {
        self.selected = Some(key);
        cx.notify();
    }

    /// Selects the row; a double-click or keyboard activation also opens its editor.
    pub(super) fn activate_binding(&mut self, key: BindingKey, event: &ClickEvent, cx: &mut Context<Self>) {
        self.select_binding(key, cx);
        if event.click_count() >= 2 || event.is_keyboard() {
            self.open_edit(key, cx);
        }
    }

    pub(super) fn clear_binding(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut() {
            draft.keystrokes.clear();
            draft.recorded = true;
            draft.invalid = false;
            draft.replace_conflicts = false;
        }
        cx.notify();
    }

    pub(super) fn replace_conflicts(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut() {
            draft.replace_conflicts = true;
        }
        self.save_binding(cx);
    }

    pub(super) fn close_page(&mut self, window: &mut Window, cx: &mut App) {
        self.stop_recording();
        (self.close)(window, cx);
    }
}

impl Render for KeyboardShortcuts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus_target = if self.draft.is_some() {
            &self.editor_focus
        } else {
            &self.focus_handle
        };
        let weak = cx.weak_entity();

        let close = Button::new("keyboard-shortcuts-close")
            .text()
            .label(labels::CLOSE_WITH_ESCAPE)
            .rounded(px(2.0))
            .min_h(px(32.0))
            .disabled(self.draft.is_some() || self.save_pending)
            .on_click(move |_, window, cx| {
                let _ = weak.update(cx, |this, cx| this.close_page(window, cx));
            });

        let title = div()
            .text_color(cx.theme().foreground)
            .child(page_heading(labels::TITLE));

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .mb(px(24.0))
            .child(title)
            .child(close);

        let controls = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .mb(px(24.0))
            .child(search(self))
            .child(toolbar(self, window, cx));

        div()
            .id("keyboard-shortcuts-overlay")
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .p(px(crate::components::layout::PAGE_GUTTER))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter"
                    && !event.keystroke.modifiers.modified()
                    && this.draft.is_none()
                    && !this.save_pending
                    && let Some(key) = this.selected
                {
                    this.open_edit(key, cx);
                    cx.stop_propagation();
                }
            }))
            .child(header)
            .child(controls)
            .child(render(self, cx))
            .role(Role::Dialog)
            .aria_label(labels::TITLE)
            .focus_trap("keyboard-shortcuts-focus-trap", focus_target)
    }
}
