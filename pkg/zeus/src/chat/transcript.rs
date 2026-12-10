use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use corv::{DiscussError, DiscussSessionId, DiscussSubagentRecord};
use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, FollowMode, ImageSource,
    InteractiveElement as _, IntoElement, ListAlignment, ListOffset, ListState, ParentElement as _, Pixels, Render,
    RenderImage, SharedUri, StatefulInteractiveElement as _, StyleRefinement, Styled as _, Subscription, Window, div,
    list, px,
};
use gpui_kit::base::text::TextView;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    text::{MarkdownNode, TableData},
};

use {
    crate::application::theme::{TypographyPairing, code_text},
    crate::chat::fullscreen::MessageImage,
    crate::chat::fullscreen::SafeImagePlugin,
    crate::chat::fullscreen::file_link,
    crate::chat::fullscreen::safe_image_source,
    crate::chat::page::ChatPage,
    crate::chat::transcript_rows::ActivityLayer,
    crate::chat::transcript_rows::ActivitySlots,
    crate::chat::transcript_turn::error_block,
    crate::chat::view_model::BoundaryReason,
    crate::chat::view_model::DispatchProjection,
    crate::chat::view_model::MessagePart,
    crate::chat::view_model::PlanEntry,
    crate::chat::view_model::Speaker,
    crate::chat::view_model::ToolCall,
    crate::chat::view_model::ToolIdentity,
    crate::chat::view_model::TranscriptItem,
    crate::chat::view_model::TranscriptProjection,
    crate::chat::view_model::Turn,
    crate::chat::view_model::TurnIdentity,
    crate::chat::view_model::TurnLifecycle,
    crate::chat::view_model::image_data_url,
    crate::chat::view_model::is_safe_image_source,
    crate::chat::view_model::turn_plain_text,
    crate::components::Button,
    crate::components::markdown::{
        MarkdownState, code_block_markdown, link_activates, open_web_link, styled_with_diagram_expansion, text_view,
    },
    crate::components::rail::scroll_link,
    crate::labels::chat as labels,
    crate::settings::store::AssistantDisplayPreference,
    crate::settings::store::AssistantReadingSettings,
};

use crate::components::front_matter;

// Phosphor Icons 2.1.1: assets/regular/brain.svg.
pub(super) const PHOSPHOR_BRAIN_SVG: &[u8] = br##"<!--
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
// Lucide (ISC license): bot.svg.
pub(super) const LUCIDE_BOT_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/></svg>"##;

pub(super) const LUCIDE_WRENCH_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/></svg>"##;

// Lucide (ISC license): pencil.svg, omitted from Kit's default icon set.
pub(super) const LUCIDE_PENCIL_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/></svg>"##;

// Phosphor regular star, MIT licensed (Copyright 2023 Phosphor Icons).
pub(super) const PHOSPHOR_STAR_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M239.2,97.3a16,16,0,0,0-13.8-10.8l-58.3-5L144.4,27.6a16,16,0,0,0-29.5,0L92.2,81.5l-58.3,5A16,16,0,0,0,24.8,114l44.3,38.4L55.7,209.2a16,16,0,0,0,23.9,17.3L128,196.1l48.4,30.4a16,16,0,0,0,23.9-17.3l-13.4-56.8L231.2,114A16,16,0,0,0,239.2,97.3ZM176.4,140.3a16,16,0,0,0-5.1,15.8l13.4,56.8-48.4-30.4a16,16,0,0,0-16.6,0L71.3,212.9l13.4-56.8a16,16,0,0,0-5.1-15.8L35.3,101.9l58.3-5a16,16,0,0,0,13.4-9.8L128,33.2l21,53.9a16,16,0,0,0,13.4,9.8l58.3,5Z"/></svg>"##;

#[derive(Clone)]
pub(crate) enum HistoryLoad {
    Loading,
    Failed(Arc<DiscussError>),
    Ready {
        turn_count: usize,
        bounded_window: bool,
        /// Whether Corv holds saved history before what is shown, and whether a page of it is on its way.
        earlier: EarlierHistory,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EarlierHistory {
    None,
    Available,
    Loading,
}

impl PartialEq for HistoryLoad {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Loading, Self::Loading) => true,
            (Self::Failed(left), Self::Failed(right)) => Arc::ptr_eq(left, right),
            (
                Self::Ready {
                    turn_count: left_count,
                    bounded_window: left_bounded,
                    earlier: left_earlier,
                },
                Self::Ready {
                    turn_count: right_count,
                    bounded_window: right_bounded,
                    earlier: right_earlier,
                },
            ) => left_count == right_count && left_bounded == right_bounded && left_earlier == right_earlier,
            _ => false,
        }
    }
}

