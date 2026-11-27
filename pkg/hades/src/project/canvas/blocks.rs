use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::labels::project as labels;

use super::builtins::{CanvasBuiltins, CanvasSession};

/// Structural scope token; command resolution belongs to the UI boundary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandScope {
    Global,
    Project { project_id: String },
    Ticket { ticket_id: String },
}

/// Stable command identity and the scope argument supplied on invocation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommandCall {
    pub identity: String,
    pub scope: CommandScope,
}

/// A validated, theme-neutral canvas node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CanvasBlock {
    SectionHeading {
        text: String,
    },
    Text {
        text: String,
    },
    Markdown {
        text: String,
    },
    Graph {
        direction: GraphDirection,
        nodes: Vec<DiagramNode>,
        edges: Vec<DiagramEdge>,
    },
    Drawing {
        width: f64,
        height: f64,
        elements: Vec<DrawingElement>,
    },
    LabelValue {
        label: String,
        value: String,
    },
    TickedList {
        items: Vec<TickedItem>,
    },
    StatusLine {
        status: StatusKind,
        reason: String,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    ProportionalBar {
        passed: u64,
        failed: u64,
        running: u64,
        waiting: u64,
    },
    CommandButton {
        label: String,
        command: CommandCall,
    },
    Avatar {
        name: String,
        identity: String,
    },
    Code {
        text: String,
    },
    CommitList {
        commits: Vec<CommitItem>,
    },
    CommitGraph {
        commits: Vec<GraphCommit>,
    },
    LiveSession {
        session: CanvasSession,
    },
    Row {
        children: Vec<CanvasBlock>,
    },
    Column {
        children: Vec<CanvasBlock>,
    },
    Accordion {
        sections: Vec<AccordionSection>,
    },
}

/// The requested orientation of a connected diagram.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphDirection {
    LeftToRight,
    TopToBottom,
}

/// An author-supplied graph node and optional registered command.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
    pub command: Option<CommandCall>,
}

/// A directed connection between declared graph nodes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DiagramEdge {
    pub from: String,
    pub to: String,
}

/// Drawing primitives in author coordinates, without styling or executable content.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DrawingElement {
    Text { x: f64, y: f64, text: String },
    Line { x1: f64, y1: f64, x2: f64, y2: f64 },
    Box { x: f64, y: f64, width: f64, height: f64 },
    Circle { x: f64, y: f64, radius: f64 },
}

/// A titled section whose contents are validated canvas blocks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccordionSection {
    pub title: String,
    pub children: Vec<CanvasBlock>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TickedItem {
    pub text: String,
    pub ticked: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommitItem {
    pub id: String,
    pub summary: Option<String>,
    pub has_record: Option<bool>,
}

/// A graph node hydrated from repository facts, with ticket landing annotations.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GraphCommit {
    pub id: String,
    pub summary: GraphSummary,
    pub parents: Vec<String>,
    pub landings: Vec<GraphLanding>,
}

/// A repository summary or the absence of one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GraphSummary {
    Text(String),
    Missing,
}

/// A ticket and phase associated with a graph commit.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphLanding {
    pub ticket: String,
    pub stage: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusKind {
    Passed,
    Failed,
    Running,
    Waiting,
}

/// Canvas evaluation failures retain their source and position for bus/UI projection.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error, Serialize, Deserialize)]
#[error("Canvas script could not be evaluated: {reason}")]
pub struct CanvasError {
    pub script: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    #[source]
    pub reason: CanvasErrorReason,
    pub kind: CanvasErrorKind,
}

