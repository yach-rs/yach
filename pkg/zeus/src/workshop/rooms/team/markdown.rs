use serde::Deserialize;

use crate::labels::workshop as labels;

#[derive(Deserialize)]
struct Frontmatter {
    name: String,
    description: String,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum MarkdownError {
    #[error("{}", labels::TEAM_MARKDOWN_DELIMITERS)]
    Delimiters,
    #[error("{}", labels::TEAM_MARKDOWN_YAML)]
    Yaml(#[source] yaml_serde::Error),
    #[error("{}", labels::TEAM_MARKDOWN_BLANK)]
    BlankFields,
}

/// Parses the same frontmatter delimiters and fields as Corv's asset importer.
pub(super) fn parse_markdown(source: &str) -> Result<(String, String, &str), MarkdownError> {
    let rest = source
        .strip_prefix("---\n")
        .ok_or(MarkdownError::Delimiters)?;
    let (yaml, body) = rest
        .split_once("\n---\n")
        .ok_or(MarkdownError::Delimiters)?;
    let frontmatter: Frontmatter = yaml_serde::from_str(yaml).map_err(MarkdownError::Yaml)?;
    if frontmatter.name.trim().is_empty() || frontmatter.description.trim().is_empty() {
        return Err(MarkdownError::BlankFields);
    }
    Ok((frontmatter.name, frontmatter.description, body.trim_start_matches('\n')))
}