/// Everything the transcript body renders from: while these stay equal, a page change leaves the
/// cached body alone instead of rebuilding every message.
#[derive(Clone, PartialEq)]
pub(crate) struct TranscriptInputs {
    pub(crate) history: Option<HistoryLoad>,
    pub(crate) projection: Option<TranscriptProjection>,
    pub(crate) controls: Option<TranscriptControls>,
    pub(crate) reading: AssistantReadingSettings,
    pub(crate) assistant_name: String,
    pub(crate) turn_active: bool,
    pub(crate) image_dir: Option<PathBuf>,
    pub(crate) subagents: Vec<DiscussSubagentRecord>,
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
    Diagram {
        session: DiscussSessionId,
        image: Arc<RenderImage>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TranscriptAction {
    ToggleGroup(ToolIdentity, bool),
    ToggleSubagents(TurnIdentity),
    ToggleThought(ToolIdentity),
    ToggleTool(ToolIdentity),
    SelectTool(ToolIdentity),
}

pub(crate) enum TranscriptUiAction {
    Action(TranscriptAction),
    SaveResponse(TurnIdentity, String),
    /// Copy a reply's Markdown; the text is built when asked for, not on every draw.
    CopyMarkdown(TurnIdentity),
    Expand(TranscriptExpansion),
    RetryHistory(DiscussSessionId),
    /// Load the page of saved history before what is shown.
    LoadEarlier(DiscussSessionId),
    RetryMessage(TurnIdentity),
    /// Show a file the agent linked to, by the link's path, in the chat's file viewer.
    OpenFile(String),
    /// Load a linked ticket through the shared store before presenting it.
    LoadTicketLink(hades::ticket::TicketId),
    /// Navigate to a resolved Yach destination.
    OpenYachLink(hades::utils::ticket_link::YachLink),
}

pub(crate) type TranscriptUiHandler = Arc<dyn Fn(TranscriptUiAction, &mut App) + Send + Sync>;

pub(super) type TranscriptExpansionHandler = Arc<dyn Fn(TranscriptExpansion, &mut App) + Send + Sync>;

#[derive(Clone, Default, PartialEq)]
pub(crate) struct TranscriptControls {
    /// Finished turns whose subagent delegations the reader chose to show.
    shown_subagents: HashSet<TurnIdentity>,
    expanded_tools: HashSet<ToolIdentity>,
    expanded_groups: HashMap<ToolIdentity, bool>,
    selected_tool: Option<ToolIdentity>,
    pub(super) read_only: bool,
}

impl TranscriptControls {
    pub(crate) fn toggle_group(&mut self, identity: ToolIdentity, expanded: bool) {
        self.expanded_groups.insert(identity, !expanded);
    }

    pub(super) fn group_expanded(
        &self,
        turn: &Turn,
        start: usize,
        end: usize,
        settings: &AssistantReadingSettings,
        subagents: &[DiscussSubagentRecord],
    ) -> bool {
        let identity = ToolIdentity {
            turn: turn.identity.clone(),
            part_index: start,
        };
        self.expanded_groups
            .get(&identity)
            .copied()
            .unwrap_or_else(|| {
                turn.parts[start..end]
                    .iter()
                    .any(|part| !part_hidden(self, settings, subagents, turn, part))
            })
    }
    /// Controls for a transcript that can never resend a message.
    pub(crate) fn read_only() -> Self {
        Self {
            read_only: true,
            ..Self::default()
        }
    }

    pub(crate) fn toggle_subagents(&mut self, identity: TurnIdentity) {
        if !self.shown_subagents.remove(&identity) {
            self.shown_subagents.insert(identity);
        }
    }

    pub(crate) fn toggle_tool(&mut self, identity: ToolIdentity) {
        self.toggle_part(identity.clone());
        self.selected_tool = Some(identity);
    }

    pub(crate) fn toggle_part(&mut self, identity: ToolIdentity) {
        if !self.expanded_tools.remove(&identity) {
            self.expanded_tools.insert(identity);
        }
    }

    pub(crate) fn select_tool(&mut self, identity: ToolIdentity) {
        self.selected_tool = Some(identity);
    }

    /// Follows a turn's tool rows after `added` parts were put in front of them.
    pub(crate) fn shift_parts(&mut self, turn: &TurnIdentity, added: usize) {
        let shift = |mut identity: ToolIdentity| {
            if identity.turn == *turn {
                identity.part_index += added;
            }
            identity
        };
        self.expanded_tools = self.expanded_tools.drain().map(shift).collect();
        self.expanded_groups = self
            .expanded_groups
            .drain()
            .map(|(identity, expanded)| (shift(identity), expanded))
            .collect();
        self.selected_tool = self.selected_tool.take().map(shift);
    }

    /// Closes the tool details panel; the tool row stays as it was.
    pub(crate) fn close_tool(&mut self) {
        self.selected_tool = None;
    }
    pub(crate) fn selected_tool(&self) -> Option<&ToolIdentity> {
        self.selected_tool.as_ref()
    }

    /// The selected tool, only while its row is visible; hiding its turn's tool calls (or, for a
    /// subagent delegation, its subagents) hides its details.
    pub(crate) fn visible_selected_tool(
        &self,
        items: &VecDeque<TranscriptItem>,
        settings: &AssistantReadingSettings,
        subagents: &[DiscussSubagentRecord],
    ) -> Option<&ToolIdentity> {
        let selected = self.selected_tool.as_ref()?;
        items
            .iter()
            .any(|item| {
                let TranscriptItem::Turn(turn) = item else {
                    return false;
                };
                turn.identity == selected.turn
                    && matches!(
                        turn.parts.get(selected.part_index).map(|part| &**part),
                        Some(MessagePart::ToolCall(_))
                    )
                    && activity_rows(turn, self, settings, subagents).contains(&ItemRow::Part(selected.part_index))
            })
            .then_some(selected)
    }

    /// Whether a tool row in this turn shows by default.
    pub(super) fn row_visible(&self, turn: &Turn, delegation: bool, settings: &AssistantReadingSettings) -> bool {
        let active = turn.lifecycle == TurnLifecycle::Streaming;
        if delegation {
            display_visible(
                settings.subagents,
                active,
                self.shown_subagents.contains(&turn.identity),
            )
        } else {
            display_visible(settings.tool_calls, active, false)
        }
    }

    pub(crate) fn retain_projection(&mut self, items: &VecDeque<TranscriptItem>) {
        let mut turns = HashSet::new();
        let mut tools = HashSet::new();
        let mut groups = HashSet::new();
        for item in items {
            let TranscriptItem::Turn(turn) = item else {
                continue;
            };
            turns.insert(turn.identity.clone());
            for (part_index, part) in turn.parts.iter().enumerate() {
                if is_activity(part) {
                    groups.insert(ToolIdentity {
                        turn: turn.identity.clone(),
                        part_index,
                    });
                }
                if is_activity(part) {
                    tools.insert(ToolIdentity {
                        turn: turn.identity.clone(),
                        part_index,
                    });
                }
            }
        }
        self.shown_subagents
            .retain(|identity| turns.contains(identity));
        self.expanded_tools
            .retain(|identity| tools.contains(identity));
        self.expanded_groups
            .retain(|identity, _| groups.contains(identity));
        if self
            .selected_tool
            .as_ref()
            .is_some_and(|identity| !tools.contains(identity))
        {
            self.selected_tool = None;
        }
    }

    /// Whether the reader chose to show this turn's subagent delegations.
    pub(super) fn subagents_toggled(&self, identity: &TurnIdentity) -> bool {
        self.shown_subagents.contains(identity)
    }

    pub(super) fn tool_expanded(&self, identity: &ToolIdentity) -> bool {
        self.expanded_tools.contains(identity)
    }
}

pub(super) fn is_activity(part: &MessagePart) -> bool {
    matches!(part, MessagePart::Thought(_) | MessagePart::ToolCall(_))
}

pub(super) fn activity_counts(
    turn: &Turn,
    start: usize,
    end: usize,
    subagents: &[DiscussSubagentRecord],
) -> (usize, usize, usize) {
    turn.parts[start..end]
        .iter()
        .fold((0, 0, 0), |(thoughts, tools, delegates), part| match &**part {
            MessagePart::Thought(_) => (thoughts + 1, tools, delegates),
            MessagePart::ToolCall(tool) if is_delegation(tool, subagents) => (thoughts, tools, delegates + 1),
            MessagePart::ToolCall(_) => (thoughts, tools + 1, delegates),
            _ => (thoughts, tools, delegates),
        })
}

/// Whether this tool call delegated work to one of the session's subagents.
pub(super) fn is_delegation(tool: &ToolCall, subagents: &[DiscussSubagentRecord]) -> bool {
    subagents.iter().any(|record| tool.launched(record))
}

/// Whether the reader's settings and toggles hide this part of the turn.
pub(super) fn part_hidden(
    controls: &TranscriptControls,
    settings: &AssistantReadingSettings,
    subagents: &[DiscussSubagentRecord],
    turn: &Turn,
    part: &MessagePart,
) -> bool {
    match part {
        MessagePart::Thought(_) => {
            !display_visible(settings.thinking, turn.lifecycle == TurnLifecycle::Streaming, false)
        }
        MessagePart::ToolCall(tool) => !controls.row_visible(turn, is_delegation(tool, subagents), settings),
        _ => false,
    }
}

/// Default shows a streaming turn and any turn the reader opened; Always hide keeps even a
/// streaming turn closed but still lets the reader peek with the turn's button.
pub(super) fn display_visible(preference: AssistantDisplayPreference, active: bool, toggled: bool) -> bool {
    match preference {
        AssistantDisplayPreference::Default => active || toggled,
        AssistantDisplayPreference::AlwaysShow => true,
        AssistantDisplayPreference::AlwaysHide => toggled,
    }
}

/// The turn's show/hide button is inert only when its state cannot change: always shown, or a
/// streaming turn under Default.
pub(super) fn display_toggle_disabled(preference: AssistantDisplayPreference, active: bool) -> bool {
    match preference {
        AssistantDisplayPreference::Default => active,
        AssistantDisplayPreference::AlwaysShow => true,
        AssistantDisplayPreference::AlwaysHide => false,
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
    pub(crate) column_width: Option<Pixels>,
    /// The session's reported subagents; a reply lists those launched by its own tool calls.
    pub(crate) subagents: &'a [DiscussSubagentRecord],
    /// Where running marks are recorded for the activity layer; without one they animate inline.
    pub(crate) activity: Option<&'a ActivitySlots>,
}

pub(crate) fn render_transcript(
    items: &VecDeque<TranscriptItem>,
    renderer: &TranscriptView,
    cx: &mut App,
) -> AnyElement {
    render_transcript_with_metrics(items, renderer, None, cx)
}

fn render_transcript_with_metrics(
    items: &VecDeque<TranscriptItem>,
    renderer: &TranscriptView,
    projection: Option<&TranscriptProjection>,
    cx: &mut App,
) -> AnyElement {
    let mut transcript = div().flex().flex_col().gap(px(ITEM_GAP)).w_full().min_w_0();
    let mut prior_user_text = false;
    for item in items {
        transcript = transcript.children(render_item(item, prior_user_text, renderer, projection, cx));
        prior_user_text = follows_user_text(item, prior_user_text);
    }
    transcript.into_any_element()
}

/// Space between transcript items.
const ITEM_GAP: f32 = 28.0;

/// Scrolling to within this many rows of the top loads the page of saved history before them.
const EARLIER_TRIGGER_ROWS: usize = 12;

/// How far beyond the visible area the transcript list lays out items, so scrolling does not pop in.
const LIST_OVERDRAW: f32 = 600.0;

/// One transcript item; `prior_user_text` says whether the newest user turn before it carried text.
fn render_item(
    item: &TranscriptItem,
    prior_user_text: bool,
    renderer: &TranscriptView,
    projection: Option<&TranscriptProjection>,
    cx: &mut App,
) -> Option<AnyElement> {
    match item {
        TranscriptItem::Turn(turn) => {
            Some(renderer.render_turn(turn, prior_user_text && !renderer.controls.read_only, projection, cx))
        }
        TranscriptItem::Boundary(reason) => Some(render_boundary(reason, cx).into_any_element()),
        TranscriptItem::Metadata(projection) => render_metadata(projection, cx),
    }
}

/// Whether the newest user turn up to and including `item` carried text.
fn follows_user_text(item: &TranscriptItem, prior_user_text: bool) -> bool {
    match item {
        TranscriptItem::Turn(turn) if turn.speaker == Speaker::User => turn_plain_text(turn).is_some(),
        _ => prior_user_text,
    }
}

/// One session's transcript: a cached body with an activity layer for running marks and the elapsed clock.
pub(crate) struct TranscriptPane {
    body: Entity<TranscriptBody>,
    activity: Entity<ActivityLayer>,
}

impl TranscriptPane {
    pub(crate) fn new(page: Entity<ChatPage>, session: DiscussSessionId, cx: &mut Context<Self>) -> Self {
        let slots = ActivitySlots::default();
        let body = cx.new(|cx| TranscriptBody::new(page, session, slots.clone(), cx));
        let activity = cx.new(|_| ActivityLayer::new(slots));
        Self { body, activity }
    }
}

impl Render for TranscriptPane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(
                self.body
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(self.activity.clone()),
            )
    }
}

/// One row of the virtualized transcript. A reply is split into its speaker line, one row per
/// shown part and its closing line, so a streamed chunk re-measures one part and parts out of
/// view are never built. Every other item is one row.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    /// A whole item: a user turn, a boundary or metadata.
    Whole(usize),
    /// A reply's speaker line.
    Header(usize),
    /// Part `1` of the reply at item `0`.
    Part(usize, usize),
    /// The rule left where hidden tool calls or thinking sat, before part `1`.
    Group(usize, usize, usize),
    /// The line under a reply that failed or was stopped.
    Tail(usize),
}

