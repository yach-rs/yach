use gpui::{App, IntoElement, ParentElement as _, Pixels, RenderOnce, Styled as _, Window, div, svg};
use gpui_kit::component::ActiveTheme as _;

/// The Yach yak mark; views tint it through the theme.
pub(crate) const YACH_MARK: &[u8] = include_bytes!("../../../content/logos/yach_mark_dark.svg");

/// The application-level spinner: the yak mark filling bottom-to-top with real step progress.
#[derive(IntoElement)]
pub(crate) struct AppSpinner {
    size: Pixels,
    progress: f32,
}

impl AppSpinner {
    /// `progress` is the completed share of the wait, from 0 to 1.
    pub(crate) fn new(size: Pixels, progress: f32) -> Self {
        Self {
            size,
            progress: progress.clamp(0.0, 1.0),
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
        div()
            .relative()
            .flex_none()
            .size(size)
            .child(mark(theme.secondary))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w(size)
                    .h(size * self.progress)
                    .overflow_hidden()
                    .child(mark(theme.cyan)),
            )
    }
}
