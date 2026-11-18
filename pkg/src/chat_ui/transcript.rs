use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

use corv::{DiscussError, DiscussSessionId};
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, ImageSource, Img, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, SharedUri, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::text::TextView;
use gpui_kit::component::text::{
    InlineElement, MarkdownNode, MarkdownParseContext, MarkdownPlugin, TableData, markdown_ast,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _, spinner::Spinner,
};

use crate::{
    application_runtime::AssistantReadingSettings,
    application_ui::{
        TypographyPairing,
        components::{Button, Icon},
        labels::chat as labels,
        theme::code_text,
    },
    chat_ui::fullscreen::{ProviderImage, ProviderImageAsset, SafeImageAsset, SafeImageSource, safe_image_asset},
    chat_ui::page::ChatPage,
    chat_ui::view_model::{
        BoundaryReason, DispatchProjection, MessagePart, Speaker, ToolCall, ToolIdentity, TranscriptItem,
        TranscriptProjection, Turn, TurnIdentity, TurnLifecycle, assistant_markdown, code_block_markdown,
        image_data_url, is_safe_image_source, pretty_json, strip_section_markers, table_markdown, turn_plain_text,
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

// Lucide (ISC license, bundled with gpui-kit-assets): wrench.svg, which Kit's default icon set omits.
const LUCIDE_WRENCH_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/></svg>"##;

// Lucide (ISC license): pencil.svg, omitted from Kit's default icon set.
const LUCIDE_PENCIL_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/></svg>"##;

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
    RetryMessage(TurnIdentity),
}

pub(crate) type TranscriptUiHandler = Arc<dyn Fn(TranscriptUiAction, &mut App) + Send + Sync>;

type TranscriptExpansionHandler = Arc<dyn Fn(TranscriptExpansion, &mut App) + Send + Sync>;

#[derive(Default)]
pub(crate) struct TranscriptControls {
    /// Finished turns whose tool calls the reader chose to show; a streaming turn always shows them.
    shown_tools: HashSet<TurnIdentity>,
    visible_thoughts: HashSet<TurnIdentity>,
    expanded_tools: HashSet<ToolIdentity>,
    selected_tool: Option<ToolIdentity>,
    read_only: bool,
}

impl TranscriptControls {
    /// Controls for a transcript that can never resend a message.
    pub(crate) fn read_only() -> Self {
        Self {
            read_only: true,
            ..Self::default()
        }
    }

    pub(crate) fn toggle_tools(&mut self, identity: TurnIdentity) {
        if !self.shown_tools.remove(&identity) {
            self.shown_tools.insert(identity);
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

    /// Closes the tool details panel; the tool row stays as it was.
    pub(crate) fn close_tool(&mut self) {
        self.selected_tool = None;
    }
    pub(crate) fn selected_tool(&self) -> Option<&ToolIdentity> {
        self.selected_tool.as_ref()
    }

    /// The selected tool, only while its turn's tool calls are visible; hiding them hides its details.
    pub(crate) fn visible_selected_tool(&self, items: &VecDeque<TranscriptItem>) -> Option<&ToolIdentity> {
        let selected = self.selected_tool.as_ref()?;
        items
            .iter()
            .any(|item| {
                matches!(item, TranscriptItem::Turn(turn)
                    if turn.identity == selected.turn
                        && self.tools_visible(&turn.identity, turn.lifecycle == TurnLifecycle::Streaming))
            })
            .then_some(selected)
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
        self.shown_tools.retain(|identity| turns.contains(identity));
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
        active || self.shown_tools.contains(identity)
    }

    fn thoughts_visible(&self, identity: &TurnIdentity, active: bool) -> bool {
        active || self.visible_thoughts.contains(identity)
    }

    fn tool_expanded(&self, identity: &ToolIdentity) -> bool {
        self.expanded_tools.contains(identity)
    }
}

/// Borrowed rendering inputs shared by every turn of one transcript.
pub(crate) struct TranscriptView<'a> {
    pub(crate) controls: &'a TranscriptControls,
    pub(crate) on_action: &'a TranscriptUiHandler,
    pub(crate) settings: &'a AssistantReadingSettings,
    pub(crate) assistant_name: &'a str,
    /// Whether Corv has a prompt in flight; an unfinished replayed turn is not "Working" without one.
    pub(crate) turn_active: bool,
    /// The provider's image folder; reply images saved there show as thumbnails.
    pub(crate) image_dir: Option<&'a Path>,
}

/// Semantic status roles; each also carries a glyph form so colour never speaks alone.
#[derive(Clone, Copy)]
pub(super) enum Tone {
    Active,
    Passed,
    Failed,
    Waiting,
    Plain,
}

pub(super) fn status_chip(tone: Tone, word: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    let (glyph, color) = match tone {
        Tone::Active => (
            Some(
                div()
                    .size(px(14.0))
                    .child(Spinner::new().color(theme.cyan))
                    .into_any_element(),
            ),
            theme.cyan,
        ),
        Tone::Passed => (
            Some(
                Icon::new(IconName::Check)
                    .small()
                    .text_color(theme.success)
                    .into_any_element(),
            ),
            theme.success,
        ),
        Tone::Failed => (
            Some(
                Icon::new(IconName::CircleX)
                    .small()
                    .text_color(theme.danger)
                    .into_any_element(),
            ),
            theme.danger,
        ),
        Tone::Waiting => (
            Some(
                div()
                    .size(px(8.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.muted_foreground)
                    .into_any_element(),
            ),
            theme.muted_foreground,
        ),
        Tone::Plain => (None, theme.muted_foreground),
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .flex_shrink_0()
        .text_size(px(12.0))
        .text_color(color)
        .children(glyph)
        .child(word)
}

/// Inset block with a danger edge for failures that belong to one turn.
fn error_block(text: String, action: Option<Button>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .w_full()
        .min_w_0()
        .bg(theme.muted)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .w(px(2.0))
                .flex_shrink_0()
                .self_stretch()
                .bg(theme.danger),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .flex_1()
                .min_w_0()
                .px(px(12.0))
                .py(px(8.0))
                .child(div().min_w_0().flex_1().child(text))
                .children(action),
        )
}

pub(crate) fn render_transcript(items: &VecDeque<TranscriptItem>, renderer: &TranscriptView, cx: &App) -> AnyElement {
    let mut transcript = div().flex().flex_col().gap(px(28.0)).w_full().min_w_0();
    let mut prior_user_text = false;
    for item in items {
        transcript = match item {
            TranscriptItem::Turn(turn) => {
                let element = renderer.render_turn(turn, prior_user_text && !renderer.controls.read_only, cx);
                if turn.speaker == Speaker::User {
                    prior_user_text = turn_plain_text(turn).is_some();
                }
                transcript.child(element)
            }
            TranscriptItem::Boundary(reason) => transcript.child(render_boundary(reason, cx)),
            TranscriptItem::Metadata(projection) => transcript.children(render_metadata(projection, cx)),
        };
    }
    transcript.into_any_element()
}

/// One session's transcript as its own cached view. It observes the chat page, so it redraws when
/// the page's state changes but not on composer keystrokes, which only notify the composer.
pub(crate) struct TranscriptPane {
    page: Entity<ChatPage>,
    session: DiscussSessionId,
    _page_changes: Subscription,
}

impl TranscriptPane {
    pub(crate) fn new(page: Entity<ChatPage>, session: DiscussSessionId, cx: &mut Context<Self>) -> Self {
        let page_changes = cx.observe(&page, |_, _, cx| cx.notify());
        Self {
            page,
            session,
            _page_changes: page_changes,
        }
    }
}

impl Render for TranscriptPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.session;
        let history = self
            .page
            .update(cx, |page, cx| page.render_history(session, cx));
        div().size_full().flex().child(history)
    }
}

/// Keeps the transcript pinned to its newest message while the reader is already at the bottom.
fn follow_newest(scroll: &ScrollHandle) {
    let distance = scroll.offset().y + scroll.max_offset().y;
    if distance <= px(4.0) {
        scroll.scroll_to_bottom();
    }
}

pub(crate) fn render_history(
    id: DiscussSessionId,
    history: Option<&HistoryLoad>,
    projection: Option<&TranscriptProjection>,
    view: &TranscriptView,
    scroll: &ScrollHandle,
    cx: &App,
) -> AnyElement {
    follow_newest(scroll);
    let mut body = div()
        .id("chat-saved-history")
        .aria_label(labels::SAVED_HISTORY)
        .flex()
        .flex_col()
        .gap_2()
        .flex_1()
        .min_w_0()
        .track_scroll(scroll)
        .overflow_y_scroll();
    match history {
        Some(HistoryLoad::Loading) => body = body.child(labels::HISTORY_LOADING),
        Some(HistoryLoad::Failed(error)) => {
            body = body
                .child(labels::HISTORY_FAILED)
                .child(error.to_string())
                .child(
                    Button::new("chat-history-retry")
                        .label(labels::RETRY_HISTORY)
                        .on_click({
                            let on_action = Arc::clone(view.on_action);
                            move |_, _, app| on_action(TranscriptUiAction::RetryHistory(id), app)
                        }),
                )
        }
        Some(HistoryLoad::Ready {
            turn_count,
            bounded_window,
        }) => {
            let starts_with_boundary = projection.is_some_and(|history| {
                matches!(
                    history.items().front(),
                    Some(TranscriptItem::Boundary(
                        BoundaryReason::HistoryTruncated { .. } | BoundaryReason::ProjectionLimit { .. }
                    ))
                )
            });
            if *bounded_window && !starts_with_boundary {
                body = body.child(render_boundary(
                    &BoundaryReason::HistoryTruncated { skipped_events: 0 },
                    cx,
                ));
            }
            if *turn_count == 0
                && projection.is_none_or(|history| {
                    !history
                        .items()
                        .iter()
                        .any(|item| matches!(item, TranscriptItem::Turn(_)))
                })
            {
                body = body.child(labels::NO_SAVED_TURNS);
            }
        }
        None => body = body.child(labels::HISTORY_NOT_LOADED),
    }
    if let Some(projection) = projection
        && !projection.items().is_empty()
    {
        body = body.child(render_transcript(projection.items(), view, cx));
    }
    body.into_any_element()
}

impl TranscriptView<'_> {
    fn render_turn(&self, turn: &Turn, can_retry: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let active = turn.lifecycle == TurnLifecycle::Streaming;
        let assistant = turn.speaker == Speaker::Assistant;
        let name = if assistant {
            self.assistant_name.to_owned()
        } else {
            turn.persisted_role
                .as_deref()
                .map(labels::saved_turn_role)
                .unwrap_or(match turn.speaker {
                    Speaker::User => labels::saved_turn_role("user"),
                    _ => labels::saved_turn_role("notification"),
                })
                .to_owned()
        };
        let mut head = div().flex().items_center().gap_2().min_w_0().child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .child(name),
        );
        if let Some(time) = turn
            .at_ms
            .map(labels::turn_time)
            .filter(|time| !time.is_empty())
        {
            head = head.child(div().text_size(px(12.0)).text_color(muted).child(time));
        }
        if assistant {
            head = head.children(match &turn.lifecycle {
                TurnLifecycle::Streaming if self.turn_active => {
                    Some(status_chip(Tone::Active, labels::TURN_WORKING, cx))
                }
                TurnLifecycle::Streaming => None,
                TurnLifecycle::Complete => Some(status_chip(Tone::Passed, labels::TURN_COMPLETED, cx)),
                TurnLifecycle::Failed(_) => Some(status_chip(Tone::Failed, labels::TURN_FAILED, cx)),
                TurnLifecycle::Stopped(_) => None,
            });
        }
        let mut line = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .w_full()
            .min_w_0()
            .child(head);
        if assistant {
            line = line.child(self.action_cluster(turn, active));
        }
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w_full()
            .min_w_0()
            .child(line);
        for note in [
            turn.unreadable.then_some(labels::UNREADABLE_SAVED_TURN),
            turn.has_hidden_structured_content
                .then_some(labels::STRUCTURED_TURN_CONTENT),
        ]
        .into_iter()
        .flatten()
        {
            row = row.child(div().text_size(px(12.0)).text_color(muted).child(note));
        }

        let mut body = div().flex().flex_col().gap_2().w_full().min_w_0();
        if turn.speaker == Speaker::User {
            body = body
                .px(px(12.0))
                .py(px(8.0))
                .bg(theme.popover)
                .rounded(px(4.0));
        }
        let tools_visible = self.controls.tools_visible(&turn.identity, active);
        let thoughts_visible = self.controls.thoughts_visible(&turn.identity, active);
        let assistant_settings = assistant.then_some(self.settings);
        for (index, part) in turn.parts.iter().enumerate() {
            body = match part {
                MessagePart::Markdown(text) => body.child(self.markdown(turn, index, text, assistant_settings)),
                MessagePart::Code { language, source } => body.child(self.markdown(
                    turn,
                    index,
                    &code_block_markdown(language.as_deref(), source),
                    assistant_settings,
                )),
                MessagePart::Table { headers, rows } => {
                    body.child(self.markdown(turn, index, &table_markdown(headers, rows), assistant_settings))
                }
                MessagePart::Image { mime_type, data, uri } => body.child(render_image(
                    &turn.identity,
                    index,
                    mime_type.as_deref(),
                    data.as_deref(),
                    uri.as_deref(),
                    self.on_action,
                    cx,
                )),
                MessagePart::Uninterpreted(value) => body.child(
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
                    body.child(self.markdown(turn, index, text, assistant_settings))
                }
                MessagePart::Thought(_) => body,
                MessagePart::Plan(entries) => {
                    body.child(self.markdown(turn, index, &plan_markdown(entries), assistant_settings))
                }
                MessagePart::ToolCall(tool) if tools_visible => {
                    let identity = ToolIdentity {
                        turn: turn.identity.clone(),
                        part_index: index,
                    };
                    let expanded = self.controls.tool_expanded(&identity);
                    let selected = self.controls.selected_tool() == Some(&identity);
                    body.child(self.tool_row(tool, identity, expanded, selected, cx))
                }
                MessagePart::ToolCall(_) => body,
            };
        }
        row = row.child(body);
        match &turn.lifecycle {
            TurnLifecycle::Failed(reason) => {
                let retry = can_retry.then(|| {
                    let on_action = Arc::clone(self.on_action);
                    let identity = turn.identity.clone();
                    Button::new(element_key("chat-retry", &turn.identity, 0))
                        .outline()
                        .small()
                        .label(labels::RETRY_MESSAGE)
                        .on_click(move |_, _, app| on_action(TranscriptUiAction::RetryMessage(identity.clone()), app))
                });
                row = row.child(error_block(labels::turn_failure(reason), retry, cx));
            }
            TurnLifecycle::Stopped(reason) => {
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(div().size(px(8.0)).flex_shrink_0().bg(muted))
                        .child(labels::turn_stopped(reason, turn.ended_at_ms)),
                );
            }
            TurnLifecycle::Streaming | TurnLifecycle::Complete => {}
        }
        row.into_any_element()
    }

    /// Right-aligned icon buttons on an assistant speaker line.
    fn action_cluster(&self, turn: &Turn, active: bool) -> Div {
        let identity = turn.identity.clone();
        let markdown = assistant_markdown(turn);
        let mut cluster = div().flex().items_center().gap_2().flex_shrink_0();
        if turn
            .parts
            .iter()
            .any(|part| matches!(part, MessagePart::ToolCall(_)))
        {
            let visible = self.controls.tools_visible(&identity, active);
            let on_action = Arc::clone(self.on_action);
            let toggle = identity.clone();
            cluster = cluster.child(
                Button::new(element_key("chat-tools", &identity, 0))
                    .outline()
                    .icon(Icon::default().data(LUCIDE_WRENCH_SVG))
                    .tooltip(if visible {
                        labels::HIDE_TOOL_CALLS
                    } else {
                        labels::SHOW_TOOL_CALLS
                    })
                    .selected(visible)
                    .disabled(active)
                    .on_click(move |_, _, app| {
                        on_action(
                            TranscriptUiAction::Action(TranscriptAction::ToggleTools(toggle.clone())),
                            app,
                        )
                    }),
            );
        }
        if turn
            .parts
            .iter()
            .any(|part| matches!(part, MessagePart::Thought(_)))
        {
            let visible = self.controls.thoughts_visible(&identity, active);
            let on_action = Arc::clone(self.on_action);
            let toggle = identity.clone();
            cluster = cluster.child(
                Button::new(element_key("chat-thoughts", &identity, 0))
                    .outline()
                    .icon(Icon::default().data(PHOSPHOR_BRAIN_SVG))
                    .tooltip(if visible {
                        labels::HIDE_THINKING
                    } else {
                        labels::SHOW_THINKING
                    })
                    .selected(visible)
                    .disabled(active)
                    .on_click(move |_, _, app| {
                        on_action(
                            TranscriptUiAction::Action(TranscriptAction::ToggleThoughts(toggle.clone())),
                            app,
                        )
                    }),
            );
        }
        cluster.child(
            Button::new(element_key("chat-copy", &identity, 0))
                .outline()
                .icon(IconName::Copy)
                .tooltip(labels::COPY_MARKDOWN)
                .on_click(move |_, _, app| app.write_to_clipboard(gpui::ClipboardItem::new_string(markdown.clone()))),
        )
    }

    fn markdown(
        &self,
        turn: &Turn,
        part_index: usize,
        markdown: &str,
        settings: Option<&AssistantReadingSettings>,
    ) -> AnyElement {
        let markdown = if turn.speaker == Speaker::Assistant {
            strip_section_markers(markdown)
        } else {
            markdown.into()
        };
        div()
            .w_full()
            .min_w_0()
            .child(markdown_view(
                turn,
                part_index,
                &markdown,
                self.on_action,
                settings,
                self.image_dir,
            ))
            .into_any_element()
    }

    fn tool_row(
        &self,
        tool: &ToolCall,
        identity: ToolIdentity,
        expanded: bool,
        selected: bool,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (tone, word) = tool_status(tool.status.as_deref());
        let title = tool.title.as_deref().unwrap_or(labels::UNKNOWN_TOOL_TITLE);
        let argument = tool
            .locations
            .first()
            .map(|location| labels::tool_argument(&location.path, location.line));
        let toggle = {
            let on_action = Arc::clone(self.on_action);
            let identity = identity.clone();
            Button::new(element_key("chat-tool-toggle", &identity.turn, identity.part_index))
                .ghost()
                .icon(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .tooltip(if expanded {
                    labels::COLLAPSE_TOOL
                } else {
                    labels::EXPAND_TOOL
                })
                .on_click(move |_, _, app| {
                    on_action(
                        TranscriptUiAction::Action(TranscriptAction::ToggleTool(identity.clone())),
                        app,
                    )
                })
        };
        let details = {
            let on_action = Arc::clone(self.on_action);
            let identity = identity.clone();
            Button::new(element_key("chat-tool", &identity.turn, identity.part_index))
                .text()
                .label(labels::DETAILS_BUTTON)
                .on_click(move |_, _, app| {
                    on_action(
                        TranscriptUiAction::Action(TranscriptAction::SelectTool(identity.clone())),
                        app,
                    )
                })
        };
        let mut summary = div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .min_w_0()
            .min_h(px(36.0))
            .pr(px(12.0))
            .border_1()
            .border_color(theme.border)
            .rounded(px(2.0))
            .when(selected, |row| {
                row.bg(theme.accent).child(
                    div()
                        .w(px(3.0))
                        .self_stretch()
                        .flex_shrink_0()
                        .bg(theme.primary),
                )
            })
            .child(toggle)
            .child(
                tool_kind_icon(tool.kind.as_deref())
                    .small()
                    .text_color(muted),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(260.0))
                    .truncate()
                    .text_size(px(13.0))
                    .child(title.to_owned()),
            );
        summary = summary.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(muted)
                .children(argument.map(code_text)),
        );
        summary = summary
            .child(status_chip(tone, word, cx))
            .child(
                div()
                    .w(px(1.0))
                    .h(px(16.0))
                    .flex_shrink_0()
                    .bg(theme.border),
            )
            .child(details);
        let mut row = div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .min_w_0()
            .child(summary);
        if expanded {
            let mut facts = div()
                .flex()
                .flex_col()
                .gap_1()
                .w_full()
                .min_w_0()
                .p(px(12.0))
                .bg(theme.muted)
                .border_1()
                .border_color(theme.border)
                .text_size(px(12.0));
            if let Some(kind) = &tool.kind {
                facts = facts.child(code_text(kind.clone()));
            }
            for location in &tool.locations {
                facts = facts.child(code_text(location.path.clone()));
                if let Some(line) = location.line {
                    facts = facts.child(code_text(labels::tool_line(line)));
                }
            }
            if let Some(id) = &tool.id {
                facts = facts.child(code_text(labels::tool_reported_id(id)));
            }
            row = row.child(facts);
        }
        row.into_any_element()
    }
}

