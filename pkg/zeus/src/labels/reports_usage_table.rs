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

pub(crate) fn show_more(count: usize) -> String {
    format!("Show {count} more …")
}
pub(crate) fn heading(title: &str) -> String {
    format!("{title} ⌄")
}
pub(crate) fn filter_heading(open: bool) -> String {
    if open { format!("{NAME} ⌃") } else { heading(NAME) }
}
pub(crate) fn menu_entry(label: &str, tokens: Option<u64>, selected: bool) -> String {
    let mark = if selected { "✓" } else { " " };
    let count = tokens
        .map(super::reports::count)
        .unwrap_or_else(|| UNAVAILABLE.to_owned());
    format!("{mark}  {label}    {count}")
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
