use std::collections::{BTreeMap, BTreeSet};

use aves_utils::{SavedResetOutcome, UseSavedResetInput};
use chrono::{DateTime, FixedOffset, TimeDelta, Utc};
use corv::{DiscussAllowanceProjection, DiscussAllowanceWindow, DiscussAllowanceWindows, DiscussError};
use gpui::{
    AnyElement, Context, Div, ElementId, IntoElement, ParentElement as _, PathBuilder, Pixels, Point, Styled as _,
    Window, canvas, div, point, px, relative,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, accordion::Accordion};
use uuid::Uuid;

use hades::utils::error::YachError;
use {
    crate::application::shell::services::DomainServices,
    crate::application::theme,
    crate::components::{Button, ProviderIcon},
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

/// Which pace visual each allowance window shows; the user compares both.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AllowanceChart {
    Burn,
    Pace,
}

/// One window's use over its current span, measured against even pace.
struct Trend {
    start: i64,
    reset: i64,
    samples: Vec<(i64, f64)>,
    elapsed: f64,
    used: f64,
    projected: f64,
}

impl Trend {
    /// Fraction of the window a timestamp sits at.
    fn x(&self, at: i64) -> f32 {
        ((at - self.start) as f64 / (self.reset - self.start) as f64).clamp(0.0, 1.0) as f32
    }

    /// Green by default, orange when projected to run out, blue when running cold; projections count after 10% elapsed.
    #[expect(
        clippy::disallowed_types,
        reason = "Maps allowance pace to existing semantic chart colors for painting"
    )]
    fn colour(&self, cx: &Context<ReportsPage>) -> gpui::Hsla {
        let theme = cx.theme();
        if self.elapsed < 0.1 {
            theme.success
        } else if self.projected > 100.0 {
            theme.warning
        } else if self.projected < 50.0 {
            theme.blue
        } else {
            theme.success
        }
    }
}

pub(super) struct AllowanceState {
    domains: DomainServices,
    generation: u64,
    current_state: SourceState,
    history_state: SourceState,
    current: Option<CurrentAllowanceReply>,
    history: Option<AllowanceHistoryReply>,
    last_fetched: Option<DateTime<Utc>>,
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
            generation: 0,
            current_state: SourceState::Loading,
            history_state: SourceState::Loading,
            current: None,
            history: None,
            last_fetched: None,
            expanded_resets: BTreeSet::new(),
            redemptions: BTreeMap::new(),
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

