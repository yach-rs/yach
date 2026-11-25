use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use corv::{DiscussError, DiscussSessionId, DiscussSubagentRecord};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FollowMode, ImageSource, InteractiveElement as _, IntoElement,
    ListAlignment, ListState, ParentElement as _, Pixels, Render, SharedUri, StatefulInteractiveElement as _,
    StyleRefinement, Styled as _, Subscription, Window, div, list, px,
};
use gpui_kit::base::text::TextView;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::TableData;

use {
    crate::application::TypographyPairing, crate::application::theme::code_text, crate::chat::fullscreen::MessageImage,
    crate::chat::fullscreen::SafeImagePlugin, crate::chat::fullscreen::open_web_link,
    crate::chat::fullscreen::safe_image_source, crate::chat::page::ChatPage,
    crate::chat::transcript_rows::ActivityLayer, crate::chat::transcript_rows::ActivitySlots,
    crate::chat::transcript_turn::error_block, crate::chat::view_model::BoundaryReason,
    crate::chat::view_model::DispatchProjection, crate::chat::view_model::MessagePart,
    crate::chat::view_model::PlanEntry, crate::chat::view_model::Speaker, crate::chat::view_model::ToolCall,
    crate::chat::view_model::ToolIdentity, crate::chat::view_model::TranscriptItem,
    crate::chat::view_model::TranscriptProjection, crate::chat::view_model::Turn,
    crate::chat::view_model::TurnIdentity, crate::chat::view_model::TurnLifecycle,
    crate::chat::view_model::image_data_url, crate::chat::view_model::is_safe_image_source,
    crate::chat::view_model::turn_plain_text, crate::components::Button, crate::labels::chat as labels,
    crate::settings::store::AssistantDisplayPreference, crate::settings::store::AssistantReadingSettings,
};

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
    Ready { turn_count: usize, bounded_window: bool },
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
                },
                Self::Ready {
                    turn_count: right_count,
                    bounded_window: right_bounded,
                },
            ) => left_count == right_count && left_bounded == right_bounded,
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TranscriptAction {
    ToggleTools(TurnIdentity),
    ToggleSubagents(TurnIdentity),
    ToggleThoughts(TurnIdentity),
    ToggleTool(ToolIdentity),
    SelectTool(ToolIdentity),
}

pub(crate) enum TranscriptUiAction {
    Action(TranscriptAction),
    SaveResponse(TurnIdentity, String),
    Expand(TranscriptExpansion),
    RetryHistory(DiscussSessionId),
    RetryMessage(TurnIdentity),
}

pub(crate) type TranscriptUiHandler = Arc<dyn Fn(TranscriptUiAction, &mut App) + Send + Sync>;

pub(super) type TranscriptExpansionHandler = Arc<dyn Fn(TranscriptExpansion, &mut App) + Send + Sync>;

#[derive(Clone, Default, PartialEq)]
pub(crate) struct TranscriptControls {
    /// Finished turns whose tool calls the reader chose to show; a streaming turn always shows them.
    shown_tools: HashSet<TurnIdentity>,
    /// Finished turns whose subagent delegations the reader chose to show.
    shown_subagents: HashSet<TurnIdentity>,
    visible_thoughts: HashSet<TurnIdentity>,
    expanded_tools: HashSet<ToolIdentity>,
    selected_tool: Option<ToolIdentity>,
    pub(super) read_only: bool,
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

    pub(crate) fn toggle_subagents(&mut self, identity: TurnIdentity) {
        if !self.shown_subagents.remove(&identity) {
            self.shown_subagents.insert(identity);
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
                let Some(MessagePart::ToolCall(tool)) = turn.parts.get(selected.part_index) else {
                    return false;
                };
                turn.identity == selected.turn && self.row_visible(turn, is_delegation(tool, subagents), settings)
            })
            .then_some(selected)
    }

    /// Whether a tool row in this turn shows: delegations follow the subagent setting and toggle,
    /// other tool calls the tool setting and toggle.
    pub(super) fn row_visible(&self, turn: &Turn, delegation: bool, settings: &AssistantReadingSettings) -> bool {
        let active = turn.lifecycle == TurnLifecycle::Streaming;
        if delegation {
            display_visible(
                settings.subagents,
                active,
                self.shown_subagents.contains(&turn.identity),
            )
        } else {
            display_visible(settings.tool_calls, active, self.shown_tools.contains(&turn.identity))
        }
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
        self.shown_subagents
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

    /// Whether the reader chose to show this turn's tool calls.
    pub(super) fn tools_toggled(&self, identity: &TurnIdentity) -> bool {
        self.shown_tools.contains(identity)
    }

    /// Whether the reader chose to show this turn's subagent delegations.
    pub(super) fn subagents_toggled(&self, identity: &TurnIdentity) -> bool {
        self.shown_subagents.contains(identity)
    }

    /// Whether the reader chose to show this turn's thinking.
    pub(super) fn thoughts_toggled(&self, identity: &TurnIdentity) -> bool {
        self.visible_thoughts.contains(identity)
    }

    pub(super) fn tool_expanded(&self, identity: &ToolIdentity) -> bool {
        self.expanded_tools.contains(identity)
    }
}

