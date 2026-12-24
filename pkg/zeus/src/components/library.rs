//! The list-and-detail library every Workshop lens draws: a bordered frame filling the page, a ruled side list
//! and a detail panel with one heading row, meta line and sections.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, AppContext as _, ClickEvent, Context, Div, ElementId, Entity, Focusable as _, Global,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, canvas, div, px, rems,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputState, SelectAll};
use gpui_kit::component::{
    ActiveTheme as _, Disableable, Icon, IconName, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    popover::{Popover, PopoverState},
    scroll::ScrollableElement as _,
    tooltip::Tooltip,
};

use crate::application::shell::services::DomainServices;
use crate::application::theme::section_heading;
use crate::components::Button;
use crate::labels::workshop as labels;
use crate::settings::store::{read_workshop_order, save_library_icon_tone, save_workshop_order};

pub(crate) const BUILDS_LIST: &str = "workshop-builds";
pub(crate) const BUILD_ICON: IconName = IconName::SquareTerminal;

struct SharedWorkshopOrder(WeakEntity<OrderState>);

impl Global for SharedWorkshopOrder {}

/// The user's saved card orders and icon colours. Built only through [`OrderState::persisted`], which loads them
/// and saves every change, and every card list renders through it, so every list can be reordered and every icon
/// recoloured.
pub(crate) struct OrderState {
    tabs: Option<BTreeMap<String, Vec<String>>>,
    tones: BTreeMap<String, IconTone>,
    failed: bool,
    menu: Option<(&'static str, String)>,
    writes: tokio::sync::mpsc::UnboundedSender<LibraryWrite>,
}

/// One saved change to the library settings.
enum LibraryWrite {
    Order(&'static str, Vec<String>),
    Tone(String, IconTone),
}

impl OrderState {
    /// Workshop and its build projections share the live preferences and their writer.
    pub(crate) fn workshop(domains: Option<&DomainServices>, cx: &mut App) -> Entity<Self> {
        if let Some(order) = cx
            .try_global::<SharedWorkshopOrder>()
            .and_then(|shared| shared.0.upgrade())
        {
            return order;
        }
        let order = Self::persisted(domains, cx);
        if domains.is_some() {
            cx.set_global(SharedWorkshopOrder(order.downgrade()));
        }
        order
    }

    pub(crate) fn sort<T>(&self, tab: &str, items: &mut [T], id: impl Fn(&T) -> &str) {
        if let Some(saved) = self.tabs.as_ref().and_then(|tabs| tabs.get(tab)) {
            items.sort_by_cached_key(|item| {
                saved
                    .iter()
                    .position(|saved| saved == id(item))
                    .unwrap_or(usize::MAX)
            });
        }
    }

    pub(crate) fn build_icon(&self, id: &str, cx: &App) -> Icon {
        Icon::new(BUILD_ICON).text_color(self.tone(&icon_key(BUILDS_LIST, id)).color(cx))
    }