/// Structural failures in decoded canvas output.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error, Serialize, Deserialize, specta::Type)]
pub enum CanvasValidationError {
    /// A graph node has no identity.
    #[error("{}", labels::DIAGRAM_EMPTY_NODE_ID)]
    EmptyNodeId,
    /// Node identities must be unique.
    #[error("{}", labels::DIAGRAM_DUPLICATE_NODE)]
    DuplicateNodeId,
    /// Parallel edges cannot be represented faithfully.
    #[error("{}", labels::DIAGRAM_DUPLICATE_EDGE)]
    DuplicateEdge,
    /// An edge references an undeclared node.
    #[error("{} {}", labels::DIAGRAM_UNKNOWN_ENDPOINT, .0)]
    UnknownEdgeEndpoint(String),
    /// A graph has no nodes.
    #[error("{}", labels::DIAGRAM_EMPTY_GRAPH)]
    EmptyGraph,
    /// A graph direction token is unknown.
    #[error("{}", labels::DIAGRAM_DIRECTION)]
    InvalidGraphDirection,
    /// Drawing dimensions are not positive and finite.
    #[error("{}", labels::DRAWING_DIMENSIONS)]
    InvalidDrawingDimensions,
    /// A drawing coordinate is not finite.
    #[error("{}", labels::DRAWING_COORDINATES)]
    NonFiniteDrawingCoordinate,
    /// A drawing text run is empty.
    #[error("{}", labels::DRAWING_EMPTY_TEXT)]
    EmptyDrawingText,
    /// A text-bearing block has no text.
    #[error("Canvas text must not be empty.")]
    EmptyText,
    /// A label/value block has no label.
    #[error("Canvas labels must not be empty.")]
    EmptyLabel,
    /// A button lacks a label or command identity.
    #[error("Command buttons need a label and command identity.")]
    CommandFieldsRequired,
    /// A scoped command has no target identity.
    #[error("A scoped command needs a non-empty project or ticket id.")]
    EmptyScopeId,
    /// A row or column contains no blocks.
    #[error("Canvas rows and columns must contain blocks.")]
    EmptyContainer,
    /// A table has no columns or mismatched row widths.
    #[error("Table rows must match the declared columns.")]
    TableColumnsRequired,
    /// The returned value is not a canvas root.
    #[error("The script must return a canvas root.")]
    InvalidRoot,
    /// Canvas children are not an array.
    #[error("Canvas children must be an array of blocks.")]
    InvalidChildren,
    /// A block is not an object.
    #[error("A canvas block must be an object.")]
    InvalidBlock,
    /// A block field is missing or has the wrong type.
    #[error("A canvas block has a missing or invalid field.")]
    InvalidField,
    /// A status token is not recognized.
    #[error("Canvas status must be passed, failed, running, or waiting.")]
    InvalidStatus,
    /// A command scope token is not recognized.
    #[error("A command uses an unknown scope.")]
    InvalidCommandScope,
    /// The representative input has no live session.
    #[error("A live session is unavailable in this canvas context.")]
    LiveSessionUnavailable,
    /// The returned block type is not recognized.
    #[error("The script returned an unknown canvas block.")]
    UnknownBlock,
}

