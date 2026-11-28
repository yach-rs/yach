//! The list-and-detail library every Workshop lens draws: a bordered frame filling the page, a ruled side list
//! and a detail panel with one heading row, meta line and sections.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Div, ElementId, Entity, EventEmitter, Fill,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, rems,
};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, button::ButtonVariants as _, popover::Popover,
    scroll::ScrollableElement as _,
};

use crate::application::theme::section_heading;
use crate::components::Button;
use crate::labels::workshop as labels;

/// A new complete order for one list, ready for its host to persist.
#[derive(Clone)]
pub(crate) struct OrderChanged {
    pub(crate) tab: &'static str,
    pub(crate) ids: Vec<String>,
}

#[derive(Default)]
pub(crate) struct OrderState {
    tabs: Option<BTreeMap<String, Vec<String>>>,
    failed: bool,
    menu: Option<(&'static str, String)>,
}

impl EventEmitter<OrderChanged> for OrderState {}

impl OrderState {
    pub(crate) fn loaded(&mut self, tabs: BTreeMap<String, Vec<String>>, cx: &mut Context<Self>) {
        self.tabs = Some(tabs);
        self.failed = false;
        cx.notify();
    }

    pub(crate) fn report_failure(&mut self, failed: bool, cx: &mut Context<Self>) {
        if self.failed != failed {
            self.failed = failed;
            cx.notify();
        }
    }

    fn reorder(&mut self, ids: &CardOrder, source: usize, target: usize, cx: &mut Context<Self>) {
        let Some(tabs) = &mut self.tabs else { return };
        if source == target || source >= ids.shown.len() || target >= ids.shown.len() {
            return;
        }
        let mut visible = ids
            .shown
            .iter()
            .map(|&index| ids.all[index].clone())
            .collect::<Vec<_>>();
        let moved = visible.remove(source);
        visible.insert(target, moved);
        let mut order = ids.all.clone();
        for (&slot, id) in ids.shown.iter().zip(visible) {
            order[slot] = id;
        }
        tabs.insert(ids.tab.to_owned(), order.clone());
        self.menu = None;
        cx.emit(OrderChanged {
            tab: ids.tab,
            ids: order,
        });
        cx.notify();
    }
}

struct CardOrder {
    tab: &'static str,
    all: Vec<String>,
    shown: Vec<usize>,
}

#[derive(Clone)]
struct CardDrag {
    tab: &'static str,
    id: String,
    title: SharedString,
}

impl Render for CardDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(cx.theme().list_active)
            .px_3()
            .py_2()
            .child(self.title.clone())
    }
}

/// A list records hidden IDs too, so filtered reorders leave their slots untouched.
struct Card {
    title: SharedString,
    row: Stateful<Div>,
    action: Option<Rc<dyn Fn() -> Button>>,
}

#[derive(Default)]
pub(crate) struct Cards(Vec<(String, Option<Card>)>);

impl Cards {
    pub(crate) fn hidden(&mut self, id: String) {
        self.0.push((id, None));
    }

    pub(crate) fn push(&mut self, id: String, title: impl Into<SharedString>, row: Stateful<Div>) {
        self.0.push((
            id,
            Some(Card {
                title: title.into(),
                row,
                action: None,
            }),
        ));
    }

    pub(crate) fn push_with_action(
        &mut self,
        id: String,
        title: impl Into<SharedString>,
        row: Stateful<Div>,
        action: impl Fn() -> Button + 'static,
    ) {
        self.0.push((
            id,
            Some(Card {
                title: title.into(),
                row,
                action: Some(Rc::new(action)),
            }),
        ));
    }