/// One row of an item, without the item's index; an unchanged item keeps its rows between models.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ItemRow {
    Whole,
    Header,
    Part(usize),
    Group(usize, usize),
    Tail,
}

pub(super) fn activity_rows(
    turn: &Turn,
    controls: &TranscriptControls,
    settings: &AssistantReadingSettings,
    subagents: &[DiscussSubagentRecord],
) -> Vec<ItemRow> {
    let show_subagents = controls.row_visible(turn, true, settings);
    let grouped = |part: &MessagePart| {
        is_activity(part)
            && !(show_subagents && matches!(part, MessagePart::ToolCall(tool) if is_delegation(tool, subagents)))
    };
    let mut rows = Vec::new();
    let mut index = 0;
    while index < turn.parts.len() {
        if !grouped(&turn.parts[index]) {
            rows.push(ItemRow::Part(index));
            index += 1;
            continue;
        }
        let start = index;
        let end = start
            + turn.parts[start..]
                .iter()
                .take_while(|part| grouped(part))
                .count();
        rows.push(ItemRow::Group(start, end));
        let identity = ToolIdentity {
            turn: turn.identity.clone(),
            part_index: start,
        };
        let override_expanded = controls.expanded_groups.get(&identity).copied();
        let expanded = controls.group_expanded(turn, start, end, settings, subagents);
        while index < end {
            if expanded
                && (override_expanded == Some(true)
                    || !part_hidden(controls, settings, subagents, turn, &turn.parts[index]))
            {
                rows.push(ItemRow::Part(index));
            }
            index += 1;
        }
    }
    rows
}

/// What one transcript render draws from, with its rows and each item's preceding-user-text flag
/// worked out once.
struct TranscriptModel {
    inputs: TranscriptInputs,
    prior_user_text: Vec<bool>,
    /// Each item's rows; a streamed chunk recomputes only the items it changed.
    item_rows: Vec<Rc<[ItemRow]>>,
    rows: Vec<Row>,
}

