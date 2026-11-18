use gpui::{
    AnyElement, App, ClickEvent, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _, text::TextView};

use crate::{
    application_ui::{
        components::{Button, Icon},
        labels::chat as labels,
        theme::mono_text,
    },
    chat_ui::{
        transcript::{element_key, status_chip, tool_kind_icon, tool_status},
        view_model::{ToolCall, ToolContent, ToolIdentity, code_block_markdown, pretty_json},
    },
};
use gpui_kit::assets::IconName;

/// The selected tool's details: a header with its name, kind, status and ID, then its reported data.
pub(crate) fn render_tool_rail(
    tool: &ToolCall,
    identity: &ToolIdentity,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let section = |label: &'static str| {
        div()
            .pt(px(8.0))
            .text_size(px(12.0))
            .text_color(muted)
            .child(label)
    };
    let title = tool.title.as_deref().unwrap_or(labels::UNKNOWN_TOOL_TITLE);
    let (tone, word) = tool_status(tool.status.as_deref());
    let heading = div()
        .flex()
        .items_center()
        .justify_between()
        .child(div().text_size(px(16.0)).child(labels::TOOL_DETAILS))
        .child(
            Button::new("chat-tool-rail-close")
                .ghost()
                .small()
                .icon(Icon::new(IconName::Close))
                .tooltip(labels::CLOSE_TOOL_DETAILS)
                .on_click(on_close),
        );
    let name = div()
        .flex()
        .items_start()
        .gap_2()
        .child(
            div().pt(px(2.0)).child(
                tool_kind_icon(tool.kind.as_deref())
                    .small()
                    .text_color(muted),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.0))
                .child(mono_text(title.to_owned())),
        );
    let mut facts = div().flex().items_center().gap_3().text_size(px(12.0));
    if let Some(kind) = tool.kind.as_deref().filter(|kind| *kind != title) {
        facts = facts.child(div().text_color(muted).child(kind.to_owned()));
    }
    facts = facts.child(status_chip(tone, word, cx));
    let mut header = div()
        .flex()
        .flex_col()
        .gap_2()
        .pb(px(12.0))
        .border_b_1()
        .border_color(border)
        .child(heading)
        .child(name)
        .child(facts);
    if let Some(id) = &tool.id {
        header = header.child(
            div()
                .flex()
                .gap_2()
                .text_size(px(12.0))
                .text_color(muted)
                .child(labels::TOOL_ID)
                .child(div().min_w_0().truncate().child(mono_text(id.clone()))),
        );
    }
    let mut rail: Div = div().flex().flex_col().gap_2().child(header);

    if let Some(input) = tool.input.as_ref().and_then(pretty_json) {
        rail = rail
            .child(section(labels::TOOL_INPUT))
            .child(TextView::markdown(
                element_key("tool-input", &identity.turn, identity.part_index),
                code_block_markdown(Some("json"), &input),
            ));
    }
    if let Some(output) = tool.output.as_ref().and_then(pretty_json) {
        rail = rail
            .child(section(labels::TOOL_OUTPUT))
            .child(TextView::markdown(
                element_key("tool-output", &identity.turn, identity.part_index),
                code_block_markdown(Some("json"), &output),
            ));
    }
    if !tool.locations.is_empty() {
        rail = rail.child(section(labels::TOOL_LOCATION));
        for location in &tool.locations {
            rail = rail.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.0))
                    .child(mono_text(location.path.clone())),
            );
            if let Some(line) = location.line {
                rail = rail.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(labels::tool_line(line)),
                );
            }
        }
    }
    for (index, content) in tool.content.iter().enumerate() {
        rail = match content {
            ToolContent::Text(text) => rail
                .child(section(labels::TOOL_CONTENT))
                .child(TextView::markdown(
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
                    rail = rail
                        .child(section(labels::DIFF_OLD))
                        .child(TextView::markdown(
                            content_id("tool-diff-old", identity, index),
                            code_block_markdown(Some("diff"), text),
                        ));
                }
                if let Some(text) = new_text {
                    rail = rail
                        .child(section(labels::DIFF_NEW))
                        .child(TextView::markdown(
                            content_id("tool-diff-new", identity, index),
                            code_block_markdown(Some("diff"), text),
                        ));
                }
                rail
            }
            ToolContent::TerminalReference(id) => rail
                .child(section(labels::TERMINAL_REFERENCE))
                .child(mono_text(id.clone())),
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
        rail = rail.child(section(labels::TOOL_ERRORS));
        for error in &tool.errors {
            rail = rail.child(error.clone());
        }
    }
    // Its own column beside the transcript, scrolling independently and never past the chat body.
    div()
        .id("chat-tool-rail")
        .flex_shrink_0()
        .w(gpui::rems(20.0))
        .h_full()
        .min_h_0()
        .overflow_y_scroll()
        .child(rail)
        .into_any_element()
}

fn content_id(prefix: &str, identity: &ToolIdentity, index: usize) -> String {
    element_key(prefix, &identity.turn, identity.part_index.saturating_add(index))
}
