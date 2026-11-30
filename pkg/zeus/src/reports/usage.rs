use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, Utc};
use futures_util::future::try_join_all;
use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _,
    button::{Button, ButtonGroup, ButtonVariants as _},
    chart::AreaChart,
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
};

use super::{
    page::{ReportsCompletion, ReportsPage},
    queries::{ReportRange, TokenUsageReply, UsageGroupBy, UsageRow, read_filtered_token_usage, read_token_usage},
};
use crate::application::{shell::services::DomainServices, theme};
use crate::labels::reports as labels;
use hades::utils::{acp_registry::display_name, error::YachError};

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
    stamp: Option<DateTime<Utc>>,
    picker: Option<Entity<DatePickerState>>,
    picker_subscription: Option<Subscription>,
    show_custom: bool,
    details: Option<Breakdown>,
    detail_generation: u64,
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
            stamp: None,
            picker: None,
            picker_subscription: None,
            show_custom: false,
            details: None,
            detail_generation: 0,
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
        self.fetch_details(cx);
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
        cx.notify();
    }

    fn open_details(&mut self, metric: Metric, provider: Option<String>, cx: &mut Context<ReportsPage>) {
        self.details = Some(Breakdown {
            group: if provider.is_some() {
                UsageGroupBy::Model
            } else {
                UsageGroupBy::Provider
            },
            metric,
            provider,
            model: None,
            split: false,
            ascending: false,
            source: Source::default(),
        });
        self.fetch_details(cx);
    }

    fn fetch_details(&mut self, cx: &mut Context<ReportsPage>) {
        self.detail_generation = self.detail_generation.wrapping_add(1);
        let Some(details) = &mut self.details else { return };
        details.source.start(true);
        if !self.key.is_ordered() {
            details.source.apply(Err(labels::RANGE_INVALID.to_owned()));
            cx.notify();
            return;
        }
        let generation = self.detail_generation;
        let range = self.key;
        let group = details.group;
        let provider = details.provider.clone();
        let model = details.model.clone();
        let split = details.split && group == UsageGroupBy::Model && provider.is_none();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            if !split {
                let mut reply = read_filtered_token_usage(requests, range, group, provider.clone(), model).await?;
                if group == UsageGroupBy::Model
                    && let Some(provider) = provider
                {
                    for row in &mut reply.report.rows {
                        row.key.provider = Some(provider.clone());
                    }
                }
                return Ok(reply);
            }
            let mut providers = read_token_usage(requests.clone(), range, UsageGroupBy::Provider).await?;
            let ids: BTreeSet<_> = providers
                .report
                .rows
                .drain(..)
                .filter_map(|row| row.key.provider)
                .collect();
            let replies = try_join_all(ids.into_iter().map(|provider| {
                let requests = requests.clone();
                let model = model.clone();
                async move {
                    let mut reply =
                        read_filtered_token_usage(requests, range, group, Some(provider.clone()), model).await?;
                    for row in &mut reply.report.rows {
                        row.key.provider = Some(provider.clone());
                    }
                    Ok::<_, YachError>(reply)
                }
            }))
            .await?;
            for reply in replies {
                providers.report.truncated |= reply.report.truncated;
                providers.report.rows.extend(reply.report.rows);
            }
            Ok::<_, YachError>(providers)
        });
        cx.spawn(async move |page, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = page.update(cx, |page, cx| {
                if page.usage.detail_generation == generation
                    && let Some(details) = &mut page.usage.details
                {
                    details.source.apply(result);
                    cx.notify();
                }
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
        let mut left = div().flex().flex_col().gap(px(32.0)).flex_1().min_w_0();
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
            .gap(px(16.0))
            .p(px(24.0))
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
                    div()
                        .id("usage-trend")
                        .h(px(360.))
                        .w_full()
                        .focusable()
                        .tab_stop(true)
                        .role(gpui::Role::Button)
                        .aria_label(labels::DETAILS_TITLE)
                        .on_click(cx.listener(|page, _, _, cx| page.usage.open_details(Metric::Tokens, None, cx)))
                        .child(
                            AreaChart::new(points)
                                .x(|point: &(i64, u64)| labels::day_label(point.0))
                                .y(|point| point.1 as f64)
                                .natural()
                                .tooltip_title(|point| labels::usage_tooltip_date(point.0).into())
                                .tooltip_value(|point, _, _| labels::tooltip_value(point.1).into())
                                .x_axis(true)
                                .x_tick_count(5)
                                .y_axis(true)
                                .y_tick_format(labels::token_axis_tick)
                                .appear_key((self.key.from_ms, self.key.to_ms))
                                .stroke(cx.theme().blue)
                                .fill(cx.theme().blue.opacity(0.15)),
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
        if let Some(details) = &self.details {
            left = left.child(details.render(self.domains.store.models().as_deref(), cx));
        }
        let mut breakdown = div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .p(px(24.0))
            .border_1()
            .border_color(cx.theme().border)
            .child(theme::section_heading(labels::BREAKDOWN_TITLE))
            .child(labels::BREAKDOWN_SUBTITLE)
            .child(legend(cx));
        if let Some(error) = &self.providers.error {
            breakdown = breakdown.child(labels::error(error));
        }
        if let Some(data) = &self.providers.data {
            breakdown = breakdown.children(
                data.report
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(index, row)| provider_row(index, row, cx)),
            );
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
        div().flex().gap(px(32.0)).child(left).children(right)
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
        .items_center()
        .gap(px(16.0))
        .child(labels::LEGEND_HEADING)
        .children(names.into_iter().zip(CATEGORIES).map(|(name, category)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(tinted(div().size(px(12.)).rounded_sm(), category, cx))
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
    let theme = cx.theme();
    element.bg(match category {
        Category::Input => theme.blue,
        Category::Output => theme.cyan,
        Category::Thought => theme.magenta,
        Category::CachedRead => theme.green,
        Category::CachedWrite => theme.yellow,
    })
}

fn provider_row(index: usize, row: &UsageRow, cx: &mut Context<ReportsPage>) -> impl IntoElement + use<> {
    let provider = row.key.provider.clone();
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
    let mut track = div()
        .flex()
        .flex_1()
        .h(px(14.))
        .rounded_full()
        .overflow_hidden()
        .bg(cx.theme().muted);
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
                .id(("usage-provider", index))
                .focusable()
                .tab_stop(true)
                .role(gpui::Role::Button)
                .aria_label(name.clone())
                .flex()
                .items_center()
                .gap(px(16.0))
                .py(px(12.0))
                .border_t_1()
                .border_color(cx.theme().border)
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.usage
                        .open_details(Metric::Tokens, provider.clone(), cx);
                }))
                .child(div().w(px(150.)).min_w_0().truncate().child(name))
                .child(
                    div().flex_shrink_0().whitespace_nowrap().child(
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
    div().w(px(280.)).flex().flex_col().gap(px(8.0)).children(
        items
            .into_iter()
            .zip([
                Metric::Tokens,
                Metric::Tokens,
                Metric::Cache,
                Metric::Rate,
                Metric::Cost,
            ])
            .enumerate()
            .map(|(index, ((icon, name, value), metric))| {
                div()
                    .id(("usage-summary", index))
                    .focusable()
                    .tab_stop(true)
                    .role(gpui::Role::Button)
                    .aria_label(name)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .py(px(16.0))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .on_click(cx.listener(move |page, _, _, cx| page.usage.open_details(metric, None, cx)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(Icon::new(icon).size(px(20.)).text_color({
                                let theme = cx.theme();
                                [theme.blue, theme.cyan, theme.magenta, theme.green, theme.yellow][index % 5]
                            }))
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .whitespace_nowrap()
                                    .child(theme::mono_text(value)),
                            ),
                    )
                    .child(
                        div()
                            .pl(px(32.))
                            .text_color(cx.theme().muted_foreground)
                            .child(name),
                    )
            }),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Metric {
    Tokens,
    Rate,
    Cost,
    Cache,
}

impl Metric {
    fn label(self) -> &'static str {
        match self {
            Self::Tokens => labels::METRIC_TOKENS,
            Self::Rate => labels::METRIC_RATE,
            Self::Cost => labels::METRIC_COST,
            Self::Cache => labels::METRIC_CACHE,
        }
    }
}

struct Breakdown {
    group: UsageGroupBy,
    metric: Metric,
    provider: Option<String>,
    model: Option<String>,
    split: bool,
    ascending: bool,
    source: Source<TokenUsageReply>,
}

impl Breakdown {
    fn render(&self, catalog: Option<&hermes::ModelCatalog>, cx: &mut Context<ReportsPage>) -> Div {
        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(theme::section_heading(labels::DETAILS_TITLE))
            .child(
                Button::new("usage-details-close")
                    .text()
                    .label(labels::CLOSE_BREAKDOWN)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.usage.details = None;
                        cx.notify();
                    })),
            );
        if self.group == UsageGroupBy::Model {
            let split = self.split;
            header = header.child(
                Button::new("usage-details-split")
                    .outline()
                    .label(labels::SPLIT_PROVIDER)
                    .selected(split)
                    .on_click(cx.listener(|page, _, _, cx| {
                        if let Some(details) = &mut page.usage.details {
                            details.split = !details.split;
                        }
                        page.usage.fetch_details(cx);
                    })),
            );
        }
        let mut groups = div().flex().items_center().gap_2().child(labels::GROUP_BY);
        for (index, (group, label)) in [
            (UsageGroupBy::Provider, labels::PROVIDER),
            (UsageGroupBy::Model, labels::MODEL),
            (UsageGroupBy::Session, labels::SESSION),
        ]
        .into_iter()
        .enumerate()
        {
            groups = groups.child(
                Button::new(("usage-detail-group", index))
                    .outline()
                    .label(label)
                    .selected(self.group == group)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if let Some(details) = &mut page.usage.details {
                            details.group = group;
                        }
                        page.usage.fetch_details(cx);
                    })),
            );
        }
        let mut metrics = div().flex().items_center().gap_2().child(labels::SHOW);
        for (index, metric) in [Metric::Tokens, Metric::Rate, Metric::Cost, Metric::Cache]
            .into_iter()
            .enumerate()
        {
            metrics = metrics.child(
                Button::new(("usage-detail-metric", index))
                    .outline()
                    .label(metric.label())
                    .selected(self.metric == metric)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if let Some(details) = &mut page.usage.details {
                            details.metric = metric;
                        }
                        cx.notify();
                    })),
            );
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(groups)
                    .child(metrics),
            );
        for (value, provider, name, id) in [
            (&self.provider, true, labels::PROVIDER, "usage-clear-provider"),
            (&self.model, false, labels::MODEL, "usage-clear-model"),
        ] {
            if let Some(value) = value {
                panel = panel.child(
                    Button::new(id)
                        .text()
                        .label(labels::remove_filter(name, value))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            if let Some(details) = &mut page.usage.details {
                                if provider {
                                    details.provider = None;
                                } else {
                                    details.model = None;
                                }
                            }
                            page.usage.fetch_details(cx);
                        })),
                );
            }
        }
        if let Some(error) = &self.source.error {
            panel.child(labels::error(error))
        } else if let Some(data) = &self.source.data {
            self.render_rows(panel, data, catalog, cx)
        } else {
            panel.child(labels::LOADING)
        }
    }

    fn render_rows(
        &self,
        panel: Div,
        data: &TokenUsageReply,
        catalog: Option<&hermes::ModelCatalog>,
        cx: &mut Context<ReportsPage>,
    ) -> Div {
        let mut rows = breakdown_rows(&data.report.rows, self.group, self.split);
        if rows.is_empty() {
            return panel
                .child(labels::EMPTY_PERIOD)
                .children(data.report.truncated.then_some(labels::TRUNCATED));
        }
        let peak = rows
            .iter()
            .filter_map(|row| row.value(self.metric))
            .fold(0.0, f64::max);
        self.sort_rows(&mut rows);
        let sort = if self.ascending {
            labels::SORT_DESCENDING
        } else {
            labels::SORT_ASCENDING
        };
        panel
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().w(px(280.)).min_w_0().child(match self.group {
                        UsageGroupBy::Model => labels::MODEL,
                        UsageGroupBy::Session => labels::SESSION,
                        _ => labels::PROVIDER,
                    }))
                    .child(div().flex_1())
                    .child(
                        Button::new("usage-details-sort")
                            .text()
                            .label(self.metric.label())
                            .tooltip(sort)
                            .accessibility_label(sort)
                            .on_click(cx.listener(|page, _, _, cx| {
                                if let Some(details) = &mut page.usage.details {
                                    details.ascending = !details.ascending;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .w(px(84.))
                            .flex_shrink_0()
                            .text_right()
                            .child(labels::TURNS),
                    ),
            )
            .children(
                rows.into_iter()
                    .enumerate()
                    .map(|(index, row)| self.detail_row(index, row, peak, catalog, cx)),
            )
            .children(data.report.truncated.then_some(labels::TRUNCATED))
    }

    fn sort_rows(&self, rows: &mut [DetailRow]) {
        let compare = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) if self.ascending => a.total_cmp(&b),
            (Some(a), Some(b)) => b.total_cmp(&a),
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (None, None) => Ordering::Equal,
        };
        let mut blocks = BTreeMap::new();
        if self.group == UsageGroupBy::Model && self.split {
            for row in rows.iter() {
                let value = row.value(self.metric);
                let best = blocks.entry(row.model_key.clone()).or_insert(value);
                if compare(value, *best).is_lt() {
                    *best = value;
                }
            }
        }
        rows.sort_by(|a, b| {
            let block_order = if blocks.is_empty() {
                Ordering::Equal
            } else {
                compare(blocks[&a.model_key], blocks[&b.model_key]).then_with(|| a.model_key.cmp(&b.model_key))
            };
            block_order.then_with(|| compare(a.value(self.metric), b.value(self.metric)))
        });
    }

    fn detail_row(
        &self,
        index: usize,
        row: DetailRow,
        peak: f64,
        catalog: Option<&hermes::ModelCatalog>,
        cx: &mut Context<ReportsPage>,
    ) -> Div {
        let fraction = row
            .value(self.metric)
            .filter(|_| peak > 0.0)
            .map_or(0.0, |value| (value / peak).clamp(0., 1.));
        let value = row.display(self.metric);
        let mut filter = div().flex().flex_wrap().gap_2().w(px(280.)).min_w_0();
        if let Some(provider) = row.provider {
            let name = provider_name(&provider);
            if self.provider.is_some() {
                filter = filter.child(name);
            } else {
                filter = filter.child(
                    Button::new(("detail-provider", index))
                        .text()
                        .label(name)
                        .tooltip(labels::FILTER_PROVIDER)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            if let Some(details) = &mut page.usage.details {
                                details.provider = Some(provider.clone());
                            }
                            page.usage.fetch_details(cx);
                        })),
                );
            }
        }
        for model in row.models {
            let name = catalog
                .and_then(|catalog| {
                    model
                        .0
                        .as_deref()
                        .and_then(|provider| catalog.model_name(provider, &model.1))
                        .or_else(|| {
                            let (provider, id) = model.1.split_once('/')?;
                            catalog.model_name(provider, id)
                        })
                })
                .unwrap_or(&model.1)
                .to_owned();
            let model = model.1;
            if self.model.is_some() {
                filter = filter.child(name);
            } else {
                filter = filter.child(
                    Button::new((gpui::ElementId::from(("detail-model", index)), model.clone()))
                        .text()
                        .label(name)
                        .tooltip(labels::FILTER_MODEL)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            if let Some(details) = &mut page.usage.details {
                                details.model = Some(model.clone());
                            }
                            page.usage.fetch_details(cx);
                        })),
                );
            }
        }
        filter = filter.children(row.session);
        if !row.identified {
            filter = filter.child(labels::UNAVAILABLE);
        }
        div()
            .flex()
            .items_center()
            .gap_3()
            .py_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(filter)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(10.))
                    .bg(cx.theme().border)
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(fraction as f32))
                            .bg(cx.theme().blue),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(theme::mono_text(value)),
            )
            .child(
                div()
                    .w(px(84.))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_right()
                    .child(theme::mono_text(labels::count(row.turns))),
            )
    }
}