impl TranscriptModel {
    fn new(inputs: TranscriptInputs, old: Option<&Self>) -> Self {
        let mut prior = false;
        let prior_user_text = inputs
            .projection
            .iter()
            .flat_map(|projection| projection.items())
            .map(|item| {
                let before = prior;
                prior = follows_user_text(item, prior);
                before
            })
            .collect();
        let item_rows = Self::item_rows(&inputs, old);
        let rows = item_rows
            .iter()
            .enumerate()
            .flat_map(|(ix, rows)| {
                rows.iter().map(move |row| match *row {
                    ItemRow::Whole => Row::Whole(ix),
                    ItemRow::Header => Row::Header(ix),
                    ItemRow::Part(part) => Row::Part(ix, part),
                    ItemRow::Group(start, end) => Row::Group(ix, start, end),
                    ItemRow::Tail => Row::Tail(ix),
                })
            })
            .collect();
        Self {
            inputs,
            prior_user_text,
            item_rows,
            rows,
        }
    }

    /// Rows per item, reusing `old`'s for the unchanged items at either end when nothing that
    /// decides visibility changed.
    fn item_rows(inputs: &TranscriptInputs, old: Option<&Self>) -> Vec<Rc<[ItemRow]>> {
        let empty = TranscriptControls::default();
        let controls = inputs.controls.as_ref().unwrap_or(&empty);
        let Some(items) = inputs.projection.as_ref().map(TranscriptProjection::items) else {
            return Vec::new();
        };
        let reusable = old.filter(|old| {
            old.inputs.controls == inputs.controls
                && old.inputs.reading == inputs.reading
                && old.inputs.subagents == inputs.subagents
        });
        let old_items = reusable.and_then(Self::items);
        let (leading, trailing) = old_items.map_or((0, 0), |old_items| {
            let leading = old_items
                .iter()
                .zip(items)
                .take_while(|(before, after)| before == after)
                .count();
            let room = old_items.len().min(items.len()) - leading;
            let trailing = old_items
                .iter()
                .rev()
                .zip(items.iter().rev())
                .take(room)
                .take_while(|(before, after)| before == after)
                .count();
            (leading, trailing)
        });
        items
            .iter()
            .enumerate()
            .map(|(ix, item)| match reusable {
                Some(old) if ix < leading => Rc::clone(&old.item_rows[ix]),
                Some(old) if ix >= items.len() - trailing => {
                    Rc::clone(&old.item_rows[old.item_rows.len() - (items.len() - ix)])
                }
                _ => Self::rows_of(item, controls, inputs).into(),
            })
            .collect()
    }

    fn rows_of(item: &TranscriptItem, controls: &TranscriptControls, inputs: &TranscriptInputs) -> Vec<ItemRow> {
        let turn = match item {
            TranscriptItem::Turn(turn) if turn.speaker == Speaker::Assistant => turn,
            _ => return vec![ItemRow::Whole],
        };
        let mut rows = vec![ItemRow::Header];
        rows.extend(activity_rows(turn, controls, &inputs.reading, &inputs.subagents));
        if matches!(turn.lifecycle, TurnLifecycle::Failed(_) | TurnLifecycle::Stopped(_)) {
            rows.push(ItemRow::Tail);
        }
        rows
    }

    fn turn(&self, ix: usize) -> Option<&Turn> {
        match self.items()?.get(ix)? {
            TranscriptItem::Turn(turn) => Some(turn),
            _ => None,
        }
    }

    /// Row `ix` named by its distance from the end, which earlier history put in front leaves alone.
    fn tail_key(&self, ix: usize) -> (usize, u8, usize) {
        let items = self.items().map_or(0, VecDeque::len);
        let from_end = |item: usize, part: usize| self.turn(item).map_or(0, |turn| turn.parts.len() - part);
        match self.rows[ix] {
            Row::Whole(item) => (items - item, 0, 0),
            Row::Header(item) => (items - item, 1, 0),
            Row::Part(item, part) => (items - item, 2, from_end(item, part)),
            Row::Group(item, start, _) => (items - item, 3, from_end(item, start)),
            Row::Tail(item) => (items - item, 4, 0),
        }
    }

    /// Whether row `ix` may have changed height since it was row `old_ix` of `old`.
    fn row_changed(&self, old: &Self, old_ix: usize, ix: usize) -> bool {
        match (old.rows[old_ix], self.rows[ix]) {
            (Row::Group(old_item, old_start, old_end), Row::Group(item, start, end)) => {
                match (old.turn(old_item), self.turn(item)) {
                    (Some(before), Some(after)) => {
                        activity_counts(before, old_start, old_end, &old.inputs.subagents)
                            != activity_counts(after, start, end, &self.inputs.subagents)
                    }
                    _ => true,
                }
            }
            (Row::Whole(before), Row::Whole(after)) => {
                old.items().and_then(|items| items.get(before)) != self.items().and_then(|items| items.get(after))
            }
            (Row::Part(old_item, old_part), Row::Part(item, part)) => {
                let (Some(before), Some(after)) = (old.turn(old_item), self.turn(item)) else {
                    return true;
                };
                let (before_part, after_part) = (before.parts.get(old_part), after.parts.get(part));
                if before_part != after_part {
                    return true;
                }
                if matches!(after_part.map(|part| &**part), Some(MessagePart::Thought(_))) {
                    let expanded = |inputs: &TranscriptInputs, turn: &Turn, part_index| {
                        inputs.controls.as_ref().is_some_and(|controls| {
                            controls.tool_expanded(&ToolIdentity {
                                turn: turn.identity.clone(),
                                part_index,
                            })
                        })
                    };
                    return expanded(&old.inputs, before, old_part) != expanded(&self.inputs, after, part);
                }
                if !matches!(after_part.map(|part| &**part), Some(MessagePart::ToolCall(_))) {
                    return false;
                }
                let state = |inputs: &TranscriptInputs, turn: &Turn, part_index: usize| {
                    let identity = ToolIdentity {
                        turn: turn.identity.clone(),
                        part_index,
                    };
                    inputs.controls.as_ref().map(|controls| {
                        (
                            controls.tool_expanded(&identity),
                            controls.selected_tool() == Some(&identity),
                        )
                    })
                };
                state(&old.inputs, before, old_part) != state(&self.inputs, after, part)
                    || old.inputs.subagents != self.inputs.subagents
            }
            _ => false,
        }
    }

    fn items(&self) -> Option<&VecDeque<TranscriptItem>> {
        self.inputs
            .projection
            .as_ref()
            .map(TranscriptProjection::items)
    }

