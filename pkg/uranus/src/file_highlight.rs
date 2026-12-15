//! Standalone source highlighting for the mobile file viewer.

use tree_sitter::Language;
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

/// Semantic styling independent of a particular presentation toolkit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HighlightClass {
    Plain,
    Comment,
    Constant,
    String,
    Number,
    Keyword,
    Function,
    Type,
    Variable,
    Property,
    Operator,
    Punctuation,
    Tag,
    Attribute,
}

/// A byte range within its line's UTF-8 text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HighlightSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) class: HighlightClass,
}

/// One source line, without its newline, and its styled spans.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct HighlightLine {
    pub(crate) text: String,
    pub(crate) spans: Vec<HighlightSpan>,
}

/// Configuration and highlighting failures remain distinguishable to the caller.
#[derive(Debug)]
pub(crate) enum HighlightError {
    Configuration(tree_sitter::QueryError),
    Highlight(tree_sitter_highlight::Error),
}

impl std::fmt::Display for HighlightError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Configuration(error) => std::fmt::Display::fmt(error, f),
            Self::Highlight(error) => std::fmt::Display::fmt(error, f),
        }
    }
}

impl std::error::Error for HighlightError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Configuration(error) => Some(error),
            Self::Highlight(error) => Some(error),
        }
    }
}

const CAPTURES: &[&str] = &[
    "comment",
    "constant",
    "string",
    "number",
    "boolean",
    "keyword",
    "function",
    "constructor",
    "type",
    "variable",
    "property",
    "field",
    "operator",
    "punctuation",
    "tag",
    "attribute",
    "embedded",
    "escape",
    "character",
    "module",
    "label",
];

fn class(index: usize) -> HighlightClass {
    match CAPTURES[index] {
        "comment" => HighlightClass::Comment,
        "constant" | "boolean" => HighlightClass::Constant,
        "string" | "escape" | "character" => HighlightClass::String,
        "number" => HighlightClass::Number,
        "keyword" => HighlightClass::Keyword,
        "function" | "constructor" => HighlightClass::Function,
        "type" | "module" => HighlightClass::Type,
        "variable" => HighlightClass::Variable,
        "property" | "field" => HighlightClass::Property,
        "operator" => HighlightClass::Operator,
        "punctuation" => HighlightClass::Punctuation,
        "tag" => HighlightClass::Tag,
        "attribute" => HighlightClass::Attribute,
        _ => HighlightClass::Plain,
    }
}