/// A structural cause or an interpreter, schema, or upload diagnostic.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error, Serialize, Deserialize, specta::Type)]
pub enum CanvasErrorReason {
    /// The returned block tree failed structural validation.
    #[error(transparent)]
    Validation(#[from] CanvasValidationError),
    /// Rhai reported a parse, evaluation, or limit error.
    #[error("{0}")]
    Interpreter(String),
    /// The script exceeds the source size limit.
    #[error("The canvas script exceeds the supported source size.")]
    ScriptTooLarge,
    /// Evaluation panicked and was caught.
    #[error("Canvas evaluation stopped after a script panic.")]
    Panic,
    /// The script calls an unregistered function.
    #[error("Canvas script calls an unregistered function '{0}'.")]
    UnknownFunction(String),
    /// The declared canvas version is newer than supported.
    #[error("The canvas script set targets an unknown future version.")]
    FutureVersion,
    /// The declared canvas version is invalid.
    #[error("The canvas script set has an invalid version.")]
    InvalidVersion,
    /// A representative slot did not validate against its schema.
    #[error("Ticket field '{slot}' did not match its project schema: {reason}")]
    Schema { slot: String, reason: String },
    /// A required script is empty.
    #[error("A page or supplied flyover script must not be empty.")]
    ScriptRequired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasErrorKind {
    Parse,
    Evaluation,
    Limit,
    Panic,
    InvalidTree,
    UnknownFunction,
    InvalidVersion,
    UnknownFutureVersion,
    Schema,
}

impl CanvasBlock {
    pub(crate) fn validate(&self) -> Result<(), CanvasValidationError> {
        match self {
            Self::SectionHeading { text } | Self::Text { text } | Self::Code { text } | Self::Markdown { text }
                if text.trim().is_empty() =>
            {
                Err(CanvasValidationError::EmptyText)
            }
            Self::LabelValue { label, .. } if label.trim().is_empty() => Err(CanvasValidationError::EmptyLabel),
            Self::CommandButton { label, command } => {
                if label.trim().is_empty() || command.identity.trim().is_empty() {
                    return Err(CanvasValidationError::CommandFieldsRequired);
                }
                validate_command(command)
            }
            Self::Graph { nodes, edges, .. } => validate_graph(nodes, edges),
            Self::Drawing {
                width,
                height,
                elements,
            } => validate_drawing(*width, *height, elements),
            Self::Row { children } | Self::Column { children } => {
                if children.is_empty() {
                    return Err(CanvasValidationError::EmptyContainer);
                }
                children.iter().try_for_each(Self::validate)
            }
            Self::Accordion { sections } => {
                if sections.is_empty() {
                    return Err(CanvasValidationError::EmptyContainer);
                }
                for section in sections {
                    if section.title.trim().is_empty() {
                        return Err(CanvasValidationError::EmptyLabel);
                    }
                    if section.children.is_empty() {
                        return Err(CanvasValidationError::EmptyContainer);
                    }
                    section.children.iter().try_for_each(Self::validate)?;
                }
                Ok(())
            }
            Self::Table { columns, rows } => {
                if columns.is_empty() || rows.iter().any(|row| row.len() != columns.len()) {
                    return Err(CanvasValidationError::TableColumnsRequired);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// Evaluate the script output as a strict JSON-shaped Rhai value and validate every block.
pub(crate) fn validate_block_tree(
    value: rhai::Dynamic,
    builtins: &CanvasBuiltins,
    script: &str,
) -> Result<Vec<CanvasBlock>, CanvasError> {
    let map = value
        .try_cast::<rhai::Map>()
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidRoot))?;
    if map
        .get("type")
        .and_then(|value| value.clone().try_cast::<String>())
        .as_deref()
        != Some("canvas")
    {
        return Err(invalid(script, CanvasValidationError::InvalidRoot));
    }
    let roots = map
        .get("children")
        .and_then(|value| value.clone().try_cast::<rhai::Array>())
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidChildren))?;
    roots
        .into_iter()
        .map(|node| decode_node(node, builtins, script))
        .collect()
}

fn decode_node(value: rhai::Dynamic, builtins: &CanvasBuiltins, script: &str) -> Result<CanvasBlock, CanvasError> {
    let map = value
        .try_cast::<rhai::Map>()
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidBlock))?;
    let text = |key: &str| -> Result<String, CanvasError> {
        map.get(key)
            .and_then(|value| value.clone().try_cast::<String>())
            .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))
    };
    let children = || -> Result<Vec<CanvasBlock>, CanvasError> {
        map.get("children")
            .and_then(|value| value.clone().try_cast::<rhai::Array>())
            .ok_or_else(|| invalid(script, CanvasValidationError::InvalidChildren))?
            .into_iter()
            .map(|child| decode_node(child, builtins, script))
            .collect()
    };
    let kind = text("type")?;
    let block = match kind.as_str() {
        "section_heading" => CanvasBlock::SectionHeading { text: text("text")? },
        "text" => CanvasBlock::Text { text: text("text")? },
        "markdown" => CanvasBlock::Markdown { text: text("text")? },
        "graph" => CanvasBlock::Graph {
            direction: match text("direction")?.as_str() {
                "left_to_right" => GraphDirection::LeftToRight,
                "top_to_bottom" => GraphDirection::TopToBottom,
                _ => return Err(invalid(script, CanvasValidationError::InvalidGraphDirection)),
            },
            nodes: decode_diagram_nodes(map.get("nodes"), script)?,
            edges: decode_diagram_edges(map.get("edges"), script)?,
        },
        "drawing" => CanvasBlock::Drawing {
            width: number(&map, "width", script)?,
            height: number(&map, "height", script)?,
            elements: decode_drawing(map.get("elements"), script)?,
        },
        "code" => CanvasBlock::Code { text: text("text")? },
        "label_value" => CanvasBlock::LabelValue {
            label: text("label")?,
            value: text("value")?,
        },
        "status_line" => CanvasBlock::StatusLine {
            status: match text("status")?.as_str() {
                "passed" => StatusKind::Passed,
                "failed" => StatusKind::Failed,
                "running" => StatusKind::Running,
                "waiting" => StatusKind::Waiting,
                _ => return Err(invalid(script, CanvasValidationError::InvalidStatus)),
            },
            reason: text("reason")?,
        },
        "row" => CanvasBlock::Row { children: children()? },
        "column" => CanvasBlock::Column { children: children()? },
        "accordion" => CanvasBlock::Accordion {
            sections: decode_sections(map.get("sections"), builtins, script)?,
        },
        "command_button" => CanvasBlock::CommandButton {
            label: text("label")?,
            command: decode_command(&map, script)?,
        },
        "live_session" => CanvasBlock::LiveSession {
            session: builtins
                .ticket
                .session
                .clone()
                .ok_or_else(|| invalid(script, CanvasValidationError::LiveSessionUnavailable))?,
        },
        "ticked_list" => CanvasBlock::TickedList {
            items: decode_ticked(map.get("items"), script)?,
        },
        "table" => CanvasBlock::Table {
            columns: decode_strings(map.get("columns"), script)?,
            rows: decode_rows(map.get("rows"), script)?,
        },
        "proportional_bar" => CanvasBlock::ProportionalBar {
            passed: integer(&map, "passed", script)?,
            failed: integer(&map, "failed", script)?,
            running: integer(&map, "running", script)?,
            waiting: integer(&map, "waiting", script)?,
        },
        "commit_list" => CanvasBlock::CommitList {
            commits: decode_commits(map.get("commits"), script)?,
        },
        "commit_graph" => CanvasBlock::CommitGraph {
            commits: graph_commits(decode_commits(map.get("commits"), script)?, builtins),
        },
        "avatar" => CanvasBlock::Avatar {
            name: text("name")?,
            identity: text("identity")?,
        },
        _ => return Err(invalid(script, CanvasValidationError::UnknownBlock)),
    };
    block.validate().map_err(|reason| invalid(script, reason))?;
    Ok(block)
}