    /// Row `ix` with the gap above it, for the virtualized list.
    fn render_list_item(
        &self,
        ix: usize,
        column_width: Option<Pixels>,
        slots: &ActivitySlots,
        on_action: &TranscriptUiHandler,
        cx: &mut App,
    ) -> AnyElement {
        let inputs = &self.inputs;
        let empty = TranscriptControls::default();
        let view = TranscriptView {
            controls: inputs.controls.as_ref().unwrap_or(&empty),
            on_action,
            settings: &inputs.reading,
            assistant_name: &inputs.assistant_name,
            turn_active: inputs.turn_active,
            image_dir: inputs.image_dir.as_deref(),
            column_width,
            subagents: &inputs.subagents,
            activity: Some(slots),
        };
        let projection = inputs.projection.as_ref();
        let prior = |item: usize| self.prior_user_text.get(item).copied().unwrap_or(false);
        let Some(row) = self.rows.get(ix).copied() else {
            return div().into_any_element();
        };
        // The spacing a whole reply had: 6px under its speaker line and above its closing line, 8px between parts.
        let after_header = ix > 0 && matches!(self.rows[ix - 1], Row::Header(_));
        let (gap, element) = match row {
            Row::Whole(item) => (
                ITEM_GAP,
                self.items()
                    .and_then(|items| items.get(item))
                    .and_then(|item_ref| render_item(item_ref, prior(item), &view, projection, cx)),
            ),
            Row::Header(item) => (
                ITEM_GAP,
                self.turn(item)
                    .map(|turn| view.turn_header(turn, projection, cx).into_any_element()),
            ),
            Row::Part(item, part) => (
                if after_header { 6.0 } else { 8.0 },
                self.turn(item).and_then(|turn| {
                    let part_ref = turn.parts.get(part)?;
                    Some(view.render_part(turn, part, part_ref, cx))
                }),
            ),
            Row::Group(item, start, end) => (
                if after_header { 6.0 } else { 8.0 },
                self.turn(item)
                    .map(|turn| view.activity_group(turn, start, end)),
            ),
            Row::Tail(item) => (
                6.0,
                self.turn(item)
                    .and_then(|turn| view.turn_tail(turn, prior(item) && !view.controls.read_only, cx)),
            ),
        };
        div()
            .w_full()
            .min_w_0()
            .pt(px(if ix == 0 { 0.0 } else { gap }))
            .children(element)
            .into_any_element()
    }
}

/// The transcript content as a virtualized list: only items in or near view are laid out, and a
/// streamed chunk remeasures only the items it changed. It observes the chat page but redraws only
/// when what it renders from changed, not on every page change, keystroke or activity-layer frame.
struct TranscriptBody {
    page: Entity<ChatPage>,
    session: DiscussSessionId,
    column_width: Option<Pixels>,
    slots: ActivitySlots,
    model: Option<Rc<TranscriptModel>>,
    list: ListState,
    focus: FocusHandle,
    on_action: TranscriptUiHandler,
    _page_changes: Subscription,
    _ticket_changes: Option<Subscription>,
    _user_changes: Option<Subscription>,
}

impl TranscriptBody {
    fn new(page: Entity<ChatPage>, session: DiscussSessionId, slots: ActivitySlots, cx: &mut Context<Self>) -> Self {
        let page_changes = cx.observe(&page, |body, page, cx| {
            let page = page.read(cx);
            if !page.transcript_is_displayed(body.session) {
                return;
            }
            let inputs = page.transcript_inputs(body.session, cx);
            if body.model.as_ref().map(|model| &model.inputs) != Some(&inputs) {
                body.apply(inputs);
                cx.notify();
            }
        });
        let list = ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW));
        list.set_follow_mode(FollowMode::Tail);
        let on_action = ChatPage::transcript_handler(page.downgrade(), session);
        let ticket_changes =
            crate::components::project_store::ProjectStore::watch_tickets(cx, |body: &mut Self, cx| {
                body.list.remeasure();
                cx.notify();
            });
        let user_changes = crate::components::project_store::ProjectStore::watch_user(
            hermes::UserUnit::State,
            cx,
            |body: &mut Self, cx| {
                body.list.remeasure();
                cx.notify();
            },
        );
        // Scrolling up to the first rows asks for the page of saved history before them.
        list.set_scroll_handler({
            let on_action = Arc::clone(&on_action);
            move |event, _, cx| {
                if event.is_scrolled && !event.is_following_tail && event.visible_range.start < EARLIER_TRIGGER_ROWS {
                    on_action(TranscriptUiAction::LoadEarlier(session), cx);
                }
            }
        });
        Self {
            page,
            session,
            column_width: None,
            slots,
            model: None,
            list,
            focus: cx.focus_handle(),
            on_action,
            _page_changes: page_changes,
            _ticket_changes: ticket_changes,
            _user_changes: user_changes,
        }
    }

    /// Adopts new inputs, telling the list which items changed so unchanged ones keep their measurements.
    fn apply(&mut self, inputs: TranscriptInputs) {
        let model = TranscriptModel::new(inputs, self.model.as_deref());
        let old = self.model.as_deref();
        let old_len = old.map_or(0, |old| old.rows.len());
        let new_len = model.rows.len();
        // Rows up to `same` are the same rows as before; only those whose content changed are re-measured.
        let same = old.map_or(0, |old| {
            old.rows
                .iter()
                .zip(&model.rows)
                .take_while(|(before, after)| before == after)
                .count()
        });
        // Rows after the change that kept their place from the end, as when earlier history is put in front.
        let kept = old.map_or(0, |old| {
            (1..=old_len.min(new_len) - same)
                .take_while(|back| old.tail_key(old_len - back) == model.tail_key(new_len - back))
                .count()
        });
        if let Some(old) = old {
            let leading = (0..same).map(|ix| (ix, ix));
            let trailing = (1..=kept).map(|back| (old_len - back, new_len - back));
            for (old_ix, ix) in leading.chain(trailing) {
                if model.row_changed(old, old_ix, ix) {
                    self.list.remeasure_items(old_ix..old_ix + 1);
                }
            }
        }
        if same + kept < old_len || same + kept < new_len {
            let replaced = same..old_len - kept;
            // The list would jump to the start of replaced rows it was showing; stay on the first kept row.
            let hold = kept > 0 && !self.list.is_following_tail() && {
                let top = self.list.logical_scroll_top().item_ix;
                replaced.contains(&top)
            };
            self.list.splice(replaced, new_len - same - kept);
            if hold {
                self.list.scroll_to(ListOffset {
                    item_ix: new_len - kept,
                    offset_in_item: px(0.0),
                });
            }
        }
        // Text settings and the image folder can change every row's height.
        if old.is_some_and(|old| {
            old.inputs.reading != model.inputs.reading || old.inputs.image_dir != model.inputs.image_dir
        }) {
            self.list.remeasure();
        }
        self.model = Some(Rc::new(model));
    }
}

fn can_scroll_to_latest(list: &ListState) -> bool {
    !list.is_following_tail() && list.max_offset_for_scrollbar().y + list.scroll_px_offset_for_scrollbar().y > px(1.0)
}