    pub(super) fn render_body(&self, chart: AllowanceChart, cx: &mut Context<ReportsPage>) -> impl IntoElement {
        let now = Utc::now();
        let entries = self
            .current
            .as_ref()
            .map(|reply| reply.entries.as_slice())
            .unwrap_or_default();
        let readings = self.recent_readings(entries, now);
        let mut balances = div().flex().flex_col().gap(px(24.0)).w_full().min_w_0();
        if !matches!(self.current_state, SourceState::NoObservations) || readings.is_empty() {
            balances = balances.children(source_message(&self.current_state));
        }
        balances = balances.children(source_message(&self.history_state));
        if self
            .history
            .as_ref()
            .is_some_and(|data| data.report.truncated)
        {
            balances = balances.child(labels::TRUNCATED);
        }
        if readings.is_empty() && matches!(self.current_state, SourceState::Ready) {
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
        &'a self,
        current: &'a [DiscussAllowanceProjection],
        now: DateTime<Utc>,
    ) -> Vec<(&'a DiscussAllowanceProjection, DateTime<Utc>)> {
        let cutoff = now - TimeDelta::hours(24);
        let history = self
            .history
            .iter()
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
            .px(px(20.0))
            .py(px(16.0))
            .child(ProviderIcon::new(logo))
            .child(theme::section_heading(name.to_owned()));
        if entry.stale.is_some() {
            header = header.child(labels::STALE);
        }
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
        let mut card = div()
            .border_1()
            .border_color(cx.theme().border)
            .child(header);
        if let Some(windows) = &entry.windows {
            for (key, name, window) in window_list(windows) {
                card = card.child(self.window_row(entry, key, name, window, chart, cx));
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
                .px(px(20.0))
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
        footer.px(px(20.0)).child(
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
                (Some(message), !reading.is_some_and(|(_, at)| at > *after_ms))
            }
            None => (None, false),
        };
        let kinds = reading
            .and_then(|(entry, _)| entry.saved_resets.as_ref())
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

    fn reset_reading(&self, key: &(String, String)) -> Option<(&DiscussAllowanceProjection, i64)> {
        if !matches!(self.current_state, SourceState::Ready) {
            return None;
        }
        let entry = self.current.as_ref()?.entries.iter().find(|entry| {
            entry.provider == key.0
                && entry.account.as_ref() == Some(&key.1)
                && entry.stale.is_none()
                && entry.error.is_none()
                && entry.error_class.is_none()
        })?;
        Some((entry, parse_time(entry.fetched_at.as_deref()?)?.timestamp_millis()))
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
                page.allowance.fetch(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn window_row(
        &self,
        entry: &DiscussAllowanceProjection,
        key: WindowKey<'_>,
        name: String,
        window: &DiscussAllowanceWindow,
        chart: AllowanceChart,
        cx: &mut Context<ReportsPage>,
    ) -> AnyElement {
        let trend = self.trend(entry, key, window);
        let visual = match (chart, &trend) {
            (AllowanceChart::Burn, Some(trend)) => Self::burn_chart(trend, cx),
            (AllowanceChart::Pace, Some(trend)) => Self::pace_bar(trend, cx),
            (_, None) => div().h(px(64.0)).into_any_element(),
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
            .border_t_1()
            .border_color(cx.theme().border)
            .px(px(20.0))
            .py(px(16.0))
            .child(
                div()
                    .w(px(164.0))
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
        let reset = window
            .resets_at
            .as_deref()
            .and_then(parse_time)?
            .timestamp_millis();
        let duration = window
            .window_minutes?
            .checked_mul(60_000)
            .filter(|duration| *duration > 0)?;
        let start = reset.checked_sub(duration)?;
        // A sample belongs to this window only when it reported the same reset; earlier windows' levels would
        // otherwise draw a spike at the start.
        let same_window = |sample: &DiscussAllowanceWindow| {
            sample
                .resets_at
                .as_deref()
                .and_then(parse_time)
                .is_none_or(|at| (at.timestamp_millis() - reset).abs() <= 3_600_000)
        };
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
                    .filter(|window| same_window(window))
                    .map(|window| (sample.observed_at_ms, window.used_percent))
            })
            .filter(|(at, percent)| (start..=reset).contains(at) && percent.is_finite())
            .collect::<Vec<_>>();
        let used = if window.used_percent.is_finite() {
            window.used_percent.clamp(0.0, 100.0)
        } else {
            0.0
        };
        let now = Utc::now().timestamp_millis().clamp(start, reset);
        if samples.iter().all(|sample| sample.0 < now) {
            samples.push((now, used));
        }
        samples.sort_by_key(|sample| sample.0);
        let elapsed = (now - start) as f64 / duration as f64;
        let projected = if elapsed > 0.0 { used / elapsed } else { 0.0 };
        Some(Trend {
            start,
            reset,
            samples,
            elapsed,
            used,
            projected,
        })
    }

    /// Option A: filled use up to now, the even-pace diagonal, a dashed projection to the reset and the 100% line.
    fn burn_chart(trend: &Trend, cx: &Context<ReportsPage>) -> AnyElement {
        let colour = trend.colour(cx);
        let guide = cx.theme().muted_foreground.opacity(0.6);
        let points: Vec<(f32, f32)> = trend
            .samples
            .iter()
            .map(|(at, used)| (trend.x(*at), (used / 100.0).clamp(0.0, 1.0) as f32))
            .collect();
        let now = (trend.elapsed as f32, (trend.used / 100.0) as f32);
        let end = if trend.projected > 100.0 && trend.used > 0.0 {
            ((trend.elapsed * 100.0 / trend.used) as f32, 1.0)
        } else {
            (1.0, (trend.projected / 100.0).clamp(0.0, 1.0) as f32)
        };
        let hot = trend.projected > 100.0 && trend.elapsed >= 0.1;
        canvas(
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
                    let mut line = PathBuilder::stroke(px(2.0));
                    line.move_to(at(*first));
                    for sample in &points[1..] {
                        line.line_to(at(*sample));
                    }
                    if let Ok(path) = line.build() {
                        window.paint_path(path, colour);
                    }
                }
                let mut projection = PathBuilder::stroke(px(1.5));
                dashes(
                    &mut projection,
                    at(now),
                    at(end),
                    bounds.size.width * (end.0 - now.0).max(0.0),
                );
                if let Ok(path) = projection.build() {
                    window.paint_path(path, colour);
                }
                for (centre, radius) in [(now, 4.0), (end, 3.5)]
                    .into_iter()
                    .take(if hot { 2 } else { 1 })
                {
                    let mut dot = PathBuilder::fill();
                    let centre = at(centre);
                    for step in 0..12 {
                        let angle = step as f32 * std::f32::consts::TAU / 12.0;
                        let corner = point(centre.x + px(radius * angle.cos()), centre.y + px(radius * angle.sin()));
                        if step == 0 {
                            dot.move_to(corner)
                        } else {
                            dot.line_to(corner)
                        }
                    }
                    dot.close();
                    if let Ok(path) = dot.build() {
                        window.paint_path(path, colour);
                    }
                }
            },
        )
        .w_full()
        .h(px(64.0))
        .into_any_element()
    }

    /// Option B: a thick bar with use, a ghost to projected use, a tick at today's even pace, and daily use beneath.
    fn pace_bar(trend: &Trend, cx: &Context<ReportsPage>) -> AnyElement {
        let colour = trend.colour(cx);
        let theme = cx.theme();
        let fraction = |value: f64| relative((value / 100.0).clamp(0.0, 1.0) as f32);
        let track = div()
            .relative()
            .w_full()
            .h(px(14.0))
            .rounded_full()
            .bg(theme.border)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(fraction(trend.projected))
                    .rounded_full()
                    .bg(colour.opacity(0.35)),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(fraction(trend.used))
                    .rounded_full()
                    .bg(colour),
            )
            .child(
                div()
                    .absolute()
                    .top(px(-3.0))
                    .left(relative(trend.elapsed.clamp(0.0, 1.0) as f32))
                    .w(px(2.0))
                    .h(px(20.0))
                    .bg(theme.foreground),
            );
        let pace = div().relative().w_full().h(px(20.0)).child(
            div()
                .absolute()
                .top_0()
                .left(relative(trend.elapsed.clamp(0.0, 1.0) as f32))
                .ml(px(6.0))
                .text_size(px(12.0))
                .text_color(theme.muted_foreground)
                .child(labels::PACE),
        );
        let days = ((trend.reset - trend.start) / 86_400_000).clamp(0, 31) as usize;
        let mut daily = vec![None::<f64>; days];
        for (at, used) in &trend.samples {
            if let Some(day) = daily.get_mut(((at - trend.start) / 86_400_000) as usize) {
                *day = Some(day.map_or(*used, |known| known.max(*used)));
            }
        }
        let mut previous = 0.0;
        let increments: Vec<Option<f64>> = daily
            .iter()
            .map(|day| {
                day.map(|used| {
                    let increment = (used - previous).max(0.0);
                    previous = used;
                    increment
                })
            })
            .collect();
        let peak = increments
            .iter()
            .flatten()
            .fold(0.0_f64, |peak, value| peak.max(*value));
        let histogram = (days > 1).then(|| {
            div()
                .mt(px(8.0))
                .h(px(20.0))
                .flex()
                .items_end()
                .gap(px(4.0))
                .children(increments.iter().map(|increment| {
                    let height = match increment {
                        Some(value) if peak > 0.0 => (20.0 * value / peak).max(2.0) as f32,
                        _ => 0.0,
                    };
                    div().w(px(12.0)).h(px(height)).bg(colour.opacity(0.5))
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

fn unavailable(entry: &DiscussAllowanceProjection) -> bool {
    entry.error.is_some() || entry.error_class.is_some()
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
