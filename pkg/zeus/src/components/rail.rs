//! The parts every supplemental rail is built from: section labels, rows with their state mark, the segmented
//! switch, and the empty and failure lines. The panel frame, its header and its scrolling stay in
//! `chat/tool_rail.rs`; these parts only fill its body.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Stateful, Styled as _, Window, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{ButtonGroup, ButtonVariants as _},
    spinner::Spinner,
};

use crate::components::marks::MarkState;
use crate::components::{Button, Icon};
use crate::labels::chat as labels;

/// A rail that lists items and shows one of them as a detail; the panel header carries the back arrow.
pub(crate) trait RailDetail: Sized {
    /// The open item's title, or none while the rail shows its list.
    fn detail_title(&self) -> Option<SharedString>;
    /// Returns the rail to its list.
    fn back(&mut self, cx: &mut Context<Self>);
}

/// The width of the leading mark column every rail row keeps, marked or not.
const MARK_COLUMN: f32 = 16.0;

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
            .child(match self.mark {
                Some(state) => rail_mark(state, self.spinning, cx),
                None => div().flex_none().w(px(MARK_COLUMN)).into_any_element(),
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
                    .map(|trailing| div().flex_none().child(trailing)),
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