fn provider_name(provider: &str) -> String {
    display_name(provider)
        .map(crate::labels::providers::provider_name)
        .unwrap_or_else(|| provider.to_owned())
}

struct DetailRow {
    provider: Option<String>,
    models: BTreeSet<(Option<String>, String)>,
    model_key: Option<String>,
    session: Option<String>,
    identified: bool,
    tokens: Option<u64>,
    cached: Option<u64>,
    cost: Option<f64>,
    output: u64,
    elapsed: u64,
    turns: u64,
}

impl DetailRow {
    fn value(&self, metric: Metric) -> Option<f64> {
        match metric {
            Metric::Tokens => self.tokens.map(|tokens| tokens as f64),
            Metric::Rate => (self.elapsed > 0).then(|| self.output as f64 * 1000.0 / self.elapsed as f64),
            Metric::Cost => self.cost,
            Metric::Cache => self
                .cached
                .zip(self.tokens.filter(|&total| total > 0))
                .map(|(cached, total)| cached as f64 / total as f64),
        }
    }

    fn display(&self, metric: Metric) -> String {
        match metric {
            Metric::Tokens => self.tokens.map(labels::count),
            Metric::Rate => self.value(metric).map(labels::rate),
            Metric::Cost => self.cost.map(labels::money_usd),
            Metric::Cache => self.value(metric).map(labels::share_percent),
        }
        .unwrap_or_else(|| labels::UNAVAILABLE.to_owned())
    }
}

