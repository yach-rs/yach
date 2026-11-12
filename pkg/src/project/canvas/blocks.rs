use serde::{Deserialize, Serialize};

use super::builtins::{CanvasBuiltins, CanvasSession};
use crate::application_ui::labels::canvas as labels;

/// Structural scope token; command resolution belongs to the UI boundary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CommandScope {
    Global,
    Project { project_id: String },
    Ticket { ticket_id: String },
}

/// Stable command identity and the scope argument supplied on invocation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct CommandCall {
    pub identity: String,
    pub scope: CommandScope,
}

/// A validated, theme-neutral canvas node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum CanvasBlock {
    SectionHeading {
        text: String,
    },
    Text {
        text: String,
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

/// A titled section whose contents are validated canvas blocks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct AccordionSection {
    pub title: String,
    pub children: Vec<CanvasBlock>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct TickedItem {
    pub text: String,
    pub ticked: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct CommitItem {
    pub id: String,
    pub summary: Option<String>,
    pub has_record: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StatusKind {
    Passed,
    Failed,
    Running,
    Waiting,
}

/// Canvas evaluation failures retain their source and position for bus/UI projection.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error, Serialize, Deserialize)]
#[error("{}", labels::canvas_failure(.reason))]
pub(crate) struct CanvasError {
    pub script: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    #[source]
    pub reason: CanvasErrorReason,
    pub kind: CanvasErrorKind,
}

/// Structural failures in decoded canvas output.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error, Serialize, Deserialize, specta::Type)]
pub enum CanvasValidationError {
    /// A text-bearing block has no text.
    #[error("{}", labels::EMPTY_TEXT)]
    EmptyText,
    /// A label/value block has no label.
    #[error("{}", labels::EMPTY_LABEL)]
    EmptyLabel,
    /// A button lacks a label or command identity.
    #[error("{}", labels::COMMAND_FIELDS_REQUIRED)]
    CommandFieldsRequired,
    /// A scoped command has no target identity.
    #[error("{}", labels::EMPTY_SCOPE_ID)]
    EmptyScopeId,
    /// A row or column contains no blocks.
    #[error("{}", labels::EMPTY_CONTAINER)]
    EmptyContainer,
    /// A table has no columns or mismatched row widths.
    #[error("{}", labels::TABLE_COLUMNS_REQUIRED)]
    TableColumnsRequired,
    /// The returned value is not a canvas root.
    #[error("{}", labels::ROOT_INVALID)]
    InvalidRoot,
    /// Canvas children are not an array.
    #[error("{}", labels::CHILDREN_INVALID)]
    InvalidChildren,
    /// A block is not an object.
    #[error("{}", labels::BLOCK_INVALID)]
    InvalidBlock,
    /// A block field is missing or has the wrong type.
    #[error("{}", labels::BLOCK_FIELD_INVALID)]
    InvalidField,
    /// A status token is not recognized.
    #[error("{}", labels::STATUS_INVALID)]
    InvalidStatus,
    /// A command scope token is not recognized.
    #[error("{}", labels::COMMAND_SCOPE_INVALID)]
    InvalidCommandScope,
    /// The representative input has no live session.
    #[error("{}", labels::LIVE_SESSION_UNAVAILABLE)]
    LiveSessionUnavailable,
    /// The returned block type is not recognized.
    #[error("{}", labels::UNKNOWN_BLOCK)]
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
    #[error("{}", labels::SCRIPT_TOO_LARGE)]
    ScriptTooLarge,
    /// Evaluation panicked and was caught.
    #[error("{}", labels::EVALUATION_PANICKED)]
    Panic,
    /// The script calls an unregistered function.
    #[error("{}", labels::unknown_function(.0))]
    UnknownFunction(String),
    /// The declared canvas version is newer than supported.
    #[error("{}", labels::FUTURE_VERSION)]
    FutureVersion,
    /// The declared canvas version is invalid.
    #[error("{}", labels::INVALID_VERSION)]
    InvalidVersion,
    /// A representative slot did not validate against its schema.
    #[error("{}", labels::slot_validation_failed(.slot, .reason))]
    Schema { slot: String, reason: String },
    /// A required script is empty.
    #[error("{}", labels::SCRIPT_REQUIRED)]
    ScriptRequired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CanvasErrorKind {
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
            Self::SectionHeading { text } | Self::Text { text } | Self::Code { text } if text.trim().is_empty() => {
                Err(CanvasValidationError::EmptyText)
            }
            Self::LabelValue { label, .. } if label.trim().is_empty() => Err(CanvasValidationError::EmptyLabel),
            Self::CommandButton { label, command } => {
                if label.trim().is_empty() || command.identity.trim().is_empty() {
                    return Err(CanvasValidationError::CommandFieldsRequired);
                }
                if let CommandScope::Project { project_id } = &command.scope
                    && project_id.trim().is_empty()
                {
                    return Err(CanvasValidationError::EmptyScopeId);
                }
                if let CommandScope::Ticket { ticket_id } = &command.scope
                    && ticket_id.trim().is_empty()
                {
                    return Err(CanvasValidationError::EmptyScopeId);
                }
                Ok(())
            }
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
        "command_button" => {
            let identity = text("command")?;
            let scope = match text("scope")?.as_str() {
                "global" => CommandScope::Global,
                "project" => CommandScope::Project {
                    project_id: text("scope_id")?,
                },
                "ticket" => CommandScope::Ticket {
                    ticket_id: text("scope_id")?,
                },
                _ => return Err(invalid(script, CanvasValidationError::InvalidCommandScope)),
            };
            CanvasBlock::CommandButton {
                label: text("label")?,
                command: CommandCall { identity, scope },
            }
        }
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
        "avatar" => CanvasBlock::Avatar {
            name: text("name")?,
            identity: text("identity")?,
        },
        _ => return Err(invalid(script, CanvasValidationError::UnknownBlock)),
    };
    block.validate().map_err(|reason| invalid(script, reason))?;
    Ok(block)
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