impl Render for TranscriptBody {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.slots.clear();
        if self.model.is_none() {
            let inputs = self.page.read(cx).transcript_inputs(self.session, cx);
            self.apply(inputs);
        }
        let header = self
            .model
            .as_deref()
            .map(|model| render_history_header(self.session, &model.inputs, &self.on_action, cx));
        let weak = cx.weak_entity();
        let items = list(self.list.clone(), move |ix, _, cx| {
            let Some(body) = weak.upgrade() else {
                return div().into_any_element();
            };
            let body = body.read(cx);
            let (model, column_width, slots, on_action) = (
                body.model.clone(),
                body.column_width,
                body.slots.clone(),
                Arc::clone(&body.on_action),
            );
            match model {
                Some(model) => model.render_list_item(ix, column_width, &slots, &on_action, cx),
                None => div().into_any_element(),
            }
        })
        .size_full();
        let can_jump = can_scroll_to_latest(&self.list);
        let list = self.list.clone();
        let weak = cx.weak_entity();
        let measure = gpui::canvas(
            move |bounds, _, cx| {
                let width = bounds.size.width;
                let scroll_changed = can_jump != can_scroll_to_latest(&list);
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |body, cx| {
                        let width = (width > px(0.0)).then_some(width);
                        if body.column_width != width || scroll_changed {
                            body.column_width = width;
                            cx.notify();
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .w_full()
        .h_0();
        let jump = can_jump.then(|| {
            let focus = self.focus.clone();
            div().flex().flex_shrink_0().justify_end().child(
                scroll_link("transcript-scroll-bottom", labels::SCROLL_TO_BOTTOM, cx).on_activate(cx.listener(
                    move |body, _, window, cx| {
                        body.list.set_follow_mode(FollowMode::Tail);
                        window.focus(&focus, cx);
                        cx.notify();
                    },
                )),
            )
        });
        div()
            .id("chat-saved-history")
            .aria_label(labels::SAVED_HISTORY)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .children(header)
            .child(div().flex_1().min_h_0().min_w_0().child(items))
            .children(jump)
            .child(measure)
    }
}

/// The lines above the transcript items: loading, failure with Retry, a truncation mark, or "no turns".
fn render_history_header(
    id: DiscussSessionId,
    inputs: &TranscriptInputs,
    on_action: &TranscriptUiHandler,
    cx: &App,
) -> AnyElement {
    let projection = inputs.projection.as_ref();
    let mut header = div().flex().flex_col().gap_2().min_w_0();
    match &inputs.history {
        Some(HistoryLoad::Loading) => header = header.child(labels::HISTORY_LOADING),
        Some(HistoryLoad::Failed(error)) => {
            header = header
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
            earlier,
        }) => {
            match earlier {
                EarlierHistory::None => {}
                EarlierHistory::Loading => {
                    header = header.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::EARLIER_LOADING),
                    )
                }
                EarlierHistory::Available => {
                    header = header.child(
                        div().child(
                            Button::new("chat-history-earlier")
                                .label(labels::LOAD_EARLIER)
                                .on_click({
                                    let on_action = Arc::clone(on_action);
                                    move |_, _, app| on_action(TranscriptUiAction::LoadEarlier(id), app)
                                }),
                        ),
                    )
                }
            }
            let starts_with_boundary = projection.is_some_and(|history| {
                matches!(
                    history.items().front(),
                    Some(TranscriptItem::Boundary(
                        BoundaryReason::HistoryTruncated { .. } | BoundaryReason::ProjectionLimit { .. }
                    ))
                )
            });
            if *bounded_window && !starts_with_boundary {
                header = header.child(render_boundary(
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
                header = header.child(labels::NO_SAVED_TURNS);
            }
        }
        None => header = header.child(labels::HISTORY_NOT_LOADED),
    }
    header.into_any_element()
}

pub(super) fn markdown_view(
    turn: &Turn,
    part_index: usize,
    markdown: &str,
    on_action: &TranscriptUiHandler,
    settings: Option<&AssistantReadingSettings>,
    image_dir: Option<&Path>,
    column_width: Option<Pixels>,
) -> AnyElement {
    let (front_matter, markdown) =
        front_matter::split(markdown).map_or((None, markdown), |(map, body)| (Some(map), body));
    let session = turn_session(&turn.identity);
    let table_action_id = element_key("chat-expand-table", &turn.identity, part_index);
    let on_expand: TranscriptExpansionHandler = {
        let on_action = Arc::clone(on_action);
        Arc::new(move |expansion, app| on_action(TranscriptUiAction::Expand(expansion), app))
    };
    // A file the agent linked to opens in the file viewer; any other link opens only when it is a web link.
    let on_file = Arc::clone(on_action);
    let view = TextView::markdown(
        element_key("chat-markdown", &turn.identity, part_index),
        markdown.to_owned(),
    )
    .on_link_click(move |url, event, window, cx| match file_link(url) {
        Some(path) if link_activates(event) => on_file(TranscriptUiAction::OpenFile(path), cx),
        Some(_) => {}
        None => open_web_link(url, event, window, cx),
    })
    .image_source(safe_image_source as fn(&SharedUri) -> ImageSource)
    .plugin(SafeImagePlugin {
        session,
        turn: turn.identity.clone(),
        part_index,
        on_expand,
        image_dir: image_dir.map(Path::to_path_buf),
        column_width,
    })
    .plugin(crate::chat::fullscreen::YachLinkPlugin {
        on_action: Arc::clone(on_action),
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
    let on_diagram = Arc::clone(on_action);
    let body = styled_with_diagram_expansion(
        with_code_sample_headers(view, settings),
        settings,
        Some(Arc::new(move |image, cx| {
            on_diagram(
                TranscriptUiAction::Expand(TranscriptExpansion::Diagram { session, image }),
                cx,
            );
        })),
        markdown_state(&turn.lifecycle),
    );
    front_matter::with_table(front_matter, None, body)
}

fn markdown_state(lifecycle: &TurnLifecycle) -> MarkdownState {
    match lifecycle {
        TurnLifecycle::Streaming => MarkdownState::Streaming,
        TurnLifecycle::Complete | TurnLifecycle::Stopped(_) | TurnLifecycle::Failed(_) => MarkdownState::Complete,
    }
}

fn with_code_sample_headers(view: TextView, settings: Option<&AssistantReadingSettings>) -> TextView {
    let settings = settings.cloned();
    view.markdown_block_parser(|node, context| {
        let markdown::mdast::Node::Code(code) = node else {
            return None;
        };
        if code.lang.as_deref() == Some("mermaid") {
            return None;
        }
        let data = (
            code.lang.clone(),
            code.value.clone(),
            code.position.as_ref()?.start.offset,
        );
        Some(
            MarkdownNode::new("chat-code-sample", data)
                .text(code.value.clone())
                .markdown(context.node_source(node)?.to_owned()),
        )
    })
    .markdown_block_renderer("chat-code-sample", move |node, _, cx| {
        let Some((language, code, offset)) = node.data::<(Option<String>, String, usize)>() else {
            return div();
        };
        let copy = code.clone();
        let body = TextView::markdown(
            ("chat-code-sample-body", *offset),
            code_block_markdown(language.as_deref(), code),
        );
        div()
            .relative()
            .w_full()
            .min_w_0()
            .child(TypographyPairing::assistant_code_with_header(body, settings.as_ref()))
            .child(
                div()
                    .absolute()
                    .top_2()
                    .left_4()
                    .right_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .children(language.clone()),
                    )
                    .child(
                        Button::new(("chat-copy-code", *offset))
                            .outline()
                            .small()
                            .icon(IconName::Copy)
                            .tooltip(labels::COPY_CODE)
                            .accessibility_label(labels::COPY_CODE)
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            }),
                    ),
            )
    })
}

/// A message image part (sent with a user turn or carried in a reply) as a thumbnail.
pub(super) fn render_image(
    turn: &TurnIdentity,
    part_index: usize,
    mime_type: Option<&str>,
    data: Option<&str>,
    uri: Option<&str>,
    on_action: &TranscriptUiHandler,
    column_width: Option<Pixels>,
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
    MessageImage {
        id: element_key("chat-image", turn, part_index),
        source,
        column_width,
        open: Box::new(move |app| {
            on_action(
                TranscriptUiAction::Expand(TranscriptExpansion::Image {
                    session,
                    source: expanded_source.clone(),
                    alt: labels::IMAGE_ALT.to_owned(),
                }),
                app,
            );
        }),
    }
    .into_any_element()
}

fn turn_session(identity: &TurnIdentity) -> DiscussSessionId {
    match identity {
        TurnIdentity::Live { session, .. } | TurnIdentity::Persisted { session, .. } => *session,
    }
}

pub(super) fn plan_markdown(entries: &[PlanEntry]) -> String {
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
        BoundaryReason::PersistedLiveOverlapUnknown => labels::PERSISTED_LIVE_BOUNDARY.to_owned(),
        BoundaryReason::HistoryTruncated { .. } => labels::HISTORY_BOUNDARY.to_owned(),
        BoundaryReason::Reconnected { .. } => labels::RECONNECTED_BOUNDARY.to_owned(),
        BoundaryReason::ProjectionLimit { .. } => labels::PROJECTION_LIMIT.to_owned(),
        BoundaryReason::ProviderChanged { provider } => labels::provider_changed(provider),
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
        DispatchProjection::Notice { title, description } => Some(
            div()
                .flex()
                .gap_2()
                .text_size(px(13.0))
                .text_color(cx.theme().muted_foreground)
                .child(title.clone())
                .children(description.clone())
                .into_any_element(),
        ),
        DispatchProjection::PlanUpdate { part, .. } => Some(match part {
            MessagePart::Plan(entries) => text_view("chat-plan".into(), plan_markdown(entries), None),
            MessagePart::Markdown(text) => text_view("chat-plan".into(), text.clone(), None),
            _ => return None,
        }),
        DispatchProjection::Compaction {
            running,
            summary,
            error,
            ..
        } => {
            let mut line = div()
                .flex()
                .flex_col()
                .text_size(px(13.0))
                .text_color(cx.theme().muted_foreground);
            if *running {
                line = line.child(labels::COMPACTING_CONTEXT);
            } else {
                for part in summary.iter().flatten() {
                    match part {
                        MessagePart::Markdown(text) => {
                            line = line.child(text_view("chat-compaction".into(), text.clone(), None))
                        }
                        MessagePart::Code { source, .. } => line = line.child(code_text(source.clone())),
                        MessagePart::ResourceLink { name, uri } => {
                            line = line.child(name.clone()).child(code_text(uri.clone()))
                        }
                        _ => {}
                    }
                }
                if let Some(Some(error)) = error {
                    line = line.child(error.clone());
                }
            }
            Some(line.into_any_element())
        }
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

    fn activity_turn(parts: Vec<MessagePart>, lifecycle: TurnLifecycle) -> Turn {
        Turn {
            identity: turn(DiscussSessionId::new(), 0),
            speaker: Speaker::Assistant,
            persisted_role: None,
            author: None,
            parts: parts.into_iter().map(Into::into).collect(),
            lifecycle,
            has_hidden_structured_content: false,
            unreadable: false,
            at_ms: None,
            ended_at_ms: None,
        }
    }

    #[test]
    fn activity_groups_are_separated_by_prose_and_follow_visibility() {
        let turn = activity_turn(
            vec![
                MessagePart::Thought("a".into()),
                MessagePart::Thought("b".into()),
                MessagePart::Markdown("prose".into()),
                MessagePart::Thought("c".into()),
            ],
            TurnLifecycle::Complete,
        );
        let mut settings = AssistantReadingSettings::default();
        let mut controls = TranscriptControls::default();
        assert_eq!(
            activity_rows(&turn, &controls, &settings, &[]),
            vec![ItemRow::Group(0, 2), ItemRow::Part(2), ItemRow::Group(3, 4)]
        );
        settings.thinking = AssistantDisplayPreference::AlwaysShow;
        assert_eq!(
            activity_rows(&turn, &controls, &settings, &[]),
            vec![
                ItemRow::Group(0, 2),
                ItemRow::Part(0),
                ItemRow::Part(1),
                ItemRow::Part(2),
                ItemRow::Group(3, 4),
                ItemRow::Part(3)
            ]
        );
        controls.toggle_group(
            ToolIdentity {
                turn: turn.identity.clone(),
                part_index: 0,
            },
            true,
        );
        assert_eq!(
            activity_rows(&turn, &controls, &settings, &[]),
            vec![
                ItemRow::Group(0, 2),
                ItemRow::Part(2),
                ItemRow::Group(3, 4),
                ItemRow::Part(3)
            ]
        );
    }

    #[test]
    fn activity_counts_follow_streamed_parts_and_group_state_shifts() {
        let mut turn = activity_turn(vec![MessagePart::Thought("a".into())], TurnLifecycle::Streaming);
        let settings = AssistantReadingSettings::default();
        let mut controls = TranscriptControls::default();
        assert_eq!(activity_counts(&turn, 0, 1, &[]), (1, 0, 0));
        assert!(controls.group_expanded(&turn, 0, 1, &settings, &[]));
        turn.parts.push(MessagePart::Thought("b".into()).into());
        assert_eq!(activity_counts(&turn, 0, 2, &[]), (2, 0, 0));
        controls.toggle_group(
            ToolIdentity {
                turn: turn.identity.clone(),
                part_index: 0,
            },
            true,
        );
        controls.shift_parts(&turn.identity, 1);
        turn.parts
            .insert(0, MessagePart::Markdown("before".into()).into());
        assert!(!controls.group_expanded(&turn, 1, 3, &settings, &[]));
        controls.retain_projection(&VecDeque::new());
        assert!(controls.expanded_groups.is_empty());
    }

    fn reported_tool_turn() -> Turn {
        use corv::{AcpAgentMessagePayload, AcpDispatchPayload, DiscussStreamEvent};

        let session = DiscussSessionId::new();
        let event = Arc::new(DiscussStreamEvent::AgentMessage {
            discuss_session_id: session,
            acp_session_id: "provider-session".into(),
            turn_usage: None,
            turn_author: None,
            payload: AcpAgentMessagePayload::Dispatch {
                session_id: "provider-session".into(),
                dispatch: AcpDispatchPayload::Notification {
                    method: "session/update".into(),
                    params: serde_json::json!({"sessionId":"provider-session", "update": {
                        "sessionUpdate":"tool_call", "toolCallId":"read", "title":"Read"
                    }}),
                },
            },
        });
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 0, 0, 0, &[event]);
        let Some(TranscriptItem::Turn(tool_turn)) = projection.items().front() else {
            panic!("tool turn missing");
        };
        tool_turn.clone()
    }