fn breakdown_rows(rows: &[UsageRow], group: UsageGroupBy, split: bool) -> Vec<DetailRow> {
    let mut grouped = BTreeMap::new();
    for row in rows {
        let model = row.key.model_id.as_deref();
        let key = match group {
            UsageGroupBy::Model => (
                model.and_then(|id| id.rsplit('/').next()),
                split.then_some(row.key.provider.as_deref()).flatten(),
            ),
            UsageGroupBy::Session => (row.key.session_id.as_deref(), None),
            _ => (row.key.provider.as_deref(), None),
        };
        let cost = row
            .calculated_cost_usd
            .as_ref()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite());
        let detail = grouped.entry(key).or_insert_with(|| DetailRow {
            provider: row.key.provider.clone(),
            models: BTreeSet::new(),
            model_key: model
                .and_then(|id| id.rsplit('/').next())
                .map(str::to_owned),
            session: row.key.session_id.clone(),
            identified: key.0.is_some() || row.key.provider.is_some(),
            tokens: Some(0),
            cached: Some(0),
            cost: Some(0.),
            output: 0,
            elapsed: 0,
            turns: 0,
        });
        detail.models.extend(
            row.key
                .model_id
                .clone()
                .map(|model| (row.key.provider.clone(), model)),
        );
        detail.tokens = detail
            .tokens
            .zip(row.tokens.total_tokens)
            .and_then(|(a, b)| a.checked_add(b));
        detail.cached = detail
            .cached
            .zip(row.tokens.cached_read_tokens)
            .and_then(|(a, b)| a.checked_add(b));
        detail.cost = detail
            .cost
            .zip(cost)
            .map(|(a, b)| a + b)
            .filter(|value| value.is_finite());
        detail.output = detail
            .output
            .saturating_add(row.tokens.throughput_output_tokens);
        detail.elapsed = detail
            .elapsed
            .saturating_add(row.tokens.throughput_end_to_end_ms);
        detail.turns = detail.turns.saturating_add(row.coverage.turns_total);
    }
    grouped.into_values().collect()
}
