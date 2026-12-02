use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, App, IntoElement, ParentElement as _, Pixels, RenderOnce, Styled as _, Window, div,
    svg,
};
use gpui_kit::component::ActiveTheme as _;

/// The Yach yak mark; views tint it through the theme.
pub(crate) const YACH_MARK: &[u8] = include_bytes!("../../../content/logos/yach_mark_dark.svg");

/// The application-level spinner: the yak mark filling bottom-to-top with real step progress.
#[derive(IntoElement)]
pub(crate) struct AppSpinner {
    size: Pixels,
    progress: f32,
    indeterminate: bool,
}

impl AppSpinner {
    /// `progress` is the completed share of the wait, from 0 to 1.
    pub(crate) fn new(size: Pixels, progress: f32) -> Self {
        Self {
            size,
            progress: progress.clamp(0.0, 1.0),
            indeterminate: false,
        }
    }

    /// Loops the fill for a wait without a measurable duration.
    pub(crate) fn indeterminate(size: Pixels, reduce_motion: bool) -> Self {
        Self {
            size,
            progress: 0.5,
            indeterminate: !reduce_motion,
        }
    }
}

impl RenderOnce for AppSpinner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let size = self.size;
        let mark = |color| {
            svg()
                .data(YACH_MARK)
                .absolute()
                .bottom_0()
                .left_0()
                .size(size)
                .text_color(color)
        };
        let fill = div()
            .absolute()
            .bottom_0()
            .left_0()
            .w(size)
            .h(size * self.progress)
            .overflow_hidden()
            .child(mark(theme.cyan));
        let fill = if self.indeterminate {
            fill.with_animation(
                "yak-indeterminate-fill",
                Animation::new(Duration::from_secs(2))
                    .repeat()
                    .with_max_fps(30.0),
                move |fill, progress| fill.h(size * (1.0 - (2.0 * progress - 1.0).abs())),
            )
            .into_any_element()
        } else {
            fill.into_any_element()
        };
        div()
            .relative()
            .flex_none()
            .size(size)
            .child(mark(theme.secondary))
            .child(fill)
    }
}
