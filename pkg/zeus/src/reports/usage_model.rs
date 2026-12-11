//! Pure projections of measured usage and durable session ownership.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::NaiveDate;
use corv::DiscussSessionInfo;
use hades::project::{Project, SonyaScope, SonyaScopeSession};
use hades::ticket::TicketId;
use hermes::StoredTicket;

use super::queries::{ReportRange, UsageRow, UsageTokens};
use crate::labels::reports_usage;

const DAY: i64 = 86_400_000;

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
    pub(super) fn days(self) -> i64 {
        match self {
            Self::Days7 => 7,
            Self::Days30 => 30,
            Self::Days90 => 90,
        }
    }
}

#[derive(Clone)]
pub(super) enum Attribution {
    Ticket {
        project_id: String,
        project_name: String,
        ticket_id: TicketId,
        ticket_title: String,
        stage_number: u32,
        phase: String,
    },
    OutsideTickets {
        project_id: String,
        project_name: String,
        title: Option<String>,
    },
    Unattributed,
}
#[derive(Clone)]
pub(super) struct SessionFacts {
    pub attribution: Attribution,
    pub last_interaction_ms: Option<i64>,
}

pub(super) fn attribute_sessions(
    projects: &[Project],
    tickets: &[StoredTicket],
    scopes: &[SonyaScopeSession],
    sessions: &[DiscussSessionInfo],
) -> HashMap<String, SessionFacts> {
    let mut facts: HashMap<_, _> = sessions
        .iter()
        .map(|s| {
            (
                s.discuss_session_id.to_string(),
                SessionFacts {
                    attribution: Attribution::Unattributed,
                    last_interaction_ms: s.last_interaction_at,
                },
            )
        })
        .collect();
    let name = |id: &str| {
        projects
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.clone())
            .or_else(|| {
                tickets
                    .iter()
                    .find(|t| t.view.ticket.project_id.0 == id)
                    .map(|t| t.view.project_name.clone())
            })
            .unwrap_or_else(|| id.to_owned())
    };
    for scope in scopes {
        if let SonyaScope::Project { project_id } = &scope.scope {
            let id = scope.session_id.to_string();
            let title = sessions
                .iter()
                .find(|s| s.discuss_session_id == scope.session_id)
                .and_then(|s| {
                    s.display_title
                        .clone()
                        .or_else(|| Some(s.session_name.clone()))
                });
            let entry = facts.entry(id).or_insert(SessionFacts {
                attribution: Attribution::Unattributed,
                last_interaction_ms: None,
            });
            entry.attribution = Attribution::OutsideTickets {
                project_id: project_id.0.clone(),
                project_name: name(&project_id.0),
                title,
            };
        }
    }
    for stored in tickets {
        let view = &stored.view;
        for entry in &view.ticket.entries {
            let recovery = stored
                .detail
                .as_ref()
                .and_then(|d| d.stages.as_ref())
                .and_then(|stages| stages.iter().find(|s| s.stage_number == entry.stage_number));
            for id in [
                entry.session_id,
                recovery.and_then(|s| s.merge_back_session_id),
                recovery.and_then(|s| s.merge_back_automated_session_id),
            ]
            .into_iter()
            .flatten()
            {
                let fact = facts.entry(id.to_string()).or_insert(SessionFacts {
                    attribution: Attribution::Unattributed,
                    last_interaction_ms: None,
                });
                fact.attribution = Attribution::Ticket {
                    project_id: view.ticket.project_id.0.clone(),
                    project_name: name(&view.ticket.project_id.0),
                    ticket_id: view.ticket.id.clone(),
                    ticket_title: view.ticket.title.clone(),
                    stage_number: entry.stage_number,
                    phase: entry.definition.step_name(entry.stage_number),
                };
            }
        }
    }
    facts
}

#[derive(Clone, Default)]
pub(super) struct Figures {
    pub tokens: Option<u64>,
    pub turns: Option<u64>,
    pub cached_read: Option<u64>,
    pub tokens_per_second: Option<f64>,
}
pub(super) fn figures(rows: &[UsageRow]) -> Figures {
    if rows.is_empty() {
        return Figures::default();
    }
    let sum = |f: fn(&UsageRow) -> Option<u64>| rows.iter().try_fold(0u64, |n, r| n.checked_add(f(r)?));
    let output = sum(|r| Some(r.tokens.throughput_output_tokens));
    let elapsed = sum(|r| Some(r.tokens.throughput_end_to_end_ms));
    Figures {
        tokens: rows
            .iter()
            .filter_map(|row| row.tokens.total_tokens)
            .reduce(u64::saturating_add),
        turns: sum(|r| Some(r.coverage.turns_total)),
        cached_read: sum(|r| r.tokens.total_tokens.and(r.tokens.cached_read_tokens)),
        tokens_per_second: output
            .zip(elapsed.filter(|v| *v > 0))
            .map(|(o, d)| o as f64 * 1000.0 / d as f64),
    }
}
#[derive(Clone, Copy, Default)]
pub(super) struct Mix {
    pub input: u64,
    pub output: u64,
    pub thought: u64,
    pub cached_write: u64,
}
pub(super) fn mix(t: &UsageTokens) -> Mix {
    Mix {
        input: t.input_tokens.unwrap_or(0),
        output: t.output_tokens.unwrap_or(0),
        thought: t.thought_tokens.unwrap_or(0),
        cached_write: t.cached_write_tokens.unwrap_or(0),
    }
}

