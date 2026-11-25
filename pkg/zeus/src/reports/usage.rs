use chrono::{DateTime, NaiveDate, Utc};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement, ParentElement as _, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _,
    button::{Button, ButtonGroup},
    chart::LineChart,
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
};

use super::{
    allowance::unavailable_disclosure,
    page::{ReportsCompletion, ReportsPage},
    queries::{
        CurrentAllowanceReply, ReportRange, TokenUsageReply, UsageGroupBy, UsageRow, read_current_allowance,
        read_token_usage,
    },
};
use crate::application::{shell::services::DomainServices, theme};
use crate::labels::reports as labels;
use hades::utils::acp_registry::display_name;

/// A chrono date from the date picker's civil year, month and day.
pub(super) fn naive_date(year: i16, month: i8, day: i8) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(i32::from(year), u32::try_from(month).ok()?, u32::try_from(day).ok()?)
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UsagePreset {
    Days7,
    Days30,
    Days90,
}

impl UsagePreset {
    fn days(self) -> i64 {
        match self {
            Self::Days7 => 7,
            Self::Days30 => 30,
            Self::Days90 => 90,
        }
    }
}

enum SourceResult {
    Trend(Result<TokenUsageReply, String>),
    Providers(Result<TokenUsageReply, String>),
    Availability(Result<CurrentAllowanceReply, String>),
}

pub(super) struct UsageCompletion {
    generation: u64,
    key: ReportRange,
    result: SourceResult,
}

struct Source<T> {
    data: Option<T>,
    error: Option<String>,
    loading: bool,
    success: bool,
}

impl<T> Default for Source<T> {
    fn default() -> Self {
        Self {
            data: None,
            error: None,
            loading: false,
            success: false,
        }
    }
}

impl<T> Source<T> {
    fn start(&mut self, changed: bool) {
        if changed {
            self.data = None;
        }
        self.error = None;
        self.loading = true;
        self.success = false;
    }

    fn apply(&mut self, result: Result<T, String>) {
        self.loading = false;
        match result {
            Ok(data) => {
                self.data = Some(data);
                self.error = None;
                self.success = true;
            }
            Err(error) => {
                self.error = Some(error);
                self.success = false;
            }
        }
    }
}

pub(super) struct UsageState {
    domains: DomainServices,
    key: ReportRange,
    fetched_key: Option<ReportRange>,
    preset: Option<UsagePreset>,
    generation: u64,
    trend: Source<TokenUsageReply>,
    providers: Source<TokenUsageReply>,
    availability: Source<CurrentAllowanceReply>,
    stamp: Option<DateTime<Utc>>,
    picker: Option<Entity<DatePickerState>>,
    picker_subscription: Option<Subscription>,
    show_custom: bool,
}

impl UsageState {
    pub(super) fn new(domains: &DomainServices) -> Self {
        Self {
            domains: domains.clone(),
            key: ReportRange::preset_days(30, Utc::now().date_naive()),
            fetched_key: None,
            preset: Some(UsagePreset::Days30),
            generation: 0,
            trend: Source::default(),
            providers: Source::default(),
            availability: Source::default(),
            stamp: None,
            picker: None,
            picker_subscription: None,
            show_custom: false,
        }
    }

    pub(super) fn ensure_controls(&mut self, window: &mut Window, cx: &mut Context<ReportsPage>) {
        if self.picker.is_some() {
            return;
        }
        let picker = cx.new(|cx| DatePickerState::range(window, cx));
        let subscription = cx.subscribe_in(&picker, window, |page, _, event: &DatePickerEvent, _, cx| {
            let DatePickerEvent::Change(value) = event;
            if let (Some(from), Some(to)) = (value.start(), value.end())
                && let (Some(from), Some(to)) = (
                    naive_date(from.year(), from.month(), from.day()),
                    naive_date(to.year(), to.month(), to.day()),
                )
            {
                page.usage.set_custom_range(from, to, cx);
            }
        });
        self.picker = Some(picker);
        self.picker_subscription = Some(subscription);
    }

    pub(super) fn select_preset(&mut self, preset: UsagePreset, cx: &mut Context<ReportsPage>) {
        self.preset = Some(preset);
        self.show_custom = false;
        self.key = ReportRange::preset_days(preset.days(), Utc::now().date_naive());
        self.fetch(cx);
    }

    pub(super) fn set_custom_range(&mut self, from: NaiveDate, to: NaiveDate, cx: &mut Context<ReportsPage>) {
        self.preset = None;
        self.show_custom = true;
        self.key = ReportRange::custom(from, to);
        self.fetch(cx);
    }

