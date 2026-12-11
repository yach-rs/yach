use std::collections::{BTreeMap, BTreeSet};

use aves_utils::{SavedResetOutcome, UseSavedResetInput};
use chrono::{DateTime, TimeDelta, Utc};
use corv::{DiscussAllowanceProjection, DiscussAllowanceWindow};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Div, ElementId, IntoElement, ParentElement as _, PathBuilder, Pixels, Point, Styled as _,
    Task, Window, canvas, div, point, px, relative,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, accordion::Accordion};
use uuid::Uuid;

use hades::utils::allowance::{Pace, WindowKey, find_window, parse_time, unavailable, window_list};
use hermes::{
    CurrentAllowanceReply, PollKey, PollLease, PollReading, current_allowance_key, current_allowance_read, discuss_read,
};
use {
    crate::application::shell::services::DomainServices,
    crate::application::theme,
    crate::components::allowance::{AllowanceBar, pace_colour, window_display_name},
    crate::components::{Button, ProviderIcon},
    crate::labels::reports as labels,
};

use super::page::ReportsPage;
use super::queries::{AllowanceHistoryReply, ReportRange, allowance_history_input};

enum SourceState {
    Loading,
    Ready,
    Failed(String),
    NoObservations,
}

/// Which pace visual each allowance window shows; the user compares both.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AllowanceChart {
    Burn,
    Pace,
}

/// One window's use over its current span, measured against even pace.
struct Trend {
    pace: Pace,
    samples: Vec<(i64, f64)>,
}

struct WindowRow<'a> {
    key: WindowKey<'a>,
    name: String,
    window: &'a DiscussAllowanceWindow,
}

pub(super) struct AllowanceState {
    domains: DomainServices,
    current: Option<PollLease<CurrentAllowanceReply>>,
    history: Option<PollLease<AllowanceHistoryReply>>,
    retained_current: Option<PollReading<CurrentAllowanceReply>>,
    retained_history: Option<PollReading<AllowanceHistoryReply>>,
    current_watch: Option<Task<()>>,
    history_watch: Option<Task<()>>,
    expanded_resets: BTreeSet<(String, Option<String>)>,
    redemptions: BTreeMap<(String, String), Redemption>,
}

enum Redemption {
    Pending,
    Finished {
        after_ms: i64,
        outcome: Option<SavedResetOutcome>,
    },
}

impl AllowanceState {
    pub(super) fn new(domains: &DomainServices) -> Self {
        Self {
            domains: domains.clone(),
            current: None,
            history: None,
            retained_current: None,
            retained_history: None,
            current_watch: None,
            history_watch: None,
            expanded_resets: BTreeSet::new(),
            redemptions: BTreeMap::new(),
        }
    }

