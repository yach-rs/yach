//! Stateless presentation of the measured usage tree.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

#[expect(
    clippy::disallowed_types,
    reason = "The caller supplies resolved theme swatches for the usage series"
)]
use gpui::Hsla;
use gpui::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use gpui_kit::component::{
    ActiveTheme as _, IconName,
    button::{Button, ButtonVariants as _},
    popover::Popover,
    tooltip::Tooltip,
};

use super::page::ReportsPage;
use super::usage_model::{
    CHILD_CHUNK, FilterChange, FilterEntry, FilterSection, FilterState, Mix, NodeKey, SortColumn, SortState, TreeNode,
    sort_tree, visible_children,
};
use crate::application::theme;
use crate::labels::{reports as numbers, reports_usage_table as labels};

pub(super) enum TableEvent {
    Toggle(NodeKey),
    ShowMore(NodeKey),
    Sort(SortColumn),
    Filter(FilterChange),
    FilterOpen(bool),
}

#[expect(
    clippy::disallowed_types,
    reason = "The caller supplies resolved theme swatches for the usage series"
)]
pub(super) struct TableModel<'a> {
    pub roots: &'a [TreeNode],
    pub expanded: &'a BTreeSet<NodeKey>,
    pub shown: &'a BTreeMap<NodeKey, usize>,
    pub sort: SortState,
    pub filter: &'a FilterState,
    pub filter_open: bool,
    pub filter_entries: &'a [(FilterSection, Vec<FilterEntry>)],
    pub swatches: &'a [Option<Hsla>],
}

type Handler = Rc<dyn Fn(TableEvent, &mut ReportsPage, &mut Context<ReportsPage>)>;

pub(super) fn render_table(model: TableModel<'_>, on_event: Handler, cx: &mut Context<ReportsPage>) -> AnyElement {
    let mut roots = model.roots.to_vec();
    sort_tree(&mut roots, model.sort);
    let mut body = div()
        .flex()
        .flex_col()
        .w_full()
        .child(header(&model, on_event.clone(), cx));
    for node in &roots {
        body = body.children(render_node(node, 0, &model, &on_event, cx));
    }
    body.into_any_element()
}

fn header(model: &TableModel<'_>, on_event: Handler, cx: &mut Context<ReportsPage>) -> AnyElement {
    let mut row = div()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(filter_menu(model, on_event.clone(), cx)),
        )
        .child(div().w(px(160.)).flex_shrink_0().child(labels::MIX));
    for (index, (column, title, width)) in [
        (SortColumn::Tokens, labels::TOKENS, 120.),
        (SortColumn::CachedRead, labels::CACHED_READ, 110.),
        (SortColumn::TokPerSec, labels::RATE, 80.),
        (SortColumn::Turns, labels::TURNS, 80.),
    ]
    .into_iter()
    .enumerate()
    {
        let handler = on_event.clone();
        let color = if model.sort.column == column {
            cx.theme().foreground
        } else {
            cx.theme().muted_foreground
        };
        row = row.child(
            div()
                .w(px(width))
                .flex_shrink_0()
                .text_right()
                .text_color(color)
                .child(
                    Button::new(("usage-sort", index))
                        .text()
                        .label(labels::heading(title))
                        .on_click(cx.listener(move |page, _, _, cx| handler(TableEvent::Sort(column), page, cx))),
                ),
        );
    }
    row.into_any_element()
}

fn selection(filter: &FilterState, section: FilterSection) -> &Option<String> {
    match section {
        FilterSection::Project => &filter.project,
        FilterSection::Provider => &filter.provider,
        FilterSection::Model => &filter.model,
    }
}

fn section_text(section: FilterSection) -> (&'static str, &'static str) {
    match section {
        FilterSection::Project => (labels::PROJECT, labels::ALL_PROJECTS),
        FilterSection::Provider => (labels::PROVIDER, labels::ALL_PROVIDERS),
        FilterSection::Model => (labels::MODEL, labels::ALL_MODELS),
    }
}