    pub(super) fn fetch(&mut self, cx: &mut Context<ReportsPage>) {
        if let Some(preset) = self.preset {
            self.key = ReportRange::preset_days(preset.days(), Utc::now().date_naive());
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let key = self.key;
        let changed = self.fetched_key != Some(key);
        self.fetched_key = Some(key);
        if changed {
            self.stamp = None;
        }
        self.trend.start(changed);
        self.providers.start(changed);
        self.availability.start(changed);
        let page = cx.entity().downgrade();
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { read_token_usage(requests, key, UsageGroupBy::UtcDay).await });
        cx.spawn(async move |_, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|r| r.map_err(|error| error.to_string()));
            let _ = page.update(cx, |page, cx| {
                page.complete(
                    ReportsCompletion::Usage(UsageCompletion {
                        generation,
                        key,
                        result: SourceResult::Trend(result),
                    }),
                    cx,
                )
            });
        })
        .detach();
        let page = cx.entity().downgrade();
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { read_token_usage(requests, key, UsageGroupBy::Provider).await });
        cx.spawn(async move |_, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|r| r.map_err(|error| error.to_string()));
            let _ = page.update(cx, |page, cx| {
                page.complete(
                    ReportsCompletion::Usage(UsageCompletion {
                        generation,
                        key,
                        result: SourceResult::Providers(result),
                    }),
                    cx,
                )
            });
        })
        .detach();
        let page = cx.entity().downgrade();
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { read_current_allowance(requests).await });
        cx.spawn(async move |_, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|r| r.map_err(|error| error.to_string()));
            let _ = page.update(cx, |page, cx| {
                page.complete(
                    ReportsCompletion::Usage(UsageCompletion {
                        generation,
                        key,
                        result: SourceResult::Availability(result),
                    }),
                    cx,
                )
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn has_fetched(&self) -> bool {
        self.fetched_key.is_some()
    }
    pub(super) fn last_fetched(&self) -> Option<DateTime<Utc>> {
        self.stamp
    }

    pub(super) fn apply(&mut self, completion: UsageCompletion, _cx: &mut Context<ReportsPage>) {
        if completion.generation != self.generation || completion.key != self.key {
            return;
        }
        match completion.result {
            SourceResult::Trend(result) => self.trend.apply(result),
            SourceResult::Providers(result) => self.providers.apply(result),
            SourceResult::Availability(result) => self.availability.apply(result),
        }
        if self.trend.success && self.providers.success && !self.trend.loading && !self.providers.loading {
            self.stamp = Some(Utc::now());
            self.trend.success = false;
            self.providers.success = false;
        }
    }

    fn period_control(&self, cx: &mut Context<ReportsPage>) -> impl IntoElement + use<> {
        let group = ButtonGroup::new("usage-period")
            .child(
                Button::new("usage-7")
                    .label(labels::PERIOD_7D)
                    .selected(self.preset == Some(UsagePreset::Days7) && !self.show_custom),
            )
            .child(
                Button::new("usage-30")
                    .label(labels::PERIOD_30D)
                    .selected(self.preset == Some(UsagePreset::Days30) && !self.show_custom),
            )
            .child(
                Button::new("usage-90")
                    .label(labels::PERIOD_90D)
                    .selected(self.preset == Some(UsagePreset::Days90) && !self.show_custom),
            )
            .child(
                Button::new("usage-custom")
                    .label(labels::PERIOD_CUSTOM)
                    .selected(self.show_custom),
            )
            .on_click(cx.listener(|page, indices: &Vec<usize>, _, cx| match indices.last() {
                Some(0) => page.usage.select_preset(UsagePreset::Days7, cx),
                Some(1) => page.usage.select_preset(UsagePreset::Days30, cx),
                Some(2) => page.usage.select_preset(UsagePreset::Days90, cx),
                Some(3) => {
                    page.usage.show_custom = true;
                    cx.notify();
                }
                _ => {}
            }));
        div().flex().flex_col().gap_2().child(group).children(
            self.show_custom
                .then(|| self.picker.as_ref().map(DatePicker::new))
                .flatten(),
        )
    }

    pub(super) fn render_body(&self, cx: &mut Context<ReportsPage>) -> impl IntoElement + use<> {
        let mut left = div().flex().flex_col().gap_4().flex_1().min_w_0();
        let header = div()
            .flex()
            .justify_between()
            .items_start()
            .child(
                div()
                    .child(theme::section_heading(labels::USAGE_TITLE))
                    .child(div().child(labels::USAGE_SUBTITLE)),
            )
            .child(self.period_control(cx));
        let mut chart = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .border_1()
            .border_color(cx.theme().border)
            .child(header);
        if !self.key.is_ordered() {
            chart = chart.child(labels::RANGE_INVALID);
        }
        if let Some(error) = &self.trend.error {
            chart = chart.child(labels::error(error));
        }
        if let Some(data) = &self.trend.data {
            let points: Vec<(i64, u64)> = data
                .report
                .rows
                .iter()
                .filter_map(|row| Some((row.key.bucket_start_ms?, row.tokens.total_tokens?)))
                .collect();
            if data
                .report
                .rows
                .iter()
                .all(|row| row.coverage.turns_total == 0)
            {
                chart = chart.child(labels::EMPTY_PERIOD);
            } else if !points.is_empty() {
                chart = chart.child(
                    div().h(px(200.)).w_full().child(
                        LineChart::new(points)
                            .x(|point: &(i64, u64)| labels::day_label(point.0))
                            .y(|point| point.1 as f64)
                            .tooltip_title(|point| labels::day_label(point.0).into())
                            .tooltip_value(|point, _| labels::tooltip_value(point.1).into())
                            .x_axis(true)
                            .x_tick_count(5)
                            .appear_key((self.key.from_ms, self.key.to_ms))
                            .stroke(cx.theme().primary),
                    ),
                );
            }
            if data.report.truncated {
                chart = chart.child(labels::TRUNCATED);
            }
        } else if self.trend.loading {
            chart = chart.child(labels::LOADING);
        }
        left = left.child(chart);
        let mut breakdown = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .border_1()
            .border_color(cx.theme().border)
            .child(theme::section_heading(labels::BREAKDOWN_TITLE))
            .child(labels::BREAKDOWN_SUBTITLE)
            .child(legend(cx));
        if let Some(error) = &self.providers.error {
            breakdown = breakdown.child(labels::error(error));
        }
        if let Some(data) = &self.providers.data {
            breakdown = breakdown.children(data.report.rows.iter().map(|row| provider_row(row, cx)));
            if data.report.truncated {
                breakdown = breakdown.child(labels::TRUNCATED);
            }
        } else if self.providers.loading {
            breakdown = breakdown.child(labels::LOADING);
        }
        left = left.child(breakdown);
        let right = self
            .providers
            .data
            .as_ref()
            .map(|data| summary(&data.report.rows, cx));
        div().flex().gap(px(24.0)).child(left).children(right)
    }

    pub(super) fn far_right_slot(&self, _cx: &mut Context<ReportsPage>) -> Option<AnyElement> {
        if self.availability.error.is_some() {
            return Some(
                div()
                    .child(labels::UNAVAILABLE_SLOT_FAILED)
                    .into_any_element(),
            );
        }
        let data = self.availability.data.as_ref()?;
        Some(unavailable_disclosure(&data.entries, "usage-unavailable"))
    }
}

fn legend(cx: &mut Context<ReportsPage>) -> impl IntoElement + use<> {
    let names = [
        labels::CATEGORY_INPUT,
        labels::CATEGORY_OUTPUT,
        labels::CATEGORY_THOUGHT,
        labels::CATEGORY_CACHED_READ,
        labels::CATEGORY_CACHED_WRITE,
    ];
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .child(labels::LEGEND_HEADING)
        .children(names.into_iter().zip(CATEGORIES).map(|(name, category)| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(tinted(div().size(px(10.)), category, cx))
                .child(name)
        }))
}