    pub(super) fn activate(&mut self, cx: &mut Context<ReportsPage>) {
        if self.current.is_some() {
            return;
        }
        let current = self.domains.poller.register(
            current_allowance_key(),
            current_allowance_read(self.domains.requests.clone()),
        );
        let history = self.domains.poller.register(
            PollKey::<AllowanceHistoryReply>::new("discuss.getAllowanceReport", "30d"),
            discuss_read::<AllowanceHistoryReply>(self.domains.requests.clone(), "discuss.getAllowanceReport", || {
                allowance_history_input(ReportRange::preset_days(30, Utc::now().date_naive()))
            }),
        );
        let mut current_changes = current.subscribe();
        let mut history_changes = history.subscribe();
        self.current_watch = Some(cx.spawn(async move |page, cx| {
            while current_changes.changed().await.is_ok() {
                if page.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
        self.history_watch = Some(cx.spawn(async move |page, cx| {
            while history_changes.changed().await.is_ok() {
                if page.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
        self.current = Some(current);
        self.history = Some(history);
        cx.notify();
    }

    pub(super) fn deactivate(&mut self) {
        self.current_watch = None;
        self.history_watch = None;
        self.retained_current = effective_reading(
            self.current.as_ref().and_then(PollLease::latest),
            self.retained_current.as_ref(),
        );
        self.retained_history = effective_reading(
            self.history.as_ref().and_then(PollLease::latest),
            self.retained_history.as_ref(),
        );
        self.current = None;
        self.history = None;
    }

    pub(super) fn render_body(&self, chart: AllowanceChart, cx: &mut Context<ReportsPage>) -> impl IntoElement {
        let now = Utc::now();
        let current = effective_reading(
            self.current.as_ref().and_then(PollLease::latest),
            self.retained_current.as_ref(),
        );
        let history = effective_reading(
            self.history.as_ref().and_then(PollLease::latest),
            self.retained_history.as_ref(),
        );
        let current_state = source_state(current.as_ref());
        let history_state = source_state(history.as_ref());
        let entries = current
            .as_ref()
            .and_then(|reading| reading.value.as_ref())
            .map(|reply| reply.entries.as_slice())
            .unwrap_or_default();
        let history = history.as_ref().and_then(|reading| reading.value.as_ref());
        let readings = Self::recent_readings(entries, history, now);
        let mut balances = div().flex().flex_col().gap(px(24.0)).w_full().min_w_0();
        if (readings.is_empty() || !matches!(current_state, SourceState::Loading))
            && (!matches!(current_state, SourceState::NoObservations) || readings.is_empty())
        {
            balances = balances.children(source_message(&current_state));
        }
        if readings.is_empty() || !matches!(history_state, SourceState::Loading) {
            balances = balances.children(source_message(&history_state));
        }
        if history.is_some_and(|data| data.report.truncated) {
            balances = balances.child(labels::TRUNCATED);
        }
        if readings.is_empty() && matches!(current_state, SourceState::Ready) {
            balances = balances.child(if entries.is_empty() {
                labels::NO_OBSERVATIONS
            } else {
                labels::ALLOWANCES_UNAVAILABLE
            });
        }
        balances = balances.children(
            readings
                .into_iter()
                .map(|(entry, at)| self.provider(entry, at, now, chart, cx)),
        );
        balances
    }

    /// Prefer the freshest usable provider observation, regardless of which report returned it.
    fn recent_readings<'a>(
        current: &'a [DiscussAllowanceProjection],
        history: Option<&'a AllowanceHistoryReply>,
        now: DateTime<Utc>,
    ) -> Vec<(&'a DiscussAllowanceProjection, DateTime<Utc>)> {
        let cutoff = now - TimeDelta::hours(24);
        let history = history
            .into_iter()
            .flat_map(|reply| &reply.report.rows)
            .flat_map(|row| &row.observations)
            .filter(|sample| sample.observed_at_ms >= cutoff.timestamp_millis())
            .map(|sample| &sample.projection);
        let mut readings = BTreeMap::new();
        for entry in current
            .iter()
            .chain(history)
            .filter(|entry| !unavailable(entry))
        {
            // Repeated snapshots of stale data must not move the original fetch time forward.
            let Some(at) = entry
                .fetched_at
                .as_deref()
                .and_then(parse_time)
                .map(|at| at.to_utc())
            else {
                continue;
            };
            if at < cutoff {
                continue;
            }
            let reading = readings
                .entry((entry.provider.as_str(), entry.account.as_deref()))
                .or_insert((entry, at));
            if at > reading.1 {
                *reading = (entry, at);
            }
        }
        readings.into_values().collect()
    }

    fn provider(
        &self,
        entry: &DiscussAllowanceProjection,
        observed_at: DateTime<Utc>,
        now: DateTime<Utc>,
        chart: AllowanceChart,
        cx: &mut Context<ReportsPage>,
    ) -> AnyElement {
        let catalog = self.domains.store.models();
        let catalog_id = entry.api_provider.as_deref();
        let name = catalog_id
            .and_then(|id| catalog.as_ref()?.provider_name(id))
            .unwrap_or(&entry.provider);
        let logo = catalog_id.and_then(|id| {
            self.domains
                .store
                .model_logo(self.domains.roots.cache_dir(), id)
        });
        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .py(px(16.0))
            .child(ProviderIcon::new(logo))
            .child(theme::section_heading(name.to_owned()));
        if entry.stale.is_some() {
            header = header.child(labels::STALE);
        }
        header = header.child(div().flex_1().h(px(1.0)).bg(cx.theme().border));
        let observation_color = if now - observed_at > TimeDelta::minutes(30) {
            cx.theme().warning
        } else {
            cx.theme().muted_foreground
        };
        header = header.child(
            div()
                .ml_auto()
                .text_size(px(12.0))
                .text_color(observation_color)
                .child(labels::observed_at(&observed_at)),
        );
        let mut card = div().child(header);
        if let Some(windows) = &entry.windows {
            for (index, window) in window_list(windows).into_iter().enumerate() {
                card = card.child(self.window_row(
                    entry,
                    WindowRow {
                        key: window.key,
                        name: window_display_name(&window),
                        window: window.window,
                    },
                    chart,
                    index == 0,
                    cx,
                ));
            }
        }
        card.child(self.saved_resets_footer(entry, cx))
            .into_any_element()
    }

    fn saved_resets_footer(&self, entry: &DiscussAllowanceProjection, cx: &mut Context<ReportsPage>) -> Div {
        let footer = div()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_color(cx.theme().muted_foreground);
        let actions = self.reset_actions(entry, cx);
        let credits = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(24.0))
            .children(entry.pools.iter().flatten().map(|pool| {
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
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(labels::prepaid_credits(&amount))
                    .children(
                        pool.expires_at
                            .as_deref()
                            .and_then(parse_time)
                            .map(|at| labels::expires(&at)),
                    )
            }));
        let Some(saved) = entry
            .saved_resets
            .as_ref()
            .filter(|saved| saved.available_count > 0)
        else {
            return footer
                .py(px(12.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(24.0))
                .child(labels::NO_SAVED_RESETS)
                .child(credits)
                .children(actions);
        };
        let key = (entry.provider.clone(), entry.account.clone());
        let open = self.expanded_resets.contains(&key);
        let id = ElementId::from((ElementId::from("allowance-resets"), entry.provider.clone()));
        let id = ElementId::from((id, entry.account.as_deref().unwrap_or_default().to_owned()));
        let mut expiries: Vec<_> = saved
            .credit_expiries
            .iter()
            .filter_map(|value| parse_time(value))
            .collect();
        expiries.sort_unstable();
        let missing = saved
            .available_count
            .saturating_sub(u32::try_from(expiries.len()).unwrap_or(u32::MAX));
        let dates = div()
            .flex()
            .flex_col()
            .gap_1()
            .children(expiries.iter().map(labels::expires))
            .children((missing > 0).then(|| labels::missing_reset_expiries(missing)));
        let soonest = saved
            .soonest_expires_at
            .as_deref()
            .and_then(parse_time)
            .or_else(|| expiries.first().copied());
        // One line: the count, its soonest expiry and the credits, then the reset action on the right beside the
        // accordion's caret.
        let heading = div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .child(labels::saved_resets(saved.available_count))
            .children(soonest.as_ref().map(labels::expires))
            .child(div().ml(px(16.0)).min_w_0().child(credits))
            .children(actions.map(|actions| div().ml_auto().flex_none().child(actions)));
        let page = cx.weak_entity();
        footer.child(
            Accordion::new(id)
                .bordered(false)
                .item(|item| item.title(heading).open(open).child(dates))
                .on_toggle_click(move |indices, _, cx| {
                    let _ = page.update(cx, |page, cx| {
                        if indices.is_empty() {
                            page.allowance.expanded_resets.remove(&key);
                        } else {
                            page.allowance.expanded_resets.insert(key.clone());
                        }
                        cx.notify();
                    });
                }),
        )
    }

    fn reset_actions(&self, entry: &DiscussAllowanceProjection, cx: &mut Context<ReportsPage>) -> Option<Div> {
        let Some(account) = entry.account.as_ref() else {
            return entry
                .saved_resets
                .as_ref()
                .filter(|saved| saved.available_count > 0)
                .map(|_| {
                    div()
                        .text_size(px(12.0))
                        .child(labels::RESET_ACCOUNT_UNAVAILABLE)
                });
        };
        self.domains.subscription.as_ref()?;
        let key = (entry.provider.clone(), account.clone());
        let reading = self.reset_reading(&key);
        let status = self.redemptions.get(&key);
        let (message, blocked) = match status {
            Some(Redemption::Pending) => (Some(labels::RESET_PENDING), true),
            Some(Redemption::Finished { after_ms, outcome }) => {
                let message = match outcome {
                    Some(SavedResetOutcome::Reset) => labels::RESET_USED,
                    Some(SavedResetOutcome::NothingToReset) => labels::RESET_NOTHING,
                    Some(SavedResetOutcome::NoCredit) => labels::RESET_NO_CREDIT,
                    Some(SavedResetOutcome::AlreadyRedeemed) => labels::RESET_ALREADY_USED,
                    None => labels::RESET_FAILED,
                };
                (Some(message), !reading.as_ref().is_some_and(|(_, at)| *at > *after_ms))
            }
            None => (None, false),
        };
        let kinds = reading
            .and_then(|(entry, _)| entry.saved_resets)
            .filter(|saved| saved.available_count > 0)
            .map(|saved| {
                if saved.kinds.is_empty() {
                    vec![None]
                } else {
                    saved
                        .kinds
                        .iter()
                        .filter(|kind| kind.available_count > 0)
                        .map(|kind| Some(kind.kind.clone()))
                        .collect()
                }
            })
            .unwrap_or_default();
        if message.is_none() && kinds.is_empty() {
            return None;
        }
        let id = ElementId::from((ElementId::from("allowance-reset-action"), entry.provider.clone()));
        let id = ElementId::from((id, account.clone()));
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(kinds.into_iter().enumerate().map(|(index, kind)| {
                    let key = key.clone();
                    Button::new(ElementId::from((id.clone(), index.to_string())))
                        .small()
                        .outline()
                        .label(labels::reset_action(kind.as_deref()))
                        .disabled(blocked)
                        .on_click(cx.listener(move |page, _, window, cx| {
                            cx.stop_propagation();
                            page.allowance
                                .confirm_reset(key.clone(), kind.clone(), window, cx);
                        }))
                }))
                .children(message),
        )
    }

    fn reset_reading(&self, key: &(String, String)) -> Option<(DiscussAllowanceProjection, i64)> {
        let reading = self.current.as_ref()?.latest()?;
        if reading.error.is_some() {
            return None;
        }
        let entry = reading.value?.entries.into_iter().find(|entry| {
            entry.provider == key.0
                && entry.account.as_ref() == Some(&key.1)
                && entry.stale.is_none()
                && entry.error.is_none()
                && entry.error_class.is_none()
        })?;
        let at = parse_time(entry.fetched_at.as_deref()?)?.timestamp_millis();
        Some((entry, at))
    }

    fn confirm_reset(
        &self,
        key: (String, String),
        kind: Option<String>,
        window: &mut Window,
        cx: &mut Context<ReportsPage>,
    ) {
        let page = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (page, key, kind) = (page.clone(), key.clone(), kind.clone());
            alert
                .title(labels::reset_action(kind.as_deref()))
                .description(labels::confirm_saved_reset(&key.0, &key.1))
                .confirm()
                .ok_text(labels::USE_SAVED_RESET)
                .cancel_text(labels::RESET_CANCEL)
                .on_ok(move |_, _, cx| {
                    let _ = page.update(cx, |page, cx| {
                        page.allowance
                            .use_saved_reset(key.clone(), kind.clone(), cx)
                    });
                    true
                })
        });
    }

    fn use_saved_reset(&mut self, key: (String, String), kind: Option<String>, cx: &mut Context<ReportsPage>) {
        let Some((entry, at)) = self.reset_reading(&key) else {
            return;
        };
        let Some(saved) = entry.saved_resets.as_ref() else {
            return;
        };
        let allowed = saved.available_count > 0
            && match &kind {
                Some(kind) => saved
                    .kinds
                    .iter()
                    .any(|item| &item.kind == kind && item.available_count > 0),
                None => saved.kinds.is_empty(),
            };
        if !allowed
            || self
                .redemptions
                .get(&key)
                .is_some_and(|status| match status {
                    Redemption::Pending => true,
                    Redemption::Finished { after_ms, .. } => at <= *after_ms,
                })
        {
            return;
        }
        let Some(service) = self.domains.subscription.clone() else {
            return;
        };
        self.redemptions.insert(key.clone(), Redemption::Pending);
        let input = UseSavedResetInput {
            provider: key.0.clone(),
            account: key.1.clone(),
            kind,
            request_id: Uuid::new_v4().to_string(),
        };
        let work = self
            .domains
            .runtime
            .spawn(async move { service.use_saved_reset(input).await });
        cx.spawn(async move |page, cx| {
            let (after_ms, outcome) = match work.await {
                Ok(Ok(reply)) => (reply.decided_at_ms.max(at), Some(reply.outcome)),
                _ => (Utc::now().timestamp_millis().max(at), None),
            };
            let _ = page.update(cx, |page, cx| {
                page.allowance
                    .redemptions
                    .insert(key, Redemption::Finished { after_ms, outcome });
                if let Some(lease) = &page.allowance.current {
                    lease.refresh();
                }
                if let Some(lease) = &page.allowance.history {
                    lease.refresh();
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn window_row(
        &self,
        entry: &DiscussAllowanceProjection,
        row: WindowRow<'_>,
        chart: AllowanceChart,
        first: bool,
        cx: &mut Context<ReportsPage>,
    ) -> AnyElement {
        let WindowRow { key, name, window } = row;
        let trend = self.trend(entry, key, window);
        let visual = match (chart, &trend) {
            (AllowanceChart::Burn, Some(trend)) => Self::burn_chart(Some(trend), first, cx),
            (AllowanceChart::Pace, Some(trend)) => Self::pace_bar(trend, cx),
            (AllowanceChart::Burn, None) => Self::burn_chart(None, first, cx),
            (AllowanceChart::Pace, None) => div()
                .w_full()
                .h(px(14.0))
                .rounded_full()
                .bg(cx.theme().border)
                .into_any_element(),
        };
        let mut figures = div()
            .w(px(150.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(24.0))
                            .child(theme::mono_text(labels::percent_used(window.used_percent))),
                    )
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::USED),
                    ),
            )
            .children(window.resets_at.as_deref().and_then(parse_time).map(|at| {
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::reset_moment(&at))
            }));
        if window.used_percent >= 100.0 {
            figures = figures.child(
                div()
                    .text_color(cx.theme().warning)
                    .child(labels::LIMIT_REACHED),
            );
        }
        div()
            .flex()
            .items_center()
            .gap(px(24.0))
            .when(!first, |row| row.border_t_1())
            .border_color(cx.theme().border)
            .py(px(16.0))
            .child(
                div()
                    .w(px(164.0))
                    .flex_shrink_0()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .text_size(px(16.0))
                    .child(name)
                    .children(window.window_minutes.map(labels::window_span)),
            )
            .child(div().flex_1().min_w_0().child(visual))
            .child(figures)
            .into_any_element()
    }

    /// The window's observations inside its current span, with its pace figures.
    fn trend(
        &self,
        entry: &DiscussAllowanceProjection,
        key: WindowKey<'_>,
        window: &DiscussAllowanceWindow,
    ) -> Option<Trend> {
        let pace = Pace::new(window, Utc::now().timestamp_millis())?;
        let history = effective_reading(
            self.history.as_ref().and_then(PollLease::latest),
            self.retained_history.as_ref(),
        )
        .and_then(|reading| reading.value);
        let samples = trend_samples(entry, key, &pace, history.as_ref(), Utc::now().timestamp_millis());
        Some(Trend { pace, samples })
    }

    /// Draw actual use and its lighter projection against the limit and even pace.
    fn burn_chart(trend: Option<&Trend>, first: bool, cx: &Context<ReportsPage>) -> AnyElement {
        let colour = trend.map_or(cx.theme().muted_foreground, |trend| pace_colour(trend.pace.tone(), cx));
        let guide = cx.theme().muted_foreground.opacity(0.6);
        let points: Vec<(f32, f32)> = trend
            .into_iter()
            .flat_map(|trend| {
                trend
                    .samples
                    .iter()
                    .map(|(at, used)| (trend.pace.x(*at), (used / 100.0).clamp(0.0, 1.0) as f32))
            })
            .collect();
        let projection = trend.map(|trend| {
            let pace = trend.pace;
            let now = (pace.elapsed as f32, (pace.used / 100.0) as f32);
            let end = if pace.projected > 100.0 && pace.used > 0.0 {
                ((pace.elapsed * 100.0 / pace.used) as f32, 1.0)
            } else {
                (1.0, (pace.projected / 100.0).clamp(0.0, 1.0) as f32)
            };
            (now, end)
        });
        let drawing = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let at = |(x, y): (f32, f32)| {
                    point(
                        bounds.left() + bounds.size.width * x,
                        bounds.bottom() - px(4.0) - (bounds.size.height - px(8.0)) * y,
                    )
                };
                let mut lines = PathBuilder::stroke(px(1.0));
                dashes(&mut lines, at((0.0, 1.0)), at((1.0, 1.0)), bounds.size.width);
                lines.move_to(at((0.0, 0.0)));
                lines.line_to(at((1.0, 1.0)));
                lines.move_to(at((0.0, 0.0)));
                lines.line_to(at((1.0, 0.0)));
                if let Ok(path) = lines.build() {
                    window.paint_path(path, guide);
                }
                if let (Some(first), Some(last)) = (points.first(), points.last()) {
                    let mut area = PathBuilder::fill();
                    area.move_to(at((first.0, 0.0)));
                    for sample in &points {
                        area.line_to(at(*sample));
                    }
                    area.line_to(at((last.0, 0.0)));
                    area.close();
                    if let Ok(path) = area.build() {
                        window.paint_path(path, colour.opacity(0.28));
                    }
                    let mut line = PathBuilder::stroke(px(3.0));
                    line.move_to(at(*first));
                    for sample in &points[1..] {
                        line.line_to(at(*sample));
                    }
                    if let Ok(path) = line.build() {
                        window.paint_path(path, colour);
                    }
                }
                if let Some((now, end)) = projection {
                    let mut area = PathBuilder::fill();
                    area.move_to(at((now.0, 0.0)));
                    area.line_to(at(now));
                    area.line_to(at(end));
                    area.line_to(at((end.0, 0.0)));
                    area.close();
                    if let Ok(path) = area.build() {
                        window.paint_path(path, colour.opacity(0.1));
                    }
                    let mut line = PathBuilder::stroke(px(1.0));
                    dotted(
                        &mut line,
                        at(now),
                        at(end),
                        bounds.size.width * (end.0 - now.0).max(0.0),
                    );
                    if let Ok(path) = line.build() {
                        window.paint_path(path, colour.opacity(0.5));
                    }
                    for (centre, radius, hollow) in [(now, 4.0, false), (end, 3.0, true)] {
                        let mut dot = if hollow {
                            PathBuilder::stroke(px(1.0))
                        } else {
                            PathBuilder::fill()
                        };
                        let centre = at(centre);
                        for step in 0..12 {
                            let angle = step as f32 * std::f32::consts::TAU / 12.0;
                            let corner =
                                point(centre.x + px(radius * angle.cos()), centre.y + px(radius * angle.sin()));
                            if step == 0 {
                                dot.move_to(corner)
                            } else {
                                dot.line_to(corner)
                            }
                        }
                        dot.close();
                        if let Ok(path) = dot.build() {
                            window.paint_path(path, if hollow { colour.opacity(0.5) } else { colour });
                        }
                    }
                }
            },
        )
        .w_full()
        .h(px(64.0));
        div()
            .relative()
            .w_full()
            .child(drawing)
            .when(first, |view| {
                view.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .text_size(px(12.0))
                        .text_color(guide)
                        .child(labels::LIMIT),
                )
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .top(px(24.0))
                        .text_size(px(12.0))
                        .text_color(guide)
                        .child(labels::PACE),
                )
            })
            .into_any_element()
    }

    /// Draw the shared pace bar, projection and daily use on one time scale.
    fn pace_bar(trend: &Trend, cx: &Context<ReportsPage>) -> AnyElement {
        let colour = pace_colour(trend.pace.tone(), cx);
        let theme = cx.theme();
        let actual = (trend.pace.used / 100.0).clamp(0.0, 1.0) as f32;
        let projected = (trend.pace.projected / 100.0)
            .clamp(0.0, 1.0)
            .max(f64::from(actual)) as f32;
        let line = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let y = bounds.top() + bounds.size.height * 0.5;
                let mut path = PathBuilder::stroke(px(1.0));
                dashes(
                    &mut path,
                    point(bounds.left() + bounds.size.width * actual, y),
                    point(bounds.left() + bounds.size.width * projected, y),
                    bounds.size.width * (projected - actual),
                );
                if let Ok(path) = path.build() {
                    window.paint_path(path, colour);
                }
            },
        )
        .w_full()
        .h(px(14.0));
        let track = div()
            .relative()
            .w_full()
            .h(px(14.0))
            .child(AllowanceBar::new(&trend.pace, colour).track_start(projected))
            .child(div().absolute().top_0().left_0().w_full().child(line));
        let pace = div().relative().w_full().h(px(20.0)).child(
            div()
                .absolute()
                .top_0()
                .left(relative(trend.pace.elapsed.clamp(0.0, 1.0) as f32))
                .ml(px(6.0))
                .text_size(px(12.0))
                .text_color(theme.muted_foreground)
                .child(labels::PACE),
        );
        let duration = trend.pace.reset_ms - trend.pace.start_ms;
        let mut daily = BTreeMap::<i64, f64>::new();
        for (at, used) in &trend.samples {
            if *at < trend.pace.reset_ms {
                let day = (at - trend.pace.start_ms) / 86_400_000;
                daily
                    .entry(day)
                    .and_modify(|known| *known = known.max(*used))
                    .or_insert(*used);
            }
        }
        let mut previous = 0.0;
        let increments: Vec<(i64, f64)> = daily
            .into_iter()
            .map(|(day, used)| {
                let increment = (used - previous).max(0.0);
                previous = used;
                (day, increment)
            })
            .collect();
        let peak = increments
            .iter()
            .fold(0.0_f64, |peak, (_, value)| peak.max(*value));
        let histogram = (duration > 86_400_000).then(|| {
            let pace = trend.pace;
            let axis_colour = theme.border;
            let axis = canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let days = duration / 86_400_000;
                    let mut marks = PathBuilder::stroke(px(1.0));
                    // At subpixel density a tick cannot be distinguished from its neighbour.
                    let stride = (days / (bounds.size.width.as_f32().max(1.0) as i64)).max(1);
                    let mut day = 0_i64;
                    while day <= days {
                        let at = pace.start_ms.saturating_add(day.saturating_mul(86_400_000));
                        let x = bounds.left() + bounds.size.width * pace.x(at);
                        marks.move_to(point(x, bounds.bottom()));
                        marks.line_to(point(x, bounds.bottom() - px(3.0)));
                        day = day.saturating_add(stride);
                    }
                    if let Ok(path) = marks.build() {
                        window.paint_path(path, axis_colour);
                    }
                },
            )
            .w_full()
            .h(px(20.0));
            div()
                .mt(px(8.0))
                .h(px(20.0))
                .relative()
                .border_b_1()
                .border_color(theme.border)
                .child(div().absolute().top_0().left_0().w_full().child(axis))
                .children(increments.iter().map(|(day, increment)| {
                    let height = if peak > 0.0 {
                        (20.0 * increment / peak).max(2.0) as f32
                    } else {
                        0.0
                    };
                    let at = trend
                        .pace
                        .start_ms
                        .saturating_add(day.saturating_mul(86_400_000))
                        .saturating_add(43_200_000);
                    div()
                        .absolute()
                        .bottom_0()
                        .left(relative(trend.pace.x(at)))
                        .w(px(8.0))
                        .h(px(height))
                        .bg(colour.opacity(0.5))
                }))
        });
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(pace)
            .child(track)
            .children(histogram)
            .into_any_element()
    }
}