fn filter_menu(model: &TableModel<'_>, on_event: Handler, cx: &mut Context<ReportsPage>) -> AnyElement {
    let mut sections = Vec::new();
    let mut active = Vec::new();
    for section in [FilterSection::Project, FilterSection::Provider, FilterSection::Model] {
        let selected = selection(model.filter, section).clone();
        let entries = model
            .filter_entries
            .iter()
            .find(|(kind, _)| *kind == section)
            .map(|(_, entries)| entries.as_slice())
            .unwrap_or(&[]);
        if let Some(value) = &selected {
            active.push(
                entries
                    .iter()
                    .find(|entry| entry.value.as_ref() == Some(value))
                    .map_or_else(|| value.clone(), |entry| entry.label.clone()),
            );
        }
        let total = entries
            .iter()
            .try_fold(0u64, |sum, entry| sum.checked_add(entry.tokens?));
        let mut choices = vec![(None, section_text(section).1.to_owned(), total)];
        choices.extend(
            entries
                .iter()
                .filter(|entry| entry.value.is_some())
                .map(|entry| (entry.value.clone(), entry.label.clone(), entry.tokens)),
        );
        sections.push((section, selected, choices));
    }
    let owner = cx.entity().downgrade();
    let open_owner = owner.clone();
    let open_handler = on_event.clone();
    let open = model.filter_open;
    let popover = Popover::new("usage-filter")
        .open(open)
        .on_open_change(move |open, _, cx| {
            let _ = open_owner.update(cx, |page, cx| open_handler(TableEvent::FilterOpen(*open), page, cx));
        })
        .trigger(
            Button::new("usage-filter-trigger")
                .outline()
                .label(labels::filter_heading(open)),
        )
        .overlay_closable(true)
        .content(move |_, _, _| {
            let mut menu = div().flex().flex_col().w(px(300.)).gap_1();
            for (section_index, (section, selected, choices)) in sections.iter().enumerate() {
                menu = menu.child(div().child(section_text(*section).0));
                for (index, (value, label, total)) in choices.iter().enumerate() {
                    let handler = on_event.clone();
                    let owner = owner.clone();
                    let value = value.clone();
                    let section = *section;
                    menu = menu.child(
                        Button::new(("usage-filter-entry", section_index * 100000 + index))
                            .text()
                            .label(labels::menu_entry(label, *total, value == *selected))
                            .on_click(move |_, _, cx| {
                                let _ = owner.update(cx, |page, cx| {
                                    handler(TableEvent::FilterOpen(false), page, cx);
                                    handler(TableEvent::Filter(FilterChange::Set(section, value.clone())), page, cx);
                                });
                            }),
                    );
                }
            }
            menu.into_any_element()
        });
    let mut heading = div().flex().items_center().gap_1().child(popover);
    for value in active {
        heading = heading.child(div().text_color(cx.theme().blue).child(value));
    }
    heading.into_any_element()
}