    /// Without a backend nothing loads, so the lists stay in their pushed order and cannot be moved.
    pub(crate) fn persisted(domains: Option<&DomainServices>, cx: &mut App) -> Entity<Self> {
        let (writes, mut pending) = tokio::sync::mpsc::unbounded_channel::<LibraryWrite>();
        let empty = |writes| Self {
            tabs: None,
            tones: BTreeMap::new(),
            failed: false,
            menu: None,
            writes,
        };
        let Some(domains) = domains else {
            return cx.new(|_| empty(writes));
        };
        let bus = domains.requests.clone();
        let (results, mut updates) = tokio::sync::mpsc::unbounded_channel();
        let load = domains.runtime.spawn({
            let bus = bus.clone();
            async move { read_workshop_order(&bus).await }
        });
        domains.runtime.spawn(async move {
            while let Some(write) = pending.recv().await {
                let saved = match write {
                    LibraryWrite::Order(tab, ids) => save_workshop_order(&bus, tab, ids).await,
                    LibraryWrite::Tone(key, tone) => save_library_icon_tone(&bus, key, tone).await,
                };
                if results.send(saved).is_err() {
                    break;
                }
            }
        });
        let order = cx.new(|_| empty(writes));
        let view = order.downgrade();
        cx.spawn(async move |cx| {
            let loaded = load.await;
            let _ = view.update(cx, |view, cx| match loaded {
                Ok(Ok(settings)) => view.loaded(settings.tabs, settings.icon_tones, cx),
                _ => view.report_failure(true, cx),
            });
            while let Some(result) = updates.recv().await {
                if view
                    .update(cx, |view, cx| view.report_failure(result.is_err(), cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        order
    }

    fn loaded(
        &mut self,
        tabs: BTreeMap<String, Vec<String>>,
        tones: BTreeMap<String, IconTone>,
        cx: &mut Context<Self>,
    ) {
        self.tabs = Some(tabs);
        self.tones = tones;
        self.failed = false;
        cx.notify();
    }

    fn report_failure(&mut self, failed: bool, cx: &mut Context<Self>) {
        if self.failed != failed {
            self.failed = failed;
            cx.notify();
        }
    }

    pub(crate) fn tone(&self, key: &str) -> IconTone {
        self.tones.get(key).copied().unwrap_or_default()
    }

    pub(crate) fn set_tone(&mut self, key: String, tone: IconTone, cx: &mut Context<Self>) {
        self.tones.insert(key.clone(), tone);
        let _ = self.writes.send(LibraryWrite::Tone(key, tone));
        cx.notify();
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
        // Saved IDs this list does not show (another project's workbooks) keep their places after it.
        let kept = tabs
            .get(ids.tab)
            .into_iter()
            .flatten()
            .filter(|id| !order.contains(id))
            .cloned()
            .collect::<Vec<_>>();
        order.extend(kept);
        tabs.insert(ids.tab.to_owned(), order.clone());
        self.menu = None;
        let _ = self.writes.send(LibraryWrite::Order(ids.tab, order));
        cx.notify();
    }
}

/// The colour a user picked for one item's icon, saved as a named theme role. Every icon starts blue.
#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum IconTone {
    Cyan,
    Violet,
    Yellow,
    #[default]
    Blue,
    Orange,
    Magenta,
    Red,
    Sky,
    Text,
    Muted,
    Green,
}

impl IconTone {
    /// The palette, in the order the right-click strip shows it.
    const ALL: [Self; 10] = [
        Self::Cyan,
        Self::Violet,
        Self::Yellow,
        Self::Blue,
        Self::Orange,
        Self::Red,
        Self::Magenta,
        Self::Sky,
        Self::Text,
        Self::Green,
    ];

    /// Workbook colours in their assigned order, independent of the icon picker order.
    pub(crate) const fn workbook_hues() -> [Self; 8] {
        [
            Self::Blue,
            Self::Magenta,
            Self::Green,
            Self::Orange,
            Self::Cyan,
            Self::Sky,
            Self::Violet,
            Self::Red,
        ]
    }

    /// Choose the first unused workbook colour, returning to blue once all are used.
    pub(crate) fn next_workbook_hue(used: &[Self]) -> Self {
        Self::workbook_hues()
            .into_iter()
            .find(|tone| !used.contains(tone))
            .unwrap_or(Self::Blue)
    }

    #[expect(clippy::disallowed_types, reason = "Resolves the saved role in the active theme")]
    pub(crate) fn color(self, cx: &App) -> gpui::Hsla {
        let theme = cx.theme();
        match self {
            Self::Cyan => theme.cyan,
            Self::Violet => theme.magenta,
            Self::Yellow => theme.yellow,
            Self::Blue => theme.blue,
            Self::Orange => theme.warning,
            Self::Red => theme.red,
            Self::Magenta => theme.magenta_light,
            Self::Sky => theme.cyan_light,
            Self::Text => theme.foreground,
            Self::Muted => theme.muted_foreground,
            Self::Green => theme.colors.success,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{BUILDS_LIST, IconTone, OrderState};

    #[test]
    fn linked_builds_keep_workshop_order_with_unranked_builds_last() {
        let (writes, _pending) = tokio::sync::mpsc::unbounded_channel();
        let order = OrderState {
            tabs: Some(BTreeMap::from([(
                BUILDS_LIST.to_owned(),
                vec!["desktop".into(), "unlinked".into(), "android".into()],
            )])),
            tones: BTreeMap::new(),
            failed: false,
            menu: None,
            writes,
        };
        let mut linked = ["new-a", "android", "new-b", "desktop"];
        order.sort(BUILDS_LIST, &mut linked, |id| id);
        assert_eq!(linked, ["desktop", "android", "new-a", "new-b"]);
    }

    #[test]
    fn workbook_hues_choose_first_unused_and_wrap() {
        let hues = IconTone::workbook_hues();
        assert!(
            hues == [
                IconTone::Blue,
                IconTone::Magenta,
                IconTone::Green,
                IconTone::Orange,
                IconTone::Cyan,
                IconTone::Sky,
                IconTone::Violet,
                IconTone::Red
            ]
        );
        assert!(IconTone::next_workbook_hue(&[]) == IconTone::Blue);
        assert!(IconTone::next_workbook_hue(&hues[..2]) == IconTone::Green);
        assert!(IconTone::next_workbook_hue(&hues) == IconTone::Blue);
    }

    #[test]
    fn icon_tone_names_remain_compatible() {
        for (tone, name) in [
            (IconTone::Cyan, "cyan"),
            (IconTone::Violet, "violet"),
            (IconTone::Yellow, "yellow"),
            (IconTone::Blue, "blue"),
            (IconTone::Orange, "orange"),
            (IconTone::Magenta, "magenta"),
            (IconTone::Red, "red"),
            (IconTone::Sky, "sky"),
            (IconTone::Text, "text"),
            (IconTone::Muted, "muted"),
            (IconTone::Green, "green"),
        ] {
            assert_eq!(serde_json::to_value(tone).unwrap(), name);
            assert!(serde_json::from_value::<IconTone>(name.into()).unwrap() == tone);
        }
    }
}

/// Which saved colour an item's icon takes: the list it belongs to and its ID. Its card and its detail header
/// share it, so recolouring either recolours both.
#[derive(Clone)]
pub(crate) struct IconKey {
    pub(crate) tab: &'static str,
    pub(crate) id: String,
    pub(crate) order: Entity<OrderState>,
}

impl IconKey {
    fn saved(&self) -> String {
        icon_key(self.tab, &self.id)
    }
}

fn icon_key(tab: &str, id: &str) -> String {
    [tab, "/", id].concat()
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
    row: CardRow,
    actions: ItemActions,
}

/// A list's cards. Built for one list, so every card and its detail header know which saved order and icon
/// colours they belong to.
pub(crate) struct Cards {
    cards: Vec<(String, Option<Card>)>,
    drafting: bool,
    tab: &'static str,
    order: Entity<OrderState>,
}

type Open = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A card cannot be mounted directly: it is pushed into [`Cards`], which draws it with its icon colour, adds its
/// item-action menu, opens the first card when nothing is chosen, and moves the choice with ↑ and ↓.
pub(crate) struct CardRow {
    id: ElementId,
    title: SharedString,
    meta: SharedString,
    chosen: bool,
    badge: Div,
    icon: CardIcon,
    date: Option<SharedString>,
    click: Option<Open>,
    open: Option<Open>,
}

impl CardRow {
    /// Choosing the card: a click, ↑/↓, or arriving at a list with nothing chosen.
    fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        let open: Open = Rc::new(handler);
        self.click = Some(Rc::clone(&open));
        self.open = Some(open);
        self
    }

    fn build(self, key: &IconKey, cx: &App) -> Stateful<Div> {
        let icon = icon_slot(self.icon, Some(key), "card", cx);
        let row = card_row(
            self.id,
            self.title,
            self.meta,
            self.chosen,
            self.badge,
            (icon, self.date),
            cx,
        );
        match self.click {
            Some(click) => row
                .cursor_pointer()
                .on_click(move |event, window, cx| click(event, window, cx)),
            None => row,
        }
    }
}

/// The cards' list: focusable so ↑ and ↓ move the choice, and, the first time it shows entries with none chosen,
/// it opens the first.
fn navigable(key: &'static str, rows: Div, opens: Vec<Option<Open>>, chosen: Option<usize>) -> Div {
    let opens = Rc::new(opens);
    let (keys, first) = (Rc::clone(&opens), opens.first().cloned().flatten());
    let shown = !opens.is_empty();
    let list = div()
        .id(ElementId::Name(["library-cards-", key].concat().into()))
        .focusable()
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            // ↑/↓ and the plain j/k keys move the choice while the list itself has focus.
            let modified = event.keystroke.modifiers.modified();
            let key = match event.keystroke.key.as_str() {
                "up" => "up",
                "down" => "down",
                "k" if !modified => "up",
                "j" if !modified => "down",
                _ => return,
            };
            let target = match (key, chosen) {
                ("up", Some(index)) => index.checked_sub(1),
                ("down", Some(index)) => index.checked_add(1),
                (_, _) => Some(0),
            };
            if let Some(open) = target
                .and_then(|index| keys.get(index))
                .and_then(Option::as_ref)
            {
                cx.stop_propagation();
                open(&ClickEvent::default(), window, cx);
            }
        })
        .child(rows)
        .child(
            canvas(
                move |_, window, cx| {
                    let opened =
                        window.use_keyed_state(ElementId::Name(["library-first-", key].concat().into()), cx, |_, _| {
                            false
                        });
                    if *opened.read(cx) || !shown {
                        return;
                    }
                    opened.update(cx, |opened, _| *opened = true);
                    if chosen.is_none()
                        && let Some(open) = first
                    {
                        window.defer(cx, move |window, cx| open(&ClickEvent::default(), window, cx));
                    }
                },
                |_, _, _, _| {},
            )
            .size_0(),
        );
    div().child(list)
}

pub(crate) type MenuRun = Rc<dyn Fn(&mut Window, &mut App)>;
type LibrarySelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Rename or Remove on one item. Every card states both, so no list can leave them out by omission.
pub(crate) enum ItemAction {
    /// The item offers it; the handler runs from the card's ⋮ and its header's ⋮.
    Offered(MenuRun),
    /// The item has nothing to rename or remove here: a built-in, a file on disk, a draft the researcher owns.
    NotOffered,
}

impl ItemAction {
    pub(crate) fn offered(run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self::Offered(Rc::new(run))
    }
}

/// One of an item's own ⋮ actions, such as Archive or Open in the file viewer. The menu draws it, so every
/// ⋮ row has the same size, alignment and spacing.
pub(crate) struct MenuEntry {
    label: SharedString,
    disabled: bool,
    run: MenuRun,
}

impl MenuEntry {
    pub(crate) fn new(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            label: label.into(),
            disabled: false,
            run: Rc::new(run),
        }
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// A card's ⋮: Rename first, the item's own actions, then Remove last in the danger colour.
pub(crate) struct CardMenu {
    rename: ItemAction,
    remove: ItemAction,
    more: Vec<MenuEntry>,
}

impl CardMenu {
    pub(crate) fn new(rename: ItemAction, remove: ItemAction) -> Self {
        Self {
            rename,
            remove,
            more: Vec::new(),
        }
    }

    /// The item's other actions, between Rename and the move items.
    pub(crate) fn more(mut self, more: Vec<MenuEntry>) -> Self {
        self.more = more;
        self
    }
}

impl Cards {
    /// The cards of the list saved under `tab`.
    pub(crate) fn new(tab: &'static str, order: &Entity<OrderState>) -> Self {
        Self {
            cards: Vec::new(),
            drafting: false,
            tab,
            order: order.clone(),
        }
    }

    /// A card: clicking opens the item, ↑/↓ reach it from the keyboard, and its ⋮ is `menu`.
    pub(crate) fn push(
        &mut self,
        id: String,
        title: impl Into<SharedString>,
        row: CardRow,
        open: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
        menu: CardMenu,
    ) {
        self.insert(id, title, row.on_click(open), menu);
    }

    /// The ⋮ actions and icon colour of a pushed card, for the same item's detail header.
    pub(crate) fn actions(&self, id: &str) -> Option<ItemActions> {
        self.cards
            .iter()
            .find(|(card_id, _)| card_id == id)
            .and_then(|(_, card)| card.as_ref())
            .map(|card| card.actions.clone())
    }

    /// The detail holds a new, unsaved item, so arriving at the list must not open the first card over it.
    pub(crate) fn drafting(&mut self, drafting: bool) {
        self.drafting = drafting;
    }

    pub(crate) fn hidden(&mut self, id: String) {
        self.cards.push((id, None));
    }

    fn insert(&mut self, id: String, title: impl Into<SharedString>, row: CardRow, menu: CardMenu) {
        let icon = IconKey {
            tab: self.tab,
            id: id.clone(),
            order: self.order.clone(),
        };
        let actions = ItemActions {
            menu: Rc::new(menu),
            icon,
            show_tones: false,
        };
        self.cards.push((
            id,
            Some(Card {
                title: title.into(),
                row,
                actions,
            }),
        ));
    }

    pub(crate) fn render(mut self, mut rows: Div, cx: &App) -> Div {
        let (tab, order) = (self.tab, self.order.clone());
        let state = order.read(cx);
        if state.failed {
            rows = rows.child(list_note(labels::LIBRARY_ORDER_FAILED, cx));
        }
        state.sort(tab, &mut self.cards, |(id, _)| id);
        let ids = Rc::new(CardOrder {
            tab,
            all: self.cards.iter().map(|(id, _)| id.clone()).collect(),
            shown: self
                .cards
                .iter()
                .enumerate()
                .filter_map(|(index, (_, card))| card.is_some().then_some(index))
                .collect(),
        });
        let mut opens = Vec::new();
        let mut chosen = None;
        for (position, (id, Card { title, row, actions })) in self
            .cards
            .into_iter()
            .filter_map(|(id, row)| row.map(|row| (id, row)))
            .enumerate()
        {
            let drag = CardDrag {
                tab,
                id: id.clone(),
                title,
            };
            let drop_order = order.clone();
            let drop_ids = Rc::clone(&ids);
            if row.chosen {
                chosen = Some(position);
            }
            opens.push(row.open.clone());
            let card = row.build(&actions.icon, cx);
            let menu = card_menu(id, position, Rc::clone(&ids), order.clone(), actions, cx);
            rows = rows.child(
                card.child(menu)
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
        navigable(tab, rows, opens, chosen.or(self.drafting.then_some(usize::MAX)))
    }
}

fn card_menu(
    id: String,
    position: usize,
    ids: Rc<CardOrder>,
    order: Entity<OrderState>,
    actions: ItemActions,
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
                .icon(Icon::default().data(DOTS_VERTICAL))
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
        .content(move |_, _, cx| {
            let (items, remove) = actions.buttons(cx);
            let mut menu = div().flex().flex_col().gap_1().children(items);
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
                    crate::components::layout::menu_item(id, label)
                        .disabled(!order_ready || target.is_none())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            if let Some(target) = target {
                                order.update(cx, |order, cx| order.reorder(&ids, position, target, cx));
                            }
                        }),
                );
            }
            menu.children(remove).into_any_element()
        })
}

const DOTS_VERTICAL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><circle cx="12" cy="5" r="1.5"/><circle cx="12" cy="12" r="1.5"/><circle cx="12" cy="19" r="1.5"/></svg>"#;

/// The bordered frame holding the side list and the detail pane; it grows to the bottom of the page.
pub(crate) struct Sidebar(Div);

/// A detail pane built through [`detail`] or [`detail_fill`], so every frame ends in the standard footer bar.
pub(crate) struct Detail(AnyElement);

impl Detail {
    /// A full-height detail pane that already owns its header and scrolling.
    pub(crate) fn self_contained(pane: impl IntoElement) -> Self {
        Self(pane.into_any_element())
    }
}

/// The required bottom bar of every library detail pane: a rule, an error on the left when there is one, then only Cancel, Save and — when the item can be assigned to projects — **Projects · N** as the one filled action.
/// Cancel and Save are required: a pane with nothing to edit passes them disabled.
pub(crate) struct DetailFooter {
    custom: Vec<AnyElement>,
    error: Option<SharedString>,
    cancel: FooterButton,
    save: FooterButton,
    projects: Option<AnyElement>,
}

/// Cancel or Save in the footer. Only [`cancel_button`] and [`save_button`] make one, and it remembers whether
/// it is disabled so the footer can tell when nothing can act.
pub(crate) struct FooterButton {
    button: Button,
    disabled: bool,
}

impl FooterButton {
    pub(crate) fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.button = self.button.on_click(handler);
        self
    }

    /// A Save that names what it does, such as Create team.
    pub(crate) fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.button = self.button.label(label);
        self
    }
}

impl Disableable for FooterButton {
    fn disabled(mut self, disabled: bool) -> Self {
        self.button = self.button.disabled(disabled);
        self.disabled = disabled;
        self
    }
}

/// The footer's standard Cancel.
pub(crate) fn cancel_button(id: impl Into<ElementId>) -> FooterButton {
    FooterButton {
        button: Button::new(id).label(labels::LIBRARY_CANCEL),
        disabled: false,
    }
}

/// The footer's standard Save.
pub(crate) fn save_button(id: impl Into<ElementId>) -> FooterButton {
    FooterButton {
        button: Button::new(id).label(labels::LIBRARY_SAVE),
        disabled: false,
    }
}

impl DetailFooter {
    pub(crate) fn new(cancel: FooterButton, save: FooterButton) -> Self {
        Self {
            custom: Vec::new(),
            error: None,
            cancel,
            save,
            projects: None,
        }
    }