pub(super) struct TrendSeries {
    pub label: String,
}
pub(super) struct DayColumn {
    pub day_ms: i64,
    pub partial: bool,
    pub stacks: Vec<(usize, u64, u64)>,
    pub lit_total: Option<u64>,
}
pub(super) struct Stacks {
    pub series: Vec<TrendSeries>,
    pub days: Vec<StackDay>,
}
pub(super) struct StackDay {
    pub day_ms: i64,
    pub all: Vec<u64>,
    pub lit: Option<Vec<u64>>,
    pub lit_total: Option<u64>,
}
pub(super) enum LitShare<'a> {
    Rows(&'a [UsageRow]),
}
pub(super) enum ProviderLit<'a> {
    PerProvider(&'a [(String, Vec<UsageRow>)]),
    Total(&'a [(i64, u64)]),
}

fn project(fact: &SessionFacts) -> Option<(&str, &str)> {
    match &fact.attribution {
        Attribution::Ticket {
            project_id,
            project_name,
            ..
        }
        | Attribution::OutsideTickets {
            project_id,
            project_name,
            ..
        } => Some((project_id, project_name)),
        Attribution::Unattributed => None,
    }
}
fn session(row: &UsageRow) -> Option<&str> {
    row.key.session_id.as_deref()
}
fn day(ms: i64) -> i64 {
    ms.div_euclid(DAY) * DAY
}
fn blank_stacks(range: ReportRange, labels: Vec<String>, lit: bool) -> Stacks {
    let count = labels.len();
    let mut days = Vec::new();
    if range.is_ordered() {
        let mut at = day(range.from_ms);
        while at <= range.to_ms {
            days.push(StackDay {
                day_ms: at,
                all: vec![0; count],
                lit: lit.then(|| vec![0; count]),
                lit_total: None,
            });
            let Some(next) = at.checked_add(DAY) else { break };
            at = next;
        }
    }
    Stacks {
        series: labels
            .into_iter()
            .map(|label| TrendSeries { label })
            .collect(),
        days,
    }
}
fn add_day(stacks: &mut Stacks, at: i64, index: usize, amount: u64, lit: bool) {
    if let Some(d) = stacks.days.iter_mut().find(|d| d.day_ms == at) {
        let values = if lit { d.lit.as_mut() } else { Some(&mut d.all) };
        if let Some(values) = values {
            values[index] = values[index].saturating_add(amount);
        }
    }
}
pub(super) fn work_stacks(
    range: ReportRange,
    facts: &HashMap<String, SessionFacts>,
    rows: &[UsageRow],
    lit: Option<LitShare<'_>>,
) -> Stacks {
    let mut names = BTreeMap::new();
    for r in rows {
        if let Some((id, name)) = session(r).and_then(|id| facts.get(id)).and_then(project) {
            names.insert(id.to_owned(), name.to_owned());
        }
    }
    let indexes: HashMap<_, _> = names
        .keys()
        .enumerate()
        .map(|(i, id)| (id.clone(), i))
        .collect();
    let has_unattributed = rows.iter().any(|row| {
        session(row)
            .and_then(|id| facts.get(id))
            .is_some_and(|fact| {
                project(fact).is_none()
                    && fact
                        .last_interaction_ms
                        .is_some_and(|at| day(at) >= day(range.from_ms) && day(at) <= day(range.to_ms))
                    && row.tokens.total_tokens.is_some()
            })
    });
    let unattributed_index = names.len();
    let mut labels: Vec<_> = names.into_values().collect();
    if has_unattributed {
        labels.push(reports_usage::UNATTRIBUTED.to_owned());
    }
    let mut stacks = blank_stacks(range, labels, lit.is_some());
    let add = |stacks: &mut Stacks, row: &UsageRow, is_lit: bool| {
        if let Some((fact, value)) = session(row)
            .and_then(|id| facts.get(id))
            .zip(row.tokens.total_tokens)
            && let Some(at) = fact.last_interaction_ms
        {
            let index = project(fact)
                .and_then(|(id, _)| indexes.get(id).copied())
                .or_else(|| (project(fact).is_none() && has_unattributed).then_some(unattributed_index));
            if let Some(index) = index {
                add_day(stacks, day(at), index, value, is_lit);
            }
        }
    };
    for row in rows {
        add(&mut stacks, row, false);
    }
    match lit {
        Some(LitShare::Rows(rows)) => {
            for row in rows {
                add(&mut stacks, row, true);
            }
        }
        None => {}
    }
    stacks
}
pub(super) fn provider_stacks(
    range: ReportRange,
    rows: &[(String, Vec<UsageRow>)],
    lit: Option<ProviderLit<'_>>,
) -> Stacks {
    let mut stacks = blank_stacks(
        range,
        rows.iter().map(|(p, _)| p.clone()).collect(),
        matches!(&lit, Some(ProviderLit::PerProvider(_))),
    );
    for (index, (provider, days)) in rows.iter().enumerate() {
        for row in days {
            if let Some((at, value)) = row.key.bucket_start_ms.zip(row.tokens.total_tokens) {
                add_day(&mut stacks, at, index, value, false);
            }
        }
        if let Some((_, days)) = match &lit {
            Some(ProviderLit::PerProvider(sets)) => sets.iter().find(|(p, _)| p == provider),
            _ => None,
        } {
            for row in days {
                if let Some((at, value)) = row.key.bucket_start_ms.zip(row.tokens.total_tokens) {
                    add_day(&mut stacks, at, index, value, true);
                }
            }
        }
    }
    if let Some(ProviderLit::Total(totals)) = lit {
        for day in &mut stacks.days {
            day.lit_total = totals
                .iter()
                .find(|(at, _)| *at == day.day_ms)
                .map(|(_, total)| *total);
        }
    }
    stacks
}
pub(super) fn project_day_share(
    facts: &HashMap<String, SessionFacts>,
    id: &str,
    rows: &[(i64, Vec<UsageRow>)],
) -> Vec<(i64, u64)> {
    rows.iter()
        .map(|(at, rows)| {
            (
                *at,
                rows.iter()
                    .filter(|r| {
                        session(r)
                            .and_then(|s| facts.get(s))
                            .and_then(project)
                            .is_some_and(|(p, _)| p == id)
                    })
                    .filter_map(|r| r.tokens.total_tokens)
                    .fold(0u64, u64::saturating_add),
            )
        })
        .collect()
}
pub(super) fn day_columns(stacks: &Stacks, today_ms: i64) -> Vec<DayColumn> {
    stacks
        .days
        .iter()
        .map(|d| DayColumn {
            day_ms: d.day_ms,
            partial: d.day_ms == day(today_ms),
            stacks: d
                .all
                .iter()
                .enumerate()
                .map(|(i, n)| (i, *n, d.lit.as_ref().and_then(|v| v.get(i)).copied().unwrap_or(0)))
                .collect(),
            lit_total: d.lit_total,
        })
        .collect()
}

#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct NodeKey(pub String);
#[derive(Clone)]
pub(super) struct TreeNode {
    pub key: NodeKey,
    pub label: String,
    pub detail: Option<String>,
    pub tokens: Option<u64>,
    pub cached_read: Option<u64>,
    pub tokens_per_second: Option<f64>,
    pub turns: Option<u64>,
    pub mix: Mix,
    pub series: Option<usize>,
    pub expandable: bool,
    pub children: Vec<TreeNode>,
}
fn node(path: &str, label: String, rows: &[UsageRow], children: Vec<TreeNode>, expandable: bool) -> TreeNode {
    let f = figures(rows);
    let m = rows
        .iter()
        .map(|r| mix(&r.tokens))
        .fold(Mix::default(), |a, b| Mix {
            input: a.input.saturating_add(b.input),
            output: a.output.saturating_add(b.output),
            thought: a.thought.saturating_add(b.thought),
            cached_write: a.cached_write.saturating_add(b.cached_write),
        });
    TreeNode {
        key: NodeKey(path.to_owned()),
        label,
        detail: None,
        tokens: f.tokens,
        cached_read: f.cached_read,
        tokens_per_second: f.tokens_per_second,
        turns: f.turns,
        mix: m,
        series: None,
        expandable,
        children,
    }
}
pub(super) fn invert_session_models(per_model: &[(String, Vec<UsageRow>)]) -> HashMap<String, Vec<(String, UsageRow)>> {
    let mut out: HashMap<String, Vec<(String, UsageRow)>> = HashMap::new();
    for (model, rows) in per_model {
        for row in rows {
            if let Some(id) = session(row) {
                out.entry(id.to_owned())
                    .or_default()
                    .push((model.clone(), row.clone()));
            }
        }
    }
    out
}
fn key(parent: &str, part: &str) -> String {
    [parent, "/", &part.len().to_string(), ":", part].concat()
}

pub(super) fn work_tree(
    facts: &HashMap<String, SessionFacts>,
    rows: &[UsageRow],
    models: &HashMap<String, Vec<(String, UsageRow)>>,
    _sessions: &[DiscussSessionInfo],
    outside_tickets: &str,
) -> Vec<TreeNode> {
    let mut projects: BTreeMap<String, (String, Vec<UsageRow>)> = BTreeMap::new();
    for row in rows {
        if let Some((id, name)) = session(row).and_then(|id| facts.get(id)).and_then(project) {
            projects
                .entry(id.to_owned())
                .or_insert_with(|| (name.to_owned(), Vec::new()))
                .1
                .push(row.clone());
        }
    }
    projects
        .into_iter()
        .enumerate()
        .map(|(index, (project_id, (name, rows)))| {
            let mut tickets: BTreeMap<(String, String), Vec<UsageRow>> = BTreeMap::new();
            let mut outside = Vec::new();
            for row in &rows {
                match session(row)
                    .and_then(|id| facts.get(id))
                    .map(|f| &f.attribution)
                {
                    Some(Attribution::Ticket {
                        ticket_id,
                        ticket_title,
                        ..
                    }) => tickets
                        .entry((ticket_id.0.clone(), ticket_title.clone()))
                        .or_default()
                        .push(row.clone()),
                    Some(Attribution::OutsideTickets { .. }) => outside.push(row.clone()),
                    _ => {}
                }
            }
            let mut children = Vec::new();
            let project_path = key("project", &project_id);
            for ((ticket_id, title), ticket_rows) in tickets {
                let ticket_path = key(&key(&project_path, "ticket"), &ticket_id);
                let sessions = work_sessions(&ticket_path, &ticket_rows, facts, models, outside_tickets);
                children.push(node(&ticket_path, title, &ticket_rows, sessions, false));
            }
            if !outside.is_empty() {
                let path = key(&project_path, "outside");
                let conversations = work_sessions(&path, &outside, facts, models, outside_tickets);
                children.push(node(&path, outside_tickets.to_owned(), &outside, conversations, false));
            }
            let mut n = node(&project_path, name, &rows, children, false);
            n.series = Some(index);
            n
        })
        .collect()
}
fn work_sessions(
    path: &str,
    rows: &[UsageRow],
    facts: &HashMap<String, SessionFacts>,
    models: &HashMap<String, Vec<(String, UsageRow)>>,
    outside_tickets: &str,
) -> Vec<TreeNode> {
    let mut groups = BTreeMap::<_, (String, Vec<UsageRow>, BTreeSet<&str>)>::new();
    for row in rows {
        let Some((sid, facts)) = session(row).and_then(|sid| Some((sid, facts.get(sid)?))) else {
            continue;
        };
        let (group, title) = match &facts.attribution {
            Attribution::Ticket {
                stage_number, phase, ..
            } => (stage_number.to_string(), phase.clone()),
            Attribution::OutsideTickets { title, .. } => (
                sid.to_owned(),
                title.clone().unwrap_or_else(|| outside_tickets.to_owned()),
            ),
            Attribution::Unattributed => continue,
        };
        let (_, rows, sessions) = groups
            .entry(group)
            .or_insert_with(|| (title, Vec::new(), BTreeSet::new()));
        rows.push(row.clone());
        sessions.insert(sid);
    }
    groups
        .into_iter()
        .map(|(group, (title, rows, sessions))| {
            let path = key(path, &group);
            let mut by_model = BTreeMap::<_, Vec<_>>::new();
            for (model, row) in sessions.iter().filter_map(|sid| models.get(*sid)).flatten() {
                by_model
                    .entry(model.as_str())
                    .or_default()
                    .push(row.clone());
            }
            let children = by_model
                .into_iter()
                .map(|(model, rows)| node(&key(&path, model), model.to_owned(), &rows, vec![], false))
                .collect();
            node(
                &path,
                title,
                &rows,
                children,
                sessions.iter().any(|sid| !models.contains_key(*sid)),
            )
        })
        .collect()
}
/// Callers pass providers to `provider_stacks` in the same order as `rows`.
pub(super) fn provider_tree(
    rows: &[UsageRow],
    models: &HashMap<String, Vec<UsageRow>>,
    sessions: &HashMap<(String, String), Vec<UsageRow>>,
    facts: &HashMap<String, SessionFacts>,
    outside_tickets: &str,
) -> Vec<TreeNode> {
    rows.iter()
        .enumerate()
        .filter_map(|(index, row)| {
            let provider = row.key.provider.as_ref()?;
            let provider_path = key("provider", provider);
            let children = models
                .get(provider)
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    let model = m.key.model_id.as_ref()?;
                    let path = key(&provider_path, model);
                    let key = (provider.clone(), model.clone());
                    let mut tickets: BTreeMap<(String, String, String), Vec<UsageRow>> = BTreeMap::new();
                    let mut outside: BTreeMap<(String, String), Vec<UsageRow>> = BTreeMap::new();
                    for row in sessions.get(&key).into_iter().flatten() {
                        match session(row)
                            .and_then(|id| facts.get(id))
                            .map(|f| &f.attribution)
                        {
                            Some(Attribution::Ticket {
                                ticket_id,
                                ticket_title,
                                project_name,
                                ..
                            }) => tickets
                                .entry((ticket_id.0.clone(), ticket_title.clone(), project_name.clone()))
                                .or_default()
                                .push(row.clone()),
                            Some(Attribution::OutsideTickets {
                                project_id,
                                project_name,
                                ..
                            }) => outside
                                .entry((project_id.clone(), project_name.clone()))
                                .or_default()
                                .push(row.clone()),
                            _ => {}
                        }
                    }
                    let mut children = Vec::new();
                    for ((id, title, project_name), rows) in tickets {
                        let ticket_path = super_key(&path, "ticket", &id);
                        let mut ticket = node(&ticket_path, title, &rows, vec![], false);
                        ticket.detail = Some(project_name);
                        children.push(ticket);
                    }
                    for ((id, project_name), rows) in outside {
                        let outside_path = super_key(&path, "outside", &id);
                        let conversations = rows
                            .iter()
                            .filter_map(|row| {
                                let sid = session(row)?;
                                let Attribution::OutsideTickets { title, .. } = &facts.get(sid)?.attribution else {
                                    return None;
                                };
                                Some(node(
                                    &super_key(&outside_path, "session", sid),
                                    title.clone().unwrap_or_else(|| outside_tickets.to_owned()),
                                    std::slice::from_ref(row),
                                    vec![],
                                    false,
                                ))
                            })
                            .collect();
                        let mut group = node(&outside_path, outside_tickets.to_owned(), &rows, conversations, false);
                        group.detail = Some(project_name);
                        children.push(group);
                    }
                    Some(node(
                        &path,
                        model.clone(),
                        std::slice::from_ref(m),
                        children,
                        !sessions.contains_key(&key),
                    ))
                })
                .collect();
            let mut result = node(
                &provider_path,
                provider.clone(),
                std::slice::from_ref(row),
                children,
                !models.contains_key(provider),
            );
            result.series = Some(index);
            Some(result)
        })
        .collect()
}
fn super_key(parent: &str, kind: &str, id: &str) -> String {
    key(&key(parent, kind), id)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SortColumn {
    Tokens,
    CachedRead,
    TokPerSec,
    Turns,
}
#[derive(Clone, Copy)]
pub(super) struct SortState {
    pub column: SortColumn,
    pub descending: bool,
}
impl Default for SortState {
    fn default() -> Self {
        Self {
            column: SortColumn::Tokens,
            descending: true,
        }
    }
}
impl SortState {
    pub(super) fn toggled(self, column: SortColumn) -> Self {
        Self {
            column,
            descending: self.column != column || !self.descending,
        }
    }
}
pub(super) fn sort_tree(nodes: &mut [TreeNode], sort: SortState) {
    nodes.sort_by(|a, b| {
        let cmp = match sort.column {
            SortColumn::Tokens => a.tokens.cmp(&b.tokens),
            SortColumn::CachedRead => a.cached_read.cmp(&b.cached_read),
            SortColumn::Turns => a.turns.cmp(&b.turns),
            SortColumn::TokPerSec => match (a.tokens_per_second, b.tokens_per_second) {
                (Some(a), Some(b)) => a.total_cmp(&b),
                (a, b) => a.is_some().cmp(&b.is_some()),
            },
        };
        if sort.descending { cmp.reverse() } else { cmp }
    });
    for node in nodes {
        sort_tree(&mut node.children, sort);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FilterSection {
    Project,
    Provider,
    Model,
}
#[derive(Clone, Default)]
pub(super) struct FilterState {
    pub project: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
}
pub(super) enum FilterChange {
    Set(FilterSection, Option<String>),
}
pub(super) struct FilterEntry {
    pub value: Option<String>,
    pub label: String,
    pub tokens: Option<u64>,
}
fn entries(groups: BTreeMap<String, (String, Vec<UsageRow>)>) -> Vec<FilterEntry> {
    groups
        .into_iter()
        .map(|(id, (label, rows))| FilterEntry {
            value: Some(id),
            label,
            tokens: figures(&rows).tokens,
        })
        .collect()
}
pub(super) fn project_entries(facts: &HashMap<String, SessionFacts>, rows: &[UsageRow]) -> Vec<FilterEntry> {
    let mut groups = BTreeMap::new();
    for r in rows {
        if let Some((id, name)) = session(r).and_then(|s| facts.get(s)).and_then(project) {
            groups
                .entry(id.to_owned())
                .or_insert_with(|| (name.to_owned(), Vec::new()))
                .1
                .push(r.clone());
        }
    }
    entries(groups)
}
pub(super) fn provider_entries(rows: &[UsageRow]) -> Vec<FilterEntry> {
    dimension_entries(rows, |r| r.key.provider.as_deref())
}
pub(super) fn model_entries(rows: &[UsageRow]) -> Vec<FilterEntry> {
    dimension_entries(rows, |r| r.key.model_id.as_deref())
}
fn dimension_entries(rows: &[UsageRow], key: fn(&UsageRow) -> Option<&str>) -> Vec<FilterEntry> {
    let mut groups = BTreeMap::new();
    for r in rows {
        if let Some(id) = key(r) {
            groups
                .entry(id.to_owned())
                .or_insert_with(|| (id.to_owned(), Vec::new()))
                .1
                .push(r.clone());
        }
    }
    entries(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(id: &str, bucket: Option<i64>, total: u64) -> UsageRow {
        serde_json::from_value(json!({"key":{"sessionId":id,"bucketStartMs":bucket},"tokens":{"totalTokens":total,"throughputOutputTokens":0,"throughputEndToEndMs":0},"coverage":{"turnsTotal":1,"turnsWithCalculatedCost":0},"calculatedCostUsd":null})).unwrap()
    }

    #[test]
    fn dates_and_presets_are_civil_dates() {
        assert!(naive_date(2024, 2, 29).is_some());
        assert!(naive_date(2023, 2, 29).is_none());
        assert!(naive_date(2024, -1, 1).is_none());
        assert_eq!(
            [
                UsagePreset::Days7.days(),
                UsagePreset::Days30.days(),
                UsagePreset::Days90.days()
            ],
            [7, 30, 90]
        );
    }

    #[test]
    fn ticket_association_overrides_scope_and_supplies_project_name() {
        let id = "00000000-0000-4000-8000-000000000001";
        let view = serde_json::from_value(json!({
            "ticket":{"id":"t","projectId":"p","title":"Ticket","state":"active","currentStage":1,
                "entries":[{"stageNumber":1,"definition":{"stage":{"stage":{"name":"build","child":{"interactive":{"config":{"provider":"test"}}},"gate":"userOpen","permissionSetIds":[]}}},"status":"running","childFlowId":null,"executionId":null,"sessionId":id}]},
            "projectName":"Project","gates":[],"currentFact":{"kind":"closed","text":"closed"},
            "record":{"level":"full","reason":null,"shape":null,"files":[],"commits":[],"scripts":null}
        })).unwrap();
        let ticket = StoredTicket { view, detail: None };
        let scope = SonyaScopeSession {
            scope: SonyaScope::Project {
                project_id: hades::ticket::ProjectId("p".into()),
            },
            provider: "test".into(),
            session_id: id.parse().unwrap(),
        };
        let facts = attribute_sessions(&[], &[ticket], &[scope], &[]);
        match &facts[id].attribution {
            Attribution::Ticket {
                project_name,
                ticket_title,
                phase,
                ..
            } => {
                assert_eq!(
                    (project_name.as_str(), ticket_title.as_str(), phase.as_str()),
                    ("Project", "Ticket", "build")
                );
            }
            _ => panic!("ticket attribution must win"),
        }
        assert_eq!(facts[id].last_interaction_ms, None);
    }

    #[test]
    fn scope_without_known_project_uses_identifier_not_title_for_ownership() {
        let id = "00000000-0000-4000-8000-000000000002";
        let scope = SonyaScopeSession {
            scope: SonyaScope::Project {
                project_id: hades::ticket::ProjectId("missing".into()),
            },
            provider: "test".into(),
            session_id: id.parse().unwrap(),
        };
        let facts = attribute_sessions(&[], &[], &[scope], &[]);
        assert!(
            matches!(&facts[id].attribution, Attribution::OutsideTickets { project_id, project_name, .. } if project_id == "missing" && project_name == "missing")
        );
    }

    #[test]
    fn work_uses_close_day_without_clamping() {
        let facts = HashMap::from([
            (
                "in".to_owned(),
                SessionFacts {
                    attribution: Attribution::OutsideTickets {
                        project_id: "p".into(),
                        project_name: "P".into(),
                        title: None,
                    },
                    last_interaction_ms: Some(DAY + 1),
                },
            ),
            (
                "out".to_owned(),
                SessionFacts {
                    attribution: Attribution::OutsideTickets {
                        project_id: "p".into(),
                        project_name: "P".into(),
                        title: None,
                    },
                    last_interaction_ms: Some(2 * DAY),
                },
            ),
            (
                "unknown".to_owned(),
                SessionFacts {
                    attribution: Attribution::OutsideTickets {
                        project_id: "p".into(),
                        project_name: "P".into(),
                        title: None,
                    },
                    last_interaction_ms: None,
                },
            ),
        ]);
        let rows = [
            row("in", Some(0), 5),
            row("out", Some(0), 7),
            row("unknown", Some(0), 9),
        ];
        let stacks = work_stacks(
            ReportRange {
                from_ms: 0,
                to_ms: 2 * DAY - 1,
            },
            &facts,
            &rows,
            None,
        );
        assert_eq!(stacks.days[0].all, [0]);
        assert_eq!(stacks.days[1].all, [5]);
        assert_eq!(figures(&rows).tokens, Some(21));
        assert!(day_columns(&stacks, DAY)[1].partial);
    }

    #[test]
    fn work_stacks_include_dated_unattributed_without_a_tree_row() {
        let facts = HashMap::from([
            (
                "owned".into(),
                SessionFacts {
                    attribution: Attribution::OutsideTickets {
                        project_id: "p".into(),
                        project_name: "Project".into(),
                        title: None,
                    },
                    last_interaction_ms: Some(DAY),
                },
            ),
            (
                "unknown".into(),
                SessionFacts {
                    attribution: Attribution::Unattributed,
                    last_interaction_ms: Some(DAY + 1),
                },
            ),
            (
                "undated".into(),
                SessionFacts {
                    attribution: Attribution::Unattributed,
                    last_interaction_ms: None,
                },
            ),
            (
                "outside".into(),
                SessionFacts {
                    attribution: Attribution::Unattributed,
                    last_interaction_ms: Some(2 * DAY),
                },
            ),
        ]);
        let rows = [
            row("owned", None, 5),
            row("unknown", None, 7),
            row("undated", None, 11),
            row("outside", None, 13),
        ];
        let selected = [rows[1].clone()];
        let range = ReportRange {
            from_ms: 0,
            to_ms: 2 * DAY - 1,
        };
        let stacks = work_stacks(range, &facts, &rows, Some(LitShare::Rows(&selected)));
        assert_eq!(stacks.series.len(), 2);
        assert_eq!(stacks.series[1].label, reports_usage::UNATTRIBUTED);
        assert_eq!(stacks.days[1].all, [5, 7]);
        assert_eq!(stacks.days[1].lit.as_deref(), Some(&[0, 7][..]));
        assert_eq!(figures(&rows).tokens, Some(36));
        let tree = work_tree(&facts, &rows, &HashMap::new(), &[], "Outside tickets");
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].tokens, Some(5));
    }

    #[test]
    fn provider_stacks_use_calendar_bucket() {
        let stacks = provider_stacks(
            ReportRange {
                from_ms: 0,
                to_ms: DAY - 1,
            },
            &[("p".into(), vec![row("s", Some(0), 3)])],
            None,
        );
        assert_eq!(stacks.days[0].all, [3]);
    }

    #[test]
    fn sort_toggles_direction() {
        let initial = SortState::default();
        assert!(!initial.toggled(SortColumn::Tokens).descending);
        assert!(initial.toggled(SortColumn::Turns).descending);
        assert!(figures(&[]).tokens.is_none());
    }

    #[test]
    fn missing_session_tokens_do_not_erase_measured_totals() {
        let mut missing = row("missing", None, 0);
        missing.tokens.total_tokens = None;
        assert_eq!(figures(&[row("measured", None, 42), missing]).tokens, Some(42));
    }

    #[test]
    fn mix_excludes_cached_read_and_rate_uses_measured_duration() {
        let mut r = row("s", None, 100);
        r.tokens.input_tokens = Some(10);
        r.tokens.output_tokens = Some(20);
        r.tokens.thought_tokens = Some(3);
        r.tokens.cached_read_tokens = Some(50);
        r.tokens.cached_write_tokens = Some(4);
        r.tokens.throughput_output_tokens = 20;
        r.tokens.throughput_end_to_end_ms = 2_000;
        let m = mix(&r.tokens);
        assert_eq!((m.input, m.output, m.thought, m.cached_write), (10, 20, 3, 4));
        let f = figures(&[r]);
        assert_eq!(f.cached_read, Some(50));
        assert_eq!(f.tokens_per_second, Some(10.0));
    }

    #[test]
    fn project_filters_and_provider_day_share_use_measured_owned_sessions() {
        let facts = HashMap::from([
            (
                "owned".into(),
                SessionFacts {
                    attribution: Attribution::OutsideTickets {
                        project_id: "p".into(),
                        project_name: "Project".into(),
                        title: None,
                    },
                    last_interaction_ms: None,
                },
            ),
            (
                "unknown".into(),
                SessionFacts {
                    attribution: Attribution::Unattributed,
                    last_interaction_ms: None,
                },
            ),
        ]);
        let rows = vec![row("owned", None, 7), row("unknown", None, 11)];
        let entries = project_entries(&facts, &rows);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].value.as_deref(), Some("p"));
        assert_eq!(entries[0].tokens, Some(7));
        assert_eq!(project_day_share(&facts, "p", &[(DAY, rows)]), [(DAY, 7)]);
    }

    #[test]
    fn provider_and_model_entries_only_include_measured_keys() {
        let mut a = row("s", None, 4);
        a.key.provider = Some("provider".into());
        a.key.model_id = Some("model".into());
        let absent = row("s", None, 9);
        let providers = provider_entries(&[a.clone(), absent.clone()]);
        let models = model_entries(&[a, absent]);
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].value.as_deref(), Some("provider"));
        assert_eq!(providers[0].tokens, Some(4));
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].value.as_deref(), Some("model"));
    }

    #[test]
    fn session_models_are_inverted_and_work_tree_retains_undated_usage() {
        let facts = HashMap::from([(
            "s".into(),
            SessionFacts {
                attribution: Attribution::OutsideTickets {
                    project_id: "p".into(),
                    project_name: "Project".into(),
                    title: Some("Chat".into()),
                },
                last_interaction_ms: None,
            },
        )]);
        let usage = row("s", None, 8);
        let models = invert_session_models(&[("model".into(), vec![usage.clone()])]);
        assert_eq!(models["s"][0].0, "model");
        let tree = work_tree(&facts, &[usage], &models, &[], "Outside tickets");
        assert_eq!(tree[0].tokens, Some(8));
        assert_eq!(tree[0].children[0].label, "Outside tickets");
        assert_eq!(tree[0].children[0].children[0].label, "Chat");
        assert_eq!(tree[0].children[0].children[0].children[0].label, "model");
    }

    #[test]
    fn provider_tree_is_lazy_until_children_are_supplied() {
        let mut provider = row("s", None, 10);
        provider.key.provider = Some("p".into());
        let tree = provider_tree(
            &[provider],
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            "Outside tickets",
        );
        assert_eq!(tree[0].label, "p");
        assert!(tree[0].expandable);
        assert_eq!(tree[0].series, Some(0));
    }

    #[test]
    fn work_tree_groups_sessions_by_phase_then_model() {
        let attribution = || Attribution::Ticket {
            project_id: "p".into(),
            project_name: "Project".into(),
            ticket_id: TicketId("t".into()),
            ticket_title: "Ticket".into(),
            stage_number: 1,
            phase: "Build".into(),
        };
        let facts = HashMap::from([
            (
                "one".into(),
                SessionFacts {
                    attribution: attribution(),
                    last_interaction_ms: None,
                },
            ),
            (
                "two".into(),
                SessionFacts {
                    attribution: attribution(),
                    last_interaction_ms: None,
                },
            ),
        ]);
        let tree = work_tree(
            &facts,
            &[row("one", None, 2), row("two", None, 3)],
            &HashMap::from([
                ("one".into(), vec![("Model A".into(), row("one", None, 2))]),
                ("two".into(), vec![("Model B".into(), row("two", None, 3))]),
            ]),
            &[],
            "Outside tickets",
        );
        let phases = &tree[0].children[0].children;
        assert_eq!(phases.len(), 1);
        assert_eq!(phases[0].label, "Build");
        assert_eq!(phases[0].tokens, Some(5));
        assert_eq!(
            phases[0]
                .children
                .iter()
                .map(|model| model.label.as_str())
                .collect::<Vec<_>>(),
            ["Model A", "Model B"]
        );
    }

    #[test]
    fn provider_tree_aggregates_tickets_and_groups_outside_by_project() {
        let mut provider = row("ignored", None, 20);
        provider.key.provider = Some("p".into());
        let mut model = row("ignored", None, 20);
        model.key.model_id = Some("m".into());
        let ticket = || Attribution::Ticket {
            project_id: "project".into(),
            project_name: "Project".into(),
            ticket_id: TicketId("t".into()),
            ticket_title: "Ticket".into(),
            stage_number: 1,
            phase: "Build".into(),
        };
        let facts = HashMap::from([
            (
                "one".into(),
                SessionFacts {
                    attribution: ticket(),
                    last_interaction_ms: None,
                },
            ),
            (
                "two".into(),
                SessionFacts {
                    attribution: ticket(),
                    last_interaction_ms: None,
                },
            ),
            (
                "chat".into(),
                SessionFacts {
                    attribution: Attribution::OutsideTickets {
                        project_id: "project".into(),
                        project_name: "Project".into(),
                        title: None,
                    },
                    last_interaction_ms: None,
                },
            ),
            (
                "unattributed".into(),
                SessionFacts {
                    attribution: Attribution::Unattributed,
                    last_interaction_ms: None,
                },
            ),
        ]);
        let models = HashMap::from([("p".into(), vec![model])]);
        let sessions = HashMap::from([(
            ("p".into(), "m".into()),
            vec![
                row("one", None, 2),
                row("two", None, 3),
                row("chat", None, 4),
                row("unattributed", None, 11),
            ],
        )]);
        let tree = provider_tree(&[provider], &models, &sessions, &facts, "Outside tickets");
        let children = &tree[0].children[0].children;
        assert_eq!(children.len(), 2);
        assert_eq!(children[0].label, "Ticket");
        assert_eq!(children[0].tokens, Some(5));
        assert_eq!(children[0].detail.as_deref(), Some("Project"));
        assert_eq!(children[1].label, "Outside tickets");
        assert_eq!(children[1].children[0].label, "Outside tickets");
        assert!(children[0].key != children[1].key);
    }

    #[test]
    fn sorting_applies_to_nested_numeric_columns() {
        let small = row("small", None, 2);
        let large = row("large", None, 9);
        let child_small = node("s", "s".into(), &[small], vec![], false);
        let child_large = node("l", "l".into(), &[large], vec![], false);
        let mut tree = vec![node("root", "root".into(), &[], vec![child_small, child_large], false)];
        sort_tree(&mut tree, SortState::default());
        assert_eq!(tree[0].children[0].tokens, Some(9));
        sort_tree(&mut tree, SortState::default().toggled(SortColumn::Tokens));
        assert_eq!(tree[0].children[0].tokens, Some(2));
        assert_eq!(visible_children(&tree[0].children, 1).1, 1);
    }

    #[test]
    fn provider_lit_share_is_looked_up_by_provider_and_day() {
        let range = ReportRange {
            from_ms: 0,
            to_ms: DAY - 1,
        };
        let all = [("p".into(), vec![row("all", Some(0), 12)])];
        let lit = [("p".into(), vec![row("selected", Some(0), 5)])];
        let stacks = provider_stacks(range, &all, Some(ProviderLit::PerProvider(&lit)));
        assert_eq!(day_columns(&stacks, 0)[0].stacks, [(0, 12, 5)]);
    }

    #[test]
    fn provider_project_share_is_unsplit_and_missing_days_remain_unlit() {
        let range = ReportRange {
            from_ms: 0,
            to_ms: 2 * DAY - 1,
        };
        let all = [("p".into(), vec![row("all", Some(0), 12)])];
        let totals = [(0, 5)];
        let stacks = provider_stacks(range, &all, Some(ProviderLit::Total(&totals)));
        assert!(stacks.days[0].lit.is_none());
        let columns = day_columns(&stacks, DAY);
        assert_eq!(columns[0].lit_total, Some(5));
        assert_eq!(columns[0].stacks, [(0, 12, 0)]);
        assert_eq!(columns[1].lit_total, None);
    }
}