#[derive(Clone, Copy)]
enum Category {
    Input,
    Output,
    Thought,
    CachedRead,
    CachedWrite,
}

const CATEGORIES: [Category; 5] = [
    Category::Input,
    Category::Output,
    Category::Thought,
    Category::CachedRead,
    Category::CachedWrite,
];

fn tinted(element: Div, category: Category, cx: &App) -> Div {
    match category {
        Category::Input => element.bg(cx.theme().primary),
        Category::Output => element.bg(cx.theme().cyan),
        Category::Thought => element.bg(cx.theme().magenta),
        Category::CachedRead => element.bg(cx.theme().success),
        Category::CachedWrite => element.bg(cx.theme().warning),
    }
}

fn provider_row(row: &UsageRow, cx: &mut Context<ReportsPage>) -> impl IntoElement + use<> {
    let values = [
        row.tokens.input_tokens,
        row.tokens.output_tokens,
        row.tokens.thought_tokens,
        row.tokens.cached_read_tokens,
        row.tokens.cached_write_tokens,
    ];
    let name = row
        .key
        .provider
        .as_ref()
        .map(|id| {
            display_name(id)
                .map(crate::labels::providers::provider_name)
                .unwrap_or_else(|| id.clone())
        })
        .unwrap_or_else(|| labels::UNAVAILABLE.to_owned());
    let mut track = div().flex().flex_1().h(px(10.)).bg(cx.theme().muted);
    if let Some(total) = row.tokens.total_tokens.filter(|total| *total > 0) {
        for (value, category) in values.into_iter().zip(CATEGORIES) {
            if let Some(value) = value {
                track = track.child(tinted(
                    div()
                        .h_full()
                        .w(gpui::relative((value as f32 / total as f32).clamp(0., 1.))),
                    category,
                    cx,
                ));
            }
        }
    }
    let missing = values
        .into_iter()
        .zip([
            labels::CATEGORY_INPUT,
            labels::CATEGORY_OUTPUT,
            labels::CATEGORY_THOUGHT,
            labels::CATEGORY_CACHED_READ,
            labels::CATEGORY_CACHED_WRITE,
        ])
        .filter_map(|(value, name)| value.is_none().then_some(name));
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .py_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(div().w(px(150.)).child(name))
                .child(
                    div().w(px(100.)).child(
                        row.tokens
                            .total_tokens
                            .map(labels::count)
                            .unwrap_or_else(|| labels::UNAVAILABLE.to_owned()),
                    ),
                )
                .when(row.tokens.total_tokens.is_some(), |this| this.child(track)),
        )
        .children(missing.map(|name| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(name)
                .child(labels::UNAVAILABLE)
        }))
}