/// Yach's own change map for the project Changes tab: the project's full recorded history as a commit graph.
pub fn project_change_map(builtins: &CanvasBuiltins) -> CanvasBlock {
    let items = builtins
        .project
        .iter()
        .flat_map(|project| &project.history.graph_commits)
        .map(|commit| CommitItem {
            id: commit.id.clone(),
            summary: None,
            has_record: None,
        })
        .collect();
    CanvasBlock::CommitGraph {
        commits: graph_commits(items, builtins),
    }
}

fn graph_commits(items: Vec<CommitItem>, builtins: &CanvasBuiltins) -> Vec<GraphCommit> {
    items
        .into_iter()
        .map(|item| {
            let project = builtins.project.as_ref();
            let mut matches = project
                .into_iter()
                .flat_map(|p| &p.history.graph_commits)
                .filter(|commit| item.id.len() >= 8 && commit.id.starts_with(&item.id));
            let first = matches.next();
            let source = if matches.next().is_none() { first } else { None };
            let id = source.map_or_else(|| item.id.clone(), |commit| commit.id.clone());
            let landings = project
                .into_iter()
                .flat_map(|p| &p.history.landings)
                .filter(|landing| landing.commit_id == id)
                .map(|landing| {
                    let title = project
                        .and_then(|p| {
                            p.tickets
                                .iter()
                                .find(|t| t.ticket.id.0 == landing.ticket_id)
                        })
                        .map(|t| t.ticket.title.as_str())
                        .unwrap_or(&landing.ticket_id);
                    GraphLanding {
                        ticket: title.to_owned(),
                        stage: landing.stage_number,
                    }
                })
                .collect();
            GraphCommit {
                id,
                summary: source
                    .map(|commit| commit.summary.clone())
                    .or(item.summary)
                    .filter(|summary| !summary.trim().is_empty())
                    .map_or(GraphSummary::Missing, GraphSummary::Text),
                parents: source
                    .map(|commit| commit.parents.clone())
                    .unwrap_or_default(),
                landings,
            }
        })
        .collect()
}

fn decode_sections(
    value: Option<&rhai::Dynamic>,
    builtins: &CanvasBuiltins,
    script: &str,
) -> Result<Vec<AccordionSection>, CanvasError> {
    value
        .and_then(|value| value.clone().try_cast::<rhai::Array>())
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?
        .into_iter()
        .map(|section| {
            let section = section
                .try_cast::<rhai::Map>()
                .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?;
            let title = section
                .get("title")
                .and_then(|value| value.clone().try_cast::<String>())
                .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?;
            let children = section
                .get("children")
                .and_then(|value| value.clone().try_cast::<rhai::Array>())
                .ok_or_else(|| invalid(script, CanvasValidationError::InvalidChildren))?
                .into_iter()
                .map(|child| decode_node(child, builtins, script))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(AccordionSection { title, children })
        })
        .collect()
}