/// Adds a dashed line from `from` to `to`, one dash per ~9px of `length`.
fn dashes(path: &mut PathBuilder, from: Point<Pixels>, to: Point<Pixels>, length: Pixels) {
    let count = (length.as_f32() / 9.0).max(1.0) as usize;
    let along = |fraction: f32| point(from.x + (to.x - from.x) * fraction, from.y + (to.y - from.y) * fraction);
    for index in 0..count {
        path.move_to(along(index as f32 / count as f32));
        path.line_to(along((index as f32 + 0.55) / count as f32));
    }
}

fn dotted(path: &mut PathBuilder, from: Point<Pixels>, to: Point<Pixels>, length: Pixels) {
    let count = (length.as_f32() / 4.0).max(1.0) as usize;
    let along = |fraction: f32| point(from.x + (to.x - from.x) * fraction, from.y + (to.y - from.y) * fraction);
    for index in 0..count {
        path.move_to(along(index as f32 / count as f32));
        path.line_to(along((index as f32 + 0.25) / count as f32));
    }
}

fn effective_reading<T: Clone>(
    reading: Option<PollReading<T>>,
    retained: Option<&PollReading<T>>,
) -> Option<PollReading<T>> {
    match reading {
        Some(mut reading) => {
            if reading.value.is_none() {
                reading.value = retained.and_then(|previous| previous.value.clone());
            }
            Some(reading)
        }
        None => retained.cloned(),
    }
}