    pub(crate) fn render(mut self, mut rows: Div, tab: &'static str, order: &Entity<OrderState>, cx: &App) -> Div {
        let state = order.read(cx);
        if state.failed {
            rows = rows.child(list_note(labels::LIBRARY_ORDER_FAILED, cx));
        }
        if let Some(saved) = state.tabs.as_ref().and_then(|tabs| tabs.get(tab)) {
            self.0.sort_by_cached_key(|(id, _)| {
                saved
                    .iter()
                    .position(|saved| saved == id)
                    .unwrap_or(usize::MAX)
            });
        }
        let ids = Rc::new(CardOrder {
            tab,
            all: self.0.iter().map(|(id, _)| id.clone()).collect(),
            shown: self
                .0
                .iter()
                .enumerate()
                .filter_map(|(index, (_, card))| card.is_some().then_some(index))
                .collect(),
        });
        for (position, (id, Card { title, row, action })) in self
            .0
            .into_iter()
            .filter_map(|(id, row)| row.map(|row| (id, row)))
            .enumerate()
        {
            if state.tabs.is_none() && action.is_none() {
                rows = rows.child(row);
                continue;
            }
            let drag = CardDrag {
                tab,
                id: id.clone(),
                title,
            };
            let drop_order = order.clone();
            let drop_ids = Rc::clone(&ids);
            let menu = card_menu(id, position, Rc::clone(&ids), order.clone(), action, cx);
            rows = rows.child(
                row.child(menu)
                    .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    .on_drop(move |drag: &CardDrag, _, cx| {
                        if drag.tab != tab {
                            return;
                        }
                        if let Some(source) = drop_ids
                            .shown
                            .iter()
                            .position(|&i| drop_ids.all[i] == drag.id)
                        {
                            drop_order.update(cx, |order, cx| order.reorder(&drop_ids, source, position, cx));
                        }
                    }),
            );
        }
        rows
    }
}

fn card_menu(
    id: String,
    position: usize,
    ids: Rc<CardOrder>,
    order: Entity<OrderState>,
    action: Option<Rc<dyn Fn() -> Button>>,
    cx: &App,
) -> impl IntoElement {
    let key = (ids.tab, id);
    let open = order.read(cx).menu.as_ref() == Some(&key);
    let open_order = order.clone();
    let key_order = order.clone();
    let key_ids = Rc::clone(&ids);
    let order_ready = order.read(cx).tabs.is_some();
    Popover::new("library-card-menu")
        .anchor(Anchor::TopRight)
        .open(open)
        .on_open_change(move |open, _, cx| {
            open_order.update(cx, |state, cx| {
                if *open {
                    state.menu = Some(key.clone());
                } else if state.menu.as_ref() == Some(&key) {
                    state.menu = None;
                } else {
                    return;
                }
                cx.notify();
            });
        })
        .trigger(
            Button::new("library-more")
                .ghost()
                .small()
                .icon(IconName::Ellipsis)
                .accessibility_label(labels::LIBRARY_CARD_ACTIONS)
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    let target = match event.keystroke.key.as_str() {
                        "up" => position.checked_sub(1),
                        "down" => Some(position + 1),
                        _ => return,
                    };
                    if let Some(target) = target {
                        cx.stop_propagation();
                        key_order.update(cx, |order, cx| order.reorder(&key_ids, position, target, cx));
                    }
                }),
        )
        .content(move |_, _, _| {
            let mut menu = div().flex().flex_col().gap_1();
            for (id, label, target) in [
                ("library-move-up", labels::LIBRARY_MOVE_UP, position.checked_sub(1)),
                (
                    "library-move-down",
                    labels::LIBRARY_MOVE_DOWN,
                    (position + 1 < ids.shown.len()).then_some(position + 1),
                ),
            ] {
                let order = order.clone();
                let ids = Rc::clone(&ids);
                menu = menu.child(
                    Button::new(id)
                        .ghost()
                        .label(label)
                        .disabled(!order_ready || target.is_none())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            if let Some(target) = target {
                                order.update(cx, |order, cx| order.reorder(&ids, position, target, cx));
                            }
                        }),
                );
            }
            menu.children(action.as_ref().map(|action| action()))
                .into_any_element()
        })
}