    /// A pane with nothing to edit: Cancel and Save both disabled.
    pub(crate) fn disabled() -> Self {
        Self::new(
            cancel_button("library-cancel").disabled(true),
            save_button("library-save").disabled(true),
        )
    }

    /// Nothing can act and nothing is reported, so the bar is not drawn.
    fn idle(&self) -> bool {
        self.cancel.disabled
            && self.save.disabled
            && self.error.is_none()
            && self.projects.is_none()
            && self.custom.is_empty()
    }

    /// A view's own action that has no standard home yet, held in a strip above the bar.
    pub(crate) fn custom(mut self, action: impl IntoElement) -> Self {
        self.custom.push(action.into_any_element());
        self
    }

    /// What failed, in red on the left of the bar. The bar carries no other state: progress shows through the
    /// disabled buttons, and notes belong in the pane.
    pub(crate) fn error(mut self, error: impl Into<SharedString>) -> Self {
        self.error = Some(error.into());
        self
    }

    /// The item is assignable to projects: the picker's button becomes the footer's primary action.
    pub(crate) fn projects(
        mut self,
        picker: &Entity<crate::components::project_picker::ProjectPicker>,
        cx: &App,
    ) -> Self {
        self.projects = Some(crate::components::project_picker::ProjectPicker::trigger(picker, cx));
        self
    }

