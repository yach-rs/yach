//! Usage attributed to the work that produced it.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use chrono::Utc;
use gpui::{Context, IntoElement, ParentElement as _, Styled as _, Subscription, Task, Window, div};
use gpui_kit::component::ActiveTheme as _;
use hermes::{PollKey, PollLease, PollReading, shared};

use super::page::ReportsPage;
use super::queries::{ReportRange, TokenUsageReply, UsageGroupBy, UsageRow, token_usage_input};
use super::usage_model::{
    self, Attribution, CHILD_CHUNK, FilterChange, FilterSection, FilterState, LitShare, NodeKey, SortState, UsagePreset,
};
use super::usage_table::{TableEvent, TableModel, render_table};
use super::usage_trend::{PeriodChange, PeriodControl, render_figures, render_trend, series_colour};
use crate::application::{shell::services::DomainServices, theme};
use crate::components::project_store::ProjectStore;
use crate::labels::{reports as labels, reports_usage_table};

const OPERATION: &str = "discuss.getTokenUsageReport";

struct Reading {
    lease: PollLease<TokenUsageReply>,
    _watch: Task<()>,
}

/// Retains the user's controls independently of periodic accounting reads.
pub(super) struct UsageWorkState {
    domains: DomainServices,
    period: PeriodControl,
    preset: Option<UsagePreset>,
    range: ReportRange,
    active: bool,
    expanded: BTreeSet<NodeKey>,
    shown: BTreeMap<NodeKey, usize>,
    sort: SortState,
    filter: FilterState,
    filter_open: bool,
    reads: BTreeMap<String, Reading>,
    retained: BTreeMap<String, PollReading<TokenUsageReply>>,
    subscriptions: Vec<Subscription>,
    store_task: Option<Task<()>>,
}

impl UsageWorkState {
    pub(super) fn new(domains: &DomainServices) -> Self {
        Self {
            domains: domains.clone(),
            period: PeriodControl::new(),
            preset: Some(UsagePreset::Days30),
            range: ReportRange::preset_days(30, Utc::now().date_naive()),
            active: false,
            expanded: BTreeSet::new(),
            shown: BTreeMap::new(),
            sort: SortState::default(),
            filter: FilterState::default(),
            filter_open: false,
            reads: BTreeMap::new(),
            retained: BTreeMap::new(),
            subscriptions: Vec::new(),
            store_task: None,
        }
    }

    pub(super) fn ensure_controls(&mut self, window: &mut Window, cx: &mut Context<ReportsPage>) {
        self.period
            .ensure(window, cx, |change, page, cx| page.usage_work.change_period(change, cx));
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
            page.usage_work.read_store(cx);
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
        for (key, read) in &self.reads {
            if let Some(reading) = read
                .lease
                .latest()
                .filter(|reading| reading.value.is_some())
            {
                self.retained.insert(key.clone(), reading);
            }
        }
        self.reads.clear();
        self.subscriptions.clear();
        self.store_task = None;
        self.filter_open = false;
    }

