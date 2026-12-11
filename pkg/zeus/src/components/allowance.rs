//! Shared allowance bar presentation.

#[expect(clippy::disallowed_types, reason = "Semantic chart colors are supplied for painting")]
use gpui::Hsla;
use gpui::{App, IntoElement, ParentElement as _, Pixels, RenderOnce, Styled as _, Window, div, px, relative};
use gpui_kit::component::ActiveTheme as _;
use hades::utils::allowance::{Pace, PaceTone, WindowEntry, WindowSlot};

use crate::labels::reports as labels;

/// A solid usage bar with an even-pace tick.
#[derive(IntoElement)]
#[expect(
    clippy::disallowed_types,
    reason = "Stores the semantic chart color supplied for painting"
)]
pub(crate) struct AllowanceBar {
    pace: Pace,
    colour: Hsla,
    height: Pixels,
    track_start: f32,
}

impl AllowanceBar {
    #[expect(
        clippy::disallowed_types,
        reason = "Accepts the semantic chart color supplied for painting"
    )]
    pub(crate) fn new(pace: &Pace, colour: Hsla) -> Self {
        Self {
            pace: *pace,
            colour,
            height: px(14.0),
            track_start: 0.0,
        }
    }

    pub(crate) fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }

    /// Hide the neutral track before this fraction, without moving the fill or tick.
    pub(crate) fn track_start(mut self, fraction: f32) -> Self {
        self.track_start = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self
    }
}

impl RenderOnce for AllowanceBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .relative()
            .w_full()
            .h(self.height)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(self.track_start))
                    .w(relative(1.0 - self.track_start))
                    .h_full()
                    .rounded_full()
                    .bg(cx.theme().border),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(relative((self.pace.used / 100.0).clamp(0.0, 1.0) as f32))
                    .h_full()
                    .rounded_full()
                    .bg(self.colour),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(self.pace.elapsed.clamp(0.0, 1.0) as f32))
                    .w(px(2.0))
                    .h_full()
                    .bg(cx.theme().foreground),
            )
    }
}

/// Map pace semantics to the existing chart colours.
#[expect(
    clippy::disallowed_types,
    reason = "Maps allowance pace to existing semantic chart colors for painting"
)]
pub(crate) fn pace_colour(tone: PaceTone, cx: &App) -> Hsla {
    match tone {
        PaceTone::Success => cx.theme().success,
        PaceTone::Warning => cx.theme().warning,
        PaceTone::Cold => cx.theme().blue,
    }
}

/// Display the provider's window title or kind using report labels.
pub(crate) fn window_display_name(entry: &WindowEntry<'_>) -> String {
    if let Some(title) = entry.title {
        return title.to_owned();
    }
    if entry.slot != WindowSlot::Extra
        && let Some(kind) = entry.kind
    {
        return labels::window_name(kind);
    }
    match entry.slot {
        WindowSlot::Primary => labels::WINDOW_PRIMARY,
        WindowSlot::Secondary => labels::WINDOW_SECONDARY,
        WindowSlot::Tertiary => labels::WINDOW_TERTIARY,
        WindowSlot::Extra => labels::WINDOW_EXTRA,
    }
    .to_owned()
}
