//! The parts every supplemental rail is built from: section labels, rows with their state mark, the segmented
//! switch, scrolling, flyover framing, and the empty and failure lines.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Link;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{ButtonGroup, ButtonVariants as _},
    scroll::{Scrollbar, ScrollbarMode},
    spinner::Spinner,
};
use hades::tasks::TaskProgress;

use crate::components::marks::{MarkState, task_mark_state, task_progress_color};
use crate::components::{Button, Icon};
use crate::labels::chat as labels;

pub(crate) fn scroll_link(id: &'static str, label: &'static str, cx: &App) -> Link {
    Link::new(id)
        .accessibility_label(label)
        .text_size(px(12.0))
        .text_color(cx.theme().link)
        .cursor_pointer()
        .hover(|style| style.underline())
        .focus_visible(|style| style.underline())
        .child(label)
}

/// A panel body's own scroll position and keyboard focus, kept across renders.
struct PanelScroll {
    handle: ScrollHandle,
    focus: FocusHandle,
}

/// Optional live-tail state shared by a panel and the feed supplying its body.
#[derive(Clone, Default)]
pub(crate) struct PanelFollow(Rc<FollowState>);

#[derive(Default)]
struct FollowState {
    active: Cell<bool>,
    following: Cell<bool>,
    pending: Cell<bool>,
    handle: RefCell<Option<ScrollHandle>>,
}

impl PanelFollow {
    pub(crate) fn reset(&self) {
        self.0.following.set(true);
        self.0.pending.set(true);
    }

    pub(crate) fn set_active(&self, active: bool) {
        self.0.active.set(active);
    }

    pub(crate) fn updated(&self) {
        if self.0.active.get() && self.0.following.get() {
            if !self.0.pending.get()
                && self
                    .0
                    .handle
                    .borrow()
                    .as_ref()
                    .is_some_and(|handle| scroll_edges(handle).1)
            {
                self.detach();
                return;
            }
            self.0.pending.set(true);
        }
    }

