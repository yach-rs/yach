//! Velocity report display text.

pub(crate) const AXIS: &str = "Hours since the first flow started";
pub(crate) const TOTAL: &str = "Total";
pub(crate) const INFO: &str = "Elapsed time for completed tickets, broken down by flows and gate waits. Remote execution timing is unavailable in this release.";

pub(crate) fn detail(title: &str, total: &str, lines: &[String]) -> String {
    let mut result = format!("{title} · {total}");
    for line in lines {
        result.push('\n');
        result.push_str(line);
    }
    result
}