    fn render(self, cx: &App) -> Option<Div> {
        if self.idle() {
            return None;
        }
        let primary_save = self.projects.is_none();
        let custom = (!self.custom.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap_2()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .children(self.custom)
        });
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(52.0))
            .px_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().danger)
                    .children(self.error),
            )
            .child(footer_size(self.cancel.button.outline()))
            .child(footer_size(if primary_save {
                self.save.button.primary()
            } else {
                self.save.button.outline()
            }))
            .children(self.projects);
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .children(custom)
                .child(bar),
        )
    }
}

/// Footer buttons share one box, so a filled and an outlined button never differ in size.
pub(crate) fn footer_size(button: Button) -> Button {
    button.h(px(32.0)).min_w(px(88.0))
}

/// An item's actions and icon colour: one value shared by its card and its detail header, so the two never differ.
#[derive(Clone)]
pub(crate) struct ItemActions {
    menu: Rc<CardMenu>,
    icon: IconKey,
    show_tones: bool,
}

impl ItemActions {
    /// Item actions with the shared colour strip in their menu.
    pub(crate) fn with_tones(menu: CardMenu, icon: IconKey) -> Self {
        Self {
            menu: Rc::new(menu),
            icon,
            show_tones: true,
        }
    }
    /// Rename and the item's own actions, then Remove apart so it always comes last.
    fn buttons(&self, cx: &App) -> (Vec<Button>, Option<Button>) {
        let menu = &self.menu;
        let item = |id: ElementId, label: SharedString, run: &MenuRun| {
            let run = Rc::clone(run);
            crate::components::layout::menu_item(id, label).on_click(move |_, window, cx| {
                cx.stop_propagation();
                run(window, cx);
            })
        };
        let mut items = Vec::new();
        if !self.show_tones
            && let ItemAction::Offered(run) = &menu.rename
        {
            items.push(item("library-rename".into(), labels::LIBRARY_RENAME.into(), run));
        }
        for (index, entry) in menu.more.iter().enumerate() {
            let id = ElementId::NamedInteger("library-more-item".into(), index as u64);
            items.push(item(id, entry.label.clone(), &entry.run).disabled(entry.disabled));
        }
        if self.show_tones
            && let ItemAction::Offered(run) = &menu.rename
        {
            items.push(item("library-rename".into(), labels::LIBRARY_RENAME.into(), run));
        }
        let remove = match &menu.remove {
            ItemAction::Offered(run) => {
                let label = if self.show_tones {
                    crate::labels::agent_load::DELETE
                } else {
                    labels::LIBRARY_REMOVE
                };
                Some(item("library-remove".into(), label.into(), run).text_color(cx.theme().danger))
            }
            ItemAction::NotOffered => None,
        };
        (items, remove)
    }
}