fn decode_strings(value: Option<&rhai::Dynamic>, script: &str) -> Result<Vec<String>, CanvasError> {
    value
        .and_then(|value| value.clone().try_cast::<rhai::Array>())
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?
        .into_iter()
        .map(|value| {
            value
                .try_cast::<String>()
                .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))
        })
        .collect()
}

fn decode_rows(value: Option<&rhai::Dynamic>, script: &str) -> Result<Vec<Vec<String>>, CanvasError> {
    value
        .and_then(|value| value.clone().try_cast::<rhai::Array>())
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?
        .into_iter()
        .map(|row| decode_strings(Some(&row), script))
        .collect()
}

fn decode_ticked(value: Option<&rhai::Dynamic>, script: &str) -> Result<Vec<TickedItem>, CanvasError> {
    value
        .and_then(|value| value.clone().try_cast::<rhai::Array>())
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?
        .into_iter()
        .map(|item| {
            let item = item
                .try_cast::<rhai::Map>()
                .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?;
            let text = item
                .get("text")
                .and_then(|value| value.clone().try_cast::<String>())
                .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?;
            let ticked = item
                .get("ticked")
                .and_then(|value| value.clone().try_cast::<bool>())
                .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?;
            Ok(TickedItem { text, ticked })
        })
        .collect()
}

fn decode_commits(value: Option<&rhai::Dynamic>, script: &str) -> Result<Vec<CommitItem>, CanvasError> {
    value
        .and_then(|value| value.clone().try_cast::<rhai::Array>())
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?
        .into_iter()
        .map(|item| {
            let item = item
                .try_cast::<rhai::Map>()
                .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?;
            let get = |key: &str| {
                item.get(key)
                    .and_then(|value| value.clone().try_cast::<String>())
                    .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))
            };
            let has_record = item
                .get("has_record")
                .map(|value| {
                    value
                        .clone()
                        .try_cast::<bool>()
                        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))
                })
                .transpose()?;
            let summary = item
                .get("summary")
                .map(|value| {
                    value
                        .clone()
                        .try_cast::<String>()
                        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))
                })
                .transpose()?;
            Ok(CommitItem {
                id: get("id")?,
                summary,
                has_record,
            })
        })
        .collect()
}

fn field(map: &rhai::Map, key: &str, script: &str) -> Result<String, CanvasError> {
    map.get(key)
        .and_then(|v| v.clone().try_cast::<String>())
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))
}

fn number(map: &rhai::Map, key: &str, script: &str) -> Result<f64, CanvasError> {
    map.get(key)
        .and_then(|v| {
            v.as_float()
                .ok()
                .or_else(|| v.as_int().ok().map(|n| n as f64))
        })
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))
}

fn maps(value: Option<&rhai::Dynamic>, script: &str) -> Result<Vec<rhai::Map>, CanvasError> {
    value
        .and_then(|v| v.clone().try_cast::<rhai::Array>())
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?
        .into_iter()
        .map(|v| {
            v.try_cast::<rhai::Map>()
                .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))
        })
        .collect()
}

fn decode_command(map: &rhai::Map, script: &str) -> Result<CommandCall, CanvasError> {
    let identity = if map.contains_key("identity") {
        field(map, "identity", script)?
    } else {
        field(map, "command", script)?
    };
    let scope = match field(map, "scope", script)?.as_str() {
        "global" => CommandScope::Global,
        "project" => CommandScope::Project {
            project_id: field(map, "scope_id", script)?,
        },
        "ticket" => CommandScope::Ticket {
            ticket_id: field(map, "scope_id", script)?,
        },
        _ => return Err(invalid(script, CanvasValidationError::InvalidCommandScope)),
    };
    Ok(CommandCall { identity, scope })
}

fn decode_diagram_nodes(value: Option<&rhai::Dynamic>, script: &str) -> Result<Vec<DiagramNode>, CanvasError> {
    maps(value, script)?
        .into_iter()
        .map(|map| {
            let command = match map.get("command") {
                None => None,
                Some(value) if value.is_unit() => None,
                Some(value) => {
                    let command = value
                        .clone()
                        .try_cast::<rhai::Map>()
                        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))?;
                    Some(decode_command(&command, script)?)
                }
            };
            Ok(DiagramNode {
                id: field(&map, "id", script)?,
                label: field(&map, "label", script)?,
                command,
            })
        })
        .collect()
}

