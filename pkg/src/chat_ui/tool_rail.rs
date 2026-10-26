use gpui::{AnyElement, IntoElement, ParentElement as _, Styled as _, div};
use gpui_kit::component::text::TextView;

use crate::{
    application_ui::labels::chat as labels,
    chat_ui::{
        transcript::element_key,
        view_model::{ToolCall, ToolContent, ToolIdentity, code_block_markdown, pretty_json},
    },
};

pub(crate) fn render_tool_rail(tool: &ToolCall, identity: &ToolIdentity) -> AnyElement {
    let mut rail = div()
        .flex()
        .flex_col()
        .gap_2()
        .w(gpui::rems(20.0))
        .child(labels::TOOL_DETAILS);
    if let Some(title) = &tool.title {
        rail = rail.child(title.clone());
    }
    if let Some(kind) = &tool.kind {
        rail = rail.child(kind.clone());
    }
    if let Some(status) = &tool.status {
        rail = rail.child(status.clone());
    }
    if let Some(id) = &tool.id {
        rail = rail.child(labels::tool_reported_id(id));
    }

    if let Some(input) = tool.input.as_ref().and_then(pretty_json) {
        rail = rail.child(labels::TOOL_INPUT).child(TextView::markdown(
            element_key("tool-input", &identity.turn, identity.part_index),
            code_block_markdown(Some("json"), &input),
        ));
    }
    if let Some(output) = tool.output.as_ref().and_then(pretty_json) {
        rail = rail.child(labels::TOOL_OUTPUT).child(TextView::markdown(
            element_key("tool-output", &identity.turn, identity.part_index),
            code_block_markdown(Some("json"), &output),
        ));
    }
    if !tool.locations.is_empty() {
        rail = rail.child(labels::TOOL_LOCATION);
        for location in &tool.locations {
            rail = rail.child(location.path.clone());
            if let Some(line) = location.line {
                rail = rail.child(labels::tool_line(line));
            }
        }
    }
    for (index, content) in tool.content.iter().enumerate() {
        rail = match content {
            ToolContent::Text(text) => rail.child(labels::TOOL_CONTENT).child(TextView::markdown(
                content_id("tool-content", identity, index),
                code_block_markdown(Some("text"), text),
            )),
            ToolContent::Diff {
                path,
                old_text,
                new_text,
            } => {
                if let Some(path) = path {
                    rail = rail.child(path.clone());
                }
                if let Some(text) = old_text {
                    rail = rail.child(labels::DIFF_OLD).child(TextView::markdown(
                        content_id("tool-diff-old", identity, index),
                        code_block_markdown(Some("diff"), text),
                    ));
                }
                if let Some(text) = new_text {
                    rail = rail.child(labels::DIFF_NEW).child(TextView::markdown(
                        content_id("tool-diff-new", identity, index),
                        code_block_markdown(Some("diff"), text),
                    ));
                }
                rail
            }
            ToolContent::TerminalReference(id) => rail.child(labels::TERMINAL_REFERENCE).child(id.clone()),
            ToolContent::Uninterpreted(value) => {
                if let Some(text) = pretty_json(value) {
                    rail.child(TextView::markdown(
                        content_id("tool-content-json", identity, index),
                        code_block_markdown(Some("json"), &text),
                    ))
                } else {
                    rail.child(labels::TOOL_CONTENT_UNAVAILABLE)
                }
            }
        };
    }
    if !tool.errors.is_empty() {
        rail = rail.child(labels::TOOL_ERRORS);
        for error in &tool.errors {
            rail = rail.child(error.clone());
        }
    }
    rail.into_any_element()
}

fn content_id(prefix: &str, identity: &ToolIdentity, index: usize) -> String {
    element_key(prefix, &identity.turn, identity.part_index.saturating_add(index))
}