    #[test]
    fn subagent_toggle_splits_a_collapsed_group_at_the_delegation() {
        use corv::DiscussSubagentSurfaceState;

        let mut turn = reported_tool_turn();
        turn.lifecycle = TurnLifecycle::Complete;
        let delegated = turn.parts[0].clone();
        if let MessagePart::ToolCall(tool) = &*delegated {
            let mut ordinary = tool.clone();
            ordinary.id = Some("ordinary".into());
            let ordinary = MessagePart::ToolCall(ordinary).into();
            turn.parts = vec![ordinary; 8];
            turn.parts[3] = delegated;
        } else {
            panic!("tool call missing");
        }
        let subagents = [DiscussSubagentRecord {
            capture_id: "read".into(),
            child_session_id: None,
            agent_name: "Reviewer".into(),
            description: None,
            fallback_capability: None,
            surface_state: DiscussSubagentSurfaceState::Done,
            last_updated_at: 0,
        }];
        let settings = AssistantReadingSettings::default();
        let mut controls = TranscriptControls::default();
        controls.toggle_group(
            ToolIdentity {
                turn: turn.identity.clone(),
                part_index: 0,
            },
            true,
        );
        assert_eq!(
            activity_rows(&turn, &controls, &settings, &subagents),
            [ItemRow::Group(0, 8)]
        );
        controls.toggle_subagents(turn.identity.clone());
        assert_eq!(
            activity_rows(&turn, &controls, &settings, &subagents),
            [ItemRow::Group(0, 3), ItemRow::Part(3), ItemRow::Group(4, 8)]
        );
        assert_eq!(activity_counts(&turn, 0, 8, &subagents), (0, 7, 1));
        assert_eq!(activity_counts(&turn, 0, 3, &subagents), (0, 3, 0));
        assert_eq!(activity_counts(&turn, 4, 8, &subagents), (0, 4, 0));
        let selected = ToolIdentity {
            turn: turn.identity.clone(),
            part_index: 3,
        };
        controls.select_tool(selected.clone());
        let items = VecDeque::from([TranscriptItem::Turn(turn.clone())]);
        assert_eq!(
            controls.visible_selected_tool(&items, &settings, &subagents),
            Some(&selected)
        );
        controls.toggle_subagents(turn.identity.clone());
        assert_eq!(controls.visible_selected_tool(&items, &settings, &subagents), None);
        assert_eq!(
            activity_rows(&turn, &controls, &settings, &subagents),
            [ItemRow::Group(0, 8)]
        );
    }

