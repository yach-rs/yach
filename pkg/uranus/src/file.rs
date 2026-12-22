//! The file viewer: Markdown as prose blocks, other filed documents as highlighted source.
//! Markdown is parsed here into blocks independent of the UI toolkit. Content is converted
//! once and kept while only metadata or preferences change.

use std::rc::Rc;

use hades::documents::DocumentId;
use hades::project::TEXT_LIMIT;
use hades::ticket::TicketId;
use hermes::{Call, CallSuccess, PipeClient, Store};
use markdown::{
    ParseOptions,
    mdast::{Node, Table},
    message::Message,
    to_mdast,
};
use slint::{ModelRc, StyledText, VecModel};
use uuid::Uuid;

use crate::MeTypography as Typography;
use crate::common::{HostReason, HostStatus, Nested, cached, load_status, read_status, reason_value};
use crate::file_highlight::{self, HighlightClass};
use crate::me::ReadingOptions;
use crate::store;
use crate::{
    FileBlock, FileBlockKind, FileHighlight, FileLine, FileSpan, FileViewerModel, LoadStatus, MarkdownTableRow,
    MobileApp,
};

/// Identity of a file presented by the stack-backed viewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileSource {
    Filed { ticket: TicketId, id: Uuid },
    Repository { project_id: String, path: String },
    Vault { project_id: Option<String>, path: String },
}

/// Convert host text according to the viewer's existing extension rule.
pub(crate) fn content(title: &str, text: String) -> FileContent {
    if title.ends_with(".md") {
        FileContent::Markdown(text)
    } else {
        FileContent::Source {
            lines: text
                .lines()
                .zip(1..)
                .map(|(text, number)| SourceLine {
                    number,
                    text: text.to_owned(),
                })
                .collect(),
        }
    }
}

/// Push the viewer, preserving the pane currently on the stack.
pub(crate) fn open(app: &MobileApp, source: FileSource) {
    let (project, id) = match &source {
        FileSource::Filed { ticket: _, id } => (app.get_current_project_id().to_string(), id.to_string()),
        FileSource::Repository { project_id, .. } => (project_id.clone(), String::new()),
        FileSource::Vault { project_id, .. } => (project_id.clone().unwrap_or_default(), String::new()),
    };
    crate::shell::SCREENS.with(|screens| {
        let mut screens = screens.borrow_mut();
        screens.file.clear();
        screens.file.open = Some(source);
        screens.file.fetched = None;
    });
    app.invoke_navigate_file(project.into(), id.into());
}

