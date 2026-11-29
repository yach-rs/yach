use chrono::{DateTime, FixedOffset, Utc};
use chrono_humanize::HumanTime;

pub(crate) const MENU: &str = "Reports";
pub(crate) const OPEN_MENU: &str = "Open Reports Menu";
pub const TAB_USAGE: &str = "Usage";
pub(crate) const ALLOWANCE_BURN: &str = "Allowance Burn";
pub(crate) const ALLOWANCE_PACE: &str = "Allowance Pace";
pub const TAB_VELOCITY: &str = "Velocity";
pub const REFRESH: &str = "Refresh";
pub const NEVER_FETCHED: &str = "Never fetched";
pub const LOADING: &str = "Loading reports…";
pub const TRUNCATED: &str = "Results are truncated; some records are not shown.";
pub const UNAVAILABLE: &str = "—";
pub const PERIOD_7D: &str = "7d";
pub const PERIOD_30D: &str = "30d";
pub const PERIOD_90D: &str = "90d";
pub const PERIOD_4W: &str = "4w";
pub const PERIOD_CUSTOM: &str = "Custom";
pub const RANGE_INVALID: &str = "The start date must not be after the end date.";

pub const LIMIT_REACHED: &str = "Limit reached";
pub const STALE: &str = "Stale observation";
pub const NO_OBSERVATIONS: &str = "No allowance observations recorded.";
pub const NO_SAVED_RESETS: &str = "No saved resets";
pub(crate) const USE_SAVED_RESET: &str = "Use saved reset";
pub(crate) const RESET_ACCOUNT_UNAVAILABLE: &str = "Reset unavailable: account not identified";
pub(crate) const RESET_PENDING: &str = "Using saved reset…";
pub(crate) const RESET_USED: &str = "Saved reset used.";
pub(crate) const RESET_NOTHING: &str = "No eligible usage to reset.";
pub(crate) const RESET_NO_CREDIT: &str = "No saved reset available.";
pub(crate) const RESET_ALREADY_USED: &str = "This reset was already redeemed.";
pub(crate) const RESET_FAILED: &str = "Could not confirm the reset. Refresh before trying again.";
pub(crate) const RESET_CANCEL: &str = "Cancel";

pub(crate) fn reset_action(kind: Option<&str>) -> String {
    match kind {
        Some(kind) => format!("{USE_SAVED_RESET}: {}", kind.replace('_', " ")),
        None => USE_SAVED_RESET.to_owned(),
    }
}

pub(crate) fn confirm_saved_reset(provider: &str, account: &str) -> String {
    format!("Spend one saved reset for {provider} ({account})? This cannot be undone.")
}
pub const USED: &str = "used";
pub const PACE: &str = "pace";
pub const RESET_EXPIRY_UNAVAILABLE: &str = "Expiry unavailable";
pub const ALLOWANCES_UNAVAILABLE: &str = "No provider allowance could be read.";
pub const WINDOW_PRIMARY: &str = "Primary";
pub const WINDOW_SECONDARY: &str = "Secondary";
pub const WINDOW_TERTIARY: &str = "Tertiary";
pub const WINDOW_EXTRA: &str = "Additional limit";
pub const UNLIMITED: &str = "Unlimited";

pub const USAGE_TITLE: &str = "Usage";
pub const USAGE_SUBTITLE: &str = "Daily token usage across all providers.";
pub const BREAKDOWN_TITLE: &str = "Provider breakdown";
pub const DETAILS_TITLE: &str = "Breakdown";
pub const GROUP_BY: &str = "Group by";
pub const SHOW: &str = "Show";
pub const PROVIDER: &str = "Provider";
pub const MODEL: &str = "Model";
pub const SESSION: &str = "Session";
pub const METRIC_TOKENS: &str = "Tokens";
pub const METRIC_RATE: &str = "Tokens/sec";
pub const METRIC_COST: &str = "Cost";
pub const METRIC_CACHE: &str = "Cached read %";
pub const TURNS: &str = "Turns";
pub const SPLIT_PROVIDER: &str = "Split by provider";
pub const CLOSE_BREAKDOWN: &str = "Close breakdown";
pub const SORT_ASCENDING: &str = "Sort ascending";
pub const SORT_DESCENDING: &str = "Sort descending";
pub const FILTER_PROVIDER: &str = "Filter provider";
pub const FILTER_MODEL: &str = "Filter model";

