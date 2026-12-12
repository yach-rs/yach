//! Display text for the shared usage trend.

pub(crate) const UNATTRIBUTED: &str = "Unattributed";

pub(crate) fn day_detail(date: &str, value: &str) -> String {
    format!("{date}: {value}")
}