/// The required header of every library detail pane: the item's icon, its title with its pill, one muted
/// subtitle, any controls, then the same ⋮ as its card. Usually built from the card's own values.
pub(crate) struct DetailHeader {
    icon: CardIcon,
    title: SharedString,
    subtitle: SharedString,
    pill: Option<Div>,
    controls: Vec<AnyElement>,
    actions: Option<ItemActions>,
    name: Option<Entity<InputState>>,
}

impl DetailHeader {
    pub(crate) fn new(icon: CardIcon, title: impl Into<SharedString>, subtitle: impl Into<SharedString>) -> Self {
        Self {
            icon,
            title: title.into(),
            subtitle: subtitle.into(),
            pill: None,
            controls: Vec::new(),
            actions: None,
            name: None,
        }
    }

    pub(crate) fn pill(mut self, pill: CardPill) -> Self {
        self.pill = Some(pill.0);
        self
    }

    /// The item's name, edited in place as the header's title. Rename in its ⋮ focuses it; the footer's Save
    /// saves it with the rest of the item. A new item names itself here too, its title showing until typed over.
    pub(crate) fn name(mut self, input: &Entity<InputState>) -> Self {
        self.name = Some(input.clone());
        self
    }

    /// The title, or the editable name laid over a hidden copy of its text so the field is exactly as wide
    /// as the name and the pill still sits right after it.
    fn title(title: SharedString, name: Option<Entity<InputState>>, cx: &App) -> AnyElement {
        let Some(input) = name else {
            return div()
                .min_w_0()
                .truncate()
                .text_size(rems(1.0))
                .font_semibold()
                .child(title)
                .into_any_element();
        };
        let value = input.read(cx).value().to_string();
        let sizer = if value.is_empty() {
            div().text_color(cx.theme().muted_foreground).child(title)
        } else {
            div().invisible().child(value)
        };
        div()
            .relative()
            .min_w(rems(4.0))
            .max_w_full()
            .text_size(rems(1.0))
            .font_semibold()
            .child(sizer.whitespace_nowrap().pr(px(2.0)))
            // No padding and the title's own size, so the name starts where a plain title would.
            .child(
                div().absolute().inset_0().child(
                    Input::new(&input)
                        .appearance(false)
                        .px_0()
                        .py_0()
                        .text_size(rems(1.0))
                        .w_full()
                        .h_full(),
                ),
            )
            .into_any_element()
    }

    /// A control beside the ⋮, such as a model picker.
    pub(crate) fn control(mut self, control: impl IntoElement) -> Self {
        self.controls.push(control.into_any_element());
        self
    }

    /// The item's actions, the same value its card's ⋮ uses. A new, unsaved item has none.
    pub(crate) fn actions(mut self, actions: ItemActions) -> Self {
        self.actions = Some(actions);
        self
    }

    fn render(self, cx: &App) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py(rems(1.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .w(rems(2.25))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(icon_slot(
                        self.icon,
                        self.actions.as_ref().map(|actions| &actions.icon),
                        "header",
                        cx,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(Self::title(self.title, self.name, cx))
                            .children(self.pill.map(|pill| pill.flex_none())),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.subtitle),
                    ),
            )
            .children(
                self.controls
                    .into_iter()
                    .map(|control| div().flex_none().child(control)),
            )
            .children(
                self.actions
                    .filter(|actions| {
                        let (items, remove) = actions.buttons(cx);
                        !items.is_empty() || remove.is_some()
                    })
                    .map(item_menu),
            )
    }
}

/// Puts the cursor in the header's name with the whole name selected, once the opened item has drawn.
pub(crate) fn focus_name(input: &Entity<InputState>, window: &mut Window, cx: &mut App) {
    let focus = input.read(cx).focus_handle(cx);
    window.defer(cx, move |window, cx| {
        window.focus(&focus, cx);
        window.dispatch_action(Box::new(SelectAll), cx);
    });
}

/// The pane for an empty list: one quiet line, no header and no footer.
pub(crate) fn empty_detail(note: impl Into<SharedString>, cx: &App) -> Detail {
    empty_detail_with(muted(note, cx))
}

/// The empty pane with its one line carrying an action, such as an error with Retry.
pub(crate) fn empty_detail_with(line: impl IntoElement) -> Detail {
    Detail(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(panel().child(line))
            .into_any_element(),
    )
}

/// A scrolling detail pane under its header, ending in the footer bar.
pub(crate) fn detail(
    id: impl Into<ElementId>,
    header: DetailHeader,
    body: impl IntoElement,
    footer: DetailFooter,
    cx: &App,
) -> Detail {
    Detail(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header.render(cx))
            .child(
                div()
                    .id(id.into())
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .overflow_y_scrollbar(),
            )
            .children(footer.render(cx))
            .into_any_element(),
    )
}

