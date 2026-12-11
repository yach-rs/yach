//! Usage tree table text.

pub(crate) const NAME: &str = "Name";
pub(crate) const MIX: &str = "Mix";
pub(crate) const TOKENS: &str = "Tokens";
pub(crate) const CACHED_READ: &str = "Cached read";
pub(crate) const RATE: &str = "Tok/s";
pub(crate) const TURNS: &str = "Turns";
pub(crate) const PROJECT: &str = "Project";
pub(crate) const PROVIDER: &str = "Provider";
pub(crate) const MODEL: &str = "Model";
pub(crate) const ALL_PROJECTS: &str = "All projects";
pub(crate) const ALL_PROVIDERS: &str = "All providers";
pub(crate) const ALL_MODELS: &str = "All models";
pub(crate) const OUTSIDE_TICKETS: &str = "Outside tickets";
pub(crate) const UNAVAILABLE: &str = "—";

pub(crate) fn heading(title: &str) -> String {
    format!("{title} ⌄")
}
pub(crate) fn filter_heading(open: bool) -> String {
    if open { format!("{NAME} ⌃") } else { heading(NAME) }
}
pub(crate) fn compact_count(value: u64) -> String {
    if value < 1_000 {
        return value.to_string();
    }
    let count = human_format::Formatter::new()
        .with_decimals(1)
        .with_separator("")
        .format(value as f64);
    if let Some(billions) = count.strip_suffix('G') {
        return format!("{billions}B");
    }
    if let Some(thousands) = count.strip_suffix('k') {
        return format!("{thousands}K");
    }
    count
}

pub(crate) fn filter_choice(label: &str, tokens: Option<u64>) -> String {
    match tokens {
        Some(tokens) => format!("{label}  ·  {}", compact_count(tokens)),
        None => label.to_owned(),
    }
}

pub(crate) fn mix(input: u64, output: u64, thought: u64, write: u64) -> String {
    format!(
        "Input: {} · Output: {} · Thought: {} · Cached write: {}",
        super::reports::count(input),
        super::reports::count(output),
        super::reports::count(thought),
        super::reports::count(write)
    )
}

#[cfg(test)]
mod tests {
    use super::compact_count;

    #[test]
    fn token_counts_fit_the_table_cell() {
        assert_eq!(compact_count(12_586_143_799), "12.6B");
        assert_eq!(compact_count(48_310_730), "48.3M");
        assert_eq!(compact_count(42), "42");
    }
}
