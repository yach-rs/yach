//! Usage grouped by the provider and model that recorded it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use chrono::Utc;
use gpui::{Context, IntoElement, ParentElement as _, Styled as _, Subscription, Task, Window, div};
use gpui_kit::component::ActiveTheme as _;
use hermes::{MAX_DAY_KEYS, PollKey, PollLease, PollReading, shared};

use super::page::ReportsPage;
use super::queries::{ReportRange, TokenUsageReply, UsageGroupBy, UsageRow, token_usage_input};
use super::usage_model::{
    self, Attribution, FilterChange, FilterSection, FilterState, NodeKey, ProviderLit, SortState, UsagePreset,
};
use super::usage_table::{TableEvent, TableModel, render_table};
use super::usage_trend::{PeriodChange, PeriodControl, render_figures, render_trend, series_colour};
use crate::application::{shell::services::DomainServices, theme};
use crate::components::project_store::ProjectStore;
use crate::labels::{reports as labels, reports_usage_table};

const OPERATION: &str = "discuss.getTokenUsageReport";
const DAY: i64 = 86_400_000;

struct Reading {
    lease: PollLease<TokenUsageReply>,
    _watch: Task<()>,
}

pub(super) struct UsageProviderState {
    domains: DomainServices,
    period: PeriodControl,
    preset: Option<UsagePreset>,
    range: ReportRange,
    active: bool,
    expanded: BTreeSet<NodeKey>,
    sort: SortState,
    filter: FilterState,
    filter_open: bool,
    filter_section_open: Option<usize>,
    reads: BTreeMap<String, Reading>,
    retained: BTreeMap<String, PollReading<TokenUsageReply>>,
    subscriptions: Vec<Subscription>,
    store_task: Option<Task<()>>,
}

impl UsageProviderState {
    pub(super) fn new(domains: &DomainServices) -> Self {
        Self {
            domains: domains.clone(),
            period: PeriodControl::new(),
            preset: Some(UsagePreset::Days30),
            range: ReportRange::preset_days(30, Utc::now().date_naive()),
            active: false,
            expanded: BTreeSet::new(),
            sort: SortState::default(),
            filter: FilterState::default(),
            filter_open: false,
            filter_section_open: Some(0),
            reads: BTreeMap::new(),
            retained: BTreeMap::new(),
            subscriptions: Vec::new(),
            store_task: None,
        }
    }

    pub(super) fn ensure_controls(&mut self, window: &mut Window, cx: &mut Context<ReportsPage>) {
        self.period.ensure(window, cx, |change, page, cx| {
            page.usage_provider.change_period(change, cx)
        });
    }

    pub(super) fn activate(&mut self, cx: &mut Context<ReportsPage>) {
        if self.active {
            return;
        }
        self.active = true;
        if let Some(s) = ProjectStore::watch_tickets(cx, |_, cx| cx.notify()) {
            self.subscriptions.push(s);
        }
        if let Some(s) = ProjectStore::watch_sessions(cx, |page: &mut ReportsPage, cx| {
            page.usage_provider.read_store(cx);
            cx.notify();
        }) {
            self.subscriptions.push(s);
        }
        if let Some(store) = ProjectStore::global(cx) {
            self.subscriptions
                .push(cx.observe(&store, |_, _, cx| cx.notify()));
        }
        self.read_store(cx);
        self.sync_reads(cx);
    }

    pub(super) fn deactivate(&mut self) {
        self.active = false;
        self.retain_values();
        self.reads.clear();
        self.subscriptions.clear();
        self.store_task = None;
        self.filter_open = false;
    }

    fn read_store(&mut self, cx: &mut Context<ReportsPage>) {
        if !self.active {
            return;
        }
        let store = self.domains.store.clone();
        let task = self.domains.runtime.spawn(async move {
            let _ = shared::sessions().ask(&store).await;
            let _ = shared::scopes().ask(&store).await;
        });
        self.store_task = Some(cx.spawn(async move |weak, cx| {
            let _ = task.await;
            let _ = weak.update(cx, |_, cx| cx.notify());
        }));
    }

