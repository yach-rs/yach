use agent_client_protocol::v1::schema::{ContentBlock, ToolCallContent};
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    canvas, div, px,
};
use gpui_kit::base::Link;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::ButtonVariants as _,
    scroll::{Scrollbar, ScrollbarMode},
    text::TextView,
};

use gpui_kit::assets::IconName;
use {
    crate::application::theme::mono_text, crate::application::theme::section_heading,
    crate::application::theme::ticket_heading, crate::chat::transcript::LUCIDE_BOT_SVG,
    crate::chat::transcript::element_key, crate::chat::transcript_rows::status_chip,
    crate::chat::transcript_rows::tool_kind_icon, crate::chat::transcript_rows::tool_kind_text,
    crate::chat::transcript_rows::tool_status, crate::chat::view_model::ToolCall,
    crate::chat::view_model::ToolIdentity, crate::chat::view_model::code_block_markdown,
    crate::chat::view_model::pretty_json, crate::components::Button, crate::components::Icon,
    crate::components::rail::rail_section, crate::components::rail::rail_switch, crate::labels::chat as labels,
};

/// A click action on the supplemental panel.
pub(crate) type PanelClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// What a panel's header carries besides its title and close: a back arrow with the open detail's title, which
/// replaces the panel title, and the full-screen toggle with whether the panel is full screen now.
#[derive(Default)]
pub(crate) struct PanelNav {
    pub(crate) back: Option<(SharedString, PanelClick)>,
    pub(crate) full: Option<(bool, PanelClick)>,
    /// The phase the panel shows when it is not the conversation's own phase, drawn after the title.
    pub(crate) scope: Option<AnyElement>,
    /// Who the panel is about, drawn in place of the title (a project's tile and name).
    pub(crate) identity: Option<AnyElement>,
}

pub(super) fn scroll_link(id: &'static str, label: &'static str, cx: &App) -> Link {
    Link::new(id)
        .accessibility_label(label)
        .text_size(px(12.0))
        .text_color(cx.theme().link)
        .cursor_pointer()
        .hover(|style| style.underline())
        .focus_visible(|style| style.underline())
        .child(label)
}

/// A switch between the two sides of a subagent panel.
pub(crate) type SubagentSwitchHandler = Box<dyn Fn(SubagentSide, &mut Window, &mut App) + 'static>;

/// Which side of a subagent the panel shows: the launching tool call, or the subagent's own chat.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubagentSide {
    Tool,
    Chat,
}

/// The Tool | Chat switch shown when the panel is about a subagent.
pub(crate) struct SubagentSwitch {
    pub(crate) agent_name: String,
    pub(crate) description: Option<String>,
    /// The subagent's own model and effort, once its session has been opened.
    pub(crate) model: Option<String>,
    pub(crate) current: SubagentSide,
    pub(crate) on_switch: SubagentSwitchHandler,
}

/// A panel body's own scroll position and keyboard focus, kept across renders.
struct PanelScroll {
    handle: ScrollHandle,
    focus: FocusHandle,
}

/// Page Up/Down and Ctrl+Home/End over a panel body; reports whether the key scrolled it.
fn scroll_by_key(handle: &ScrollHandle, event: &KeyDownEvent, cx: &App) -> bool {
    let mut offset = handle.offset();
    let max = handle.max_offset().y;
    let page = handle.bounds().size.height * 0.9;
    let secondary = event.keystroke.modifiers.secondary(cx);
    offset.y = match event.keystroke.key.as_str() {
        "pagedown" => offset.y - page,
        "pageup" => offset.y + page,
        "end" if secondary => -max,
        "home" if secondary => px(0.0),
        _ => return false,
    }
    .max(-max)
    .min(px(0.0));
    handle.set_offset(offset);
    true
}

