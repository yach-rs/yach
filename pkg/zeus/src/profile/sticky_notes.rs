mod notes;

use gpui::{
    App, Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, button::ButtonVariants as _};
use hermes::UserUnit;

use self::notes::StickyNotes;
use crate::application::shell::services::DomainServices;
use crate::application::theme::section_heading;
use crate::components::Button;
use crate::components::project_store::ProjectStore;
use crate::components::rail::{flyover_anchor, flyover_backdrop, flyover_panel, rail_header};
use crate::labels::sticky_notes as labels;

pub(crate) enum StickyNotesFlyoverEvent {
    DismissRequested,
}

/// Retained personal notes and their editor.
pub(crate) struct StickyNotesFlyover {
    sticky_notes: StickyNotes,
    focus: FocusHandle,
    _notes_watch: Option<Subscription>,
}

impl EventEmitter<StickyNotesFlyoverEvent> for StickyNotesFlyover {}

impl StickyNotesFlyover {
    pub(crate) fn new(domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let notes_watch = ProjectStore::watch_user(UserUnit::StickyNotes, cx, |view: &mut Self, cx| {
            view.sticky_notes.sync(cx)
        });
        Self {
            sticky_notes: StickyNotes::new(domains, cx),
            focus: cx.focus_handle(),
            _notes_watch: notes_watch,
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub(crate) fn reopen(&mut self, cx: &mut Context<Self>) {
        self.sticky_notes.sync(cx);
    }
}

impl Render for StickyNotesFlyover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = div().flex().items_center().child(
            Button::new("sticky-notes-close")
                .icon(IconName::Close)
                .tooltip(labels::CLOSE)
                .accessibility_label(labels::CLOSE)
                .ghost()
                .small()
                .on_click(cx.listener(|_, _, _, cx| cx.emit(StickyNotesFlyoverEvent::DismissRequested))),
        );
        let header = rail_header(section_heading(labels::TITLE), actions)
            .pb_3()
            .border_b_1()
            .border_color(cx.theme().border);
        let body = self.sticky_notes.render(window, cx);
        flyover_backdrop(
            "sticky-notes-backdrop",
            cx.listener(|_, _, _, cx| cx.emit(StickyNotesFlyoverEvent::DismissRequested)),
            cx,
        )
        .child(
            flyover_panel(flyover_anchor(window), cx)
                .p(px(24.0))
                .track_focus(&self.focus)
                .id("sticky-notes-panel")
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(header)
                .child(
                    div()
                        .id("sticky-notes-content")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .py_4()
                        .child(body),
                ),
        )
    }
}