fn trend_samples(
    entry: &DiscussAllowanceProjection,
    key: WindowKey<'_>,
    pace: &Pace,
    history: Option<&AllowanceHistoryReply>,
    now: i64,
) -> Vec<(i64, f64)> {
    let candidates = history
        .into_iter()
        .flat_map(|reply| &reply.report.rows)
        .flat_map(|row| &row.observations)
        .filter(|sample| sample.provider == entry.provider && sample.projection.account == entry.account)
        .filter_map(|sample| {
            let window = sample
                .projection
                .windows
                .as_ref()
                .and_then(|windows| find_window(windows, key))?;
            let reset = window
                .resets_at
                .as_deref()
                .and_then(parse_time)
                .map(|at| at.timestamp_millis());
            Some((sample.observed_at_ms, window.used_percent, reset))
        });
    select_samples(candidates, pace.start_ms, pace.reset_ms, now, pace.used)
}

fn select_samples(
    samples: impl Iterator<Item = (i64, f64, Option<i64>)>,
    start: i64,
    reset: i64,
    now: i64,
    used: f64,
) -> Vec<(i64, f64)> {
    let mut selected: Vec<_> = samples
        .filter(|(at, percent, sample_reset)| {
            (start..=reset).contains(at)
                && percent.is_finite()
                && sample_reset.is_none_or(|at| at.abs_diff(reset) <= 3_600_000)
        })
        .map(|(at, percent, _)| (at, percent))
        .collect();
    let now = now.clamp(start, reset);
    if selected.iter().all(|sample| sample.0 < now) {
        selected.push((now, used));
    }
    selected.sort_by_key(|sample| sample.0);
    selected
}