/// Selects a grammar using the file name or extension, without guessing content.
fn grammar(name: &str) -> Option<(Language, &'static str, Vec<&'static str>)> {
    let name = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    let extension = name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    Some(match extension {
        "sql" => (
            tree_sitter_sequel::LANGUAGE.into(),
            "sql",
            vec![tree_sitter_sequel::HIGHLIGHTS_QUERY],
        ),
        "rs" => (
            tree_sitter_rust::LANGUAGE.into(),
            "rust",
            vec![tree_sitter_rust::HIGHLIGHTS_QUERY],
        ),
        "py" | "pyw" => (
            tree_sitter_python::LANGUAGE.into(),
            "python",
            vec![tree_sitter_python::HIGHLIGHTS_QUERY],
        ),
        "js" | "mjs" | "cjs" | "jsx" => (
            tree_sitter_javascript::LANGUAGE.into(),
            "javascript",
            vec![
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            ],
        ),
        "ts" | "mts" | "cts" => (
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "typescript",
            vec![
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
            ],
        ),
        "tsx" => (
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            "tsx",
            vec![
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
            ],
        ),
        "go" => (
            tree_sitter_go::LANGUAGE.into(),
            "go",
            vec![tree_sitter_go::HIGHLIGHTS_QUERY],
        ),
        "c" | "h" => (
            tree_sitter_c::LANGUAGE.into(),
            "c",
            vec![tree_sitter_c::HIGHLIGHT_QUERY],
        ),
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => (
            tree_sitter_cpp::LANGUAGE.into(),
            "cpp",
            vec![tree_sitter_c::HIGHLIGHT_QUERY, tree_sitter_cpp::HIGHLIGHT_QUERY],
        ),
        "sh" | "bash" => (
            tree_sitter_bash::LANGUAGE.into(),
            "bash",
            vec![tree_sitter_bash::HIGHLIGHT_QUERY],
        ),
        "json" => (
            tree_sitter_json::LANGUAGE.into(),
            "json",
            vec![tree_sitter_json::HIGHLIGHTS_QUERY],
        ),
        "yaml" | "yml" => (
            tree_sitter_yaml::LANGUAGE.into(),
            "yaml",
            vec![tree_sitter_yaml::HIGHLIGHTS_QUERY],
        ),
        "toml" => (
            tree_sitter_toml_ng::LANGUAGE.into(),
            "toml",
            vec![tree_sitter_toml_ng::HIGHLIGHTS_QUERY],
        ),
        "html" | "htm" => (
            tree_sitter_html::LANGUAGE.into(),
            "html",
            vec![tree_sitter_html::HIGHLIGHTS_QUERY],
        ),
        "css" => (
            tree_sitter_css::LANGUAGE.into(),
            "css",
            vec![tree_sitter_css::HIGHLIGHTS_QUERY],
        ),
        "md" | "markdown" => (
            tree_sitter_md::LANGUAGE.into(),
            "markdown",
            vec![tree_sitter_md::HIGHLIGHT_QUERY_BLOCK],
        ),
        _ if matches!(name.as_str(), "dockerfile" | "makefile") => return None,
        _ => return None,
    })
}

/// Whether the filename selects a supported grammar.
pub(crate) fn has_grammar(name: &str) -> bool {
    grammar(name).is_some()
}

fn append(lines: &mut Vec<HighlightLine>, text: &str, class: HighlightClass) {
    for part in text.split_inclusive('\n') {
        let (content, newline) = match part.strip_suffix('\n') {
            Some(content) => (content, true),
            None => (part, false),
        };
        let line = lines.last_mut().expect("the line model always has a line");
        let start = line.text.len();
        line.text.push_str(content);
        let end = line.text.len();
        if start != end {
            if let Some(previous) = line
                .spans
                .last_mut()
                .filter(|span| span.end == start && span.class == class)
            {
                previous.end = end;
            } else {
                line.spans.push(HighlightSpan { start, end, class });
            }
        }
        if newline {
            lines.push(HighlightLine::default());
        }
    }
}

/// Highlight source, or return unstyled lines for an unknown filename.
pub(crate) fn highlight(name: &str, source: &str) -> Result<Vec<HighlightLine>, HighlightError> {
    let mut lines = vec![HighlightLine::default()];
    let Some((language, language_name, queries)) = grammar(name) else {
        append(&mut lines, source, HighlightClass::Plain);
        return Ok(lines);
    };
    let query = queries.join("\n");
    let mut config =
        HighlightConfiguration::new(language, language_name, &query, "", "").map_err(HighlightError::Configuration)?;
    config.configure(CAPTURES);
    let mut highlighter = Highlighter::new();
    let events = highlighter
        .highlight(&config, source.as_bytes(), None, None, |_| None)
        .map_err(HighlightError::Highlight)?;
    let mut active = Vec::new();
    for event in events {
        match event.map_err(HighlightError::Highlight)? {
            HighlightEvent::HighlightStart(highlight) => active.push(class(highlight.0)),
            HighlightEvent::HighlightEnd => {
                active.pop();
            }
            HighlightEvent::Source { start, end } => {
                append(
                    &mut lines,
                    &source[start..end],
                    active.last().copied().unwrap_or(HighlightClass::Plain),
                );
            }
        }
    }
    Ok(lines)
}
