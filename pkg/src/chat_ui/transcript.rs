use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

use corv::{DiscussError, DiscussSessionId};
use gpui::{
    AnyElement, App, ImageSource, InteractiveElement as _, IntoElement, ParentElement as _, SharedUri,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::base::text::TextView;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::text::{
    InlineElement, MarkdownNode, MarkdownParseContext, MarkdownPlugin, TableData, markdown_ast,
};

use crate::{
    application_runtime::AssistantReadingSettings,
    application_ui::{
        TypographyPairing,
        components::{Button, Icon},
        labels::chat as labels,
    },
    chat_ui::fullscreen::{SafeImageAsset, safe_image_asset},
    chat_ui::view_model::{
        BoundaryReason, DispatchProjection, MessagePart, Speaker, ToolCall, ToolIdentity, TranscriptItem,
        TranscriptProjection, Turn, TurnIdentity, TurnLifecycle, assistant_markdown, code_block_markdown,
        image_data_url, is_safe_image_source, pretty_json, table_markdown,
    },
};

// Phosphor Icons 2.1.1: assets/regular/brain.svg.
const PHOSPHOR_BRAIN_SVG: &[u8] = br##"<!--
MIT License

Copyright (c) 2023 Phosphor Icons

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
-->
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M248,124a56.11,56.11,0,0,0-32-50.61V72a48,48,0,0,0-88-26.49A48,48,0,0,0,40,72v1.39a56,56,0,0,0,0,101.2V176a48,48,0,0,0,88,26.49A48,48,0,0,0,216,176v-1.41A56.09,56.09,0,0,0,248,124ZM88,208a32,32,0,0,1-31.81-28.56A55.87,55.87,0,0,0,64,180h8a8,8,0,0,0,0-16H64A40,40,0,0,1,50.67,86.27,8,8,0,0,0,56,78.73V72a32,32,0,0,1,64,0v68.26A47.8,47.8,0,0,0,88,128a8,8,0,0,0,0,16,32,32,0,0,1,0,64Zm104-44h-8a8,8,0,0,0,0,16h8a55.87,55.87,0,0,0,7.81-.56A32,32,0,1,1,168,144a8,8,0,0,0,0-16,47.8,47.8,0,0,0-32,12.26V72a32,32,0,0,1,64,0v6.73a8,8,0,0,0,5.33,7.54A40,40,0,0,1,192,164Zm16-52a8,8,0,0,1-8,8h-4a36,36,0,0,1-36-36V80a8,8,0,0,1,16,0v4a20,20,0,0,0,20,20h4A8,8,0,0,1,208,112ZM60,120H56a8,8,0,0,1,0-16h4A20,20,0,0,0,80,84V80a8,8,0,0,1,16,0v4A36,36,0,0,1,60,120Z"/></svg>"##;

pub(crate) enum HistoryLoad {
    Loading,
    Failed(Arc<DiscussError>),
    Ready { turn_count: usize, bounded_window: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TranscriptExpansion {
    Table {
        session: DiscussSessionId,
        data: TableData,
    },
    Image {
        session: DiscussSessionId,
        source: String,
        alt: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TranscriptAction {
    ToggleTools(TurnIdentity),
    ToggleThoughts(TurnIdentity),
    ToggleTool(ToolIdentity),
    SelectTool(ToolIdentity),
}

pub(crate) enum TranscriptUiAction {
    Action(TranscriptAction),
    Expand(TranscriptExpansion),
    RetryHistory(DiscussSessionId),
}

pub(crate) type TranscriptUiHandler = Arc<dyn Fn(TranscriptUiAction, &mut App) + Send + Sync>;

type TranscriptExpansionHandler = Arc<dyn Fn(TranscriptExpansion, &mut App) + Send + Sync>;

#[derive(Default)]
pub(crate) struct TranscriptControls {
    hidden_tools: HashSet<TurnIdentity>,
    visible_thoughts: HashSet<TurnIdentity>,
    expanded_tools: HashSet<ToolIdentity>,
    selected_tool: Option<ToolIdentity>,
}

impl TranscriptControls {
    pub(crate) fn toggle_tools(&mut self, identity: TurnIdentity) {
        if !self.hidden_tools.remove(&identity) {
            self.hidden_tools.insert(identity);
        }
    }

    pub(crate) fn toggle_thoughts(&mut self, identity: TurnIdentity) {
        if !self.visible_thoughts.remove(&identity) {
            self.visible_thoughts.insert(identity);
        }
    }

    pub(crate) fn toggle_tool(&mut self, identity: ToolIdentity) {
        if !self.expanded_tools.remove(&identity) {
            self.expanded_tools.insert(identity.clone());
        }
        self.selected_tool = Some(identity);
    }

    pub(crate) fn select_tool(&mut self, identity: ToolIdentity) {
        self.selected_tool = Some(identity);
    }
    pub(crate) fn selected_tool(&self) -> Option<&ToolIdentity> {
        self.selected_tool.as_ref()
    }

    pub(crate) fn retain_projection(&mut self, items: &VecDeque<TranscriptItem>) {
        let mut turns = HashSet::new();
        let mut tools = HashSet::new();
        for item in items {
            let TranscriptItem::Turn(turn) = item else {
                continue;
            };
            turns.insert(turn.identity.clone());
            for (part_index, part) in turn.parts.iter().enumerate() {
                if matches!(part, MessagePart::ToolCall(_)) {
                    tools.insert(ToolIdentity {
                        turn: turn.identity.clone(),
                        part_index,
                    });
                }
            }
        }
        self.hidden_tools
            .retain(|identity| turns.contains(identity));
        self.visible_thoughts
            .retain(|identity| turns.contains(identity));
        self.expanded_tools
            .retain(|identity| tools.contains(identity));
        if self
            .selected_tool
            .as_ref()
            .is_some_and(|identity| !tools.contains(identity))
        {
            self.selected_tool = None;
        }
    }

    fn tools_visible(&self, identity: &TurnIdentity, active: bool) -> bool {
        active || !self.hidden_tools.contains(identity)
    }

    fn thoughts_visible(&self, identity: &TurnIdentity, active: bool) -> bool {
        active || self.visible_thoughts.contains(identity)
    }

    fn tool_expanded(&self, identity: &ToolIdentity) -> bool {
        self.expanded_tools.contains(identity)
    }
}

pub(crate) fn render_transcript(
    items: &VecDeque<TranscriptItem>,
    controls: &TranscriptControls,
    on_action: &TranscriptUiHandler,
    settings: &AssistantReadingSettings,
) -> AnyElement {
    let mut transcript = div().flex().flex_col().gap_3().w_full();
    for item in items {
        transcript = match item {
            TranscriptItem::Turn(turn) => transcript.child(render_turn(turn, controls, on_action, settings)),
            TranscriptItem::Boundary(reason) => transcript.child(render_boundary(reason)),
            TranscriptItem::Metadata(projection) => transcript.children(render_metadata(projection)),
        };
    }
    transcript.into_any_element()
}

pub(crate) fn render_history(
    id: DiscussSessionId,
    history: Option<&HistoryLoad>,
    projection: Option<&TranscriptProjection>,
    controls: Option<&TranscriptControls>,
    on_action: &TranscriptUiHandler,
    settings: &AssistantReadingSettings,
) -> AnyElement {
    let mut view = div()
        .id("chat-saved-history")
        .aria_label(labels::SAVED_HISTORY)
        .flex()
        .flex_col()
        .gap_2()
        .flex_1()
        .overflow_y_scroll()
        .child(labels::SAVED_HISTORY);
    match history {
        Some(HistoryLoad::Loading) => view = view.child(labels::HISTORY_LOADING),
        Some(HistoryLoad::Failed(error)) => {
            view = view
                .child(labels::HISTORY_FAILED)
                .child(error.to_string())
                .child(
                    Button::new("chat-history-retry")
                        .label(labels::RETRY_HISTORY)
                        .on_click({
                            let on_action = Arc::clone(on_action);
                            move |_, _, app| on_action(TranscriptUiAction::RetryHistory(id), app)
                        }),
                )
        }
        Some(HistoryLoad::Ready {
            turn_count,
            bounded_window,
        }) => {
            if *bounded_window {
                view = view.child(labels::SAVED_HISTORY_LIMIT);
            }
            if *turn_count == 0
                && projection.is_none_or(|history| {
                    !history
                        .items()
                        .iter()
                        .any(|item| matches!(item, TranscriptItem::Turn(_)))
                })
            {
                view = view.child(labels::NO_SAVED_TURNS);
            }
        }
        None => view = view.child(labels::HISTORY_NOT_LOADED),
    }
    let empty = TranscriptControls::default();
    if let Some(projection) = projection
        && !projection.items().is_empty()
    {
        view = view.child(render_transcript(
            projection.items(),
            controls.unwrap_or(&empty),
            on_action,
            settings,
        ));
    }
    view.into_any_element()
}

fn render_turn(
    turn: &Turn,
    controls: &TranscriptControls,
    on_action: &TranscriptUiHandler,
    settings: &AssistantReadingSettings,
) -> impl IntoElement {
    let active = turn.lifecycle == TurnLifecycle::Streaming;
    let speaker = turn
        .persisted_role
        .as_deref()
        .map(labels::saved_turn_role)
        .unwrap_or(match turn.speaker {
            Speaker::User => labels::saved_turn_role("user"),
            Speaker::Assistant => labels::saved_turn_role("assistant"),
            Speaker::Metadata => labels::saved_turn_role("notification"),
        });
    let mut row = div().flex().flex_col().gap_1().w_full().child(speaker);
    if active {
        row = row.child(labels::TURN_STREAMING);
    } else if let Some(role) = turn.persisted_role.as_deref() {
        if let TurnIdentity::Persisted { position, .. } = &turn.identity {
            row = row.child(labels::saved_turn_position(*position));
        }
        if role == "assistant" {
            row = row.child(lifecycle_label(&turn.lifecycle));
        }
    } else if turn.speaker == Speaker::Assistant {
        row = row.child(lifecycle_label(&turn.lifecycle));
    }
    match &turn.lifecycle {
        TurnLifecycle::Stopped(reason) | TurnLifecycle::Failed(reason) => row = row.child(reason.clone()),
        _ => {}
    }
    if turn.unreadable {
        row = row.child(labels::UNREADABLE_SAVED_TURN);
    }
    if turn.has_hidden_structured_content {
        row = row.child(labels::STRUCTURED_TURN_CONTENT);
    }

    if turn.speaker == Speaker::Assistant {
        let identity = turn.identity.clone();
        let markdown = assistant_markdown(turn);
        row = row.child(
            div()
                .flex()
                .gap_1()
                .child(
                    Button::new(element_key("chat-copy", &identity, 0))
                        .label(labels::COPY_MARKDOWN)
                        .on_click(move |_, _, app| {
                            app.write_to_clipboard(gpui::ClipboardItem::new_string(markdown.clone()))
                        }),
                )
                .child(
                    Button::new(element_key("chat-tools", &identity, 0))
                        .label(if controls.tools_visible(&identity, active) {
                            labels::HIDE_TOOL_CALLS
                        } else {
                            labels::SHOW_TOOL_CALLS
                        })
                        .disabled(active)
                        .on_click({
                            let on_action = Arc::clone(on_action);
                            let identity = identity.clone();
                            move |_, _, app| {
                                on_action(
                                    TranscriptUiAction::Action(TranscriptAction::ToggleTools(identity.clone())),
                                    app,
                                )
                            }
                        }),
                )
                .child(
                    Button::new(element_key("chat-thoughts", &identity, 0))
                        .icon(Icon::default().data(PHOSPHOR_BRAIN_SVG))
                        .label(if controls.thoughts_visible(&identity, active) {
                            labels::HIDE_THINKING
                        } else {
                            labels::SHOW_THINKING
                        })
                        .disabled(active)
                        .on_click({
                            let on_action = Arc::clone(on_action);
                            move |_, _, app| {
                                on_action(
                                    TranscriptUiAction::Action(TranscriptAction::ToggleThoughts(identity.clone())),
                                    app,
                                )
                            }
                        }),
                ),
        );
    }

    let tools_visible = controls.tools_visible(&turn.identity, active);
    let thoughts_visible = controls.thoughts_visible(&turn.identity, active);
    let assistant_settings = (turn.speaker == Speaker::Assistant).then_some(settings);
    for (index, part) in turn.parts.iter().enumerate() {
        row = match part {
            MessagePart::Markdown(text) => row.child(markdown_view(turn, index, text, on_action, assistant_settings)),
            MessagePart::Code { language, source } => row.child(markdown_view(
                turn,
                index,
                &code_block_markdown(language.as_deref(), source),
                on_action,
                assistant_settings,
            )),
            MessagePart::Table { headers, rows } => row.child(markdown_view(
                turn,
                index,
                &table_markdown(headers, rows),
                on_action,
                assistant_settings,
            )),
            MessagePart::Image { mime_type, data, uri } => row.child(render_image(
                turn_session(&turn.identity),
                &turn.identity,
                index,
                mime_type.as_deref(),
                data.as_deref(),
                uri.as_deref(),
                on_action,
            )),
            MessagePart::Uninterpreted(value) => row.child(
                pretty_json(value)
                    .map(|text| {
                        text_view(
                            element_key("chat-structured", &turn.identity, index),
                            code_block_markdown(None, &text),
                            assistant_settings,
                        )
                    })
                    .unwrap_or_else(|| {
                        div()
                            .child(labels::STRUCTURED_TURN_CONTENT)
                            .into_any_element()
                    }),
            ),
            MessagePart::Thought(text) if thoughts_visible => {
                row.child(markdown_view(turn, index, text, on_action, assistant_settings))
            }
            MessagePart::Thought(_) => row,
            MessagePart::Plan(entries) => row.child(markdown_view(
                turn,
                index,
                &plan_markdown(entries),
                on_action,
                assistant_settings,
            )),
            MessagePart::ToolCall(tool) if tools_visible => {
                let identity = ToolIdentity {
                    turn: turn.identity.clone(),
                    part_index: index,
                };
                row.child(render_tool_row(
                    tool,
                    identity,
                    controls.tool_expanded(&ToolIdentity {
                        turn: turn.identity.clone(),
                        part_index: index,
                    }),
                    on_action,
                ))
            }
            MessagePart::ToolCall(_) => row,
        };
    }
    row
}

fn render_tool_row(
    tool: &ToolCall,
    identity: ToolIdentity,
    expanded: bool,
    on_action: &TranscriptUiHandler,
) -> impl IntoElement {
    let select = identity.clone();
    let toggle = identity.clone();
    let title = tool.title.as_deref().unwrap_or(labels::UNKNOWN_TOOL_TITLE);
    let controls = div()
        .flex()
        .gap_2()
        .child(
            Button::new(element_key("chat-tool", &identity.turn, identity.part_index))
                .label(title)
                .on_click({
                    let on_action = Arc::clone(on_action);
                    move |_, _, app| {
                        on_action(
                            TranscriptUiAction::Action(TranscriptAction::SelectTool(select.clone())),
                            app,
                        )
                    }
                }),
        )
        .child(
            Button::new(element_key("chat-tool-toggle", &identity.turn, identity.part_index))
                .label(if expanded {
                    labels::COLLAPSE_TOOL
                } else {
                    labels::EXPAND_TOOL
                })
                .on_click({
                    let on_action = Arc::clone(on_action);
                    move |_, _, app| {
                        on_action(
                            TranscriptUiAction::Action(TranscriptAction::ToggleTool(toggle.clone())),
                            app,
                        )
                    }
                }),
        )
        .child(
            tool.status
                .clone()
                .unwrap_or_else(|| labels::UNKNOWN_TOOL_STATUS.to_owned()),
        );
    let mut row = div().flex().flex_col().gap_1().w_full().child(controls);
    if expanded {
        if let Some(kind) = &tool.kind {
            row = row.child(kind.clone());
        }
        for location in &tool.locations {
            row = row.child(location.path.clone());
            if let Some(line) = location.line {
                row = row.child(labels::tool_line(line));
            }
        }
        if let Some(id) = &tool.id {
            row = row.child(labels::tool_reported_id(id));
        }
    }
    row
}

fn markdown_view(
    turn: &Turn,
    part_index: usize,
    markdown: &str,
    on_action: &TranscriptUiHandler,
    settings: Option<&AssistantReadingSettings>,
) -> AnyElement {
    let session = turn_session(&turn.identity);
    let table_action_id = element_key("chat-expand-table", &turn.identity, part_index);
    let on_expand: TranscriptExpansionHandler = {
        let on_action = Arc::clone(on_action);
        Arc::new(move |expansion, app| on_action(TranscriptUiAction::Expand(expansion), app))
    };
    let view = TextView::markdown(
        element_key("chat-markdown", &turn.identity, part_index),
        markdown.to_owned(),
    )
    .on_link_click(|_, _, _, _| {})
    .image_source(safe_image_source)
    .plugin(SafeImagePlugin {
        session,
        turn: turn.identity.clone(),
        part_index,
        on_expand,
    })
    .table_actions({
        let on_action = Arc::clone(on_action);
        move |table, _, _| {
            let table = table.clone();
            let on_action = Arc::clone(&on_action);
            Button::new(table_action_id.clone())
                .label(labels::EXPAND_TABLE)
                .on_click(move |_, _, app| {
                    on_action(
                        TranscriptUiAction::Expand(TranscriptExpansion::Table {
                            session,
                            data: table.clone(),
                        }),
                        app,
                    )
                })
        }
    });
    style_assistant_view(view, settings)
}

fn text_view(id: String, markdown: String, settings: Option<&AssistantReadingSettings>) -> AnyElement {
    style_assistant_view(
        TextView::markdown(id, markdown).on_link_click(|_, _, _, _| {}),
        settings,
    )
}

fn style_assistant_view(view: TextView, settings: Option<&AssistantReadingSettings>) -> AnyElement {
    match settings {
        Some(settings) => TypographyPairing::assistant_content(view, settings).into_any_element(),
        None => view.into_any_element(),
    }
}

fn render_image(
    session: DiscussSessionId,
    turn: &TurnIdentity,
    part_index: usize,
    mime_type: Option<&str>,
    data: Option<&str>,
    uri: Option<&str>,
    on_action: &TranscriptUiHandler,
) -> AnyElement {
    let Some(data_uri) = data
        .and_then(|data| image_data_url(mime_type?, data))
        .or_else(|| {
            uri.filter(|source| is_safe_image_source(source))
                .map(str::to_owned)
        })
    else {
        return div().child(labels::UNAVAILABLE_IMAGE).into_any_element();
    };
    let source = SharedUri::from(data_uri);
    let on_action = Arc::clone(on_action);
    let expanded_source = source.as_ref().to_owned();
    div()
        .id(element_key("chat-image", turn, part_index))
        .aria_label(labels::IMAGE_ALT)
        .on_click(move |_, _, app| {
            let source = expanded_source.clone();
            on_action(
                TranscriptUiAction::Expand(TranscriptExpansion::Image {
                    session,
                    source,
                    alt: labels::IMAGE_ALT.to_owned(),
                }),
                app,
            );
        })
        .child(safe_image_asset(source).max_h(px(320.0)))
        .into_any_element()
}

#[derive(Clone)]
struct MarkdownImage {
    url: String,
    alt: String,
    source_offset: usize,
}

#[derive(Clone)]
struct SafeImagePlugin {
    session: DiscussSessionId,
    turn: TurnIdentity,
    part_index: usize,
    on_expand: TranscriptExpansionHandler,
}

impl MarkdownPlugin for SafeImagePlugin {
    fn name(&self) -> &str {
        "yach-safe-chat-image"
    }

    fn parse(&self, node: &markdown_ast::Node, context: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let markdown_ast::Node::Image(image) = node else {
            return None;
        };
        let source_offset = context
            .offset()
            .saturating_add(node.position()?.start.offset);
        let source = context.node_source(node)?.to_owned();
        let alt = image.alt.clone();
        Some(
            MarkdownNode::new(
                self.name(),
                MarkdownImage {
                    url: image.url.clone(),
                    alt: alt.clone(),
                    source_offset,
                },
            )
            .text(if alt.is_empty() { labels::IMAGE_ALT } else { &alt })
            .markdown(source),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        _: &gpui_kit::component::text::InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let image = node.data::<MarkdownImage>()?;
        let uri = SharedUri::from(image.url.clone());
        match window.use_asset::<SafeImageAsset>(&uri, cx) {
            Some(Ok(source)) => {
                let alt = image.alt.clone();
                let expanded_source = source.data_uri().as_ref().to_owned();
                let on_expand = Arc::clone(&self.on_expand);
                let session = self.session;
                let accessible_alt = if alt.is_empty() {
                    labels::IMAGE_ALT.to_owned()
                } else {
                    alt.clone()
                };
                let mut element_id = element_key("chat-inline-image", &self.turn, self.part_index);
                element_id.push('-');
                element_id.push_str(image.source_offset.to_string().as_str());
                Some(InlineElement::new(
                    div()
                        .id(element_id)
                        .aria_label(accessible_alt)
                        .on_click(move |_, _, app| {
                            on_expand(
                                TranscriptExpansion::Image {
                                    session,
                                    source: expanded_source.clone(),
                                    alt: alt.clone(),
                                },
                                app,
                            )
                        })
                        .child(source.render().max_h(px(320.0))),
                ))
            }
            Some(Err(_)) => Some(InlineElement::new(labels::UNAVAILABLE_IMAGE)),
            None => Some(InlineElement::new(labels::IMAGE_LOADING)),
        }
    }
}

fn safe_image_source(_uri: &SharedUri) -> ImageSource {
    ImageSource::Custom(Arc::new(|_, _| None))
}

fn turn_session(identity: &TurnIdentity) -> DiscussSessionId {
    match identity {
        TurnIdentity::Live { session, .. } | TurnIdentity::Persisted { session, .. } => *session,
    }
}

fn plan_markdown(entries: &[crate::chat_ui::view_model::PlanEntry]) -> String {
    let mut markdown = String::new();
    for entry in entries {
        markdown.push_str("- ");
        markdown.push_str(&entry.content);
        markdown.push('\n');
    }
    markdown
}

fn render_boundary(reason: &BoundaryReason) -> impl IntoElement {
    let label = match reason {
        BoundaryReason::PersistedLiveOverlapUnknown => labels::PERSISTED_LIVE_BOUNDARY,
        BoundaryReason::HistoryTruncated { .. } => labels::HISTORY_BOUNDARY,
        BoundaryReason::Reconnected { .. } => labels::RECONNECTED_BOUNDARY,
        BoundaryReason::ProjectionLimit { .. } => labels::PROJECTION_LIMIT,
    };
    let mut row = div().child(label);
    if let BoundaryReason::HistoryTruncated { skipped_events } = reason {
        row = row.child(labels::skipped_event_count(*skipped_events));
    }
    if let BoundaryReason::ProjectionLimit { dropped_items } = reason {
        row = row.child(labels::projection_items_dropped(*dropped_items));
    }
    row
}

/// Advertised-command updates feed the composer's picker and render nothing in the transcript.
fn render_metadata(projection: &DispatchProjection) -> Option<AnyElement> {
    Some(match projection {
        DispatchProjection::Unknown { method } => div()
            .child(labels::UNKNOWN_DISPATCH)
            .child(method.clone())
            .into_any_element(),
        DispatchProjection::Malformed { method } => div()
            .child(labels::MALFORMED_DISPATCH)
            .child(method.clone())
            .into_any_element(),
        DispatchProjection::Parts { parts, .. } => div()
            .child(labels::STRUCTURED_TURN_CONTENT)
            .children(parts.iter().map(|part| {
                match part {
                    MessagePart::Plan(entries) => div()
                        .children(entries.iter().map(|entry| entry.content.clone()))
                        .into_any_element(),
                    _ => labels::STRUCTURED_TURN_CONTENT.into_any_element(),
                }
            }))
            .into_any_element(),
        DispatchProjection::ResponseError(error) => div()
            .child(labels::RESPONSE_FAILED)
            .child(error.clone())
            .into_any_element(),
        DispatchProjection::Response(_) => div().child(labels::RESPONSE_RECEIVED).into_any_element(),
        DispatchProjection::ConfigOptions(_) => div().child(labels::OPTIONS_UPDATED).into_any_element(),
        DispatchProjection::Commands(_) => return None,
        DispatchProjection::SessionTitle(_) => div().child(labels::SESSION_UPDATED).into_any_element(),
        DispatchProjection::StopReason(reason) => div()
            .child(labels::TURN_STOPPED)
            .child(reason.clone())
            .into_any_element(),
    })
}

fn lifecycle_label(lifecycle: &TurnLifecycle) -> &'static str {
    match lifecycle {
        TurnLifecycle::Streaming => labels::TURN_STREAMING,
        TurnLifecycle::Complete => labels::TURN_COMPLETE,
        TurnLifecycle::Stopped(_) => labels::TURN_STOPPED,
        TurnLifecycle::Failed(_) => labels::TURN_FAILED,
    }
}

pub(super) fn element_key(prefix: &str, turn: &TurnIdentity, part_index: usize) -> String {
    let mut key = String::from(prefix);
    match turn {
        TurnIdentity::Live {
            session,
            generation,
            offset,
        } => {
            key.push_str(session.to_string().as_str());
            key.push('-');
            key.push_str(generation.to_string().as_str());
            key.push('-');
            key.push_str(offset.to_string().as_str());
        }
        TurnIdentity::Persisted { session, position } => {
            key.push_str(session.to_string().as_str());
            key.push('-');
            key.push_str(position.to_string().as_str());
        }
    }
    key.push('-');
    key.push_str(part_index.to_string().as_str());
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(session: DiscussSessionId, offset: u64) -> TurnIdentity {
        TurnIdentity::Live {
            session,
            generation: 1,
            offset,
        }
    }

    #[test]
    fn tool_and_thought_disclosures_are_independent_and_never_hide_active_content() {
        let session = DiscussSessionId::new();
        let turn = turn(session, 0);
        let mut controls = TranscriptControls::default();
        assert!(controls.tools_visible(&turn, false));
        assert!(!controls.thoughts_visible(&turn, false));
        controls.toggle_tools(turn.clone());
        controls.toggle_thoughts(turn.clone());
        assert!(!controls.tools_visible(&turn, false));
        assert!(controls.thoughts_visible(&turn, false));
        assert!(controls.tools_visible(&turn, true));
        assert!(controls.thoughts_visible(&turn, true));
    }

    #[test]
    fn tool_expansion_and_selection_are_keyed_to_turn_and_part() {
        let session = DiscussSessionId::new();
        let identity = ToolIdentity {
            turn: turn(session, 5),
            part_index: 2,
        };
        let mut controls = TranscriptControls::default();
        assert!(!controls.tool_expanded(&identity));
        controls.toggle_tool(identity.clone());
        assert!(controls.tool_expanded(&identity));
        assert_eq!(controls.selected_tool(), Some(&identity));
        controls.toggle_tool(identity.clone());
        assert!(!controls.tool_expanded(&identity));
    }

    #[test]
    fn controls_drop_state_for_turns_outside_the_bounded_projection() {
        let turn = turn(DiscussSessionId::new(), 8);
        let tool = ToolIdentity {
            turn: turn.clone(),
            part_index: 2,
        };
        let mut controls = TranscriptControls::default();
        controls.toggle_tools(turn.clone());
        controls.toggle_thoughts(turn.clone());
        controls.toggle_tool(tool.clone());
        controls.select_tool(tool.clone());
        controls.retain_projection(&VecDeque::new());

        assert!(controls.tools_visible(&turn, false));
        assert!(!controls.thoughts_visible(&turn, false));
        assert!(!controls.tool_expanded(&tool));
        assert!(controls.selected_tool().is_none());
    }

    #[test]
    fn inline_images_are_payload_carried_data_only() {
        assert!(is_safe_image_source("data:image/png;base64,AQID"));
        assert!(!is_safe_image_source("https://provider.invalid/image.png"));
        assert!(image_data_url("image/svg+xml", "PHN2Zz4=").is_none());
        assert!(image_data_url("image/png", "AQID").is_some());
        assert!(matches!(
            safe_image_source(&SharedUri::from("https://provider.invalid/image.png")),
            ImageSource::Custom(_)
        ));
    }
}