    fn detach(&self) {
        self.0.following.set(false);
    }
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

/// Owns scrolling for supplemental content, including panels that supply their own header.
pub(crate) fn scroll_panel(id: &'static str, body: AnyElement, window: &mut Window, cx: &mut App) -> AnyElement {
    scroll_panel_follow(id, body, None, None, window, cx)
}

pub(crate) fn scroll_panel_follow(
    id: &'static str,
    body: AnyElement,
    retained_handle: Option<&ScrollHandle>,
    follow: Option<PanelFollow>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let scroll = window.use_keyed_state(ElementId::Name(id.into()), cx, |_, cx| PanelScroll {
        handle: ScrollHandle::new(),
        focus: cx.focus_handle().tab_stop(true),
    });
    let scroll = scroll.read(cx);
    let handle = retained_handle.unwrap_or(&scroll.handle).clone();
    let focus = scroll.focus.clone();
    if let Some(follow) = &follow {
        *follow.0.handle.borrow_mut() = Some(handle.clone());
    }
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
        .child(panel_scroll_footer(handle, focus, follow, cx))
        .into_any_element()
}

fn scroll_edges(handle: &ScrollHandle) -> (bool, bool) {
    let max = handle.max_offset().y;
    let position = (-handle.offset().y).clamp(px(0.0), max);
    (position > px(0.0), position < max)
}

fn panel_scroll_footer(
    handle: ScrollHandle,
    focus: FocusHandle,
    follow: Option<PanelFollow>,
    cx: &App,
) -> impl IntoElement {
    let edges = scroll_edges(&handle);
    let measured = handle.clone();
    let measured_follow = follow.clone();
    let active = follow.as_ref().is_some_and(|follow| follow.0.active.get());
    let following = follow
        .as_ref()
        .is_some_and(|follow| follow.0.following.get());
    let measure = canvas(
        move |_, window, cx| {
            let mut changed = scroll_edges(&measured) != edges;
            if let Some(follow) = &measured_follow {
                let state = &follow.0;
                if state.active.get() && state.pending.replace(false) && state.following.get() {
                    let mut offset = measured.offset();
                    offset.y = -measured.max_offset().y;
                    measured.set_offset(offset);
                    changed = true;
                } else if state.active.get() && state.following.get() && scroll_edges(&measured).1 {
                    follow.detach();
                    changed = true;
                }
                changed |= state.active.get() != active || state.following.get() != following;
            }
            if changed {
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
        (edges.1 && !active, true, "rail-scroll-bottom", labels::SCROLL_TO_BOTTOM),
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
    if active && !following {
        let handle = handle.clone();
        let focus = focus.clone();
        let follow = follow.expect("active follow state exists");
        footer = footer.child(
            scroll_link("rail-stick-bottom", labels::BUILD_STICK_TO_BOTTOM, cx).on_activate(move |_, window, cx| {
                follow.reset();
                let mut offset = handle.offset();
                offset.y = -handle.max_offset().y;
                handle.set_offset(offset);
                window.focus(&focus, cx);
                window.refresh();
            }),
        );
    }
    footer
}

#[cfg(test)]
mod follow_tests {
    use super::PanelFollow;

    #[test]
    fn detached_feed_stays_detached_until_reset() {
        let follow = PanelFollow::default();
        follow.reset();
        follow.set_active(true);
        follow.0.pending.set(false);
        follow.detach();
        follow.updated();
        assert!(!follow.0.following.get());
        assert!(!follow.0.pending.get());
        follow.reset();
        assert!(follow.0.following.get());
        assert!(follow.0.pending.get());
        follow.set_active(false);
        follow.0.pending.set(false);
        follow.updated();
        assert!(!follow.0.pending.get());
    }
}

/// A rail that lists items and shows one of them as a detail; the panel header carries the back arrow.
pub(crate) trait RailDetail: Sized {
    /// The open item's title, or none while the rail shows its list.
    fn detail_title(&self) -> Option<SharedString>;
    /// Returns the rail to its list.
    fn back(&mut self, cx: &mut Context<Self>);
}

/// The width of the leading mark column every rail row keeps, marked or not.
const MARK_COLUMN: f32 = 16.0;

/// The subject and trailing controls of a sidebar or flyover, on one line.
pub(crate) fn rail_header(lead: impl IntoElement, actions: Div) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(lead)
        .child(actions.flex_none())
}

/// The dimmed, dismissible layer behind a right-anchored flyover.
pub(crate) fn flyover_backdrop(
    id: impl Into<ElementId>,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    div()
        .absolute()
        .size_full()
        .top_0()
        .left_0()
        .id(id)
        .bg(cx.theme().background.opacity(0.38))
        .on_click(on_dismiss)
}

/// Positions a flyover at the right edge without prescribing its content hierarchy.
pub(crate) fn flyover_anchor(window: &Window) -> Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(px(super::layout::flyover_width(window)))
}

/// Common panel appearance; callers retain their own sizing, spacing and interaction.
pub(crate) fn flyover_panel(panel: Div, cx: &App) -> Div {
    panel
        .flex()
        .flex_col()
        .bg(cx.theme().background)
        .border_l_1()
        .border_color(cx.theme().border)
}

/// A rail row's state mark from the shared stage classifier: a check when landed, a cross when failed, a triangle
/// for a warning, a solid point while running or when a decision or approval is due, otherwise a hollow point. Only
/// work that is executing right now spins.
pub(crate) fn rail_mark(state: MarkState, spinning: bool, cx: &App) -> AnyElement {
    let color = state.color(cx);
    let mark = match state {
        MarkState::Running if spinning => div()
            .size(px(14.0))
            .child(Spinner::new().color(color))
            .into_any_element(),
        MarkState::Landed => Icon::new(IconName::Check)
            .small()
            .text_color(color)
            .into_any_element(),
        MarkState::Failed => Icon::new(IconName::CircleX)
            .small()
            .text_color(color)
            .into_any_element(),
        MarkState::Warning => Icon::new(IconName::TriangleAlert)
            .small()
            .text_color(color)
            .into_any_element(),
        MarkState::Running | MarkState::DecisionDue | MarkState::ApprovalDue => div()
            .size(px(8.0))
            .rounded_full()
            .bg(color)
            .into_any_element(),
        MarkState::Upcoming | MarkState::Waiting | MarkState::CancelledNeverStarted | MarkState::Unavailable => div()
            .size(px(8.0))
            .rounded_full()
            .border_1()
            .border_color(color)
            .into_any_element(),
    };
    mark_slot(mark)
}

fn mark_slot(mark: AnyElement) -> AnyElement {
    div()
        .flex_none()
        .w(px(MARK_COLUMN))
        .h(px(20.0))
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
        .into_any_element()
}

/// A section label: small muted text with a rule running to the right.
pub(crate) fn rail_section(label: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap_2()
        .pt_3()
        .pb_1()
        .child(
            div()
                .flex_none()
                .text_size(px(12.0))
                .text_color(theme.muted_foreground)
                .child(label.into()),
        )
        .child(div().flex_1().h(px(1.0)).bg(theme.border))
}

/// One quiet line for an empty list.
pub(crate) fn rail_empty(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .py_1()
        .text_size(px(13.0))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// A failure line naming what failed, with Retry beside it.
pub(crate) fn rail_failure(
    id: impl Into<ElementId>,
    message: impl Into<SharedString>,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .py_1()
        .child(
            div()
                .text_size(px(13.0))
                .text_color(cx.theme().danger)
                .child(message.into()),
        )
        .child(
            Button::new(id)
                .outline()
                .xsmall()
                .label(labels::RAIL_RETRY)
                .on_click(on_retry),
        )
}

/// The standard code block's background, border and corners around content that renders itself, such as a build
/// log in its own colours or a Markdown file; it grows with its content so the panel scrolls it.
pub(crate) fn rail_code_box(content: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .p_3()
        .rounded(theme.semantic_tokens().radius.md)
        .bg(theme.muted)
        .border_1()
        .border_color(theme.border)
        .child(content)
}

/// The one segmented switch every rail uses: full width, the current segment filled, the others outlined.
pub(crate) fn rail_switch(
    id: impl Into<ElementId>,
    segments: &[&'static str],
    current: usize,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> ButtonGroup {
    let id = id.into();
    let mut group = ButtonGroup::new(id.clone()).w_full();
    for (index, label) in segments.iter().enumerate() {
        let segment = Button::new(ElementId::NamedInteger(id.to_string().into(), index as u64))
            .label(*label)
            .flex_1()
            .selected(index == current);
        group = group.child(if index == current {
            segment.primary()
        } else {
            segment.outline()
        });
    }
    group.on_click(move |clicked: &Vec<usize>, window, cx| {
        if let Some(index) = clicked.first().copied()
            && index != current
        {
            on_select(index, window, cx);
        }
    })
}

/// One rail row: the mark column, the title with muted detail under it, an optional action, and a chevron when
/// the row opens a detail. Every rail lists its items with this row.
pub(crate) struct RailRow {
    id: ElementId,
    mark: Option<MarkState>,
    custom_mark: Option<AnyElement>,
    title: AnyElement,
    meta: Option<SharedString>,
    trailing: Option<AnyElement>,
    opens: bool,
    spinning: bool,
}

impl RailRow {
    pub(crate) fn new(id: impl Into<ElementId>, title: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            mark: None,
            custom_mark: None,
            title: title.into_any_element(),
            meta: None,
            trailing: None,
            opens: false,
            spinning: false,
        }
    }

    pub(crate) fn mark(mut self, state: MarkState) -> Self {
        self.mark = Some(state);
        self
    }

    pub(crate) fn task_progress(self, progress: TaskProgress, cx: &App) -> Self {
        if progress == TaskProgress::Cancelled {
            self.mark_icon(Icon::new(IconName::Close).text_color(task_progress_color(progress, cx)))
        } else {
            self.mark(task_mark_state(progress))
        }
    }

    pub(crate) fn mark_icon(self, icon: Icon) -> Self {
        self.custom_mark(icon.small())
    }

    pub(super) fn custom_mark(mut self, mark: impl IntoElement) -> Self {
        self.custom_mark = Some(mark.into_any_element());
        self
    }

    pub(crate) fn meta(mut self, meta: impl Into<SharedString>) -> Self {
        let meta = meta.into();
        self.meta = (!meta.is_empty()).then_some(meta);
        self
    }

    pub(crate) fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    /// Spins a running mark: only for work executing right now, such as a build run.
    pub(crate) fn spinning(mut self, spinning: bool) -> Self {
        self.spinning = spinning;
        self
    }

    /// Marks the row as opening a detail: a chevron, a pointer and a hover tone.
    pub(crate) fn opens(mut self) -> Self {
        self.opens = true;
        self
    }

    /// The row, ready for the caller's click handler.
    pub(crate) fn render(self, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.secondary);
        let opens = self.opens;
        div()
            .id(self.id)
            .flex()
            .items_start()
            .gap_2()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .when(opens, |row| row.cursor_pointer().hover(move |row| row.bg(hover)))
            .child(match (self.custom_mark, self.mark) {
                (Some(mark), _) => mark_slot(mark),
                (None, Some(state)) => rail_mark(state, self.spinning, cx),
                (None, None) => div().flex_none().w(px(MARK_COLUMN)).into_any_element(),
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(div().text_size(px(13.0)).min_w_0().child(self.title))
                    .children(self.meta.map(|meta| {
                        div()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .min_w_0()
                            .truncate()
                            .child(meta)
                    })),
            )
            .children(
                self.trailing
                    .map(|trailing| div().flex_none().self_center().child(trailing)),
            )
            .when(opens, |row| {
                row.child(
                    div()
                        .flex_none()
                        .h(px(20.0))
                        .flex()
                        .items_center()
                        .child(Icon::new(IconName::ChevronRight).small().text_color(muted)),
                )
            })
    }
}