    fn range(&self) -> ReportRange {
        self.preset.map_or(self.range, |p| {
            ReportRange::preset_days(p.days(), Utc::now().date_naive())
        })
    }

    fn key(&self, group: UsageGroupBy, provider: Option<&str>, model: Option<&str>, day: Option<i64>) -> String {
        let range = match (self.preset, day) {
            (_, Some(day)) => ["day", &day.to_string()].join(":"),
            (Some(p), None) => ["preset", &p.days().to_string()].join(":"),
            (None, None) => ["custom", &self.range.from_ms.to_string(), &self.range.to_ms.to_string()].join(":"),
        };
        let group = match group {
            UsageGroupBy::Session => "session",
            UsageGroupBy::Provider => "provider",
            UsageGroupBy::Model => "model",
            UsageGroupBy::UtcDay => "day",
        };
        let part =
            |v: Option<&str>| v.map_or_else(|| "0".to_owned(), |v| ["1:", &v.len().to_string(), ":", v].concat());
        [group, &range, &part(provider), &part(model)].join("|")
    }

    fn register(
        &mut self,
        group: UsageGroupBy,
        provider: Option<String>,
        model: Option<String>,
        day: Option<i64>,
        cx: &mut Context<ReportsPage>,
    ) {
        let key = self.key(group, provider.as_deref(), model.as_deref(), day);
        if self.reads.contains_key(&key) {
            return;
        }
        let preset = self.preset;
        let range = self.range;
        let read = hermes::discuss_read::<TokenUsageReply>(self.domains.requests.clone(), OPERATION, move || {
            let range = day.map_or_else(
                || preset.map_or(range, |p| ReportRange::preset_days(p.days(), Utc::now().date_naive())),
                |from_ms| ReportRange {
                    from_ms,
                    to_ms: from_ms.saturating_add(DAY - 1),
                },
            );
            token_usage_input(group, range, provider.as_deref(), model.as_deref())
        });
        let lease = self
            .domains
            .poller
            .register(PollKey::<TokenUsageReply>::new(OPERATION, &key), read);
        let mut changes = lease.subscribe();
        let watch = cx.spawn(async move |weak, cx| {
            while changes.changed().await.is_ok() {
                if weak
                    .update(cx, |page, cx| {
                        page.usage_provider.sync_reads(cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        self.reads.insert(key, Reading { lease, _watch: watch });
    }

    fn latest(
        &self,
        group: UsageGroupBy,
        provider: Option<&str>,
        model: Option<&str>,
        day: Option<i64>,
    ) -> Option<PollReading<TokenUsageReply>> {
        let key = self.key(group, provider, model, day);
        let cached = self.retained.get(&key);
        match self.reads.get(&key).and_then(|r| r.lease.latest()) {
            Some(mut reading) => {
                if reading.value.is_none() {
                    reading.value = cached.and_then(|r| r.value.clone());
                }
                Some(reading)
            }
            None => cached.cloned(),
        }
    }

    fn retain_values(&mut self) {
        for (key, reading) in &self.reads {
            if let Some(value) = reading.lease.latest().filter(|r| r.value.is_some()) {
                self.retained.insert(key.clone(), value);
            }
        }
    }

    fn rows(
        &self,
        group: UsageGroupBy,
        provider: Option<&str>,
        model: Option<&str>,
        day: Option<i64>,
    ) -> Vec<UsageRow> {
        self.latest(group, provider, model, day)
            .and_then(|r| r.value)
            .map(|r| r.report.rows)
            .unwrap_or_default()
    }

    fn days(&self) -> Vec<i64> {
        let range = self.range();
        if !range.is_ordered() {
            return Vec::new();
        }
        let last = range.to_ms.div_euclid(DAY) * DAY;
        let first = (range.from_ms.div_euclid(DAY) * DAY).max(last.saturating_sub((MAX_DAY_KEYS as i64 - 1) * DAY));
        (0..MAX_DAY_KEYS)
            .filter_map(|i| first.checked_add(i as i64 * DAY))
            .take_while(|day| *day <= last)
            .collect()
    }

    fn sync_reads(&mut self, cx: &mut Context<ReportsPage>) {
        if !self.active {
            return;
        }
        self.retain_values();
        let mut wanted = vec![
            (UsageGroupBy::Provider, None, None, None),
            (UsageGroupBy::Model, None, None, None),
            (UsageGroupBy::Session, None, None, None),
        ];
        let providers = self.rows(UsageGroupBy::Provider, None, None, None);
        for provider in providers.iter().filter_map(|r| r.key.provider.as_ref()) {
            wanted.push((UsageGroupBy::Model, Some(provider.clone()), None, None));
            wanted.push((UsageGroupBy::UtcDay, Some(provider.clone()), None, None));
            if self.filter.provider.as_ref().is_none_or(|p| p == provider) && self.filter.model.is_some() {
                wanted.push((
                    UsageGroupBy::UtcDay,
                    Some(provider.clone()),
                    self.filter.model.clone(),
                    None,
                ));
            }
            let provider_path = tree_key("provider", provider);
            for model in self
                .rows(UsageGroupBy::Model, Some(provider), None, None)
                .into_iter()
                .filter_map(|r| r.key.model_id)
            {
                let chosen = self.filter.provider.as_ref().is_none_or(|p| p == provider)
                    && self.filter.model.as_ref().is_none_or(|m| m == &model);
                let expanded = self.expanded.contains(&NodeKey(provider_path.clone()))
                    && self
                        .expanded
                        .contains(&NodeKey(tree_key(&provider_path, &model)));
                if chosen && (self.filter.project.is_some() || expanded) {
                    wanted.push((UsageGroupBy::Session, Some(provider.clone()), Some(model), None));
                }
            }
        }
        if self.filter.project.is_some() {
            for day in self.days() {
                wanted.push((
                    UsageGroupBy::Session,
                    self.filter.provider.clone(),
                    self.filter.model.clone(),
                    Some(day),
                ));
            }
        }
        let keys: BTreeSet<_> = wanted
            .iter()
            .map(|(g, p, m, d)| self.key(*g, p.as_deref(), m.as_deref(), *d))
            .collect();
        self.reads.retain(|key, _| keys.contains(key));
        for (g, p, m, d) in wanted {
            self.register(g, p, m, d, cx);
        }
    }

    fn change_period(&mut self, change: PeriodChange, cx: &mut Context<ReportsPage>) {
        match change {
            PeriodChange::Preset(p) => {
                self.preset = Some(p);
                self.range = ReportRange::preset_days(p.days(), Utc::now().date_naive());
            }
            PeriodChange::Custom(from, to) => {
                self.preset = None;
                self.range = ReportRange::custom(from, to);
            }
        }
        self.sync_reads(cx);
        cx.notify();
    }

    fn event(&mut self, event: TableEvent, cx: &mut Context<ReportsPage>) {
        match event {
            TableEvent::Toggle(key) => {
                if !self.expanded.remove(&key) {
                    self.expanded.insert(key);
                }
                self.sync_reads(cx);
            }
            TableEvent::Sort(column) => self.sort = self.sort.toggled(column),
            TableEvent::Filter(FilterChange::Set(section, value)) => {
                let previous: BTreeSet<_> = self.reads.keys().cloned().collect();
                match section {
                    FilterSection::Project => self.filter.project = value,
                    FilterSection::Provider => self.filter.provider = value,
                    FilterSection::Model => self.filter.model = value,
                }
                self.sync_reads(cx);
                for (key, reading) in &self.reads {
                    if previous.contains(key) {
                        reading.lease.refresh();
                    }
                }
            }
            TableEvent::FilterOpen(open) => self.filter_open = open,
            TableEvent::FilterSectionOpen(section) => self.filter_section_open = section,
        }
        cx.notify();
    }

    pub(super) fn render_body(&mut self, label: &'static str, cx: &mut Context<ReportsPage>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap_4().w_full().child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(theme::section_heading(label))
                .child(self.period.render(self.preset, cx)),
        );
        if !self.range().is_ordered() {
            return body.child(labels::RANGE_INVALID);
        }
        let provider_read = self.latest(UsageGroupBy::Provider, None, None, None);
        let Some(provider_reply) = provider_read.as_ref().and_then(|r| r.value.as_ref()) else {
            return match provider_read.as_ref().and_then(|r| r.error.as_ref()) {
                Some(error) => body.child(labels::error(&error.message)),
                None => body.child(labels::LOADING),
            };
        };
        let store = &self.domains.store;
        let projects = store.projects().and_then(Result::ok).unwrap_or_default();
        let tickets = store.tickets().and_then(Result::ok).unwrap_or_default();
        let sessions = shared::sessions().held(store);
        let scopes = shared::scopes().held(store);
        let facts = usage_model::attribute_sessions(
            &projects,
            &tickets,
            scopes
                .as_ref()
                .map(|s| s.sessions.as_slice())
                .unwrap_or(&[]),
            sessions
                .as_ref()
                .map(|s| s.sessions.as_slice())
                .unwrap_or(&[]),
        );
        let providers = &provider_reply.report.rows;
        let all_sessions = self.rows(UsageGroupBy::Session, None, None, None);
        let all_models = self.rows(UsageGroupBy::Model, None, None, None);
        let mut models = HashMap::new();
        let mut session_sets = HashMap::new();
        let mut daily = Vec::new();
        let mut lit = Vec::new();
        let mut selected_providers = Vec::new();
        let mut selected_rows = Vec::new();
        for provider_row in providers {
            let Some(provider) = &provider_row.key.provider else {
                continue;
            };
            daily.push((
                provider.clone(),
                self.rows(UsageGroupBy::UtcDay, Some(provider), None, None),
            ));
            let chosen = self.filter.provider.as_ref().is_none_or(|p| p == provider);
            if chosen {
                lit.push((
                    provider.clone(),
                    self.rows(UsageGroupBy::UtcDay, Some(provider), self.filter.model.as_deref(), None),
                ));
            }
            if !chosen {
                continue;
            }
            let mut selected_models = Vec::new();
            for model_row in self.rows(UsageGroupBy::Model, Some(provider), None, None) {
                let Some(model) = model_row.key.model_id.clone() else {
                    continue;
                };
                if self.filter.model.as_ref().is_some_and(|m| m != &model) {
                    continue;
                }
                let loaded = self
                    .latest(UsageGroupBy::Session, Some(provider), Some(&model), None)
                    .is_some_and(|r| r.value.is_some());
                let rows = self.rows(UsageGroupBy::Session, Some(provider), Some(&model), None);
                let rows: Vec<_> = rows
                    .into_iter()
                    .filter(|r| {
                        self.filter.project.as_ref().is_none_or(|project| {
                            r.key
                                .session_id
                                .as_ref()
                                .and_then(|id| facts.get(id))
                                .is_some_and(|fact| match &fact.attribution {
                                    Attribution::Ticket { project_id, .. }
                                    | Attribution::OutsideTickets { project_id, .. } => project_id == project,
                                    Attribution::Unattributed => false,
                                })
                        })
                    })
                    .collect();
                if self.filter.project.is_some() {
                    if let Some(row) = aggregate(&model_row, &rows) {
                        selected_models.push(row);
                    }
                } else {
                    selected_models.push(model_row);
                }
                selected_rows.extend(rows.iter().cloned());
                if loaded {
                    session_sets.insert((provider.clone(), model), rows);
                }
            }
            if self.filter.project.is_some() || self.filter.model.is_some() {
                if let Some(row) = aggregate(provider_row, &selected_models) {
                    selected_providers.push(row);
                }
            } else {
                selected_providers.push(provider_row.clone());
            }
            if self
                .latest(UsageGroupBy::Model, Some(provider), None, None)
                .is_some_and(|r| r.value.is_some())
            {
                models.insert(provider.clone(), selected_models);
            }
        }
        let filtered = self.filter.project.is_some() || self.filter.provider.is_some() || self.filter.model.is_some();
        let day_rows: Vec<_> = if self.filter.project.is_some() {
            self.days()
                .into_iter()
                .filter_map(|day| {
                    self.latest(
                        UsageGroupBy::Session,
                        self.filter.provider.as_deref(),
                        self.filter.model.as_deref(),
                        Some(day),
                    )
                    .and_then(|r| r.value)
                    .map(|r| (day, r.report.rows))
                })
                .collect()
        } else {
            Vec::new()
        };
        let totals = self
            .filter
            .project
            .as_ref()
            .map(|id| usage_model::project_day_share(&facts, id, &day_rows));
        let stacks = usage_model::provider_stacks(
            self.range(),
            &daily,
            if let Some(totals) = &totals {
                Some(ProviderLit::Total(totals))
            } else if filtered {
                Some(ProviderLit::PerProvider(&lit))
            } else {
                None
            },
        );
        let columns = usage_model::day_columns(&stacks, Utc::now().timestamp_millis());
        let mut tree = usage_model::provider_tree(
            &selected_providers,
            &models,
            &session_sets,
            &facts,
            reports_usage_table::OUTSIDE_TICKETS,
        );
        for node in &mut tree {
            node.series = daily
                .iter()
                .position(|(provider, _)| provider == &node.label);
        }
        let entries = [
            (
                FilterSection::Project,
                usage_model::project_entries(&facts, &all_sessions),
            ),
            (FilterSection::Provider, usage_model::provider_entries(providers)),
            (FilterSection::Model, usage_model::model_entries(&all_models)),
        ];
        let swatches: Vec<_> = stacks
            .series
            .iter()
            .enumerate()
            .map(|(i, _)| Some(series_colour(i, cx)))
            .collect();
        if let Some(error) = self
            .reads
            .values()
            .filter_map(|r| r.lease.latest())
            .find_map(|r| r.error)
        {
            body = body.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::error(&error.message)),
            );
        }
        if self
            .reads
            .values()
            .filter_map(|r| r.lease.latest())
            .any(|r| r.value.is_some_and(|v| v.report.truncated))
        {
            body = body.child(labels::TRUNCATED);
        }
        let figure_rows = if self.filter.project.is_some() {
            &selected_rows
        } else {
            &selected_providers
        };
        let trend = render_trend(&columns, &stacks.series, filtered, true, cx);
        let figures = render_figures(&usage_model::figures(figure_rows), cx);
        let table = render_table(
            TableModel {
                roots: &tree,
                provider_roots: true,
                expanded: &self.expanded,
                sort: self.sort,
                filter: &self.filter,
                filter_open: self.filter_open,
                filter_section_open: self.filter_section_open,
                filter_entries: &entries,
                swatches: &swatches,
            },
            Rc::new(|event, page, cx| page.usage_provider.event(event, cx)),
            cx,
        );
        body.child(
            div()
                .flex()
                .gap_4()
                .child(div().flex_1().min_w_0().child(trend))
                .child(figures),
        )
        .child(table)
    }
}

fn tree_key(parent: &str, part: &str) -> String {
    [parent, "/", &part.len().to_string(), ":", part].concat()
}

/// Aggregate only measured rows, preserving missing values instead of estimating them.
fn aggregate(template: &UsageRow, rows: &[UsageRow]) -> Option<UsageRow> {
    if rows.is_empty() {
        return None;
    }
    let mut result = template.clone();
    let sum = |f: fn(&UsageRow) -> Option<u64>| rows.iter().try_fold(0u64, |n, row| n.checked_add(f(row)?));
    result.tokens.input_tokens = sum(|r| r.tokens.input_tokens);
    result.tokens.output_tokens = sum(|r| r.tokens.output_tokens);
    result.tokens.thought_tokens = sum(|r| r.tokens.thought_tokens);
    result.tokens.cached_read_tokens = sum(|r| r.tokens.cached_read_tokens);
    result.tokens.cached_write_tokens = sum(|r| r.tokens.cached_write_tokens);
    result.tokens.total_tokens = sum(|r| r.tokens.total_tokens);
    result.tokens.throughput_output_tokens = rows
        .iter()
        .fold(0u64, |n, r| n.saturating_add(r.tokens.throughput_output_tokens));
    result.tokens.throughput_end_to_end_ms = rows
        .iter()
        .fold(0u64, |n, r| n.saturating_add(r.tokens.throughput_end_to_end_ms));
    result.coverage.turns_total = rows
        .iter()
        .fold(0u64, |n, r| n.saturating_add(r.coverage.turns_total));
    Some(result)
}