fn decode_diagram_edges(value: Option<&rhai::Dynamic>, script: &str) -> Result<Vec<DiagramEdge>, CanvasError> {
    maps(value, script)?
        .into_iter()
        .map(|map| {
            Ok(DiagramEdge {
                from: field(&map, "from", script)?,
                to: field(&map, "to", script)?,
            })
        })
        .collect()
}

fn decode_drawing(value: Option<&rhai::Dynamic>, script: &str) -> Result<Vec<DrawingElement>, CanvasError> {
    maps(value, script)?
        .into_iter()
        .map(|map| {
            let n = |key| number(&map, key, script);
            match field(&map, "type", script)?.as_str() {
                "text" => Ok(DrawingElement::Text {
                    x: n("x")?,
                    y: n("y")?,
                    text: field(&map, "text", script)?,
                }),
                "line" => Ok(DrawingElement::Line {
                    x1: n("x1")?,
                    y1: n("y1")?,
                    x2: n("x2")?,
                    y2: n("y2")?,
                }),
                "box" => Ok(DrawingElement::Box {
                    x: n("x")?,
                    y: n("y")?,
                    width: n("width")?,
                    height: n("height")?,
                }),
                "circle" => Ok(DrawingElement::Circle {
                    x: n("x")?,
                    y: n("y")?,
                    radius: n("radius")?,
                }),
                _ => Err(invalid(script, CanvasValidationError::InvalidField)),
            }
        })
        .collect()
}

fn validate_command(command: &CommandCall) -> Result<(), CanvasValidationError> {
    if command.identity.trim().is_empty() {
        return Err(CanvasValidationError::CommandFieldsRequired);
    }
    match &command.scope {
        CommandScope::Project { project_id } if project_id.trim().is_empty() => {
            Err(CanvasValidationError::EmptyScopeId)
        }
        CommandScope::Ticket { ticket_id } if ticket_id.trim().is_empty() => Err(CanvasValidationError::EmptyScopeId),
        _ => Ok(()),
    }
}

fn validate_graph(nodes: &[DiagramNode], edges: &[DiagramEdge]) -> Result<(), CanvasValidationError> {
    if nodes.is_empty() {
        return Err(CanvasValidationError::EmptyGraph);
    }
    let mut ids = HashSet::new();
    for node in nodes {
        if node.id.trim().is_empty() {
            return Err(CanvasValidationError::EmptyNodeId);
        }
        if !ids.insert(node.id.as_str()) {
            return Err(CanvasValidationError::DuplicateNodeId);
        }
        if let Some(command) = &node.command {
            validate_command(command)?;
        }
    }
    let mut pairs = HashSet::new();
    for edge in edges {
        for endpoint in [&edge.from, &edge.to] {
            if !ids.contains(endpoint.as_str()) {
                return Err(CanvasValidationError::UnknownEdgeEndpoint(endpoint.clone()));
            }
        }
        if !pairs.insert((&edge.from, &edge.to)) {
            return Err(CanvasValidationError::DuplicateEdge);
        }
    }
    Ok(())
}

fn validate_drawing(width: f64, height: f64, elements: &[DrawingElement]) -> Result<(), CanvasValidationError> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err(CanvasValidationError::InvalidDrawingDimensions);
    }
    for element in elements {
        let finite = match element {
            DrawingElement::Text { x, y, text } => {
                if text.trim().is_empty() {
                    return Err(CanvasValidationError::EmptyDrawingText);
                }
                [*x, *y].into_iter().all(f64::is_finite)
            }
            DrawingElement::Line { x1, y1, x2, y2 } => [*x1, *y1, *x2, *y2].into_iter().all(f64::is_finite),
            DrawingElement::Box { x, y, width, height } => [*x, *y, *width, *height].into_iter().all(f64::is_finite),
            DrawingElement::Circle { x, y, radius } => [*x, *y, *radius].into_iter().all(f64::is_finite),
        };
        if !finite {
            return Err(CanvasValidationError::NonFiniteDrawingCoordinate);
        }
    }
    Ok(())
}

