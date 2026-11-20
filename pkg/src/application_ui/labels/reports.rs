use chrono::{DateTime, FixedOffset, Utc};

pub const SHOW_REPORTS_LABEL: &str = "Show Reports";
pub const TITLE: &str = "Reports";
pub const SUBTITLE: &str = "Provider usage, allowances, and resets.";
pub const TAB_USAGE: &str = "Usage";
pub const TAB_ALLOWANCE: &str = "Allowance";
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
pub const RESETS_HEADING: &str = "Upcoming resets";
pub const RESETS_SUBTITLE: &str = "Next allowance resets by date and provider.";
pub const UNAVAILABLE_UNKNOWN_CLASS: &str = "Other unavailable providers";
pub const UNAVAILABLE_SLOT_FAILED: &str = "Provider availability could not be loaded.";
pub const WINDOW_PRIMARY: &str = "Primary";
pub const WINDOW_SECONDARY: &str = "Secondary";
pub const WINDOW_TERTIARY: &str = "Tertiary";
pub const WINDOW_EXTRA: &str = "Additional limit";
pub const UNLIMITED: &str = "Unlimited";

pub const USAGE_TITLE: &str = "Usage";
pub const USAGE_SUBTITLE: &str = "Daily token usage across all providers.";
pub const BREAKDOWN_TITLE: &str = "Provider breakdown";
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

/// Formats the time of the provider observation, not the report read.
pub fn observed_at(at: &DateTime<Utc>) -> String {
    format!("Observed {}", at.format("%b %-d %H:%M UTC"))
}

/// Describes an unsuccessful report read.
pub fn error(detail: &str) -> String {
    format!("Could not load report: {detail}")
}

/// Formats an allowance's used percentage.
pub fn percent_used(percent: f64) -> String {
    format!("{percent:.0}% used")
}

/// Formats an allowance percentage without a caption.
pub fn percent(percent: f64) -> String {
    format!("{percent:.0}%")
}

/// Labels the provider's reported prepaid credit balance.
pub fn prepaid_credits(amount: &str) -> String {
    format!("{amount} prepaid credits")
}

/// Labels saved resets separately from scheduled resets.
pub fn saved_resets(count: u32) -> String {
    format!("{count} saved {}", if count == 1 { "reset" } else { "resets" })
}

/// Counts unavailable providers.
pub fn unavailable_count(count: usize) -> String {
    format!("{count} unavailable")
}

/// Names an externally reported provider error class.
pub fn unavailable_group(error_class: &str) -> String {
    error_class.to_owned()
}

/// Formats a reset using the observation's original offset.
pub fn reset_moment(at: &DateTime<FixedOffset>) -> String {
    at.format("%b %-d, %Y %H:%M UTC%:z").to_string()
}

/// Joins the windows that reset at the same instant.
pub fn reset_windows_joined(names: &[String]) -> String {
    match names.split_last() {
        Some((last, preceding)) if !preceding.is_empty() => {
            format!("{} and {last}", preceding.join(", "))
        }
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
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

/// Formats an expiry with its original timezone offset.
pub fn expires(at: &DateTime<FixedOffset>) -> String {
    format!("expires {}", reset_moment(at))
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

/// Reports pricing coverage alongside a cost estimate.
pub fn turns_priced(priced: u64, total: u64) -> String {
    format!("{priced}/{total} turns priced")
}

/// Formats a daily bucket as a UTC date, or unavailable if out of range.
pub fn day_label(bucket_start_ms: i64) -> String {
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