    #[test]
    fn default_group_shows_only_visible_members_and_peek_shows_all() {
        let mut turn = reported_tool_turn();
        turn.parts
            .insert(0, MessagePart::Thought("thinking".into()).into());
        turn.parts
            .push(MessagePart::Markdown("prose".into()).into());
        let settings = AssistantReadingSettings {
            thinking: AssistantDisplayPreference::AlwaysHide,
            tool_calls: AssistantDisplayPreference::AlwaysShow,
            ..AssistantReadingSettings::default()
        };
        let mut controls = TranscriptControls::default();
        assert_eq!(
            activity_rows(&turn, &controls, &settings, &[]),
            vec![ItemRow::Group(0, 2), ItemRow::Part(1), ItemRow::Part(2)]
        );
        let identity = ToolIdentity {
            turn: turn.identity.clone(),
            part_index: 0,
        };
        controls.toggle_group(identity.clone(), true);
        assert_eq!(
            activity_rows(&turn, &controls, &settings, &[]),
            vec![ItemRow::Group(0, 2), ItemRow::Part(2)]
        );
        controls.toggle_group(identity, false);
        assert_eq!(
            activity_rows(&turn, &controls, &settings, &[]),
            vec![
                ItemRow::Group(0, 2),
                ItemRow::Part(0),
                ItemRow::Part(1),
                ItemRow::Part(2)
            ]
        );
        assert_eq!(activity_counts(&turn, 0, 2, &[]), (1, 1, 0));
    }

    #[test]
    fn markdown_streaming_ends_on_every_terminal_turn_lifecycle() {
        assert_eq!(markdown_state(&TurnLifecycle::Streaming), MarkdownState::Streaming);
        assert_eq!(markdown_state(&TurnLifecycle::Complete), MarkdownState::Complete);
        assert_eq!(
            markdown_state(&TurnLifecycle::Stopped("cancelled".into())),
            MarkdownState::Complete
        );
        assert_eq!(
            markdown_state(&TurnLifecycle::Failed("disconnected".into())),
            MarkdownState::Complete
        );
    }

    fn turn(session: DiscussSessionId, offset: u64) -> TurnIdentity {
        TurnIdentity::Live {
            session,
            generation: 1,
            offset,
        }
    }

    #[test]
    fn subagent_disclosure_can_show_finished_turns() {
        let session = DiscussSessionId::new();
        let turn = turn(session, 0);
        let mut controls = TranscriptControls::default();
        let default = AssistantDisplayPreference::Default;
        assert!(!display_visible(default, false, controls.subagents_toggled(&turn)));
        controls.toggle_subagents(turn.clone());
        assert!(display_visible(default, false, controls.subagents_toggled(&turn)));
    }

    #[test]
    fn always_hide_hides_streaming_turns_but_lets_the_reader_peek() {
        let hide = AssistantDisplayPreference::AlwaysHide;
        assert!(!display_visible(hide, true, false));
        assert!(display_visible(hide, true, true));
        assert!(display_visible(hide, false, true));
        assert!(!display_toggle_disabled(hide, true));
        assert!(display_toggle_disabled(AssistantDisplayPreference::AlwaysShow, false));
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
        controls.toggle_subagents(turn.clone());
        controls.toggle_tool(tool.clone());
        controls.select_tool(tool.clone());
        controls.retain_projection(&VecDeque::new());

        assert!(!controls.subagents_toggled(&turn));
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