fn integer(map: &rhai::Map, key: &str, script: &str) -> Result<u64, CanvasError> {
    map.get(key)
        .and_then(|value| value.as_int().ok())
        .and_then(|value| u64::try_from(value).ok())
        .ok_or_else(|| invalid(script, CanvasValidationError::InvalidField))
}

fn invalid(script: &str, reason: CanvasValidationError) -> CanvasError {
    CanvasError {
        script: script.to_owned(),
        line: None,
        column: None,
        reason: reason.into(),
        kind: CanvasErrorKind::InvalidTree,
    }
}

#[cfg(test)]
mod tests {
    use super::{CanvasBlock, CanvasErrorReason, CanvasValidationError, DrawingElement};
    use crate::project::canvas::{CanvasBuiltins, CanvasEngine, evaluate_script};

    fn evaluate(source: &str) -> Result<Vec<CanvasBlock>, CanvasErrorReason> {
        evaluate_script(&CanvasEngine::new(), "test", source, &CanvasBuiltins::representative())
            .map_err(|error| error.reason)
    }

    #[test]
    fn mixed_blocks_decode_and_commands_match() {
        let blocks = evaluate(r#"canvas([row([markdown("hello"), graph("left_to_right", [#{id:"a", label:"A", command:#{identity:"open", scope:"project", scope_id:"p"}}], []), drawing(100, 100, [#{type:"text", x:1, y:2, text:"A"}]), command_button("A", "open", "project", "p")])])"#).unwrap();
        let CanvasBlock::Row { children } = &blocks[0] else {
            panic!("expected row")
        };
        assert!(matches!(&children[0], CanvasBlock::Markdown { text } if text == "hello"));
        let CanvasBlock::Graph { nodes, .. } = &children[1] else {
            panic!("expected graph")
        };
        let CanvasBlock::CommandButton { command, .. } = &children[3] else {
            panic!("expected button")
        };
        assert_eq!(nodes[0].command.as_ref(), Some(command));
    }

    #[test]
    fn graph_validation_rejects_invalid_structure() {
        for (source, expected) in [
            (
                r#"canvas([graph("left_to_right", [], [])])"#,
                CanvasValidationError::EmptyGraph,
            ),
            (
                r#"canvas([graph("left_to_right", [#{id:"", label:"A"}], [])])"#,
                CanvasValidationError::EmptyNodeId,
            ),
            (
                r#"canvas([graph("left_to_right", [#{id:"a", label:"A"}, #{id:"a", label:"B"}], [])])"#,
                CanvasValidationError::DuplicateNodeId,
            ),
            (
                r#"canvas([graph("left_to_right", [#{id:"a", label:"A"}], [#{from:"a", to:"a"}, #{from:"a", to:"a"}])])"#,
                CanvasValidationError::DuplicateEdge,
            ),
            (
                r#"canvas([graph("left_to_right", [#{id:"a", label:"A"}], [#{from:"a", to:"missing"}])])"#,
                CanvasValidationError::UnknownEdgeEndpoint("missing".into()),
            ),
            (
                r#"canvas([graph("sideways", [], [])])"#,
                CanvasValidationError::InvalidGraphDirection,
            ),
            (
                r#"canvas([graph("left_to_right", [#{id:"a", label:"A", command:#{identity:"open", scope:"bad"}}], [])])"#,
                CanvasValidationError::InvalidCommandScope,
            ),
            (r#"canvas([markdown("")])"#, CanvasValidationError::EmptyText),
            (
                r#"canvas([drawing(0, 10, [])])"#,
                CanvasValidationError::InvalidDrawingDimensions,
            ),
        ] {
            assert_eq!(evaluate(source).unwrap_err(), CanvasErrorReason::Validation(expected));
        }
    }

    #[test]
    fn drawing_rejects_non_finite_coordinates_and_empty_text() {
        let drawing = |element| CanvasBlock::Drawing {
            width: 10.0,
            height: 10.0,
            elements: vec![element],
        };
        assert_eq!(
            drawing(DrawingElement::Circle {
                x: f64::NAN,
                y: 0.0,
                radius: 1.0
            })
            .validate(),
            Err(CanvasValidationError::NonFiniteDrawingCoordinate)
        );
        assert_eq!(
            drawing(DrawingElement::Text {
                x: 0.0,
                y: 0.0,
                text: " ".into()
            })
            .validate(),
            Err(CanvasValidationError::EmptyDrawingText)
        );
    }
}
