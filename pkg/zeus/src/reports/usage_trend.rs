use std::{cell::Cell, rc::Rc};

use chrono::NaiveDate;
#[expect(clippy::disallowed_types, reason = "Chart series colours come from the active theme")]
use gpui::Hsla;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, relative,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _,
    button::{Button, ButtonGroup},
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
};

use super::{
    page::ReportsPage,
    usage_model::{DayColumn, Figures, TrendSeries, UsagePreset, naive_date},
};
use crate::{
    application::theme,
    components::ProviderMark,
    labels::{reports as labels, reports_usage},
};

pub(super) enum PeriodChange {
    Preset(UsagePreset),
    Custom(NaiveDate, NaiveDate),
}

type ChangeHandler = Rc<dyn Fn(PeriodChange, &mut ReportsPage, &mut Context<ReportsPage>)>;

pub(super) struct PeriodControl {
    picker: Option<Entity<DatePickerState>>,
    subscription: Option<Subscription>,
    on_change: Option<ChangeHandler>,
    show_custom: Rc<Cell<bool>>,
}

impl PeriodControl {
    pub(super) fn new() -> Self {
        Self {
            picker: None,
            subscription: None,
            on_change: None,
            show_custom: Rc::new(Cell::new(false)),
        }
    }

    pub(super) fn ensure(
        &mut self,
        window: &mut Window,
        cx: &mut Context<ReportsPage>,
        on_change: impl Fn(PeriodChange, &mut ReportsPage, &mut Context<ReportsPage>) + Clone + 'static,
    ) {
        if self.picker.is_some() {
            return;
        }
        let handler: ChangeHandler = Rc::new(on_change);
        let callback = handler.clone();
        let picker = cx.new(|cx| DatePickerState::range(window, cx));
        let subscription = cx.subscribe_in(&picker, window, move |page, _, event: &DatePickerEvent, _, cx| {
            let DatePickerEvent::Change(value) = event;
            if let (Some(from), Some(to)) = (value.start(), value.end())
                && let (Some(from), Some(to)) = (
                    naive_date(from.year(), from.month(), from.day()),
                    naive_date(to.year(), to.month(), to.day()),
                )
            {
                callback(PeriodChange::Custom(from, to), page, cx);
            }
        });
        self.picker = Some(picker);
        self.subscription = Some(subscription);
        self.on_change = Some(handler);
    }