/// The bordered frame holding the side list and the detail pane; it grows to the bottom of the page.
pub(crate) fn frame(list: impl IntoElement, detail: impl IntoElement, cx: &App) -> Div {
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .border_1()
        .border_color(cx.theme().border)
        .child(list)
        .child(detail)
}

/// The side list: a fixed-width, scrolling column of rows.
pub(crate) fn list<I: Into<ElementId>>(id: I, rows: Div, cx: &App) -> impl IntoElement + use<I> {
    div()
        .flex()
        .flex_col()
        .w(rems(19.0))
        .flex_shrink_0()
        .min_w_0()
        .min_h_0()
        .border_r_1()
        .border_color(cx.theme().border)
        .child(rows)
        .id(id.into())
        .overflow_y_scrollbar()
}

/// A library sidebar's view switch: the standard segmented switch under the search field, for a page whose one
/// sidebar shows several kinds of item.
#[derive(Clone)]
pub(crate) struct LibrarySwitch {
    pub(crate) id: &'static str,
    pub(crate) segments: Vec<&'static str>,
    pub(crate) current: usize,
    pub(crate) on_select: Rc<dyn Fn(usize, &mut Window, &mut App)>,
}

impl LibrarySwitch {
    pub(crate) fn render(&self) -> impl IntoElement {
        let on_select = Rc::clone(&self.on_select);
        crate::components::rail::rail_switch(self.id, &self.segments, self.current, move |index, window, cx| {
            on_select(index, window, cx)
        })
    }
}

/// A fixed header above a scrolling Workshop list. The caller owns search and creation behavior.
pub(crate) fn sidebar(
    id: impl Into<ElementId>,
    title: &'static str,
    create: impl IntoElement,
    search: &Entity<InputState>,
    rows: Div,
    cx: &App,
) -> Div {
    sidebar_with(id, title, create, Input::new(search), None, rows, cx)
}

/// The library sidebar, with its view switch under the search field when the page has one. The caller passes the
/// search field itself, so a page can add a suffix such as a search-mode caret.
pub(crate) fn sidebar_with(
    id: impl Into<ElementId>,
    title: &'static str,
    create: impl IntoElement,
    search: Input,
    switch: Option<&LibrarySwitch>,
    rows: Div,
    cx: &App,
) -> Div {
    let border = cx.theme().border;
    div()
        .flex()
        .flex_col()
        .w(rems(19.0))
        .flex_shrink_0()
        .min_h_0()
        .border_r_1()
        .border_color(border)
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(section_heading(title))
                        .child(create),
                )
                .child(search)
                .children(switch.map(LibrarySwitch::render)),
        )
        .child(
            div()
                .id(id.into())
                .flex_1()
                .min_h_0()
                .child(rows)
                .overflow_y_scrollbar(),
        )
}

/// The standard create trigger in a library header, including one that opens a menu.
pub(crate) fn new_button(id: &'static str, action: &'static str) -> Button {
    Button::new(id)
        .outline()
        .small()
        .icon(IconName::Plus)
        .label(labels::LIBRARY_NEW)
        .accessibility_label(action)
}

/// A themed Yach mark for a Workshop card.
#[expect(clippy::disallowed_types, reason = "Forwards a caller-resolved theme role")]
pub(crate) fn yach_mark(color: gpui::Hsla) -> impl IntoElement {
    gpui::svg()
        .data(crate::components::YACH_MARK)
        .size(rems(1.0))
        .text_color(color)
}

/// Right-aligned editor actions, below the editor's content.
pub(crate) fn footer(cx: &App) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_end()
        .gap_2()
        .pt_2()
        .border_t_1()
        .border_color(cx.theme().border)
}

/// A list row: the name over a muted meta line, with optional trailing pills; ruled, tinted when chosen.
pub(crate) fn row(
    id: impl Into<ElementId>,
    name: AnyElement,
    meta: impl Into<SharedString>,
    chosen: bool,
    trailing: Option<Div>,
    cx: &App,
) -> Stateful<Div> {
    entry_row(id, name, meta.into(), chosen, trailing, None, cx)
}