/// Whether this tool call delegated work to one of the session's subagents.
pub(super) fn is_delegation(tool: &ToolCall, subagents: &[DiscussSubagentRecord]) -> bool {
    subagents.iter().any(|record| tool.launched(record))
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

/// One session's transcript: a cached body with an activity layer drawn over it. Running marks
/// animate in the layer, so their per-frame redraws never re-render the transcript itself.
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

/// What one transcript render draws from, with each item's preceding-user-text flag worked out once.
struct TranscriptModel {
    inputs: TranscriptInputs,
    prior_user_text: Vec<bool>,
}

impl TranscriptModel {
    fn new(inputs: TranscriptInputs) -> Self {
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
        Self {
            inputs,
            prior_user_text,
        }
    }

    fn items(&self) -> Option<&VecDeque<TranscriptItem>> {
        self.inputs
            .projection
            .as_ref()
            .map(TranscriptProjection::items)
    }

    /// Item `ix` with the gap above it, for the virtualized list.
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
        let prior_user_text = self.prior_user_text.get(ix).copied().unwrap_or(false);
        let element = self
            .items()
            .and_then(|items| items.get(ix))
            .and_then(|item| render_item(item, prior_user_text, &view, projection, cx));
        div()
            .w_full()
            .min_w_0()
            .pt(px(if ix == 0 { 0.0 } else { ITEM_GAP }))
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
    on_action: TranscriptUiHandler,
    _page_changes: Subscription,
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
        Self {
            page,
            session,
            column_width: None,
            slots,
            model: None,
            list,
            on_action,
            _page_changes: page_changes,
        }
    }

    /// Adopts new inputs, telling the list which items changed so unchanged ones keep their measurements.
    fn apply(&mut self, inputs: TranscriptInputs) {
        let model = TranscriptModel::new(inputs);
        let old = self.model.as_deref();
        let old_items = old.and_then(TranscriptModel::items);
        let new_items = model.items();
        let old_len = old_items.map_or(0, VecDeque::len);
        let new_len = new_items.map_or(0, VecDeque::len);
        let unchanged = match (old_items, new_items) {
            (Some(old), Some(new)) => old
                .iter()
                .zip(new)
                .take_while(|(old, new)| old == new)
                .count(),
            _ => 0,
        };
        if old_len == new_len {
            if unchanged < new_len {
                self.list.remeasure_items(unchanged..new_len);
            }
        } else {
            self.list.splice(unchanged..old_len, new_len - unchanged);
        }
        let layout_changed = old.is_some_and(|old| {
            let (old, new) = (&old.inputs, &model.inputs);
            old.controls != new.controls
                || old.reading != new.reading
                || old.subagents != new.subagents
                || old.turn_active != new.turn_active
                || old.image_dir != new.image_dir
        });
        if layout_changed {
            self.list.remeasure();
        }
        self.model = Some(Rc::new(model));
    }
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
        let weak = cx.weak_entity();
        let measure = gpui::canvas(
            move |bounds, _, cx| {
                let width = bounds.size.width;
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |body, cx| {
                        let width = (width > px(0.0)).then_some(width);
                        if body.column_width != width {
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
        div()
            .id("chat-saved-history")
            .aria_label(labels::SAVED_HISTORY)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(measure)
            .children(header)
            .child(div().flex_1().min_h_0().min_w_0().child(items))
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
    .on_link_click(open_web_link)
    .image_source(safe_image_source as fn(&SharedUri) -> ImageSource)
    .plugin(SafeImagePlugin {
        session,
        turn: turn.identity.clone(),
        part_index,
        on_expand,
        image_dir: image_dir.map(Path::to_path_buf),
        column_width,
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

pub(super) fn text_view(id: String, markdown: String, settings: Option<&AssistantReadingSettings>) -> AnyElement {
    style_assistant_view(TextView::markdown(id, markdown).on_link_click(open_web_link), settings)
}

fn style_assistant_view(view: TextView, settings: Option<&AssistantReadingSettings>) -> AnyElement {
    match settings {
        Some(settings) => TypographyPairing::assistant_content(view, settings).into_any_element(),
        None => view.into_any_element(),
    }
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
                        MessagePart::Markdown(text) => line = line.child(text.clone()),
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
        let default = AssistantDisplayPreference::Default;
        assert!(!display_visible(default, false, controls.tools_toggled(&turn)));
        assert!(!display_visible(default, false, controls.thoughts_toggled(&turn)));
        controls.toggle_tools(turn.clone());
        controls.toggle_thoughts(turn.clone());
        assert!(display_visible(default, false, controls.tools_toggled(&turn)));
        assert!(display_visible(default, false, controls.thoughts_toggled(&turn)));
        assert!(display_visible(default, true, controls.tools_toggled(&turn)));
        assert!(display_visible(default, true, controls.thoughts_toggled(&turn)));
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
        controls.toggle_tools(turn.clone());
        controls.toggle_thoughts(turn.clone());
        controls.toggle_tool(tool.clone());
        controls.select_tool(tool.clone());
        controls.retain_projection(&VecDeque::new());

        assert!(!controls.tools_toggled(&turn));
        assert!(!controls.thoughts_toggled(&turn));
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