pub(super) fn tool_status(status: Option<&str>) -> (Tone, &'static str) {
    match status {
        Some("pending") => (Tone::Waiting, labels::TOOL_STATUS_PENDING),
        Some("in_progress") => (Tone::Active, labels::TOOL_STATUS_RUNNING),
        Some("completed") => (Tone::Passed, labels::TOOL_STATUS_COMPLETED),
        Some("failed") => (Tone::Failed, labels::TOOL_STATUS_FAILED),
        _ => (Tone::Plain, labels::UNKNOWN_TOOL_STATUS),
    }
}

pub(super) fn tool_kind_icon(kind: Option<&str>) -> Icon {
    match kind {
        Some("read") => Icon::new(IconName::FileText),
        Some("edit") => Icon::default().data(LUCIDE_PENCIL_SVG),
        Some("delete") => Icon::new(IconName::Delete),
        Some("move") => Icon::new(IconName::ArrowRight),
        Some("search") => Icon::new(IconName::Search),
        Some("execute") => Icon::new(IconName::SquareTerminal),
        Some("think") => Icon::default().data(PHOSPHOR_BRAIN_SVG),
        Some("fetch") => Icon::new(IconName::Globe),
        _ => Icon::default().data(LUCIDE_WRENCH_SVG),
    }
}