/// Read a repository file or vault document from the paired host.
pub(crate) async fn read(client: &PipeClient, source: &FileSource) -> FileViewerRequest {
    let path = match source {
        FileSource::Repository { path, .. } | FileSource::Vault { path, .. } => path.clone(),
        FileSource::Filed { .. } => String::new(),
    };
    let title = path.rsplit('/').next().unwrap_or(&path).to_owned();
    let mut file = FileViewerRequest {
        document_id: path.clone(),
        title: title.clone(),
        subtitle: Some(path.clone()),
        git_provenance: false,
        status: HostStatus::Loading,
        content: None,
    };
    let result = match source {
        FileSource::Repository { project_id, .. } => match client
            .request(Call::ReadRepositoryFile {
                project_id: project_id.clone(),
                path,
            })
            .await
        {
            Ok(CallSuccess::RepositoryFile { content }) => Ok(content),
            Ok(CallSuccess::RepositoryFileTooLarge { .. }) => Err(HostStatus::Unavailable(HostReason::TooLarge)),
            Ok(CallSuccess::RepositoryUnavailable {
                reason: hermes::RepositoryUnavailable::NotFound,
            }) => Err(HostStatus::ErrorWithRetry(HostReason::HostError)),
            Ok(CallSuccess::RepositoryUnavailable { .. }) => Err(HostStatus::Unavailable(HostReason::NotAvailable)),
            Ok(_) => Err(HostStatus::ErrorWithRetry(HostReason::HostError)),
            Err(error) => Err(crate::shell::call_status(Err(error))),
        },
        FileSource::Vault { project_id, .. } => match client.host() {
            Some(host) => {
                let input = kea::GetKnowledgeInput {
                    vault: project_id.clone(),
                    request: path,
                };
                let operations =
                    kea::knowledge_operation_descriptors_with_root_error::<hades::utils::error::YachError>();
                match host
                    .call::<_, kea::KnowledgeFoundOutput>(operations, "getKnowledge", input)
                    .await
                {
                    Ok(output) if output.knowledge.content.len() as u64 > TEXT_LIMIT => {
                        Err(HostStatus::Unavailable(HostReason::TooLarge))
                    }
                    Ok(output) => Ok(output.knowledge.content),
                    Err(hermes::BusError::Domain(_)) => Err(HostStatus::Unavailable(HostReason::NotAvailable)),
                    Err(error) => Err(crate::shell::bus_status(Err(error))),
                }
            }
            None => Err(HostStatus::ErrorWithRetry(HostReason::TransportUnavailable)),
        },
        FileSource::Filed { .. } => Err(HostStatus::ErrorWithRetry(HostReason::HostError)),
    };
    match result {
        Ok(text) => {
            file.content = Some(content(&title, text));
            file.status = HostStatus::Populated;
        }
        Err(status) => file.status = status,
    }
    file
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourceLine {
    pub(crate) number: u64,
    pub(crate) text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileContent {
    Markdown(String),
    Source { lines: Vec<SourceLine> },
}

/// One document as the viewer shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileViewerRequest {
    pub(crate) document_id: String,
    pub(crate) title: String,
    pub(crate) subtitle: Option<String>,
    pub(crate) git_provenance: bool,
    pub(crate) status: HostStatus,
    pub(crate) content: Option<FileContent>,
}

/// The latest filed version of a document, once the store holds its record.
pub(crate) fn latest_version(store: &Store, ticket: &TicketId, id: Uuid) -> Option<i64> {
    let record = store::document(ticket, DocumentId(id)).held(store)?;
    record
        .document
        .versions
        .iter()
        .map(|version| version.version)
        .max()
}

/// A filed document from what the store holds of it. Markdown is shown as prose and anything
/// else as source; a filed document has no Git history, so it has no blame.
pub(crate) fn filed(store: Option<&Store>, ticket: &TicketId, id: Uuid) -> FileViewerRequest {
    let record = store::document(ticket, DocumentId(id));
    let held = store.and_then(|store| record.held(store));
    let version = store.and_then(|store| latest_version(store, ticket, id));
    let text = version.map(|version| store::document_versions(ticket, DocumentId(id), version, None));
    let read = store
        .zip(text.as_ref())
        .and_then(|(store, text)| text.held(store));
    let failed =
        store.is_some_and(|store| record.failed(store) || text.as_ref().is_some_and(|text| text.failed(store)));
    let title = held
        .iter()
        .flat_map(|record| &record.document.versions)
        .find(|listed| Some(listed.version) == version)
        .map(|listed| listed.title.clone())
        .unwrap_or_default();
    let markdown = held
        .as_ref()
        .and_then(|record| serde_json::to_value(&record.document.content_type).ok())
        .is_some_and(|kind| kind == "Markdown");
    let content = read.as_ref().map(|read| {
        let text = &read.version.content;
        if markdown {
            FileContent::Markdown(text.clone())
        } else {
            let lines = text
                .lines()
                .zip(1..)
                .map(|(line, number)| SourceLine {
                    number,
                    text: line.to_owned(),
                })
                .collect();
            FileContent::Source { lines }
        }
    });
    FileViewerRequest {
        document_id: id.to_string(),
        title,
        subtitle: None,
        git_provenance: false,
        status: read_status(&read, failed),
        content,
    }
}

#[derive(Clone, PartialEq, Eq)]
enum ContentKey {
    Markdown(String),
    Source { title: String, lines: Vec<SourceLine> },
    Empty,
}

impl ContentKey {
    fn from_file(file: &FileViewerRequest) -> Self {
        match &file.content {
            Some(FileContent::Markdown(text)) => Self::Markdown(text.clone()),
            Some(FileContent::Source { lines, .. }) => Self::Source {
                title: file.title.clone(),
                lines: lines.clone(),
            },
            None => Self::Empty,
        }
    }
}

/// The file viewer's retained rows and the content they were converted from.
#[derive(Default)]
pub(crate) struct File {
    /// The filed document the viewer has open: its ticket and document.
    pub(crate) open: Option<FileSource>,
    pub(crate) fetched: Option<FileViewerRequest>,
    blocks: Rc<VecModel<FileBlock>>,
    lines: Rc<VecModel<FileLine>>,
    spans: Nested<FileSpan>,
    key: Option<(String, ContentKey)>,
    view: Option<FileViewerModel>,
    failed: bool,
    previous_status: Option<HostStatus>,
}

impl File {
    /// Forget a closed file so reopening it starts a fresh conversion.
    pub(crate) fn clear(&mut self) {
        self.key = None;
        self.view = None;
        self.failed = false;
        self.previous_status = None;
    }

    /// Convert content only when its inputs change or an explicit reload completes.
    pub(crate) fn model(&mut self, file: &FileViewerRequest, reading: &ReadingOptions) -> FileViewerModel {
        let key = (file.document_id.clone(), ContentKey::from_file(file));
        let reload_completed = self.failed
            && matches!(self.previous_status, Some(HostStatus::Loading))
            && matches!(file.status, HostStatus::Populated);
        if self.key.as_ref() != Some(&key) || reload_completed || self.view.is_none() {
            let view = self.convert(file);
            self.failed = matches!(view.status, LoadStatus::ErrorWithRetry);
            self.view = Some(view);
            self.key = Some(key);
        }
        let failed = self.failed;
        let view = self.view.get_or_insert_with(FileViewerModel::default);
        view.title = file.title.clone().into();
        view.detail = file.subtitle.clone().unwrap_or_default().into();
        view.status = if failed {
            LoadStatus::ErrorWithRetry
        } else {
            load_status(&file.status)
        };
        view.reason = match &file.status {
            HostStatus::Unavailable(reason) | HostStatus::ErrorWithRetry(reason) => reason_value(*reason),
            _ => Default::default(),
        };
        view.has_git_provenance = file.git_provenance;
        view.text_scale = reading.text_scale;
        view.line_height = reading.line_height;
        let (heading, prose, code) = match reading.typography {
            Typography::Default => ("Lora", "Nunito", "Source Code Pro"),
            Typography::Literata => ("Literata", "Geist", "Geist Mono"),
            Typography::Geist => ("Geist", "Geist", "Geist Mono"),
            Typography::Warm => ("Merriweather", "Roboto", "Source Code Pro"),
            Typography::Technical => ("Prompt", "Source Serif 4", "Fira Code"),
        };
        view.heading_family = heading.into();
        view.prose_family = prose.into();
        view.code_family = code.into();
        self.previous_status = Some(file.status);
        view.clone()
    }

    /// Parses or highlights the content into rows; a conversion failure is a retryable error.
    fn convert(&self, file: &FileViewerRequest) -> FileViewerModel {
        let mut view = FileViewerModel {
            status: LoadStatus::Populated,
            ..Default::default()
        };
        match &file.content {
            Some(FileContent::Markdown(source)) => {
                view.markdown = true;
                match parse_markdown(source) {
                    Ok(blocks) => {
                        let rows = blocks.iter().flat_map(block_rows).collect::<Vec<_>>();
                        view.empty = rows.is_empty();
                        self.blocks.set_vec(rows);
                        view.blocks = ModelRc::from(self.blocks.clone());
                    }
                    Err(_) => view.status = LoadStatus::ErrorWithRetry,
                }
            }
            Some(FileContent::Source { lines }) => {
                let source = lines
                    .iter()
                    .map(|line| line.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                view.has_grammar = file_highlight::has_grammar(&file.title);
                match file_highlight::highlight(&file.title, &source) {
                    Ok(highlighted) => {
                        view.empty = lines.is_empty();
                        let rows = highlighted
                            .into_iter()
                            .enumerate()
                            .map(|(index, line)| {
                                let spans = line
                                    .spans
                                    .iter()
                                    .map(|span| FileSpan {
                                        text: line.text[span.start..span.end].into(),
                                        highlight: highlight_class(span.class),
                                    })
                                    .collect();
                                let number = lines.get(index).map(|line| line.number);
                                let shown = number.unwrap_or_default();
                                FileLine {
                                    number: i32::try_from(shown).unwrap_or_default(),
                                    spans: cached(
                                        &self.spans,
                                        &[file.document_id.as_str(), &shown.to_string()].join(":"),
                                        spans,
                                    ),
                                    blame: Default::default(),
                                }
                            })
                            .collect::<Vec<_>>();
                        self.lines.set_vec(rows);
                        view.lines = ModelRc::from(self.lines.clone());
                    }
                    Err(_) => view.status = LoadStatus::ErrorWithRetry,
                }
            }
            None => view.empty = true,
        }
        view
    }
}

fn list_prefix(ordered: bool, start: Option<u32>, index: usize) -> String {
    if ordered {
        let number = u64::from(start.unwrap_or(1)).saturating_add(index as u64);
        [number.to_string(), ". ".to_owned()].concat()
    } else {
        "• ".to_owned()
    }
}

/// One top-level Markdown block as viewer rows: a list becomes one prose row per item.
fn block_rows(block: &Block) -> Vec<FileBlock> {
    let row = |kind, text: String, level| FileBlock {
        kind,
        text: text.into(),
        level,
        ..Default::default()
    };
    match block {
        Block::List { ordered, start, items } => items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let text = [list_prefix(*ordered, *start, index), block_text(item)].concat();
                row(FileBlockKind::Prose, text, 0)
            })
            .collect(),
        Block::Heading { level, text } => vec![row(FileBlockKind::Heading, text.clone(), i32::from(*level))],
        Block::Code { text, .. } => vec![row(FileBlockKind::Code, text.clone(), 0)],
        Block::Table(rows) => vec![FileBlock {
            table: markdown_table_model(rows.iter().map(|cells| {
                cells
                    .iter()
                    .map(|text| StyledText::from_markdown(text).unwrap_or_else(|_| StyledText::from_plain_text(text)))
                    .collect()
            })),
            ..Default::default()
        }],
        _ => vec![row(FileBlockKind::Prose, block_text(block), 0)],
    }
}

