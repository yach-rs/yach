//! The retained presentation of an earned Bill; persistence and navigation live with the shell.

use crate::components::layout;

use std::path::PathBuf;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, button::ButtonVariants as _};

use hades::user::BillNumber;
use {crate::application::theme, crate::components::Button, crate::labels::celebration as labels};

pub(crate) enum CelebrationEvent {
    OpenUnlockedView(BillNumber),
    ReturnToSonya,
    Dismiss,
    Retry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HelloWorldStatus {
    Preparing,
    Ready,
    Failed,
}

impl HelloWorldStatus {
    fn allows_continue(self) -> bool {
        self == Self::Ready
    }
}

pub(crate) struct Celebration {
    number: BillNumber,
    reason: String,
    turns_on_now: bool,
    art: PathBuf,
    focus: FocusHandle,
    hello_world: HelloWorldStatus,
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
            hello_world: HelloWorldStatus::Preparing,
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub(crate) fn set_hello_world(&mut self, status: HelloWorldStatus, cx: &mut Context<Self>) {
        self.hello_world = status;
        cx.notify();
    }
}

impl Render for Celebration {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = window.viewport_size().width.as_f32();
        let stacked = width < 800.0 || window.viewport_size().height.as_f32() < 550.0;
        let art_size = if stacked {
            (width - 2.0 * layout::PAGE_GUTTER).clamp(1.0, 420.0)
        } else {
            (width * 0.42).clamp(1.0, 500.0)
        };
        let artwork = div()
            .w(px(art_size))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .border_1()
            .border_color(cx.theme().border)
            .p_3()
            .child(
                img(self.art.clone())
                    .w_full()
                    .h(px((art_size - 24.0).max(1.0)))
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::bill_number(self.number)),
            );
        let details = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(32.0))
                            .rounded_full()
                            .bg(cx.theme().accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(labels::SONYA_AVATAR),
                    )
                    .child(labels::SONYA),
            )
            .child(theme::page_heading(if self.number == BillNumber::Bill01 {
                labels::WELCOME
            } else {
                labels::EARNED
            }))
            .child(div().child(crate::labels::profile::bill_reason(&self.reason).to_owned()))
            .when(self.turns_on_now, |content| content.child(labels::NOW_TURNS_ON))
            .when(
                self.number == BillNumber::Bill01 && self.hello_world == HelloWorldStatus::Preparing,
                |content| content.child(labels::PREPARING),
            )
            .when(
                self.number == BillNumber::Bill01 && self.hello_world == HelloWorldStatus::Failed,
                |content| {
                    content
                        .child(
                            div()
                                .text_color(cx.theme().danger)
                                .child(labels::PREPARATION_FAILED),
                        )
                        .child(
                            Button::new("celebration-retry")
                                .label(labels::RETRY)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(CelebrationEvent::Retry))),
                        )
                },
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .pt_4()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::unlocked(self.number)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        Button::new("celebration-sonya")
                            .label(labels::RETURN_TO_SONYA)
                            .primary()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(CelebrationEvent::ReturnToSonya))),
                    )
                    .child(
                        Button::new("celebration-open")
                            .label(labels::open(self.number))
                            .outline()
                            .disabled(self.number == BillNumber::Bill01 && !self.hello_world.allows_continue())
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.emit(CelebrationEvent::OpenUnlockedView(this.number));
                            })),
                    ),
            );
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .bg(cx.theme().background)
            .p(px(layout::PAGE_GUTTER))
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().text_color(cx.theme().primary).child(labels::YACH))
                    .child(div().flex_1())
                    .child(
                        Button::new("celebration-dismiss")
                            .icon(IconName::Close)
                            .accessibility_label(labels::DISMISS)
                            .ghost()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(CelebrationEvent::Dismiss))),
                    ),
            )
            .child(
                div()
                    .id("celebration-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div().w_full().flex().justify_center().child(
                            div()
                                .w_full()
                                .max_w(px(1100.0))
                                .flex()
                                .when(stacked, |body| body.flex_col())
                                .items_start()
                                .pt_6()
                                .gap_6()
                                .child(artwork)
                                .child(details),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::HelloWorldStatus;

    #[test]
    fn continue_requires_ready_status() {
        assert!(!HelloWorldStatus::Preparing.allows_continue());
        assert!(!HelloWorldStatus::Failed.allows_continue());
        assert!(HelloWorldStatus::Ready.allows_continue());
    }
}