/// The one supplemental panel frame: "Tool details" and an X on top, the tool's name, status and ID, the
/// Tool | Chat switch for a subagent, a rule, then a body that scrolls on its own. Both sides of a
/// subagent share everything above the rule.
#[expect(
    clippy::too_many_arguments,
    reason = "The one panel frame takes every part a rail may carry"
)]
pub(crate) fn render_panel(
    title: &'static str,
    nav: PanelNav,
    tool: Option<&ToolCall>,
    switch: Option<SubagentSwitch>,
    on_close: PanelClick,
    body: AnyElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let close = Button::new("chat-panel-close")
        .ghost()
        .small()
        .icon(Icon::new(IconName::Close))
        .tooltip(labels::CLOSE_PANEL)
        .on_click(on_close);
    let mut header = div()
        .flex()
        .flex_col()
        .gap_2()
        .flex_shrink_0()
        .pb(px(12.0))
        .border_b_1()
        .border_color(cx.theme().border);
    // Every panel's header ends with full screen (or its exit) and close.
    let actions = move |full: Option<(bool, PanelClick)>| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .children(full.map(|(expanded, toggle)| {
                let (icon, tip) = if expanded {
                    (IconName::Minimize, labels::CLOSE_FULLSCREEN)
                } else {
                    (IconName::Maximize, labels::VIEW_FULL_SCREEN)
                };
                Button::new("chat-panel-expand")
                    .ghost()
                    .small()
                    .icon(Icon::new(icon))
                    .tooltip(tip)
                    .accessibility_label(tip)
                    .on_click(toggle)
            }))
            .child(close)
    };
    match (&switch, tool) {
        // A subagent leads with who was delegated to and what for; the launching call is one quiet line.
        (Some(switch), Some(tool)) => {
            header = header.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(Icon::default().data(LUCIDE_BOT_SVG).text_color(muted))
                            .child(ticket_heading(switch.agent_name.clone())),
                    )
                    .child(actions(nav.full)),
            );
            if let Some(description) = &switch.description {
                header = header.child(div().text_size(px(13.0)).child(description.clone()));
            }
            if let Some(model) = &switch.model {
                header = header.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(model.clone()),
                );
            }
            header = header.child(tool_meta_line(tool, cx));
        }
        _ => {
            let lead = match nav.back {
                Some((detail, on_back)) => div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .child(
                        Button::new("chat-panel-back")
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::ArrowLeft))
                            .tooltip(labels::RAIL_BACK)
                            .accessibility_label(labels::RAIL_BACK)
                            .on_click(on_back),
                    )
                    .child(div().min_w_0().truncate().child(section_heading(detail))),
                None => div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .child(nav.identity.unwrap_or_else(|| section_heading(title).into_any_element())),
            }
            .gap_2()
            .children(nav.scope.map(|scope| div().flex_none().child(scope)));
            header = header.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(lead)
                    .child(actions(nav.full)),
            );
            if let Some(tool) = tool {
                header = tool_identity_lines(header, tool, cx);
            }
        }
    }
    if let Some(switch) = switch {
        let on_switch = switch.on_switch;
        let current = match switch.current {
            SubagentSide::Chat => 0,
            SubagentSide::Tool => 1,
        };
        header = header.child(rail_switch(
            "chat-panel-side",
            &[labels::PANEL_CHAT, labels::PANEL_TOOL],
            current,
            move |index, window, app| {
                let side = if index == 0 {
                    SubagentSide::Chat
                } else {
                    SubagentSide::Tool
                };
                on_switch(side, window, app);
            },
        ));
    }
    div()
        .id(title)
        .flex()
        .flex_col()
        .gap_2()
        .size_full()
        .min_h_0()
        .child(header)
        .child(scroll_panel(title, body, window, cx))
        .into_any_element()
}

/// Owns scrolling for supplemental content, including panels that supply their own header.
pub(super) fn scroll_panel(id: &'static str, body: AnyElement, window: &mut Window, cx: &mut App) -> AnyElement {
    let scroll = window.use_keyed_state(ElementId::Name(id.into()), cx, |_, cx| PanelScroll {
        handle: ScrollHandle::new(),
        focus: cx.focus_handle().tab_stop(true),
    });
    let scroll = scroll.read(cx);
    let (handle, focus) = (scroll.handle.clone(), scroll.focus.clone());
    let click_focus = focus.clone();
    let keys = handle.clone();
    div()
        .id(id)
        .track_focus(&focus)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .on_key_down(move |event, window, cx| {
            if scroll_by_key(&keys, event, cx) {
                window.refresh();
                cx.stop_propagation();
            }
        })
        .child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(
                    div()
                        .id("chat-panel-viewport")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&handle)
                        .pr(Scrollbar::width())
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            if !click_focus.contains_focused(window, cx) {
                                window.focus(&click_focus, cx);
                            }
                        })
                        .child(body),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&handle).mode(ScrollbarMode::Always)),
                ),
        )
        .child(panel_scroll_footer(handle, focus, cx))
        .into_any_element()
}

fn scroll_edges(handle: &ScrollHandle) -> (bool, bool) {
    let max = handle.max_offset().y;
    let position = (-handle.offset().y).clamp(px(0.0), max);
    (position > px(0.0), position < max)
}

fn panel_scroll_footer(handle: ScrollHandle, focus: FocusHandle, cx: &App) -> impl IntoElement {
    let edges = scroll_edges(&handle);
    let measured = handle.clone();
    let measure = canvas(
        move |_, window, cx| {
            if scroll_edges(&measured) != edges {
                let view = window.current_view();
                cx.defer(move |cx| cx.notify(view));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .w_0()
    .h_0();

    let mut footer = div()
        .relative()
        .flex()
        .flex_shrink_0()
        .h(px(22.0))
        .items_end()
        .justify_end()
        .gap_3()
        .child(measure);
    for (visible, bottom, id, label) in [
        (edges.0, false, "rail-scroll-top", labels::SCROLL_TO_TOP),
        (edges.1, true, "rail-scroll-bottom", labels::SCROLL_TO_BOTTOM),
    ] {
        if visible {
            let handle = handle.clone();
            let focus = focus.clone();
            footer = footer.child(scroll_link(id, label, cx).on_activate(move |_, window, cx| {
                let mut offset = handle.offset();
                offset.y = if bottom { -handle.max_offset().y } else { px(0.0) };
                handle.set_offset(offset);
                window.focus(&focus, cx);
                window.refresh();
            }));
        }
    }
    footer
}

/// A nested tool's details share the parent panel viewport.
pub(super) fn render_nested_tool(
    tool: &ToolCall,
    identity: &ToolIdentity,
    on_close: PanelClick,
    cx: &App,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .justify_between()
                .child(labels::TOOL_DETAILS)
                .child(
                    Button::new("chat-nested-tool-close")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::Close))
                        .tooltip(labels::CLOSE_PANEL)
                        .on_click(on_close),
                ),
        )
        .child(tool_meta_line(tool, cx))
        .child(render_tool_details(tool, identity, cx))
        .into_any_element()
}