pub fn remove_filter(kind: &str, value: &str) -> String {
    format!("Remove {kind} filter: {value}")
}
pub const BREAKDOWN_SUBTITLE: &str = "Token usage by provider.";
pub const LEGEND_HEADING: &str = "Token mix";
pub const CATEGORY_INPUT: &str = "Input";
pub const CATEGORY_OUTPUT: &str = "Output";
pub const CATEGORY_THOUGHT: &str = "Thought";
pub const CATEGORY_CACHED_READ: &str = "Cached read";
pub const CATEGORY_CACHED_WRITE: &str = "Cached write";
pub const SUMMARY_TOKENS: &str = "tokens";
pub const SUMMARY_TURNS: &str = "turns";
pub const SUMMARY_CACHED_READ: &str = "cached read";
pub const SUMMARY_TOKENS_PER_SECOND: &str = "tokens/sec";
pub const SUMMARY_COST: &str = "Calculated cost";
pub const EMPTY_PERIOD: &str = "No usage recorded in this period.";

pub const VELOCITY_TITLE: &str = "Where time went";
pub const VELOCITY_SUBTITLE: &str = "Elapsed time for completed tickets, broken down by flows and gate waits.";
pub const SCOPE_ALL: &str = "All projects";
pub const AXIS_CAPTION: &str = "Hours since first flow started";
pub const LEGEND_FLOW: &str = "Flow segment";
pub const LEGEND_GATE_WAIT: &str = "Gate wait";
pub const LEGEND_UNAVAILABLE: &str = "Unavailable";
pub const PARTIAL: &str = "Partial timing";
pub const OVERLAP_PARTIAL: &str = "Overlapping timing; category totals unavailable";
pub const REMOTE_TIMING_UNAVAILABLE: &str = "Remote execution timing is unavailable in this release.";
pub const EMPTY_VELOCITY: &str = "No completed tickets in this period.";
pub const UNTIMED: &str = "Timing unavailable";

/// Formats the time of the last successful report read.
pub fn last_fetched(at: &DateTime<Utc>) -> String {
    format!("Fetched {}", at.format("%b %-d %H:%M UTC"))
}

pub fn allowance_last_fetched(at: &DateTime<Utc>) -> String {
    format!("Fetched {}", HumanTime::from(*at - Utc::now()))
}

/// Formats the time of the provider observation, not the report read.
pub fn observed_at(at: &DateTime<Utc>) -> String {
    format!("Observed {}", HumanTime::from(*at - Utc::now()))
}

/// Describes an unsuccessful report read.
pub fn error(detail: &str) -> String {
    format!("Could not load report: {detail}")
}

/// Formats an allowance's used percentage.
pub fn percent_used(percent: f64) -> String {
    if percent.is_finite() {
        format!("{percent:.0}%")
    } else {
        UNAVAILABLE.to_owned()
    }
}

/// Labels the provider's reported prepaid credit balance.
pub fn prepaid_credits(amount: &str) -> String {
    format!("{amount} prepaid credits")
}

/// Labels saved resets separately from scheduled resets.
pub fn saved_resets(count: u32) -> String {
    format!("{count} saved {}", if count == 1 { "reset" } else { "resets" })
}

/// A count of saved resets without a reported expiration date.
pub fn missing_reset_expiries(count: u32) -> String {
    format!("{} — {RESET_EXPIRY_UNAVAILABLE}", saved_resets(count))
}

/// Formats the next reset relative to now.
pub fn reset_moment(at: &DateTime<FixedOffset>) -> String {
    format!("Resets {}", HumanTime::from(at.to_utc() - Utc::now()))
}

