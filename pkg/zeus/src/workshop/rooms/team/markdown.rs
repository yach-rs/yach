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

/// A file's frontmatter YAML and the Markdown after it, using Corv's importer delimiters.
pub(super) fn split_frontmatter(source: &str) -> Option<(&str, &str)> {
    let (yaml, body) = source.strip_prefix("---\n")?.split_once("\n---\n")?;
    Some((yaml, body.trim_start_matches('\n')))
}

/// The Markdown after a file's frontmatter, or the whole source when it has none.
pub(super) fn without_frontmatter(source: &str) -> &str {
    split_frontmatter(source).map_or(source, |(_, body)| body)
}

/// Rebuilds a file from its frontmatter with `name` and `description` set, every other key kept as written.
/// A replaced key's indented continuation lines go with it.
pub(super) fn with_frontmatter(yaml: &str, name: &str, description: &str, body: &str) -> Result<String, MarkdownError> {
    let field = |key: &str, value: &str| -> Result<String, MarkdownError> {
        let value = yaml_serde::to_string(value).map_err(MarkdownError::Yaml)?;
        Ok([key, ": ", value.trim_end()].concat())
    };
    let fields = [
        ("name", field("name", name)?),
        ("description", field("description", description)?),
    ];
    let mut lines: Vec<&str> = Vec::new();
    let mut written = [false, false];
    let mut skipping = false;
    for line in yaml.lines() {
        if skipping && line.starts_with([' ', '\t']) {
            continue;
        }
        skipping = false;
        match fields
            .iter()
            .position(|(key, _)| line.split_once(':').is_some_and(|(found, _)| found == *key))
        {
            Some(index) => {
                skipping = true;
                if !written[index] {
                    written[index] = true;
                    lines.push(fields[index].1.as_str());
                }
            }
            None => lines.push(line),
        }
    }
    let mut head: Vec<&str> = Vec::new();
    for (index, (_, line)) in fields.iter().enumerate() {
        if !written[index] {
            head.push(line.as_str());
        }
    }
    head.extend(lines);
    let source = ["---\n", &head.join("\n"), "\n---\n\n", body].concat();
    parse_markdown(&source)?;
    Ok(source)
}

/// Parses the same frontmatter delimiters and fields as Corv's asset importer.
pub(super) fn parse_markdown(source: &str) -> Result<(String, String, &str), MarkdownError> {
    let (yaml, body) = split_frontmatter(source).ok_or(MarkdownError::Delimiters)?;
    let frontmatter: Frontmatter = yaml_serde::from_str(yaml).map_err(MarkdownError::Yaml)?;
    if frontmatter.name.trim().is_empty() || frontmatter.description.trim().is_empty() {
        return Err(MarkdownError::BlankFields);
    }
    Ok((frontmatter.name, frontmatter.description, body))
}
