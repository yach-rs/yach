//! The retained presentation of an earned Bill; persistence and navigation live with the shell.

use std::path::PathBuf;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, img, px,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};

use crate::application_ui::{components::Button, labels::celebration as labels, theme};
use crate::user::BillNumber;

pub(crate) enum CelebrationEvent {
    OpenUnlockedView(BillNumber),
    ReturnToSonya,
    Dismiss,
}

pub(crate) struct Celebration {
    number: BillNumber,
    reason: String,
    turns_on_now: bool,
    art: PathBuf,
    focus: FocusHandle,
}

impl EventEmitter<CelebrationEvent> for Celebration {}

impl Celebration {
    pub(crate) fn new(
        number: BillNumber,
        reason: String,
        art: PathBuf,
        turns_on_now: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            number,
            reason,
            art,
            turns_on_now,
            focus: cx.focus_handle(),
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }
}

impl Render for Celebration {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .bg(cx.theme().background)
            .track_focus(&self.focus)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_4()
                    .p_6()
                    .child(img(self.art.clone()).max_w(px(400.0)).max_h(px(320.0)))
                    .child(theme::page_heading(labels::bill_number(self.number)))
                    .child(div().max_w(px(480.0)).child(self.reason.clone()))
                    .when(self.turns_on_now, |content| content.child(labels::NOW_TURNS_ON))
                    .child(
                        Button::new("celebration-open")
                            .label(labels::OPEN_UNLOCKED_VIEW)
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.emit(CelebrationEvent::OpenUnlockedView(this.number));
                            })),
                    )
                    .child(
                        Button::new("celebration-sonya")
                            .label(labels::RETURN_TO_SONYA)
                            .ghost()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(CelebrationEvent::ReturnToSonya))),
                    )
                    .child(
                        Button::new("celebration-dismiss")
                            .label(labels::DISMISS)
                            .ghost()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(CelebrationEvent::Dismiss))),
                    ),
            )
    }
}
