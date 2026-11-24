use std::collections::BTreeMap;

use chrono::{DateTime, FixedOffset, Utc};
use corv::{DiscussAllowanceProjection, DiscussAllowanceWindow, DiscussAllowanceWindows, DiscussError};
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px, relative,
};
use gpui_kit::component::{ActiveTheme as _, chart::LineChart, popover::Popover};

use hades::utils::acp_registry;
use hades::utils::error::YachError;
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::labels::reports as labels,
};

use super::page::{ReportsCompletion, ReportsPage};
use super::queries::{
    AllowanceHistoryReply, CurrentAllowanceReply, ReportRange, read_allowance_history, read_current_allowance,
};

enum SourceState {
    Loading,
    Ready,
    Failed(String),
    NoObservations,
}

enum AllowanceResult {
    Current(Result<CurrentAllowanceReply, YachError>),
    History(Result<AllowanceHistoryReply, YachError>),
    CurrentTaskFailed(String),
    HistoryTaskFailed(String),
}

pub(super) struct AllowanceCompletion {
    generation: u64,
    result: AllowanceResult,
}

pub(super) struct AllowanceState {
    domains: DomainServices,
    generation: u64,
    current_state: SourceState,
    history_state: SourceState,
    current: Option<CurrentAllowanceReply>,
    history: Option<AllowanceHistoryReply>,
    last_fetched: Option<DateTime<Utc>>,
}

impl AllowanceState {
    pub(super) fn new(domains: &DomainServices) -> Self {
        Self {
            domains: domains.clone(),
            generation: 0,
            current_state: SourceState::Loading,
            history_state: SourceState::Loading,
            current: None,
            history: None,
            last_fetched: None,
        }
    }

    pub(super) fn has_fetched(&self) -> bool {
        self.generation != 0
    }

    pub(super) fn last_fetched(&self) -> Option<DateTime<Utc>> {
        self.last_fetched
    }