/// Workshop cards retain the shared text hierarchy, with a semantic leading glyph and optional date.
pub(crate) fn card(
    id: impl Into<ElementId>,
    name: AnyElement,
    meta: impl Into<SharedString>,
    chosen: bool,
    trailing: Option<Div>,
    mark: (IconName, Option<i64>),
    cx: &App,
) -> Stateful<Div> {
    marked_card(
        id,
        name,
        meta,
        chosen,
        trailing,
        (Icon::new(mark.0).small(), mark.1),
        cx,
    )
}

pub(crate) fn marked_card(
    id: impl Into<ElementId>,
    name: AnyElement,
    meta: impl Into<SharedString>,
    chosen: bool,
    trailing: Option<Div>,
    mark: (impl IntoElement, Option<i64>),
    cx: &App,
) -> Stateful<Div> {
    let (icon, date) = mark;
    let date = date.and_then(crate::labels::workshop::library_date);
    let trailing = if date.is_some() || trailing.is_some() {
        Some(
            div()
                .flex()
                .flex_col()
                .items_end()
                .gap_1()
                .children(date.map(|date| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(date)
                }))
                .children(trailing),
        )
    } else {
        None
    };
    entry_row(
        id,
        name,
        meta.into(),
        chosen,
        trailing,
        Some(icon.into_any_element()),
        cx,
    )
}

fn entry_row(
    id: impl Into<ElementId>,
    name: AnyElement,
    meta: SharedString,
    chosen: bool,
    trailing: Option<Div>,
    icon: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    let card = icon.is_some();
    div()
        .id(id)
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py(rems(if card { 1.25 } else { 0.5 }))
        .border_b_1()
        .border_color(cx.theme().border)
        .when(chosen, |row| row.bg(cx.theme().list_active))
        .children(icon.map(|icon| div().flex_none().text_color(cx.theme().green).child(icon)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(name)
                .child(
                    div()
                        .when(trailing.is_some() || card, |meta| meta.truncate())
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(meta),
                ),
        )
        .children(trailing.map(|trailing| trailing.flex_none()))
}

/// The quiet line a list shows when it has no rows, or while it loads.
pub(crate) fn list_note(text: impl Into<SharedString>, cx: &App) -> Div {
    div().px_3().py_2().child(muted(text, cx))
}

/// A state pill: a coloured dot and a short label.
pub(crate) fn pill(label: impl Into<SharedString>, color: impl Into<Fill>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .rounded_full()
        .bg(theme.secondary)
        .text_color(theme.foreground)
        .text_xs()
        .child(div().size(rems(0.3)).flex_none().rounded_full().bg(color))
        .child(label.into())
}

/// The scrolling detail pane beside the list.
pub(crate) fn detail(id: impl Into<ElementId>, panel: Div) -> impl IntoElement {
    div()
        .id(id.into())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(panel)
        .overflow_y_scrollbar()
}

/// The detail pane's contents column.
pub(crate) fn panel() -> Div {
    div().flex().flex_col().gap_4().p_3()
}

/// The detail heading: the title on the left, its actions on the right.
pub(crate) fn heading(title: impl Into<SharedString>, actions: Option<Div>) -> Div {
    div()
        .flex()
        .items_end()
        .justify_between()
        .gap_3()
        .child(section_heading(title.into()))
        .children(actions.map(|actions| actions.flex().items_center().gap_2()))
}

/// A section of the detail pane: its heading, then its contents.
pub(crate) fn section(title: impl Into<SharedString>, actions: Option<Div>, body: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(heading(title, actions))
        .child(body)
}

/// Muted small text: meta lines, notes and field labels.
pub(crate) fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// A labelled form field: the muted label over its control.
pub(crate) fn field(label: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(muted(label, cx))
        .child(control)
}
