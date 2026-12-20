//! Tool and subagent rows, their status chips, and the transcript activity overlay.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use agent_client_protocol::v1::schema::{ToolCallStatus, ToolKind};
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, AvailableSpace, Bounds, ContentMask, Context, Div,
    Element, ElementId, Entity, GlobalElementId, InspectorElementId, IntoElement, LayoutId, ParentElement as _, Pixels,
    Render, StyleRefinement, Styled as _, TimedTransformation, Transformation, Window, div,
    prelude::FluentBuilder as _, px, size, svg,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};

use {
    crate::application::theme::code_text, crate::chat::transcript::LUCIDE_BOT_SVG,
    crate::chat::transcript::LUCIDE_PENCIL_SVG, crate::chat::transcript::LUCIDE_WRENCH_SVG,
    crate::chat::transcript::PHOSPHOR_BRAIN_SVG, crate::chat::transcript::TranscriptAction,
    crate::chat::transcript::TranscriptUiAction, crate::chat::transcript::TranscriptView,
    crate::chat::transcript::activity_counts, crate::chat::transcript::element_key,
    crate::chat::transcript::plan_markdown, crate::chat::transcript_turn::error_block,
    crate::chat::view_model::DispatchProjection, crate::chat::view_model::MessagePart,
    crate::chat::view_model::ToolCall, crate::chat::view_model::ToolIdentity, crate::chat::view_model::Turn,
    crate::components::Button, crate::components::Icon, crate::components::markdown::text_view,
    crate::labels::chat as labels,
};