/// The launching call on one muted line: name, kind, status and ID.
fn tool_meta_line(tool: &ToolCall, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let title = tool.title.as_deref().unwrap_or(labels::UNKNOWN_TOOL_TITLE);
    let (tone, word) = tool_status(tool.status);
    let separator = || div().child(labels::META_SEPARATOR);
    let mut line = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .text_size(px(12.0))
        .text_color(muted)
        .child(mono_text(title.to_owned()));
    if let Some(kind) = tool
        .kind
        .and_then(tool_kind_text)
        .filter(|kind| kind != title)
    {
        line = line.child(separator()).child(kind);
    }
    line = line
        .child(separator())
        .child(status_chip(tone, word, "tool-rail-status".to_owned(), None, cx));
    if let Some(id) = &tool.id {
        line = line
            .child(separator())
            .child(labels::TOOL_ID)
            .child(div().min_w_0().truncate().child(mono_text(id.clone())));
    }
    line
}

/// A tool's name with its kind icon, its kind and status, then its ID.
fn tool_identity_lines(mut header: Div, tool: &ToolCall, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let title = tool.title.as_deref().unwrap_or(labels::UNKNOWN_TOOL_TITLE);
    let (tone, word) = tool_status(tool.status);
    let name = div()
        .flex()
        .items_start()
        .gap_2()
        .child(
            div()
                .pt(px(2.0))
                .child(tool_kind_icon(tool.kind).small().text_color(muted)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.0))
                .child(mono_text(title.to_owned())),
        );
    let mut facts = div().flex().items_center().gap_3().text_size(px(12.0));
    if let Some(kind) = tool
        .kind
        .and_then(tool_kind_text)
        .filter(|kind| kind != title)
    {
        facts = facts.child(div().text_color(muted).child(kind));
    }
    facts = facts.child(status_chip(tone, word, "tool-rail-status".to_owned(), None, cx));
    header = header.child(name).child(facts);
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
    header
}

/// A tool's reported data — input, output, locations and content — in the panel viewport.
pub(crate) fn render_tool_details(tool: &ToolCall, identity: &ToolIdentity, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let section = |label: &'static str| rail_section(label, cx);
    let mut rail: Div = div().flex().flex_col().gap_2();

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
                    .child(mono_text(location.path.to_string_lossy().into_owned())),
            );
            if let Some(line) = location.line {
                rail = rail.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(labels::tool_line(u64::from(line))),
                );
            }
        }
    }
    for (index, content) in tool.content.iter().enumerate() {
        rail = match content {
            ToolCallContent::Content(block) if matches!(&block.content, ContentBlock::Text(_)) => {
                let ContentBlock::Text(text) = &block.content else {
                    unreachable!()
                };
                rail.child(section(labels::TOOL_CONTENT))
                    .child(TextView::markdown(
                        content_id("tool-content", identity, index),
                        code_block_markdown(Some("text"), &text.text),
                    ))
            }
            ToolCallContent::Diff(diff) => {
                rail = rail.child(diff.path.to_string_lossy().into_owned());
                if let Some(text) = &diff.old_text {
                    rail = rail
                        .child(section(labels::DIFF_OLD))
                        .child(TextView::markdown(
                            content_id("tool-diff-old", identity, index),
                            code_block_markdown(Some("diff"), text),
                        ));
                }
                rail = rail
                    .child(section(labels::DIFF_NEW))
                    .child(TextView::markdown(
                        content_id("tool-diff-new", identity, index),
                        code_block_markdown(Some("diff"), &diff.new_text),
                    ));
                rail
            }
            ToolCallContent::Terminal(terminal) => rail
                .child(section(labels::TERMINAL_REFERENCE))
                .child(mono_text(terminal.terminal_id.to_string())),
            other => {
                if let Ok(text) = serde_json::to_string_pretty(other) {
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
    rail.w_full().min_w_0().into_any_element()
}

fn content_id(prefix: &str, identity: &ToolIdentity, index: usize) -> String {
    element_key(prefix, &identity.turn, identity.part_index.saturating_add(index))
}
