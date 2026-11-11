use gpui::{IntoElement, ParentElement as _, Styled as _, div};
use gpui_kit::component::ActiveTheme as _;

use crate::application_ui::labels::canvas as labels;
use crate::project::canvas::CanvasError;

/// Keep the original script identity and optional source position visible.
pub(super) fn render_error(error: &CanvasError, cx: &gpui::App) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_color(cx.theme().danger)
                .child(labels::SCRIPT_ERROR),
        )
        .child(field(labels::SCRIPT, error.script.clone(), cx))
        .child(field(labels::LINE, labels::position(error.line), cx))
        .child(field(labels::COLUMN, labels::position(error.column), cx))
        .child(field(labels::REASON, error.reason.to_string(), cx))
}

fn field(label: &'static str, value: String, cx: &gpui::App) -> impl IntoElement + use<> {
    div()
        .flex()
        .gap_2()
        .child(div().text_color(cx.theme().muted_foreground).child(label))
        .child(value)
}