    pub(super) fn render(&self, selected: Option<UsagePreset>, cx: &mut Context<ReportsPage>) -> AnyElement {
        let custom = self.show_custom.get() || selected.is_none();
        let show_custom = self.show_custom.clone();
        let handler = self.on_change.clone();
        let group = ButtonGroup::new("usage-period")
            .child(
                Button::new("usage-7")
                    .label(labels::PERIOD_7D)
                    .selected(!custom && selected == Some(UsagePreset::Days7)),
            )
            .child(
                Button::new("usage-30")
                    .label(labels::PERIOD_30D)
                    .selected(!custom && selected == Some(UsagePreset::Days30)),
            )
            .child(
                Button::new("usage-90")
                    .label(labels::PERIOD_90D)
                    .selected(!custom && selected == Some(UsagePreset::Days90)),
            )
            .child(
                Button::new("usage-custom")
                    .label(labels::PERIOD_CUSTOM)
                    .selected(custom),
            )
            .on_click(cx.listener(move |page, indices: &Vec<usize>, _, cx| {
                let preset = match indices.last() {
                    Some(0) => Some(UsagePreset::Days7),
                    Some(1) => Some(UsagePreset::Days30),
                    Some(2) => Some(UsagePreset::Days90),
                    Some(3) => {
                        show_custom.set(true);
                        cx.notify();
                        return;
                    }
                    _ => return,
                };
                show_custom.set(false);
                if let (Some(handler), Some(preset)) = (&handler, preset) {
                    handler(PeriodChange::Preset(preset), page, cx);
                }
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(group)
            .children(
                custom
                    .then(|| self.picker.as_ref().map(DatePicker::new))
                    .flatten(),
            )
            .into_any_element()
    }
}

#[expect(clippy::disallowed_types, reason = "Chart series colours come from the active theme")]
pub(super) fn series_colour(index: usize, cx: &App) -> Hsla {
    let theme = cx.theme();
    [theme.blue, theme.magenta, theme.green, theme.yellow, theme.cyan][index % 5]
}

fn series_swatch(index: usize, cx: &App) -> Div {
    div()
        .size(px(10.0))
        .flex_none()
        .bg(series_colour(index, cx))
}

struct DayTooltip {
    total: String,
    rows: Vec<(usize, String)>,
}

impl Render for DayTooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .text_color(cx.theme().secondary_foreground)
            .text_sm()
            .px_2()
            .py_1()
            .child(self.total.clone())
            .children(self.rows.iter().map(|(index, text)| {
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(series_swatch(*index, cx))
                    .child(text.clone())
            }))
    }
}

pub(super) fn render_trend(
    columns: &[DayColumn],
    series: &[TrendSeries],
    filtered: bool,
    provider_series: bool,
    cx: &mut Context<ReportsPage>,
) -> AnyElement {
    let peak = columns
        .iter()
        .map(|day| {
            day.stacks
                .iter()
                .fold(0u64, |sum, (_, all, _)| sum.saturating_add(*all))
        })
        .max()
        .unwrap_or(0)
        .max(1);
    let mut chart = div()
        .flex()
        .items_end()
        .gap_1()
        .h(px(180.0))
        .border_b_1()
        .border_color(cx.theme().border);
    for (index, day) in columns.iter().enumerate() {
        let total = day
            .stacks
            .iter()
            .fold(0u64, |sum, (_, all, _)| sum.saturating_add(*all));
        let shown = if filtered {
            day.lit_total.unwrap_or_else(|| {
                day.stacks
                    .iter()
                    .fold(0u64, |sum, (_, _, lit)| sum.saturating_add(*lit))
            })
        } else {
            total
        };
        let detail = reports_usage::day_detail(&labels::usage_tooltip_date(day.day_ms), &labels::tooltip_value(shown));
        let total_label = detail.clone();
        let mut rows = Vec::new();
        for &(series_index, all, lit) in &day.stacks {
            let amount = if filtered && day.lit_total.is_none() { lit } else { all };
            if amount > 0
                && let Some(item) = series.get(series_index)
            {
                let name = if provider_series {
                    crate::labels::providers::registry_name(&item.label)
                } else {
                    item.label.clone()
                };
                rows.push((
                    series_index,
                    reports_usage::day_detail(&name, &labels::tooltip_value(amount)),
                ));
            }
        }
        let focused_text = cx.theme().foreground;
        let mut column = div()
            .id(("usage-day", index))
            .focusable()
            .tab_stop(true)
            .aria_label(detail.clone())
            .tooltip(move |_, cx| {
                cx.new(|_| DayTooltip {
                    total: total_label.clone(),
                    rows: rows.clone(),
                })
                .into()
            })
            .text_color(focused_text.opacity(0.0))
            .focus_visible(move |style| style.text_color(focused_text))
            .relative()
            .flex_1()
            .h_full();
        let mut bottom = 0.0f32;
        for &(series_index, all, lit) in &day.stacks {
            let height = all as f32 / peak as f32;
            let colour = series_colour(series_index, cx);
            let strength = if day.partial { 0.55 } else { 1.0 };
            column = column.child(
                div()
                    .absolute()
                    .bottom(relative(bottom))
                    .w_full()
                    .h(relative(height))
                    .bg(colour.opacity(if filtered { strength * 0.25 } else { strength })),
            );
            if filtered && day.lit_total.is_none() {
                column = column.child(
                    div()
                        .absolute()
                        .bottom(relative(bottom))
                        .w_full()
                        .h(relative(lit.min(all) as f32 / peak as f32))
                        .bg(colour.opacity(strength)),
                );
            }
            bottom += height;
        }
        if let Some(lit) = day.lit_total {
            let strength = if day.partial { 0.55 } else { 1.0 };
            column = column.child(
                div()
                    .absolute()
                    .bottom_0()
                    .w_full()
                    .h(relative(lit.min(total) as f32 / peak as f32))
                    .bg(cx.theme().foreground.opacity(strength)),
            );
        }
        column = column.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .whitespace_nowrap()
                .child(detail),
        );
        chart = chart.child(column);
    }
    let dates = div()
        .flex()
        .justify_between()
        .children(columns.first().map(|day| labels::day_label(day.day_ms)))
        .children(
            columns
                .last()
                .filter(|_| columns.len() > 1)
                .map(|day| labels::day_label(day.day_ms)),
        );
    let legend = div()
        .flex()
        .flex_wrap()
        .gap_4()
        .children(series.iter().enumerate().map(|(index, item)| {
            let mark = div()
                .flex()
                .items_center()
                .gap_3()
                .child(series_swatch(index, cx));
            if provider_series {
                mark.child(ProviderMark::from_registry(&item.label))
            } else {
                mark.child(item.label.clone())
            }
        }));
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(labels::token_axis_tick(peak as f64))
        .child(chart)
        .child(dates)
        .child(legend)
        .into_any_element()
}

pub(super) fn render_figures(figures: &Figures, cx: &mut Context<ReportsPage>) -> AnyElement {
    let cached = figures.cached_read.map(|cached| {
        figures.tokens.filter(|total| *total > 0).map_or_else(
            || labels::count(cached),
            |total| labels::share_percent(cached as f64 / total as f64),
        )
    });
    let items = [
        (IconName::Cpu, labels::SUMMARY_TOKENS, figures.tokens.map(labels::count)),
        (
            IconName::FileText,
            labels::SUMMARY_TURNS,
            figures.turns.map(labels::count),
        ),
        (IconName::HardDrive, labels::SUMMARY_CACHED_READ, cached),
        (
            IconName::Network,
            labels::SUMMARY_TOKENS_PER_SECOND,
            figures.tokens_per_second.map(labels::rate),
        ),
    ];
    div()
        .w(px(280.0))
        .flex()
        .flex_col()
        .gap_2()
        .children(
            items
                .into_iter()
                .enumerate()
                .filter_map(|(index, (icon, name, value))| {
                    value.map(|value| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .py(px(16.0))
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        Icon::new(icon)
                                            .size(px(20.0))
                                            .text_color(series_colour(index, cx)),
                                    )
                                    .child(div().text_size(px(28.0)).child(theme::mono_text(value))),
                            )
                            .child(
                                div()
                                    .pl(px(32.0))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(name),
                            )
                    })
                }),
        )
        .into_any_element()
}