fn source_state<T>(reading: Option<&PollReading<T>>) -> SourceState {
    match reading {
        Some(reading) if reading.value.is_some() && reading.error.is_some() => SourceState::Failed(
            reading
                .error
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
        ),
        Some(reading) if reading.value.is_some() => SourceState::Ready,
        Some(reading) => match &reading.error {
            Some(error) if error.accounting_unavailable => SourceState::NoObservations,
            Some(error) => SourceState::Failed(error.to_string()),
            None => SourceState::Loading,
        },
        None => SourceState::Loading,
    }
}

fn source_message(state: &SourceState) -> Option<String> {
    match state {
        SourceState::Loading => Some(labels::LOADING.to_owned()),
        SourceState::Failed(error) => Some(labels::error(error)),
        SourceState::NoObservations => Some(labels::NO_OBSERVATIONS.to_owned()),
        SourceState::Ready => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reports::queries::{AllowanceHistoryReport, AllowanceHistoryRow, AllowanceSample};
    use corv::DiscussError;
    use hades::utils::error::YachError;
    use hermes::PollError;

    fn entry(provider: &str, account: &str, fetched: &str) -> DiscussAllowanceProjection {
        DiscussAllowanceProjection {
            provider: provider.into(),
            display_provider: provider.into(),
            api_provider: None,
            account: Some(account.into()),
            account_info: None,
            fetched_at: Some(fetched.into()),
            stale: None,
            error: None,
            error_class: None,
            windows: None,
            pools: None,
            saved_resets: None,
        }
    }

    #[test]
    fn recent_readings_choose_newest_usable_per_account_within_day() {
        let now = parse_time("2026-01-03T12:00:00Z").unwrap().to_utc();
        let old = entry("p", "old", "2026-01-02T11:59:59Z");
        let current = vec![entry("p", "a", "2026-01-03T10:00:00Z"), old];
        let newest = entry("p", "a", "2026-01-03T11:00:00Z");
        let other = entry("p", "b", "2026-01-03T09:00:00Z");
        let mut unavailable = entry("p", "c", "2026-01-03T11:00:00Z");
        unavailable.error = Some("failed".into());
        let history = AllowanceHistoryReply {
            report: AllowanceHistoryReport {
                truncated: false,
                rows: vec![AllowanceHistoryRow {
                    observations: vec![newest, other, unavailable]
                        .into_iter()
                        .map(|projection| AllowanceSample {
                            provider: projection.provider.clone(),
                            observed_at_ms: now.timestamp_millis(),
                            projection,
                        })
                        .collect(),
                }],
            },
        };
        let actual = AllowanceState::recent_readings(&current, Some(&history), now);
        assert_eq!(
            actual
                .iter()
                .map(|(entry, _)| (entry.account.as_deref().unwrap(), entry.fetched_at.as_deref().unwrap()))
                .collect::<Vec<_>>(),
            vec![("a", "2026-01-03T11:00:00Z"), ("b", "2026-01-03T09:00:00Z")]
        );
    }

    #[test]
    fn samples_exclude_other_windows_and_outside_span() {
        let samples = vec![
            (-1, 1.0, Some(10_000_000)),
            (1, 2.0, Some(6_399_999)),
            (2, 3.0, Some(6_400_000)),
            (11_000_000, 4.0, None),
        ];
        assert_eq!(
            select_samples(samples.into_iter(), 0, 10_000_000, 5, 9.0),
            vec![(2, 3.0), (5, 9.0)]
        );
        assert_eq!(
            select_samples(vec![(6, 4.0, None)].into_iter(), 0, 10, 5, 9.0),
            vec![(6, 4.0)]
        );
    }

    #[test]
    fn source_failures_remain_visible_with_retained_values() {
        let failure = PollError::from(YachError::Discuss(DiscussError::UnsupportedCapability {
            capability: "offline".into(),
        }));
        let saved = PollReading {
            value: Some(42),
            error: None,
            read_at_ms: 1,
        };
        let failed = PollReading {
            value: None,
            error: Some(failure),
            read_at_ms: 2,
        };
        assert!(matches!(source_state::<i32>(None), SourceState::Loading));
        assert!(matches!(source_state(Some(&failed)), SourceState::Failed(_)));
        let restored = effective_reading(Some(failed), Some(&saved)).unwrap();
        assert_eq!(restored.value, Some(42));
        assert!(matches!(source_state(Some(&restored)), SourceState::Failed(_)));
        assert!(source_message(&source_state(Some(&restored))).is_some());
        assert!(matches!(source_state(Some(&saved)), SourceState::Ready));
        let missing = PollReading::<i32> {
            value: None,
            error: Some(PollError::from(YachError::Discuss(DiscussError::AccountingUnavailable))),
            read_at_ms: 0,
        };
        assert!(matches!(source_state(Some(&missing)), SourceState::NoObservations));
        assert_eq!(effective_reading(None, Some(&saved)).unwrap().value, Some(42));
    }
}