    // These are store-owned, shared questions, not report polling reads.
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
        self.preset.map_or(self.range, |preset| {
            ReportRange::preset_days(preset.days(), Utc::now().date_naive())
        })
    }

    fn range_key(&self) -> String {
        match self.preset {
            Some(preset) => ["preset", &preset.days().to_string()].join(":"),
            None => ["custom", &self.range.from_ms.to_string(), &self.range.to_ms.to_string()].join(":"),
        }
    }

    fn key(&self, group: UsageGroupBy, provider: Option<&str>, model: Option<&str>) -> String {
        let group = match group {
            UsageGroupBy::Session => "session",
            UsageGroupBy::Provider => "provider",
            UsageGroupBy::Model => "model",
            UsageGroupBy::UtcDay => "day",
        };
        let part = |value: Option<&str>| match value {
            Some(value) => ["1:", &value.len().to_string(), ":", value].concat(),
            None => "0".to_owned(),
        };
        [group, &self.range_key(), &part(provider), &part(model)].join("|")
    }

    fn register(
        &mut self,
        group: UsageGroupBy,
        provider: Option<String>,
        model: Option<String>,
        cx: &mut Context<ReportsPage>,
    ) {
        let key = self.key(group, provider.as_deref(), model.as_deref());
        if self.reads.contains_key(&key) {
            return;
        }
        let preset = self.preset;
        let range = self.range;
        let read = hermes::discuss_read::<TokenUsageReply>(self.domains.requests.clone(), OPERATION, move || {
            let range = preset.map_or(range, |preset| {
                ReportRange::preset_days(preset.days(), Utc::now().date_naive())
            });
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
                        page.usage_work.sync_reads(cx);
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
    ) -> Option<PollReading<TokenUsageReply>> {
        let key = self.key(group, provider, model);
        let latest = self.reads.get(&key).and_then(|read| read.lease.latest());
        match latest {
            Some(mut reading) if reading.value.is_none() => {
                reading.value = self.retained.get(&key).and_then(|old| old.value.clone());
                Some(reading)
            }
            Some(reading) => Some(reading),
            None => self.retained.get(&key).cloned(),
        }
    }

    fn sync_reads(&mut self, cx: &mut Context<ReportsPage>) {
        if !self.active {
            return;
        }
        let mut wanted = vec![
            (UsageGroupBy::Session, None, None),
            (UsageGroupBy::Model, None, None),
            (UsageGroupBy::Provider, None, None),
        ];
        let provider = self.filter.provider.clone();
        let model = self.filter.model.clone();
        if provider.is_some() || model.is_some() {
            wanted.push((UsageGroupBy::Session, provider.clone(), model.clone()));
        }
        if self.has_open_session() {
            let models = self
                .latest(UsageGroupBy::Model, None, None)
                .and_then(|r| r.value);
            if let Some(models) = models {
                for row in models.report.rows {
                    if let Some(id) = row.key.model_id
                        && model.as_ref().is_none_or(|selected| selected == &id)
                    {
                        wanted.push((UsageGroupBy::Session, provider.clone(), Some(id)));
                    }
                }
            }
        }
        let keys: BTreeSet<_> = wanted
            .iter()
            .map(|(group, provider, model)| self.key(*group, provider.as_deref(), model.as_deref()))
            .collect();
        for (key, read) in &self.reads {
            if !keys.contains(key)
                && let Some(reading) = read
                    .lease
                    .latest()
                    .filter(|reading| reading.value.is_some())
            {
                self.retained.insert(key.clone(), reading);
            }
        }
        self.reads.retain(|key, _| keys.contains(key));
        for (group, provider, model) in wanted {
            self.register(group, provider, model, cx);
        }
    }

    fn has_open_session(&self) -> bool {
        self.expanded.iter().any(|key| {
            let Some((parent, _)) = key.0.rsplit_once("/7:session/") else {
                return false;
            };
            let project = parent
                .find("/6:ticket/")
                .or_else(|| parent.find("/7:outside"));
            project.is_some_and(|end| {
                self.expanded.contains(&NodeKey(parent.to_owned()))
                    && self.expanded.contains(&NodeKey(parent[..end].to_owned()))
            })
        })
    }

    fn change_period(&mut self, change: PeriodChange, cx: &mut Context<ReportsPage>) {
        match change {
            PeriodChange::Preset(preset) => {
                self.preset = Some(preset);
                self.range = ReportRange::preset_days(preset.days(), Utc::now().date_naive());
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
            TableEvent::ShowMore(key) => {
                *self.shown.entry(key).or_insert(CHILD_CHUNK) += CHILD_CHUNK;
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
                for (key, read) in &self.reads {
                    if previous.contains(key) {
                        read.lease.refresh();
                    }
                }
            }
            TableEvent::FilterOpen(open) => self.filter_open = open,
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
        let session_read = self.latest(UsageGroupBy::Session, None, None);
        let Some(all) = session_read.as_ref().and_then(|r| r.value.as_ref()) else {
            return match session_read.as_ref().and_then(|r| r.error.as_ref()) {
                Some(error) => body.child(labels::error(&error.message)),
                None => body.child(labels::LOADING),
            };
        };
        let store = &self.domains.store;
        let projects = match store.projects() {
            Some(Ok(projects)) => projects,
            Some(Err(())) => return body.child(labels::UNAVAILABLE),
            None => return body.child(labels::LOADING),
        };
        let tickets = match store.tickets() {
            Some(Ok(tickets)) => tickets,
            Some(Err(())) => return body.child(labels::UNAVAILABLE),
            None => return body.child(labels::LOADING),
        };
        let sessions = shared::sessions().held(store);
        let scopes = shared::scopes().held(store);
        if sessions.is_none() || scopes.is_none() {
            let failed = shared::sessions().failed(store) || shared::scopes().failed(store);
            return body.child(if failed { labels::UNAVAILABLE } else { labels::LOADING });
        }
        let sessions = sessions
            .as_ref()
            .map(|s| s.sessions.as_slice())
            .unwrap_or(&[]);
        let scopes = scopes
            .as_ref()
            .map(|s| s.sessions.as_slice())
            .unwrap_or(&[]);
        let facts = usage_model::attribute_sessions(&projects, &tickets, scopes, sessions);
        let filtered = self.filter.project.is_some() || self.filter.provider.is_some() || self.filter.model.is_some();
        let selected_read = if self.filter.provider.is_some() || self.filter.model.is_some() {
            self.latest(
                UsageGroupBy::Session,
                self.filter.provider.as_deref(),
                self.filter.model.as_deref(),
            )
        } else {
            None
        };
        let selected = if self.filter.provider.is_some() || self.filter.model.is_some() {
            selected_read
                .as_ref()
                .and_then(|r| r.value.as_ref())
                .map(|r| r.report.rows.as_slice())
                .unwrap_or(&[])
        } else {
            all.report.rows.as_slice()
        };
        let selected: Vec<UsageRow> = selected
            .iter()
            .filter(|row| {
                self.filter.project.as_ref().is_none_or(|project| {
                    row.key
                        .session_id
                        .as_ref()
                        .and_then(|id| facts.get(id))
                        .is_some_and(|fact| match &fact.attribution {
                            Attribution::Ticket { project_id, .. } | Attribution::OutsideTickets { project_id, .. } => {
                                project_id == project
                            }
                            Attribution::Unattributed => false,
                        })
                })
            })
            .cloned()
            .collect();
        let lit = filtered.then_some(LitShare::Rows(&selected));
        let stacks = usage_model::work_stacks(self.range(), &facts, &all.report.rows, lit);
        let columns = usage_model::day_columns(&stacks, Utc::now().timestamp_millis());
        let model_read = self.latest(UsageGroupBy::Model, None, None);
        let provider_read = self.latest(UsageGroupBy::Provider, None, None);
        let model_rows = model_read
            .as_ref()
            .and_then(|r| r.value.as_ref())
            .map(|v| v.report.rows.as_slice())
            .unwrap_or(&[]);
        let provider_rows = provider_read
            .as_ref()
            .and_then(|r| r.value.as_ref())
            .map(|v| v.report.rows.as_slice())
            .unwrap_or(&[]);
        let mut model_sets = Vec::new();
        if self.has_open_session() {
            for row in model_rows {
                if let Some(id) = &row.key.model_id
                    && self
                        .filter
                        .model
                        .as_ref()
                        .is_none_or(|selected| selected == id)
                    && let Some(reply) = self
                        .latest(UsageGroupBy::Session, self.filter.provider.as_deref(), Some(id))
                        .and_then(|r| r.value)
                {
                    model_sets.push((id.clone(), reply.report.rows));
                }
            }
        }
        let models = usage_model::invert_session_models(&model_sets);
        let mut tree = usage_model::work_tree(
            &facts,
            &selected,
            &models,
            sessions,
            reports_usage_table::OUTSIDE_TICKETS,
        );
        let all_tree = usage_model::work_tree(
            &facts,
            &all.report.rows,
            &Default::default(),
            sessions,
            reports_usage_table::OUTSIDE_TICKETS,
        );
        for node in &mut tree {
            node.series = all_tree
                .iter()
                .find(|all| all.key == node.key)
                .and_then(|all| all.series);
        }
        let entries = [
            (
                FilterSection::Project,
                usage_model::project_entries(&facts, &all.report.rows),
            ),
            (FilterSection::Provider, usage_model::provider_entries(provider_rows)),
            (FilterSection::Model, usage_model::model_entries(model_rows)),
        ];
        let swatches: Vec<_> = stacks
            .series
            .iter()
            .take(all_tree.len())
            .enumerate()
            .map(|(i, _)| Some(series_colour(i, cx)))
            .collect();
        let readings = [
            session_read.as_ref(),
            selected_read.as_ref(),
            model_read.as_ref(),
            provider_read.as_ref(),
        ];
        if let Some(error) = readings.iter().flatten().find_map(|r| r.error.as_ref()) {
            body = body.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::error(&error.message)),
            );
        }
        if readings
            .iter()
            .flatten()
            .any(|r| r.value.as_ref().is_some_and(|v| v.report.truncated))
        {
            body = body.child(labels::TRUNCATED);
        }
        let extra: Vec<_> = self
            .reads
            .values()
            .filter_map(|read| read.lease.latest())
            .collect();
        if let Some(error) = extra.iter().find_map(|reading| reading.error.as_ref())
            && !readings
                .iter()
                .flatten()
                .any(|reading| reading.error.is_some())
        {
            body = body.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::error(&error.message)),
            );
        }
        if extra.iter().any(|reading| {
            reading
                .value
                .as_ref()
                .is_some_and(|value| value.report.truncated)
        }) && !readings.iter().flatten().any(|reading| {
            reading
                .value
                .as_ref()
                .is_some_and(|value| value.report.truncated)
        }) {
            body = body.child(labels::TRUNCATED);
        }
        let trend = render_trend(&columns, &stacks.series, filtered, cx);
        let figures = render_figures(&usage_model::figures(&selected), cx);
        let table = render_table(
            TableModel {
                roots: &tree,
                expanded: &self.expanded,
                shown: &self.shown,
                sort: self.sort,
                filter: &self.filter,
                filter_open: self.filter_open,
                filter_entries: &entries,
                swatches: &swatches,
            },
            Rc::new(|event, page, cx| page.usage_work.event(event, cx)),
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