fn summary(rows: &[UsageRow], cx: &mut Context<ReportsPage>) -> impl IntoElement + use<> {
    let sum = |select: fn(&UsageRow) -> Option<u64>| {
        rows.iter()
            .try_fold(0u64, |sum, row| sum.checked_add(select(row)?))
    };
    let total = sum(|row| row.tokens.total_tokens);
    let turns = sum(|row| Some(row.coverage.turns_total));
    let priced = sum(|row| Some(row.coverage.turns_with_calculated_cost));
    let cached = sum(|row| row.tokens.cached_read_tokens);
    let output = sum(|row| Some(row.tokens.throughput_output_tokens));
    let duration = sum(|row| Some(row.tokens.throughput_end_to_end_ms));
    let rate = output
        .and_then(|v| v.checked_mul(1000))
        .zip(duration.filter(|v| *v != 0))
        .map(|(v, d)| labels::rate(v as f64 / d as f64));
    let share = cached
        .zip(total.filter(|v| *v != 0))
        .map(|(v, t)| labels::share_percent(v as f64 / t as f64));
    let cost = rows
        .iter()
        .try_fold(0.0f64, |sum, row| {
            let value = row.calculated_cost_usd.as_ref()?.parse::<f64>().ok()?;
            let next = sum + value;
            (value.is_finite() && next.is_finite()).then_some(next)
        })
        .filter(|_| priced.is_some_and(|value| value > 0))
        .map(labels::money_usd);
    let missing = || labels::UNAVAILABLE.to_owned();
    let coverage = priced
        .zip(turns)
        .map(|(p, t)| labels::turns_priced(p, t))
        .unwrap_or_else(missing);
    let items = [
        (
            IconName::Cpu,
            labels::SUMMARY_TOKENS,
            total.map(labels::count).unwrap_or_else(missing),
        ),
        (
            IconName::FileText,
            labels::SUMMARY_TURNS,
            turns.map(labels::count).unwrap_or_else(missing),
        ),
        (
            IconName::HardDrive,
            labels::SUMMARY_CACHED_READ,
            share.unwrap_or_else(missing),
        ),
        (
            IconName::Network,
            labels::SUMMARY_TOKENS_PER_SECOND,
            rate.unwrap_or_else(missing),
        ),
        (IconName::ChartPie, labels::SUMMARY_COST, cost.unwrap_or_else(missing)),
    ];
    div().w(px(240.)).flex().flex_col().children(
        items
            .into_iter()
            .enumerate()
            .map(|(index, (icon, name, value))| {
                div()
                    .flex()
                    .flex_col()
                    .py_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(Icon::new(icon).size(px(20.)).text_color(cx.theme().primary))
                            .child(div().text_2xl().child(theme::mono_text(value))),
                    )
                    .child(
                        div()
                            .pl(px(32.))
                            .text_color(cx.theme().muted_foreground)
                            .child(name),
                    )
                    .children((index == 4).then(|| {
                        div()
                            .pl(px(32.))
                            .text_color(cx.theme().muted_foreground)
                            .child(coverage.clone())
                    }))
            }),
    )
}