/// Flatten nested Markdown constructs that the viewer cannot represent directly.
fn block_text(block: &Block) -> String {
    match block {
        Block::Heading { text, .. } | Block::Paragraph(text) | Block::Text(text) | Block::Code { text, .. } => {
            text.clone()
        }
        Block::ListItem(children) | Block::Quote(children) => children
            .iter()
            .map(block_text)
            .collect::<Vec<_>>()
            .join("\n"),
        Block::List { ordered, start, items } => items
            .iter()
            .enumerate()
            .map(|(index, item)| [list_prefix(*ordered, *start, index), block_text(item)].concat())
            .collect::<Vec<_>>()
            .join("\n"),
        Block::Table(rows) => rows
            .iter()
            .map(|cells| cells.join(" | "))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

pub(crate) fn highlight_class(class: HighlightClass) -> FileHighlight {
    match class {
        HighlightClass::Plain => FileHighlight::Plain,
        HighlightClass::Comment => FileHighlight::Comment,
        HighlightClass::Constant => FileHighlight::Constant,
        HighlightClass::String => FileHighlight::String,
        HighlightClass::Number => FileHighlight::Number,
        HighlightClass::Keyword => FileHighlight::Keyword,
        HighlightClass::Function => FileHighlight::Function,
        HighlightClass::Type => FileHighlight::Type,
        HighlightClass::Variable => FileHighlight::Variable,
        HighlightClass::Property => FileHighlight::Property,
        HighlightClass::Operator => FileHighlight::Operator,
        HighlightClass::Punctuation => FileHighlight::Punctuation,
        HighlightClass::Tag => FileHighlight::Tag,
        HighlightClass::Attribute => FileHighlight::Attribute,
    }
}

/// A parsed document, independent of the mobile UI toolkit.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Block {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(String),
    List {
        ordered: bool,
        start: Option<u32>,
        items: Vec<Block>,
    },
    ListItem(Vec<Block>),
    Quote(Vec<Block>),
    Code {
        language: Option<String>,
        text: String,
    },
    Table(Vec<Vec<String>>),
    Text(String),
}

/// Parse Markdown into blocks, retaining the parser's error on failure.
fn parse_markdown(source: &str) -> Result<Vec<Block>, Message> {
    let root = to_mdast(source, &ParseOptions::gfm())?;
    Ok(root
        .children()
        .into_iter()
        .flatten()
        .map(|node| match node {
            Node::Table(table) => Block::Table(markdown_table_cells(table, |nodes| {
                nodes
                    .iter()
                    .filter_map(|node| {
                        let position = node.position()?;
                        source.get(position.start.offset..position.end.offset)
                    })
                    .collect()
            })),
            _ => block(node),
        })
        .collect())
}

/// Projects the parser's rows onto the declared columns, including missing cells.
pub(crate) fn markdown_table_cells<T>(table: &Table, mut cell: impl FnMut(&[Node]) -> T) -> Vec<Vec<T>> {
    table
        .children
        .iter()
        .filter_map(|row| {
            let Node::TableRow(row) = row else { return None };
            Some(
                (0..table.align.len())
                    .map(|index| {
                        cell(match row.children.get(index) {
                            Some(Node::TableCell(cell)) => &cell.children,
                            _ => &[],
                        })
                    })
                    .collect(),
            )
        })
        .collect()
}

/// The styled row model shared by mobile Markdown surfaces.
pub(crate) fn markdown_table_model(rows: impl IntoIterator<Item = Vec<StyledText>>) -> ModelRc<MarkdownTableRow> {
    ModelRc::new(VecModel::from(
        rows.into_iter()
            .map(|cells| MarkdownTableRow {
                cells: ModelRc::new(VecModel::from(cells)),
            })
            .collect::<Vec<_>>(),
    ))
}

fn blocks(nodes: &[Node]) -> Vec<Block> {
    nodes.iter().map(block).collect()
}

fn block(node: &Node) -> Block {
    match node {
        Node::Heading(heading) => Block::Heading {
            level: heading.depth,
            text: inline_text(&heading.children),
        },
        Node::Paragraph(paragraph) => Block::Paragraph(inline_text(&paragraph.children)),
        Node::List(list) => Block::List {
            ordered: list.ordered,
            start: list.start,
            items: blocks(&list.children),
        },
        Node::ListItem(item) => Block::ListItem(blocks(&item.children)),
        Node::Blockquote(quote) => Block::Quote(blocks(&quote.children)),
        Node::Code(code) => Block::Code {
            language: code.lang.clone(),
            text: code.value.clone(),
        },
        _ => Block::Text(text(node)),
    }
}

fn inline_text(nodes: &[Node]) -> String {
    nodes.iter().map(text).collect()
}

/// Readable chat prose without presenting Markdown delimiters as message text.
pub(crate) fn chat_prose(source: &str) -> String {
    if !source.contains(['*', '_', '`', '[', '#', '~', '>']) {
        return source.to_owned();
    }
    let Ok(root) = to_mdast(source, &ParseOptions::gfm()) else {
        return source.to_owned();
    };
    root.children()
        .map(|nodes| nodes.iter().map(text).collect::<Vec<_>>().join("\n\n"))
        .unwrap_or_else(|| source.to_owned())
}

fn text(node: &Node) -> String {
    match node {
        Node::Break(_) => "\n".into(),
        Node::Image(image) => image.alt.clone(),
        Node::ImageReference(image) => image.alt.clone(),
        _ => match node.children() {
            Some(children) => inline_text(children),
            None => node.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    #[test]
    fn file_markdown_preserves_table_cell_markup_and_missing_cells() {
        let blocks = parse_markdown("| A | B |\n| --- | --- |\n| **bold** |\n").unwrap();
        assert_eq!(
            blocks,
            vec![Block::Table(vec![
                vec!["A".into(), "B".into()],
                vec!["**bold**".into(), String::new()]
            ])]
        );
    }

    #[test]
    fn chat_prose_removes_markdown_delimiters_and_keeps_paragraphs() {
        assert_eq!(
            chat_prose("**Ready** to check `chat.png`.\n\n[Open report](https://example.com)."),
            "Ready to check chat.png.\n\nOpen report."
        );
    }

    fn file(content: FileContent) -> FileViewerRequest {
        FileViewerRequest {
            document_id: "document".into(),
            title: "example.md".into(),
            subtitle: None,
            git_provenance: false,
            status: HostStatus::Populated,
            content: Some(content),
        }
    }

    #[test]
    fn unchanged_content_preserves_rows_and_updates_preferences() {
        let mut retained = File::default();
        let mut request = file(FileContent::Markdown("First paragraph".into()));
        let mut reading = ReadingOptions::default();
        retained.model(&request, &reading);
        assert!(retained.blocks.row_count() > 0);
        retained.blocks.set_vec(Vec::new());
        reading.text_scale = 1.5;
        request.subtitle = Some("Updated".into());
        let view = retained.model(&request, &reading);
        assert_eq!(retained.blocks.row_count(), 0);
        assert_eq!(view.text_scale, 1.5);
        assert_eq!(view.detail.as_str(), "Updated");
        request.content = Some(FileContent::Markdown("Changed paragraph".into()));
        retained.model(&request, &reading);
        assert!(retained.blocks.row_count() > 0);
    }

    #[test]
    fn metadata_changes_do_not_rehighlight_source() {
        let mut retained = File::default();
        let mut request = file(FileContent::Source {
            lines: vec![SourceLine {
                number: 1,
                text: "let x = 1;".into(),
            }],
        });
        request.title = "example.rs".into();
        retained.model(&request, &ReadingOptions::default());
        assert!(retained.lines.row_count() > 0);
        retained.lines.set_vec(Vec::new());
        request.subtitle = Some("Current version".into());
        let view = retained.model(&request, &ReadingOptions::default());
        assert_eq!(retained.lines.row_count(), 0);
        assert_eq!(view.detail.as_str(), "Current version");
    }
}