/// Formats a provider's window kind for display.
pub fn window_name(kind: &str) -> String {
    match kind {
        "5h" | "five_hour" | "5_hour" => "5-hour".to_owned(),
        _ => {
            let name = kind.replace('_', " ");
            let mut chars = name.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
    }
}

/// Formats a window length in the largest evenly divisible unit.
pub fn window_span(minutes: i64) -> String {
    if minutes != 0 && minutes % 1440 == 0 {
        format!("{}d", minutes / 1440)
    } else if minutes != 0 && minutes % 60 == 0 {
        format!("{}h", minutes / 60)
    } else {
        format!("{minutes}m")
    }
}

/// Formats minor units with at most two decimal places, rounded half-up.
pub fn pool_amount(minor: i64, exponent: u8, unit: &str) -> String {
    let precision = exponent.min(2);
    let amount = minor.unsigned_abs();
    let rounded = match 10_u64.checked_pow(u32::from(exponent - precision)) {
        Some(divisor) => amount / divisor + u64::from(amount % divisor >= divisor / 2 && divisor > 1),
        None => 0,
    };
    let scale = 10_u64.pow(u32::from(precision));
    let sign = if minor < 0 && rounded != 0 { "-" } else { "" };
    let whole = count(rounded / scale);
    let number = if precision == 0 {
        format!("{sign}{whole}")
    } else {
        format!(
            "{sign}{whole}.{:0width$}",
            rounded % scale,
            width = usize::from(precision)
        )
    };
    if unit.eq_ignore_ascii_case("credit") || unit.eq_ignore_ascii_case("credits") || unit.is_empty() {
        number
    } else {
        format!("{number} {unit}")
    }
}

/// Pairs the remaining pool balance with its total.
pub fn pool_of_total(remaining: &str, total: &str) -> String {
    format!("{remaining} of {total}")
}

/// Formats an expiry relative to now.
pub fn expires(at: &DateTime<FixedOffset>) -> String {
    format!("expires {}", HumanTime::from(at.to_utc() - Utc::now()))
}

/// Formats a recorded count.
pub fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut result = String::with_capacity(digits.len() + (digits.len() - 1) / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            result.push(',');
        }
        result.push(digit);
    }
    result
}

/// Formats a proportion as a percentage.
pub fn share_percent(share: f64) -> String {
    format!("{:.1}%", share * 100.0)
}

/// Formats an end-to-end token rate.
pub fn rate(value: f64) -> String {
    format!("{value:.1}")
}

/// Formats a calculated display estimate in US dollars.
pub fn money_usd(value: f64) -> String {
    format!("${value:.2}")
}

/// Formats a daily bucket as a UTC date, or unavailable if out of range.
pub fn day_label(bucket_start_ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(bucket_start_ms)
        .map(|at| at.format("%b %-d").to_string())
        .unwrap_or_else(|| UNAVAILABLE.to_owned())
}

pub fn token_axis_tick(tokens: f64) -> String {
    match tokens {
        n if n >= 1e9 => format!("{:.1}B tokens", n / 1e9),
        n if n >= 1e6 => format!("{:.1}M tokens", n / 1e6),
        n if n >= 1e3 => format!("{:.1}k tokens", n / 1e3),
        n => format!("{n:.0} tokens"),
    }
}

/// Keeps the full date available when inspecting an individual usage point.
pub fn usage_tooltip_date(bucket_start_ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(bucket_start_ms)
        .map(|at| at.format("%b %-d, %Y").to_string())
        .unwrap_or_else(|| UNAVAILABLE.to_owned())
}

/// Formats the token count in a chart tooltip.
pub fn tooltip_value(tokens: u64) -> String {
    format!("{} tokens", count(tokens))
}

/// Formats elapsed milliseconds in whole minutes, clamping negative values.
pub fn duration(ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    let hours = minutes / 60;
    let remainder = minutes % 60;
    match (hours, remainder) {
        (0, _) => format!("{remainder}m"),
        (_, 0) => format!("{hours}h"),
        _ => format!("{hours}h {remainder}m"),
    }
}

/// Formats an hour-axis tick.
pub fn axis_hours(hours: i64) -> String {
    hours.to_string()
}

/// Summarizes measured flow, gate and elapsed time.
pub fn breakdown(flows: &str, gates: &str, elapsed: &str) -> String {
    format!("{flows} in flows / {gates} at gates / {elapsed} elapsed")
}

/// Labels an individual timing segment.
pub fn segment_label(name: &str, duration: &str) -> String {
    format!("{name} {duration}")
}

/// Discloses tickets excluded because their finish date is missing.
pub fn excluded_missing_finish(count: usize) -> String {
    let noun = if count == 1 { "ticket" } else { "tickets" };
    format!("{count} {noun} excluded: finish date unavailable.")
}