/// A detail pane whose body fills the height itself (a full-height editor), under its header and ending in the
/// footer bar.
pub(crate) fn detail_fill(header: DetailHeader, body: impl IntoElement, footer: DetailFooter, cx: &App) -> Detail {
    Detail(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header.render(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(body),
            )
            .children(footer.render(cx))
            .into_any_element(),
    )
}

pub(crate) fn frame(list: Sidebar, detail: Detail, cx: &App) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_1()
        .min_h_0()
        .w_full()
        .border_1()
        .border_color(cx.theme().border)
        .child(list.0)
        .child(detail.0)
}

/// A library sidebar's view switch: the standard segmented switch under the search field, for a page whose one
/// sidebar shows several kinds of item.
#[derive(Clone)]
pub(crate) struct LibrarySwitch {
    pub(crate) id: &'static str,
    pub(crate) segments: Vec<&'static str>,
    pub(crate) current: usize,
    pub(crate) on_select: LibrarySelect,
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
) -> Sidebar {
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
) -> Sidebar {
    let border = cx.theme().border;
    let header = div()
        .flex_none()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_b_1()
        .border_color(border)
        .child(sidebar_title(title, create))
        .child(search)
        .children(switch.map(LibrarySwitch::render));
    sidebar_frame(id, header, rows, cx)
}

/// A library sidebar with a fixed title and caller-composed scrolling body.
pub(crate) fn sidebar_titled(id: impl Into<ElementId>, title: &'static str, body: Div, cx: &App) -> Sidebar {
    let header = div()
        .flex_none()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(sidebar_title(title, div()));
    sidebar_frame(id, header, body, cx)
}

fn sidebar_title(title: &'static str, create: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(section_heading(title)),
        )
        .child(div().max_w_full().flex_none().child(create))
}

