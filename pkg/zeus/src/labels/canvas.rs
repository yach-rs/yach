//! User-facing text for the pure canvas contract and its refusals.

pub(crate) const NO_LAYOUT: &str = "No layout is set up yet.";
pub(crate) const ASK_SONYA: &str = "Ask Sonya";
pub(crate) const PROJECT_FLYOVER_SURFACE: &str = "project flyover";
pub(crate) const PROJECT_PAGE_SURFACE: &str = "project page";
pub(crate) fn request_layout(tab: &str, surface: &str) -> String {
    format!("Please set up the {tab} layout for this {surface}.")
}
pub(crate) const UNKNOWN_COMMAND: &str = "This command is not registered.";
pub(crate) const UNAVAILABLE_COMMAND: &str = "This command is unavailable here.";
pub(crate) const SESSION_UNAVAILABLE: &str = "The live session view is unavailable.";
pub(crate) const HARNESS_DRIVING: &str = "The harness is controlling this session. The composer is read-only.";
pub(crate) const BRING_BACK_TO_YACH: &str = "Bring back to Yach";
pub(crate) const OPEN_IN_YACH: &str = "Open in Yach";
pub(crate) const SESSION_ACTION_FAILED: &str = "Could not bring the session back to Yach.";
pub(crate) const SESSION_REFRESH_FAILED: &str =
    "Session details could not be refreshed. Controls remain unavailable until the next successful update.";
pub(crate) const SESSION_UPDATES_INCOMPLETE: &str = "Some session updates were missed. Refreshing session details.";
pub(crate) const SESSION_RETRY: &str = "Retry session details";
pub(crate) const SESSION_UPDATES_CLOSED: &str = "Session updates are unavailable. Controls are disabled.";
pub(crate) const SCRIPT_ERROR: &str = "Canvas script error";
pub(crate) const SCRIPT: &str = "Script";
pub(crate) const LINE: &str = "Line";
pub(crate) const COLUMN: &str = "Column";
pub(crate) const REASON: &str = "Reason";
pub(crate) const POSITION_UNKNOWN: &str = "Not available";
pub(crate) const PASSED: &str = "Passed";
pub(crate) const FAILED: &str = "Failed";
pub(crate) const RUNNING: &str = "Running";
pub(crate) const WAITING: &str = "Waiting";
pub(crate) const RECORD_AVAILABLE: &str = "Record available";
pub(crate) const RECORD_UNAVAILABLE: &str = "Record unavailable";

pub(crate) fn position(value: Option<usize>) -> String {
    value.map_or_else(|| POSITION_UNKNOWN.to_owned(), |number| number.to_string())
}

pub(crate) const GRAPH_NO_SUMMARY: &str = "No commit summary";
pub(crate) const GRAPH_EMPTY: &str = "No commits in the available history.";
pub(crate) const GRAPH_COMMIT: &str = "Commit";
pub(crate) const GRAPH_PARENTS: &str = "Parents";
pub(crate) const GRAPH_ROOT: &str = "Root commit";
pub(crate) const GRAPH_BOUNDARY: &str = "Some parent commits are outside this history window.";

pub(crate) const MARKDOWN_PENDING: &str = "Rendering Markdown…";
pub(crate) const MERMAID_PENDING: &str = "Rendering diagram…";

pub(crate) fn mermaid_configuration_rejected(path: &str) -> String {
    format!("Diagram at {path}: author directives and frontmatter configuration are not supported.")
}

pub(crate) fn mermaid_parse_error(path: &str) -> String {
    format!("Diagram at {path}: Mermaid could not be parsed.")
}

pub(crate) fn mermaid_diagram_type_rejected(path: &str) -> String {
    format!("Diagram at {path}: only flowchart and graph diagrams are supported.")
}

pub(crate) fn mermaid_construct_rejected(path: &str) -> String {
    format!("Diagram at {path}: author styling, clicks and external resources are not supported.")
}

pub(crate) fn mermaid_bound_exceeded(path: &str) -> String {
    format!("Diagram at {path}: the limit is 256 nodes and 512 edges.")
}

pub(crate) fn mermaid_svg_rejected(path: &str) -> String {
    format!("Diagram at {path}: SVG is malformed or contains an image, foreign object or external reference.")
}

pub(crate) fn mermaid_rasterization_failed(path: &str) -> String {
    format!("Diagram at {path}: rasterization failed.")
}

pub(crate) fn mermaid_raster_oversize(path: &str) -> String {
    format!("Diagram at {path}: the raster is too large.")
}

pub(crate) fn mermaid_raster_budget_exceeded(path: &str) -> String {
    format!("Diagram at {path}: the retained raster budget is exhausted.")
}

pub(crate) fn graph_node_placement(path: &str, node: &str) -> String {
    format!("Graph at {path}: node {node} does not have exactly one placement.")
}

pub(crate) fn graph_uncovered_edge(path: &str, from: &str, to: &str) -> String {
    format!("Graph at {path}: edge {from} → {to} could not be drawn.")
}

pub(crate) fn graph_landing(ticket: &str, stage: u32) -> String {
    format!("{ticket} · phase {stage}")
}

pub(crate) fn graph_summary(summary: &hades::project::canvas::GraphSummary) -> &str {
    match summary {
        hades::project::canvas::GraphSummary::Text(text) => text,
        hades::project::canvas::GraphSummary::Missing => GRAPH_NO_SUMMARY,
    }
}