fn markdown_view(
    turn: &Turn,
    part_index: usize,
    markdown: &str,
    on_action: &TranscriptUiHandler,
    settings: Option<&AssistantReadingSettings>,
    image_dir: Option<&Path>,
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
        image_dir: image_dir.map(Path::to_path_buf),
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

/// A message image part (sent with a user turn or carried in a reply) as a thumbnail.
fn render_image(
    turn: &TurnIdentity,
    part_index: usize,
    mime_type: Option<&str>,
    data: Option<&str>,
    uri: Option<&str>,
    on_action: &TranscriptUiHandler,
    cx: &App,
) -> AnyElement {
    let session = turn_session(turn);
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
    image_thumbnail(
        element_key("chat-image", turn, part_index),
        safe_image_asset(source),
        move |app| {
            on_action(
                TranscriptUiAction::Expand(TranscriptExpansion::Image {
                    session,
                    source: expanded_source.clone(),
                    alt: labels::IMAGE_ALT.to_owned(),
                }),
                app,
            );
        },
        cx,
    )
    .into_any_element()
}

/// An image as a thumbnail with a corner button that opens it across the whole viewport, like tables.
/// The button sits on a solid chip so it stays visible over light and busy images.
fn image_thumbnail(id: String, image: Img, open: impl Fn(&mut App) + 'static, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (backing, border) = (theme.background, theme.border);
    let mut button_id = id.clone();
    button_id.push_str("-expand");
    div()
        .id(SharedString::from(id))
        .aria_label(labels::IMAGE_ALT)
        .relative()
        .max_w(px(360.0))
        .child(image.max_h(px(220.0)).max_w(px(360.0)))
        .child(
            div()
                .absolute()
                .top_1()
                .right_1()
                .rounded(px(2.0))
                .border_1()
                .border_color(border)
                .bg(backing)
                .child(
                    Button::new(SharedString::from(button_id))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Maximize)
                        .tooltip(labels::VIEW_FULL_SCREEN)
                        .on_click(move |_, _, app| open(app)),
                ),
        )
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
    image_dir: Option<PathBuf>,
}