fn sidebar_frame(id: impl Into<ElementId>, header: Div, rows: Div, cx: &App) -> Sidebar {
    Sidebar(
        div()
            .flex()
            .flex_col()
            .w(rems(19.0))
            .flex_shrink_0()
            .min_h_0()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(header)
            .child(
                div()
                    .id(id.into())
                    .flex_1()
                    .min_h_0()
                    .child(rows)
                    .overflow_y_scrollbar(),
            ),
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

/// The create trigger of a library whose items are made elsewhere: shown disabled, its hover saying where.
pub(crate) fn new_button_elsewhere(id: &'static str, action: &'static str, reason: &'static str) -> Stateful<Div> {
    div()
        .id(ElementId::Name([id, "-hover"].concat().into()))
        .tooltip(move |window, cx| Tooltip::new(reason).build(window, cx))
        .child(new_button(id, action).disabled(true))
}

/// The detail header's ⋮: the same item actions as its card, without the list's move items.
pub(crate) fn item_menu(actions: ItemActions) -> Popover {
    Popover::new("library-item-menu")
        .anchor(Anchor::TopRight)
        .trigger(
            Button::new("library-more")
                .ghost()
                .small()
                .icon(Icon::default().data(DOTS_VERTICAL))
                .accessibility_label(labels::LIBRARY_CARD_ACTIONS),
        )
        .overlay_closable(true)
        .content(move |_, _, cx| {
            let (items, remove) = actions.buttons(cx);
            let tone = actions.icon.order.read(cx).tone(&actions.icon.saved());
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(items)
                .children(
                    actions
                        .show_tones
                        .then(|| tone_strip(&actions.icon, tone, cx)),
                )
                .children(remove)
                .into_any_element()
        })
}

// Phosphor Icons "users-three", "robot" and "sparkle" (regular), Copyright (c) 2023 Phosphor Icons, MIT License.
pub(crate) const TEAM_GLYPH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M244.8,150.4a8,8,0,0,1-11.2-1.6A51.6,51.6,0,0,0,192,128a8,8,0,0,1-7.37-4.89,8,8,0,0,1,0-6.22A8,8,0,0,1,192,112a24,24,0,1,0-23.24-30,8,8,0,1,1-15.5-4A40,40,0,1,1,219,117.51a67.94,67.94,0,0,1,27.43,21.68A8,8,0,0,1,244.8,150.4ZM190.92,212a8,8,0,1,1-13.84,8,57,57,0,0,0-98.16,0,8,8,0,1,1-13.84-8,72.06,72.06,0,0,1,33.74-29.92,48,48,0,1,1,58.36,0A72.06,72.06,0,0,1,190.92,212ZM128,176a32,32,0,1,0-32-32A32,32,0,0,0,128,176ZM72,120a8,8,0,0,0-8-8A24,24,0,1,1,87.24,82a8,8,0,1,0,15.5-4A40,40,0,1,0,37,117.51,67.94,67.94,0,0,0,9.6,139.19a8,8,0,1,0,12.8,9.61A51.6,51.6,0,0,1,64,128,8,8,0,0,0,72,120Z"/></svg>"#;
pub(crate) const AGENT_GLYPH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M200,48H136V16a8,8,0,0,0-16,0V48H56A32,32,0,0,0,24,80V192a32,32,0,0,0,32,32H200a32,32,0,0,0,32-32V80A32,32,0,0,0,200,48Zm16,144a16,16,0,0,1-16,16H56a16,16,0,0,1-16-16V80A16,16,0,0,1,56,64H200a16,16,0,0,1,16,16Zm-52-56H92a28,28,0,0,0,0,56h72a28,28,0,0,0,0-56Zm-24,16v24H116V152ZM80,164a12,12,0,0,1,12-12h8v24H92A12,12,0,0,1,80,164Zm84,12h-8V152h8a12,12,0,0,1,0,24ZM72,108a12,12,0,1,1,12,12A12,12,0,0,1,72,108Zm88,0a12,12,0,1,1,12,12A12,12,0,0,1,160,108Z"/></svg>"#;
pub(crate) const SKILL_GLYPH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M197.58,129.06,146,110l-19-51.62a15.92,15.92,0,0,0-29.88,0L78,110l-51.62,19a15.92,15.92,0,0,0,0,29.88L78,178l19,51.62a15.92,15.92,0,0,0,29.88,0L146,178l51.62-19a15.92,15.92,0,0,0,0-29.88ZM137,164.22a8,8,0,0,0-4.74,4.74L112,223.85,91.78,169A8,8,0,0,0,87,164.22L32.15,144,87,123.78A8,8,0,0,0,91.78,119L112,64.15,132.22,119a8,8,0,0,0,4.74,4.74L191.85,144ZM144,40a8,8,0,0,1,8-8h16V16a8,8,0,0,1,16,0V32h16a8,8,0,0,1,0,16H184V64a8,8,0,0,1-16,0V48H152A8,8,0,0,1,144,40ZM248,88a8,8,0,0,1-8,8h-8v8a8,8,0,0,1-16,0V96h-8a8,8,0,0,1,0-16h8V72a8,8,0,0,1,16,0v8h8A8,8,0,0,1,248,88Z"/></svg>"#;

/// The icon of a library card and its detail header. Callers choose only what it is; the library draws every kind
/// at the one size in the colour the user saved for the item (blue until they pick one), so no view can size,
/// style or colour its own.
pub(crate) enum CardIcon {
    /// A Kit glyph.
    Glyph(IconName),
    /// One of the library's own marks ([`TEAM_GLYPH`], the Yach mark, …).
    Mark(&'static [u8]),
    /// A provider's registry logo.
    Logo(std::sync::Arc<[u8]>),
}

impl CardIcon {
    /// The Yach mark, kept for phase sets.
    pub(crate) fn yach() -> Self {
        Self::Mark(crate::components::YACH_MARK)
    }

    fn render(self, tone: IconTone, cx: &App) -> AnyElement {
        let (size, color) = (px(24.0), tone.color(cx));
        match self {
            Self::Glyph(name) => Icon::new(name)
                .with_size(size)
                .text_color(color)
                .into_any_element(),
            Self::Mark(data) => gpui::svg()
                .data(data)
                .size(size)
                .text_color(color)
                .into_any_element(),
            Self::Logo(data) => gpui::svg()
                .data(&data)
                .size(size)
                .text_color(color)
                .into_any_element(),
        }
    }
}

/// The icon in its saved colour. A saved item's icon opens the colour strip on right-click; a new, unsaved
/// item's has nothing to save a colour against.
fn icon_slot(icon: CardIcon, key: Option<&IconKey>, surface: &'static str, cx: &App) -> AnyElement {
    let Some(key) = key else {
        return icon.render(IconTone::default(), cx);
    };
    let current = key.order.read(cx).tone(&key.saved());
    let id = ElementId::Name(
        ["library-icon-", surface, "-", key.tab, "-", &key.id]
            .concat()
            .into(),
    );
    let key = key.clone();
    Popover::new(id.clone())
        .anchor(Anchor::TopLeft)
        .mouse_button(gpui::MouseButton::Right)
        .trigger(IconTrigger {
            id,
            icon: icon.render(current, cx),
            open: false,
        })
        .content(move |_, _, cx| tone_strip(&key, current, cx))
        .into_any_element()
}

/// The horizontal strip of the palette's ten colours; the current one is ringed and ticked.
pub(crate) fn tone_strip(key: &IconKey, current: IconTone, cx: &mut Context<PopoverState>) -> Div {
    let popover = cx.entity().downgrade();
    let ring = cx.theme().foreground;
    let mut strip = div().flex().items_center().gap_2();
    for (index, tone) in IconTone::ALL.into_iter().enumerate() {
        let (key, popover) = (key.clone(), popover.clone());
        let key_keyboard = key.clone();
        let popover_keyboard = popover.clone();
        let swatch = div()
            .id(("library-icon-tone", index))
            .focusable()
            .size(rems(1.5))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .bg(tone.color(cx))
            .when(tone == current, |swatch| {
                swatch.border_2().border_color(ring).child(
                    Icon::new(IconName::Check)
                        .with_size(px(14.0))
                        .text_color(cx.theme().background),
                )
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    key_keyboard
                        .order
                        .update(cx, |order, cx| order.set_tone(key_keyboard.saved(), tone, cx));
                    let _ = popover_keyboard.update(cx, |state, cx| state.dismiss(window, cx));
                    cx.stop_propagation();
                }
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                key.order
                    .update(cx, |order, cx| order.set_tone(key.saved(), tone, cx));
                let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
            });
        strip = strip.child(swatch);
    }
    strip
}

/// The icon as a popover trigger: Kit's popover wants a selectable trigger, and the icon has no open look.
#[derive(IntoElement)]
struct IconTrigger {
    id: ElementId,
    icon: AnyElement,
    open: bool,
}

impl gpui_kit::component::Selectable for IconTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl gpui::RenderOnce for IconTrigger {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().id(self.id).flex().child(self.icon)
    }
}

/// A library card. The title is plain text, drawn in the one card title style.
pub(crate) fn workshop_card(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    meta: impl Into<SharedString>,
    chosen: bool,
    badge: CardPill,
    mark: (CardIcon, Option<i64>),
    _cx: &App,
) -> CardRow {
    let date = mark
        .1
        .and_then(labels::library_date)
        .map(SharedString::from)
        .unwrap_or_else(|| labels::LIBRARY_NO_DATE.into());
    card_parts(id, title, meta, chosen, badge, mark.0, Some(date))
}

/// Team and asset catalogs omit timestamps because install dates are not available.
pub(crate) fn undated_catalog_card(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    meta: impl Into<SharedString>,
    chosen: bool,
    badge: CardPill,
    mark: CardIcon,
    _cx: &App,
) -> CardRow {
    card_parts(id, title, meta, chosen, badge, mark, None)
}

fn card_parts(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    meta: impl Into<SharedString>,
    chosen: bool,
    badge: CardPill,
    icon: CardIcon,
    date: Option<SharedString>,
) -> CardRow {
    CardRow {
        id: id.into(),
        title: title.into(),
        meta: meta.into(),
        chosen,
        badge: badge.0,
        icon,
        date,
        click: None,
        open: None,
    }
}

/// A card's body as two lines: the title with the date at its right, then the subtitle with the pill at its
/// right. The title shares its line only with the short date, so it runs on past where the wider pill sits.
fn card_row(
    id: ElementId,
    title: SharedString,
    meta: SharedString,
    chosen: bool,
    badge: Div,
    mark: (AnyElement, Option<SharedString>),
    cx: &App,
) -> Stateful<Div> {
    let (icon, date) = mark;
    let muted = cx.theme().muted_foreground;
    div()
        .id(id)
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py(rems(1.0))
        .border_b_1()
        .border_color(cx.theme().border)
        .when(chosen, |row| {
            row.bg(cx.theme().list_active).relative().child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(cx.theme().cyan),
            )
        })
        .child(
            div()
                .w(rems(2.25))
                .flex_none()
                .flex()
                .justify_center()
                .child(icon),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(rems(1.0))
                                .font_semibold()
                                .id("card-title")
                                .child(title.clone())
                                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx)),
                        )
                        .children(date.map(|date| {
                            div()
                                .flex_none()
                                .text_xs()
                                .whitespace_nowrap()
                                .text_color(muted)
                                .child(date)
                        })),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(meta),
                        )
                        .child(badge.flex_none()),
                ),
        )
}

