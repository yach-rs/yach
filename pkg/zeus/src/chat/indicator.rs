//! Context occupancy and allowance pace in the shared session header.

use gpui::{
    AnyElement, Context, IntoElement as _, ParentElement as _, PathBuilder, Styled as _, canvas, div, point, px,
};
use gpui::{InteractiveElement as _, StatefulInteractiveElement as _};
use gpui_kit::component::ActiveTheme as _;

use super::{page::ChatPage, page_allowance::IndicatorWindow, view_model::ContextUsage};
use crate::components::allowance::{AllowanceBar, pace_colour};
use crate::labels::chat as labels;

/// Render only when the provider has reported context occupancy.
pub(super) fn render_indicator(
    context: Option<ContextUsage>,
    windows: &[IndicatorWindow],
    cx: &mut Context<ChatPage>,
) -> Option<AnyElement> {
    let context = context?;
    let mut accessible = labels::context_usage(context.used, context.size);
    for window in windows {
        accessible.push('\n');
        accessible.push_str(&labels::allowance_detail(
            &window.name,
            window.pace.used,
            window.pace.even_pace_percent(),
            window.pace.reset_ms,
        ));
    }
    let theme = cx.theme();
    let mut ring = div().relative().size(px(20.0));
    if let Some(outer) = windows.get(1) {
        ring = ring.child(
            div()
                .absolute()
                .top(px(4.0))
                .left(px(4.0))
                .size(px(12.0))
                .rounded_full()
                .bg(pace_colour(outer.pace.tone(), cx)),
        );
    }
    if let Some(inner) = windows.first() {
        let (offset, size) = if windows.len() > 1 { (6.5, 7.0) } else { (4.0, 12.0) };
        ring = ring.child(
            div()
                .absolute()
                .top(px(offset))
                .left(px(offset))
                .size(px(size))
                .rounded_full()
                .bg(pace_colour(inner.pace.tone(), cx)),
        );
    }
    let primary = theme.primary;
    let track = theme.border;
    let fraction = context.percent() / 100.0;
    ring = ring.child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let center = bounds.origin + point(px(10.0), px(10.0));
                for (end, colour) in [(1.0, track), (fraction, primary)] {
                    if end <= 0.0 {
                        continue;
                    }
                    let mut path = PathBuilder::stroke(px(4.0));
                    let steps = (64.0 * end).ceil() as usize;
                    for step in 0..=steps {
                        let angle =
                            -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * end * step as f32 / steps as f32;
                        let at = center + point(px(8.0 * angle.cos()), px(8.0 * angle.sin()));
                        if step == 0 {
                            path.move_to(at);
                        } else {
                            path.line_to(at);
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, colour);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    );

    let mut detail = div()
        .absolute()
        .top(px(24.0))
        .right_0()
        .w(px(280.0))
        .p_3()
        .bg(theme.popover)
        .border_1()
        .border_color(theme.border)
        .rounded_md()
        .flex()
        .flex_col()
        .gap_2()
        .child(labels::context_usage(context.used, context.size));
    for window in windows {
        let colour = pace_colour(window.pace.tone(), cx);
        detail = detail.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .border_t_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(window.name.clone())
                        .child(labels::allowance_reset(window.pace.reset_ms)),
                )
                .child(AllowanceBar::new(&window.pace, colour).height(px(6.0)))
                .child(labels::allowance_values(
                    window.pace.used,
                    window.pace.even_pace_percent(),
                )),
        );
    }
    Some(
        div()
            .relative()
            .flex_none()
            .size(px(20.0))
            .child(ring)
            .child(
                div()
                    .id("chat-context-usage")
                    .focusable()
                    .tab_stop(true)
                    .aria_label(accessible)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .opacity(0.0)
                    .hover(|style| style.opacity(1.0))
                    .focus(|style| style.opacity(1.0))
                    .child(detail),
            )
            .into_any_element(),
    )
}