    pub(super) fn fetch(&mut self, cx: &mut Context<ReportsPage>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.current_state = SourceState::Loading;
        self.history_state = SourceState::Loading;
        let page = cx.entity().downgrade();
        let requests = self.domains.requests.clone();
        let current = self
            .domains
            .runtime
            .spawn(async move { read_current_allowance(requests).await });
        let requests = self.domains.requests.clone();
        let range = ReportRange::preset_days(30, Utc::now().date_naive());
        let history = self
            .domains
            .runtime
            .spawn(async move { read_allowance_history(requests, range).await });
        let current_page = page.clone();
        cx.spawn(async move |_, cx| {
            let result = match current.await {
                Ok(result) => AllowanceResult::Current(result),
                Err(error) => AllowanceResult::CurrentTaskFailed(error.to_string()),
            };
            let completion = AllowanceCompletion { generation, result };
            let _ = current_page.update(cx, |page, cx| {
                page.complete(ReportsCompletion::Allowance(completion), cx)
            });
        })
        .detach();
        cx.spawn(async move |_, cx| {
            let result = match history.await {
                Ok(result) => AllowanceResult::History(result),
                Err(error) => AllowanceResult::HistoryTaskFailed(error.to_string()),
            };
            let completion = AllowanceCompletion { generation, result };
            let _ = page.update(cx, |page, cx| {
                page.complete(ReportsCompletion::Allowance(completion), cx)
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn apply(&mut self, completion: AllowanceCompletion, _cx: &mut Context<ReportsPage>) {
        if completion.generation != self.generation {
            return;
        }
        match completion.result {
            AllowanceResult::Current(Ok(data)) => {
                self.current = Some(data);
                self.current_state = SourceState::Ready;
            }
            AllowanceResult::Current(Err(YachError::Discuss(DiscussError::AccountingUnavailable))) => {
                self.current_state = SourceState::NoObservations;
            }
            AllowanceResult::Current(Err(error)) => self.current_state = SourceState::Failed(error.to_string()),
            AllowanceResult::History(Ok(data)) => {
                self.history = Some(data);
                self.history_state = SourceState::Ready;
            }
            AllowanceResult::History(Err(error)) => self.history_state = SourceState::Failed(error.to_string()),
            AllowanceResult::CurrentTaskFailed(error) => self.current_state = SourceState::Failed(error),
            AllowanceResult::HistoryTaskFailed(error) => self.history_state = SourceState::Failed(error),
        }
        if matches!(self.current_state, SourceState::Ready) && matches!(self.history_state, SourceState::Ready) {
            self.last_fetched = Some(Utc::now());
        }
    }

    pub(super) fn far_right_slot(&self, _cx: &mut Context<ReportsPage>) -> Option<AnyElement> {
        if self.current.is_none() && matches!(self.current_state, SourceState::Failed(_) | SourceState::NoObservations)
        {
            return Some(
                div()
                    .child(labels::UNAVAILABLE_SLOT_FAILED)
                    .into_any_element(),
            );
        }
        let entries = self
            .current
            .as_ref()
            .map(|reply| reply.entries.as_slice())
            .unwrap_or_default();
        Some(unavailable_disclosure(entries, "allowance-unavailable"))
    }

    pub(super) fn render_body(&self, cx: &mut Context<ReportsPage>) -> impl IntoElement {
        let entries = self
            .current
            .as_ref()
            .map(|reply| reply.entries.as_slice())
            .unwrap_or_default();
        let mut balances = div().flex().flex_col().gap_3().w(relative(0.7)).min_w_0();
        balances = balances.children(source_message(&self.current_state));
        balances = balances.children(source_message(&self.history_state));
        if self
            .history
            .as_ref()
            .is_some_and(|data| data.report.truncated)
        {
            balances = balances.child(labels::TRUNCATED);
        }
        if self
            .current
            .as_ref()
            .is_some_and(|data| data.entries.is_empty())
        {
            balances = balances.child(labels::NO_OBSERVATIONS);
        }
        for entry in entries.iter().filter(|entry| !unavailable(entry)) {
            balances = balances.child(self.provider(entry, cx));
        }
        div()
            .flex()
            .gap_5()
            .w_full()
            .child(balances)
            .child(reset_agenda(entries, cx))
    }

    fn provider(&self, entry: &DiscussAllowanceProjection, cx: &mut Context<ReportsPage>) -> AnyElement {
        let mut header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(theme::section_heading(
                acp_registry::display_name(&entry.display_provider)
                    .map(crate::labels::providers::provider_name)
                    .unwrap_or_else(|| entry.display_provider.clone()),
            ));
        if entry.stale.is_some() {
            header = header.child(labels::STALE);
        }
        if let Some(at) = entry.fetched_at.as_deref().and_then(parse_time) {
            header = header.child(labels::observed_at(&at.to_utc()));
        }
        for pool in entry.pools.iter().flatten() {
            let amount = if pool.unlimited == Some(true) {
                labels::UNLIMITED.to_owned()
            } else {
                match (&pool.remaining, &pool.total) {
                    (Some(remaining), Some(total)) => labels::pool_of_total(
                        &labels::pool_amount(remaining.minor, remaining.exponent, &remaining.unit),
                        &labels::pool_amount(total.minor, total.exponent, &total.unit),
                    ),
                    (Some(amount), None) => labels::pool_amount(amount.minor, amount.exponent, &amount.unit),
                    _ => labels::UNAVAILABLE.to_owned(),
                }
            };
            header = header.child(
                div()
                    .child(pool.label.clone())
                    .child(labels::prepaid_credits(&amount))
                    .children(
                        pool.expires_at
                            .as_deref()
                            .and_then(parse_time)
                            .map(|at| labels::expires(&at)),
                    ),
            );
        }
        if let Some(saved) = &entry.saved_resets {
            header = header.child(
                div()
                    .child(labels::saved_resets(saved.available_count))
                    .children(
                        saved
                            .soonest_expires_at
                            .as_deref()
                            .and_then(parse_time)
                            .map(|at| labels::expires(&at)),
                    ),
            );
        }
        let mut card = div()
            .border_1()
            .border_color(cx.theme().border)
            .child(header);
        if let Some(windows) = &entry.windows {
            for (key, name, window) in window_list(windows) {
                card = card.child(self.window_row(entry, key, name, window, cx));
            }
        }
        card.into_any_element()
    }

    fn window_row(
        &self,
        entry: &DiscussAllowanceProjection,
        key: WindowKey<'_>,
        name: String,
        window: &DiscussAllowanceWindow,
        cx: &mut Context<ReportsPage>,
    ) -> AnyElement {
        let percent = if window.used_percent.is_finite() {
            window.used_percent.clamp(0.0, 100.0)
        } else {
            0.0
        };
        let mut row = div()
            .flex()
            .items_center()
            .gap_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .p_2()
            .child(
                div()
                    .w(px(140.0))
                    .child(name)
                    .children(window.window_minutes.map(labels::window_span)),
            )
            .child(labels::percent(window.used_percent))
            .child(
                div()
                    .flex_1()
                    .h(px(8.0))
                    .rounded_full()
                    .bg(cx.theme().border)
                    .child(
                        div()
                            .h_full()
                            .w(relative(percent as f32 / 100.0))
                            .rounded_full()
                            .bg(cx.theme().primary),
                    ),
            )
            .child(labels::percent_used(window.used_percent));
        if window.used_percent >= 100.0 {
            row = row.child(labels::LIMIT_REACHED);
        }
        row.child(self.sparkline(entry, key, window, cx))
            .into_any_element()
    }

    fn sparkline(
        &self,
        entry: &DiscussAllowanceProjection,
        key: WindowKey<'_>,
        window: &DiscussAllowanceWindow,
        cx: &mut Context<ReportsPage>,
    ) -> AnyElement {
        let mut samples = self
            .history
            .iter()
            .flat_map(|reply| &reply.report.rows)
            .flat_map(|row| &row.observations)
            .filter(|sample| sample.provider == entry.provider && sample.projection.account == entry.account)
            .filter_map(|sample| {
                sample
                    .projection
                    .windows
                    .as_ref()
                    .and_then(|windows| find_window(windows, key))
                    .map(|window| (sample.observed_at_ms, window.used_percent))
            })
            .filter(|(_, percent)| percent.is_finite())
            .collect::<Vec<_>>();
        samples.sort_by_key(|sample| sample.0);
        if samples.len() < 2 {
            return div().into_any_element();
        }
        let start = samples.len().saturating_sub(20);
        let points: Vec<_> = samples.into_iter().skip(start).collect();
        div()
            .w(px(80.0))
            .h(px(24.0))
            .child(
                LineChart::new(points)
                    .id(("allowance-sparkline", window as *const DiscussAllowanceWindow as usize))
                    .x(|point: &(i64, f64)| point.0.to_string())
                    .y(|point| point.1)
                    .x_axis(false)
                    .y_axis(false)
                    .grid(false)
                    .interactive(false)
                    .appear(false)
                    .y_padding(2.0, 2.0)
                    .stroke(cx.theme().primary),
            )
            .into_any_element()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowKey<'a> {
    Primary,
    Secondary,
    Tertiary,
    ExtraId(&'a str),
    ExtraTitle(&'a str),
    ExtraUnknown,
}

fn window_list(windows: &DiscussAllowanceWindows) -> Vec<(WindowKey<'_>, String, &DiscussAllowanceWindow)> {
    let mut result = Vec::new();
    for (key, name, window) in [
        (WindowKey::Primary, labels::WINDOW_PRIMARY, &windows.primary),
        (WindowKey::Secondary, labels::WINDOW_SECONDARY, &windows.secondary),
        (WindowKey::Tertiary, labels::WINDOW_TERTIARY, &windows.tertiary),
    ] {
        if let Some(window) = window {
            result.push((
                key,
                window
                    .window_kind
                    .as_deref()
                    .map(labels::window_name)
                    .unwrap_or_else(|| name.to_owned()),
                window,
            ));
        }
    }
    for extra in windows.extra_rate_windows.iter().flatten() {
        if let Some(window) = &extra.window {
            let key = match (extra.id.as_deref(), extra.title.as_deref()) {
                (Some(id), _) => WindowKey::ExtraId(id),
                (None, Some(title)) => WindowKey::ExtraTitle(title),
                (None, None) => WindowKey::ExtraUnknown,
            };
            result.push((
                key,
                extra
                    .title
                    .clone()
                    .unwrap_or_else(|| labels::WINDOW_EXTRA.to_owned()),
                window,
            ));
        }
    }
    result
}

fn find_window<'a>(windows: &'a DiscussAllowanceWindows, key: WindowKey<'_>) -> Option<&'a DiscussAllowanceWindow> {
    match key {
        WindowKey::Primary => windows.primary.as_ref(),
        WindowKey::Secondary => windows.secondary.as_ref(),
        WindowKey::Tertiary => windows.tertiary.as_ref(),
        WindowKey::ExtraId(id) => windows
            .extra_rate_windows
            .as_ref()?
            .iter()
            .find(|extra| extra.id.as_deref() == Some(id))?
            .window
            .as_ref(),
        WindowKey::ExtraTitle(title) => windows
            .extra_rate_windows
            .as_ref()?
            .iter()
            .find(|extra| extra.title.as_deref() == Some(title))?
            .window
            .as_ref(),
        WindowKey::ExtraUnknown => None,
    }
}

/// Render unavailable observations consistently across report tabs.
pub(super) fn unavailable_disclosure(entries: &[DiscussAllowanceProjection], popover_id: &'static str) -> AnyElement {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in entries.iter().filter(|entry| unavailable(entry)) {
        groups
            .entry(
                entry
                    .error_class
                    .clone()
                    .unwrap_or_else(|| labels::UNAVAILABLE_UNKNOWN_CLASS.to_owned()),
            )
            .or_default()
            .push(
                acp_registry::display_name(&entry.display_provider)
                    .map(crate::labels::providers::provider_name)
                    .unwrap_or_else(|| entry.display_provider.clone()),
            );
    }
    let count = groups.values().map(Vec::len).sum();
    let trigger = Button::new("allowance-unavailable-trigger")
        .label(labels::unavailable_count(count))
        .outline();
    Popover::new(popover_id)
        .trigger(trigger)
        .overlay_closable(true)
        .content(move |_, _, cx| {
            let mut content = div()
                .id("allowance-unavailable-content")
                .max_h(px(480.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2();
            for (class, providers) in &groups {
                content = content.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::unavailable_group(class)),
                );
                for provider in providers {
                    content = content.child(div().pl_3().child(provider.clone()));
                }
            }
            content.into_any_element()
        })
        .into_any_element()
}

fn unavailable(entry: &DiscussAllowanceProjection) -> bool {
    entry.error.is_some() || entry.error_class.is_some()
}

fn parse_time(value: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(value).ok()
}

fn source_message(state: &SourceState) -> Option<String> {
    match state {
        SourceState::Loading => Some(labels::LOADING.to_owned()),
        SourceState::Failed(error) => Some(labels::error(error)),
        SourceState::NoObservations => Some(labels::NO_OBSERVATIONS.to_owned()),
        SourceState::Ready => None,
    }
}

type ResetProviders = BTreeMap<String, (String, Vec<String>)>;
type ResetAgenda = BTreeMap<i64, (DateTime<FixedOffset>, ResetProviders)>;

fn reset_agenda(entries: &[DiscussAllowanceProjection], cx: &mut Context<ReportsPage>) -> AnyElement {
    let mut resets: ResetAgenda = BTreeMap::new();
    let now = Utc::now();
    for entry in entries.iter().filter(|entry| !unavailable(entry)) {
        for (_, name, window) in entry.windows.iter().flat_map(window_list) {
            if let Some(at) = window
                .resets_at
                .as_deref()
                .and_then(parse_time)
                .filter(|at| at.to_utc() >= now)
            {
                resets
                    .entry(at.timestamp().div_euclid(60))
                    .or_insert_with(|| (at, BTreeMap::new()))
                    .1
                    .entry(entry.provider.clone())
                    .or_insert_with(|| {
                        (
                            acp_registry::display_name(&entry.display_provider)
                                .map(crate::labels::providers::provider_name)
                                .unwrap_or_else(|| entry.display_provider.clone()),
                            Vec::new(),
                        )
                    })
                    .1
                    .push(name);
            }
        }
    }
    let mut agenda = div()
        .flex_1()
        .min_w_0()
        .border_l_1()
        .border_color(cx.theme().border)
        .pl_4()
        .child(theme::section_heading(labels::RESETS_HEADING))
        .child(labels::RESETS_SUBTITLE);
    for (_, (at, providers)) in resets {
        let mut item = div()
            .flex()
            .flex_col()
            .py_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(labels::reset_moment(&at));
        for (_, (provider, names)) in providers {
            item = item.child(
                div()
                    .flex()
                    .gap_2()
                    .child(provider)
                    .child(labels::reset_windows_joined(&names)),
            );
        }
        agenda = agenda.child(item);
    }
    agenda.into_any_element()
}