/// The quiet line a list shows when it has no rows, or while it loads.
pub(crate) fn list_note(text: impl Into<SharedString>, cx: &App) -> Div {
    div().px_3().py_2().child(muted(text, cx))
}

/// A state pill: a coloured dot and a short label.
pub(crate) struct CardPill(Div);

/// The colour of a pill's dot. A dot always carries a hue, so there is no grey: a pill with nothing to say
/// is not drawn.
#[derive(Clone, Copy)]
pub(crate) enum PillTone {
    Green,
    Blue,
    Cyan,
    Yellow,
    Orange,
    Grape,
}

pub(crate) fn pill(label: impl Into<SharedString>, tone: PillTone, cx: &App) -> CardPill {
    let theme = cx.theme();
    let color = match tone {
        PillTone::Green => theme.green,
        PillTone::Blue => theme.blue,
        PillTone::Cyan => theme.cyan,
        PillTone::Yellow => theme.yellow,
        PillTone::Orange => theme.warning,
        PillTone::Grape => theme.magenta,
    };
    CardPill(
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
            .child(label.into()),
    )
}

/// The detail pane's contents column: its sections, 28px apart, inset to line up with the header.
pub(crate) fn panel() -> Div {
    div().flex().flex_col().gap(px(28.0)).px_3().py_4()
}

/// One section of a detail pane: its heading on a 1px rule with any controls at the rule's right, then its body.
pub(crate) fn section(
    title: impl Into<SharedString>,
    controls: Option<impl IntoElement>,
    body: impl IntoElement,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(crate::components::layout::section_header_with(title, controls, cx))
        .child(body)
}

/// A setting of the item itself as a detail-header control: an outlined button naming the current choice that
/// opens a menu of the others. Picking one runs its handler and closes the menu.
pub(crate) fn header_picker(
    id: &'static str,
    current: impl Into<SharedString>,
    choices: Vec<(SharedString, MenuRun)>,
    disabled: bool,
) -> Popover {
    let choices = Rc::new(choices);
    Popover::new(id)
        .anchor(Anchor::TopRight)
        .trigger(
            Button::new(id)
                .outline()
                .small()
                .label(current.into())
                .icon(IconName::ChevronDown)
                .disabled(disabled),
        )
        .content(move |_, _, cx| {
            let popover = cx.entity().downgrade();
            let mut menu = div().flex().flex_col().gap_1();
            for (index, (label, run)) in choices.iter().enumerate() {
                let (run, popover) = (Rc::clone(run), popover.clone());
                menu = menu.child(
                    crate::components::layout::menu_item((id, index), label.clone()).on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        run(window, cx);
                        let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                    }),
                );
            }
            menu
        })
}

/// A one-of choice inside a detail pane: one compact segmented control, the current segment filled.
pub(crate) fn segmented(
    id: impl Into<ElementId>,
    segments: impl IntoIterator<Item = SharedString>,
    current: Option<usize>,
    disabled: bool,
    on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> gpui_kit::component::button::ButtonGroup {
    let id = id.into();
    let mut group = gpui_kit::component::button::ButtonGroup::new(id.clone())
        .small()
        .disabled(disabled);
    for (index, label) in segments.into_iter().enumerate() {
        let segment = Button::new(ElementId::NamedInteger(id.to_string().into(), index as u64))
            .label(label)
            .selected(current == Some(index));
        group = group.child(if current == Some(index) {
            segment.primary()
        } else {
            segment.outline()
        });
    }
    group.on_click(move |clicked: &Vec<usize>, window, cx| {
        if let Some(index) = clicked.first().copied()
            && Some(index) != current
        {
            on_select(&index, window, cx);
        }
    })
}

/// A grouped list inside a detail pane: unfilled, ruled between rows, one fine border around them.
pub(crate) fn list_box(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(2.0))
        .border_1()
        .border_color(cx.theme().border)
}

/// One row of a [`list_box`]: the title over one muted line, an optional control at its right. Rows after the
/// first carry the rule above them.
pub(crate) fn list_row(
    first: bool,
    title: impl Into<SharedString>,
    meta: Option<SharedString>,
    trailing: Option<AnyElement>,
    cx: &App,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .min_h(px(40.0))
        .when(!first, |row| row.border_t_1().border_color(cx.theme().border))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().truncate().child(title.into()))
                .children(meta.map(|meta| {
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(meta)
                })),
        )
        .children(trailing.map(|trailing| div().flex_none().child(trailing)))
}

/// A row's Remove: the same small outlined button wherever a pane removes one of its rows.
pub(crate) fn remove_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .outline()
        .small()
        .label(labels::LIBRARY_REMOVE)
}

/// One row of an editable list of fields: the name filling the row, then its kind, its Required toggle and
/// Remove. Task schemas and review schemas both list their fields with it.
pub(crate) fn field_row(
    name: impl IntoElement,
    kind: impl IntoElement,
    required: impl IntoElement,
    remove: Button,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(div().flex_1().min_w(rems(8.0)).child(name))
        .child(div().flex_none().child(kind))
        .child(div().flex_none().child(required))
        .child(remove)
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