impl SafeImagePlugin {
    /// A reply image given as a local file path, shown when it lies inside the provider's image folder.
    fn render_local(&self, image: &MarkdownImage, window: &mut Window, cx: &mut App) -> Option<InlineElement> {
        let path = Path::new(image.url.strip_prefix("file://").unwrap_or(&image.url));
        if !path.is_absolute() {
            return None;
        }
        let Some(dir) = self.image_dir.clone() else {
            return Some(InlineElement::new(labels::UNAVAILABLE_IMAGE));
        };
        let source = ProviderImage {
            path: path.to_path_buf(),
            dir,
        };
        Some(match window.use_asset::<ProviderImageAsset>(&source, cx) {
            Some(Ok(source)) => self.thumbnail(image, &source, cx),
            Some(Err(error)) => InlineElement::new(error.to_string()),
            None => InlineElement::new(labels::IMAGE_LOADING),
        })
    }

    /// A decoded reply image as a thumbnail whose corner button opens it full screen.
    fn thumbnail(&self, image: &MarkdownImage, source: &SafeImageSource, cx: &App) -> InlineElement {
        let alt = if image.alt.is_empty() {
            labels::IMAGE_ALT.to_owned()
        } else {
            image.alt.clone()
        };
        let expanded_source = source.data_uri().as_ref().to_owned();
        let on_expand = Arc::clone(&self.on_expand);
        let session = self.session;
        let mut element_id = element_key("chat-inline-image", &self.turn, self.part_index);
        element_id.push('-');
        element_id.push_str(image.source_offset.to_string().as_str());
        InlineElement::new(image_thumbnail(
            element_id,
            source.render(),
            move |app| {
                on_expand(
                    TranscriptExpansion::Image {
                        session,
                        source: expanded_source.clone(),
                        alt: alt.clone(),
                    },
                    app,
                )
            },
            cx,
        ))
    }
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
        if let Some(local) = self.render_local(image, window, cx) {
            return Some(local);
        }
        let uri = SharedUri::from(image.url.clone());
        match window.use_asset::<SafeImageAsset>(&uri, cx) {
            Some(Ok(source)) => Some(self.thumbnail(image, &source, cx)),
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

/// A full-width rule with one centred muted line, marking a break in continuity.
fn render_boundary(reason: &BoundaryReason, cx: &App) -> impl IntoElement {
    let label = match reason {
        BoundaryReason::PersistedLiveOverlapUnknown => labels::PERSISTED_LIVE_BOUNDARY,
        BoundaryReason::HistoryTruncated { .. } => labels::HISTORY_BOUNDARY,
        BoundaryReason::Reconnected { .. } => labels::RECONNECTED_BOUNDARY,
        BoundaryReason::ProjectionLimit { .. } => labels::PROJECTION_LIMIT,
    };
    let theme = cx.theme();
    div()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .w_full()
        .h(px(20.0))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(10.0))
                .h(px(1.0))
                .bg(theme.border),
        )
        .child(
            div()
                .px(px(12.0))
                .bg(theme.background)
                .text_size(px(12.0))
                .text_color(theme.muted_foreground)
                .child(label),
        )
}

/// Metadata kept in the transcript: structured notices and failed provider replies.
fn render_metadata(projection: &DispatchProjection, cx: &App) -> Option<AnyElement> {
    match projection {
        DispatchProjection::Parts { parts, .. } => Some(
            div()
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
        ),
        DispatchProjection::ResponseError(error) => {
            Some(error_block(labels::response_error(error), None, cx).into_any_element())
        }
        _ => None,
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
        assert!(!controls.tools_visible(&turn, false));
        assert!(!controls.thoughts_visible(&turn, false));
        controls.toggle_tools(turn.clone());
        controls.toggle_thoughts(turn.clone());
        assert!(controls.tools_visible(&turn, false));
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

        assert!(!controls.tools_visible(&turn, false));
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