/// Metadata kept in the transcript: structured notices and failed provider replies.
pub(super) fn render_metadata(projection: &DispatchProjection, cx: &App) -> Option<AnyElement> {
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

/// Semantic status roles; each also carries a glyph form so colour never speaks alone.
#[derive(Clone, Copy)]
pub(super) enum Tone {
    Active,
    Passed,
    Failed,
    Waiting,
    Plain,
}

/// What the activity layer draws in one recorded slot.
#[derive(Clone, Copy)]
pub(super) enum ActivityKind {
    Spinner,
    /// A live reply clock counting from the turn's start.
    Elapsed(Option<Instant>),
}

impl ActivityKind {
    fn slot_size(self) -> gpui::Size<Pixels> {
        match self {
            Self::Spinner => size(px(14.0), px(14.0)),
            Self::Elapsed(_) => size(px(96.0), px(18.0)),
        }
    }

    fn render(self, id: ElementId, cx: &App) -> AnyElement {
        let theme = cx.theme();
        match self {
            Self::Spinner => running_indicator(cx),
            Self::Elapsed(start) => {
                let clock = div()
                    .text_size(px(12.0))
                    .text_color(theme.muted_foreground)
                    .whitespace_nowrap()
                    .child(labels::reply_live_elapsed(start.map(|start| start.elapsed())));
                if start.is_some() {
                    clock
                        .with_animation(
                            id,
                            Animation::new(Duration::from_secs(1))
                                .repeat()
                                .with_max_fps(1.0),
                            |clock, _| clock,
                        )
                        .into_any_element()
                } else {
                    clock.into_any_element()
                }
            }
        }
    }
}

/// GPUI animates this retained SVG without invalidating its view on each tick.
fn running_indicator(cx: &App) -> AnyElement {
    svg()
        .path(IconName::Loader.path())
        .size(px(14.0))
        .text_color(cx.theme().cyan)
        .with_timed_transformation(TimedTransformation::rotation(
            Duration::from_millis(800),
            Transformation::default(),
        ))
        .into_any_element()
}

#[derive(Clone)]
struct ActivitySlot {
    id: ElementId,
    kind: ActivityKind,
    bounds: Bounds<Pixels>,
    mask: ContentMask<Pixels>,
}

/// The running marks a transcript body placed in its last layout. The body records them and
/// the activity layer draws them, so their per-frame redraws never dirty the body.
#[derive(Clone, Default)]
pub(super) struct ActivitySlots(Rc<RefCell<Vec<ActivitySlot>>>);

impl ActivitySlots {
    /// Forgets the previous layout's slots; the body calls it each time it renders again.
    pub(super) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// A fixed-size placeholder that records where its mark lands.
    pub(super) fn slot(&self, id: impl Into<ElementId>, kind: ActivityKind) -> AnyElement {
        SlotElement {
            id: id.into(),
            kind,
            slots: self.clone(),
        }
        .into_any_element()
    }
}

struct SlotElement {
    id: ElementId,
    kind: ActivityKind,
    slots: ActivitySlots,
}

impl Element for SlotElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let slot = self.kind.slot_size();
        let mut spacer = div()
            .w(slot.width)
            .h(slot.height)
            .flex_shrink_0()
            .into_any_element();
        (spacer.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        self.slots.0.borrow_mut().push(ActivitySlot {
            id: self.id.clone(),
            kind: self.kind,
            bounds,
            mask: window.content_mask(),
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

/// Draws a transcript's running marks and elapsed clock over its cached body.
pub(super) struct ActivityLayer {
    slots: ActivitySlots,
}

impl ActivityLayer {
    pub(super) fn new(slots: ActivitySlots) -> Self {
        Self { slots }
    }
}

impl Render for ActivityLayer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        ActivityOverlay(self.slots.clone())
    }
}

struct ActivityOverlay(ActivitySlots);

impl Element for ActivityOverlay {
    type RequestLayoutState = ();
    type PrepaintState = Vec<(ContentMask<Pixels>, AnyElement)>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut fill = div().size_full().into_any_element();
        (fill.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<(ContentMask<Pixels>, AnyElement)> {
        let slots = self.0.0.borrow().clone();
        let mut marks = Vec::new();
        for slot in slots {
            if !slot.bounds.intersects(&slot.mask.bounds) {
                continue;
            }
            let available = match slot.kind {
                ActivityKind::Spinner => slot.bounds.size.map(AvailableSpace::Definite),
                ActivityKind::Elapsed(_) => size(
                    AvailableSpace::MaxContent,
                    AvailableSpace::Definite(slot.bounds.size.height),
                ),
            };
            let mut element = slot.kind.render(slot.id, cx);
            window.with_content_mask(Some(slot.mask), |window| {
                element.prepaint_as_root(slot.bounds.origin, available, window, cx)
            });
            marks.push((slot.mask, element));
        }
        marks
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        marks: &mut Vec<(ContentMask<Pixels>, AnyElement)>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for (mask, element) in marks {
            window.with_content_mask(Some(*mask), |window| element.paint(window, cx));
        }
    }
}

/// Draws a running mark where there is no transcript activity layer.
struct ActivitySpinner;

impl Render for ActivitySpinner {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        running_indicator(cx)
    }
}

/// Defers the animated subtree's layout until its bounds intersect the viewport.
struct VisibleActivitySpinner(ElementId);

impl Element for VisibleActivitySpinner {
    type RequestLayoutState = ();
    type PrepaintState = Option<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        Some(self.0.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut spacer = div().size(px(14.0)).into_any_element();
        (spacer.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        if !bounds.intersects(&window.content_mask().bounds) {
            return None;
        }
        window.with_element_state(
            id.expect(labels::ACTIVITY_SPINNER_HAS_ID),
            |state: Option<Entity<ActivitySpinner>>, window| {
                let view = state.unwrap_or_else(|| cx.new(|_| ActivitySpinner));
                let mut element = view
                    .clone()
                    .cached(StyleRefinement::default().size(px(14.0)))
                    .into_any_element();
                element.prepaint_as_root(bounds.origin, bounds.size.map(AvailableSpace::Definite), window, cx);
                (Some(element), view)
            },
        )
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        element: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(element) = element {
            element.paint(window, cx);
        }
    }
}

/// A status word with its glyph; a running mark goes to the activity layer when there is one.
pub(super) fn status_chip(
    tone: Tone,
    word: &'static str,
    id: String,
    activity: Option<&ActivitySlots>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (glyph, color) = match tone {
        Tone::Active => (
            Some(match activity {
                Some(activity) => activity.slot(id, ActivityKind::Spinner),
                None => div()
                    .size(px(14.0))
                    .child(VisibleActivitySpinner(id.into()))
                    .into_any_element(),
            }),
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

impl TranscriptView<'_> {
    pub(super) fn activity_group(&self, turn: &Turn, start: usize, end: usize) -> AnyElement {
        let identity = ToolIdentity {
            turn: turn.identity.clone(),
            part_index: start,
        };
        let expanded = self
            .controls
            .group_expanded(turn, start, end, self.settings, self.subagents);
        let (thoughts, tools, subagents) = activity_counts(turn, start, end, self.subagents);
        let on_action = Arc::clone(self.on_action);
        let button = Button::new(element_key("chat-activity-group", &turn.identity, start))
            .text()
            .icon(if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .label(labels::activity_summary(thoughts, tools, subagents))
            .on_click(move |_, _, app| {
                on_action(
                    TranscriptUiAction::Action(TranscriptAction::ToggleGroup(identity.clone(), expanded)),
                    app,
                )
            });
        div().flex().child(button).into_any_element()
    }

    pub(super) fn tool_row(
        &self,
        tool: &ToolCall,
        identity: ToolIdentity,
        expanded: bool,
        selected: bool,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (tone, word) = tool_status(tool.status);
        // A delegation names its agent and task; other calls keep the provider's title.
        let delegate = self.subagents.iter().find(|record| tool.launched(record));
        let title = match delegate {
            Some(record) => labels::subagent_row_title(
                tool.input_text(&["agent", "subagent_type"])
                    .unwrap_or(&record.agent_name),
                tool.input_text(&["description"])
                    .or(record.description.as_deref()),
            ),
            None => tool
                .title
                .as_deref()
                .unwrap_or(labels::UNKNOWN_TOOL_TITLE)
                .to_owned(),
        };
        let icon = match delegate {
            Some(_) => Icon::default().data(LUCIDE_BOT_SVG),
            None => tool_kind_icon(tool.kind),
        };
        let argument = tool
            .locations
            .first()
            .map(|location| labels::tool_argument(&location.path.to_string_lossy(), location.line.map(u64::from)));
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
            .child(icon.small().text_color(muted))
            .child(
                div()
                    .when(delegate.is_none(), |title| title.flex_shrink_0().max_w(px(260.0)))
                    .when(delegate.is_some(), |title| title.flex_1().min_w_0())
                    .truncate()
                    .text_size(px(13.0))
                    .child(title),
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
            .child(status_chip(
                tone,
                word,
                element_key("tool-status", &identity.turn, identity.part_index),
                self.activity,
                cx,
            ))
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
            if let Some(kind) = tool.kind.and_then(tool_kind_text) {
                facts = facts.child(code_text(kind));
            }
            for location in &tool.locations {
                facts = facts.child(code_text(location.path.to_string_lossy().into_owned()));
                if let Some(line) = location.line {
                    facts = facts.child(code_text(labels::tool_line(u64::from(line))));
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

pub(super) fn tool_status(status: Option<ToolCallStatus>) -> (Tone, &'static str) {
    match status {
        Some(ToolCallStatus::Pending) => (Tone::Waiting, labels::TOOL_STATUS_PENDING),
        Some(ToolCallStatus::InProgress) => (Tone::Active, labels::TOOL_STATUS_RUNNING),
        Some(ToolCallStatus::Completed) => (Tone::Passed, labels::TOOL_STATUS_COMPLETED),
        Some(ToolCallStatus::Failed) => (Tone::Failed, labels::TOOL_STATUS_FAILED),
        _ => (Tone::Plain, labels::UNKNOWN_TOOL_STATUS),
    }
}

pub(super) fn tool_kind_icon(kind: Option<ToolKind>) -> Icon {
    match kind {
        Some(ToolKind::Read) => Icon::new(IconName::FileText),
        Some(ToolKind::Edit) => Icon::default().data(LUCIDE_PENCIL_SVG),
        Some(ToolKind::Delete) => Icon::new(IconName::Delete),
        Some(ToolKind::Move) => Icon::new(IconName::ArrowRight),
        Some(ToolKind::Search) => Icon::new(IconName::Search),
        Some(ToolKind::Execute) => Icon::new(IconName::SquareTerminal),
        Some(ToolKind::Think) => Icon::default().data(PHOSPHOR_BRAIN_SVG),
        Some(ToolKind::Fetch) => Icon::new(IconName::Globe),
        _ => Icon::default().data(LUCIDE_WRENCH_SVG),
    }
}

pub(super) fn tool_kind_text(kind: ToolKind) -> Option<String> {
    serde_json::to_value(kind).ok()?.as_str().map(str::to_owned)
}