fn render_node(
    node: &TreeNode,
    depth: usize,
    model: &TableModel<'_>,
    on_event: &Handler,
    cx: &mut Context<ReportsPage>,
) -> Vec<AnyElement> {
    let expanded = model.expanded.contains(&node.key);
    let can_expand = node.expandable || !node.children.is_empty();
    let mut name = div()
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .pl(px(depth as f32 * 20.));
    if can_expand {
        let key = node.key.clone();
        let handler = on_event.clone();
        name = name.child(
            Button::new(ElementId::Name(["usage-toggle-", &key.0].concat().into()))
                .text()
                .icon(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .accessibility_label(node.label.clone())
                .on_click(cx.listener(move |page, _, _, cx| handler(TableEvent::Toggle(key.clone()), page, cx))),
        );
    } else {
        name = name.child(div().w(px(24.)));
    }
    if depth == 0
        && let Some(color) = node
            .series
            .and_then(|i| model.swatches.get(i))
            .copied()
            .flatten()
    {
        name = name.child(div().size(px(10.)).rounded_sm().bg(color));
    }
    name = name.child(div().truncate().child(node.label.clone()));
    if let Some(detail) = &node.detail {
        name = name.child(
            div()
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(detail.clone()),
        );
    }
    let number = |value: Option<u64>| {
        value
            .map(numbers::count)
            .unwrap_or_else(|| labels::UNAVAILABLE.to_owned())
    };
    let cached = node
        .cached_read
        .zip(node.tokens.filter(|n| *n > 0))
        .map(|(cached, total)| numbers::share_percent(cached as f64 / total as f64))
        .unwrap_or_else(|| labels::UNAVAILABLE.to_owned());
    let row = div()
        .flex()
        .items_center()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(div().flex_1().min_w_0().child(name))
        .child(
            div()
                .w(px(160.))
                .flex_shrink_0()
                .child(mix_bar(&node.key, node.mix, cx)),
        )
        .child(cell(number(node.tokens), 120.))
        .child(cell(cached, 110.))
        .child(cell(
            node.tokens_per_second
                .map(numbers::rate)
                .unwrap_or_else(|| labels::UNAVAILABLE.to_owned()),
            80.,
        ))
        .child(cell(number(node.turns), 80.));
    let mut rows = vec![row.into_any_element()];
    if expanded {
        let (children, remaining) = visible_children(
            &node.children,
            model.shown.get(&node.key).copied().unwrap_or(CHILD_CHUNK),
        );
        for child in children {
            rows.extend(render_node(child, depth + 1, model, on_event, cx));
        }
        if remaining > 0 {
            let handler = on_event.clone();
            let key = node.key.clone();
            rows.push(
                div()
                    .pl(px((depth + 1) as f32 * 20.))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new(ElementId::Name(["usage-more-", &key.0].concat().into()))
                            .text()
                            .label(labels::show_more(remaining))
                            .on_click(
                                cx.listener(move |page, _, _, cx| handler(TableEvent::ShowMore(key.clone()), page, cx)),
                            ),
                    )
                    .into_any_element(),
            );
        }
    }
    rows
}

fn cell(value: String, width: f32) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .text_right()
        .child(theme::mono_text(value))
        .into_any_element()
}

fn mix_bar(key: &NodeKey, mix: Mix, cx: &mut Context<ReportsPage>) -> AnyElement {
    let values = [mix.input, mix.output, mix.thought, mix.cached_write];
    let total: f64 = values.iter().map(|v| *v as f64).sum();
    let colors = [cx.theme().blue, cx.theme().cyan, cx.theme().magenta, cx.theme().yellow];
    let description = labels::mix(mix.input, mix.output, mix.thought, mix.cached_write);
    let tooltip = description.clone();
    let track = div().flex().w_full().h(px(10.)).overflow_hidden().children(
        values
            .into_iter()
            .zip(colors)
            .filter(|(value, _)| *value > 0)
            .map(|(value, color)| {
                div()
                    .h_full()
                    .w(relative((value as f64 / total) as f32))
                    .bg(color)
            }),
    );
    div()
        .relative()
        .w_full()
        .h(px(10.))
        .child(track)
        .child(
            div()
                .id(ElementId::Name(["usage-mix-", &key.0].concat().into()))
                .focusable()
                .tab_stop(true)
                .aria_label(description.clone())
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h_full()
                .opacity(0.0)
                .focus(|style| style.opacity(1.0))
                .child(
                    div()
                        .absolute()
                        .top(px(12.))
                        .left_0()
                        .w(px(300.))
                        .bg(cx.theme().popover)
                        .text_color(cx.theme().foreground)
                        .border_1()
                        .border_color(cx.theme().border)
                        .p_2()
                        .child(description),
                ),
        )
        .into_any_element()
}
