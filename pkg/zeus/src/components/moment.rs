//! The two full-area moments shared by the launch splash and Chat's Approve: the filling yak with its
//! ruled step strip, and Bill's celebration.

use std::path::PathBuf;

use gpui::{
    AnyElement, App, Div, IntoElement, ObjectFit, ParentElement as _, Pixels, SharedString, Styled as _,
    StyledImage as _, div, img, px,
};
use gpui_kit::component::ActiveTheme as _;

use crate::application::theme::page_heading;
use crate::components::AppSpinner;

/// Where one step of a wait stands.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepState {
    Done,
    Current,
    Upcoming,
    Failed,
}

/// Why a wait stopped: a danger line, the reason in plain words, and the one way out.
pub(crate) struct StepFailure {
    pub(crate) what: SharedString,
    pub(crate) why: SharedString,
    pub(crate) action: AnyElement,
}

/// Selects whether the yak shows progress or indicates an open-ended wait.
pub(crate) enum StepSpinner {
    Progress(Pixels),
    Waiting { size: Pixels, reduce_motion: bool },
}

/// The filling yak, title and status centred above the ruled step strip.
pub(crate) fn step_screen(
    spinner: StepSpinner,
    title: SharedString,
    line: AnyElement,
    failure: Option<StepFailure>,
    steps: &[(SharedString, StepState)],
    cx: &App,
) -> Div {
    let done = steps
        .iter()
        .filter(|(_, state)| *state == StepState::Done)
        .count();
    let progress = if steps.is_empty() {
        0.0
    } else {
        done as f32 / steps.len() as f32
    };
    let theme = cx.theme();
    let (border, foreground, muted, passed, active, danger) = (
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.green,
        theme.cyan,
        theme.danger,
    );
    let line = match failure {
        Some(failure) => div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.0))
            .child(div().text_color(danger).child(failure.what))
            .child(div().text_color(muted).child(failure.why))
            .child(failure.action)
            .into_any_element(),
        None => line,
    };
    let body = div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(28.0))
        .child(match spinner {
            StepSpinner::Progress(size) => AppSpinner::new(size, progress),
            StepSpinner::Waiting { size, reduce_motion } => AppSpinner::indeterminate(size, reduce_motion),
        })
        .child(page_heading(title))
        .child(line);
    let strip = div()
        .h(px(40.0))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(20.0))
        .border_t_1()
        .border_color(border)
        .text_xs()
        .children(steps.iter().map(|(label, state)| {
            let dot = div().size(px(8.0)).rounded_full();
            let dot = match state {
                StepState::Done => dot.bg(passed),
                StepState::Current => dot.bg(active),
                StepState::Failed => dot.bg(danger),
                StepState::Upcoming => dot.border_1().border_color(muted),
            };
            let shown = matches!(state, StepState::Current | StepState::Failed);
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_color(if shown { foreground } else { muted })
                .child(dot)
                .child(label.clone())
        }));
    div().flex().flex_col().child(body).child(strip)
}

/// Bill centred in the area, the title and one quiet line beneath him, then the actions.
pub(crate) fn bill_moment(
    art: PathBuf,
    title: SharedString,
    line: Option<SharedString>,
    actions: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (border, inset, muted) = (theme.border, theme.muted, theme.muted_foreground);
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .p(px(28.0))
        .child(
            // A square frame the art fills, sized to the area's height and never wider than it is tall.
            div()
                .flex_none()
                .h(gpui::relative(0.62))
                .max_h(px(380.0))
                .aspect_square()
                .mb(px(14.0))
                .border_1()
                .border_color(border)
                .bg(inset)
                .child(img(art).size_full().object_fit(ObjectFit::Contain)),
        )
        .child(page_heading(title))
        .children(line.map(|line| div().text_size(px(13.0)).text_color(muted).child(line)))
        .child(div().mt(px(14.0)).flex().gap(px(10.0)).children(actions))
}
