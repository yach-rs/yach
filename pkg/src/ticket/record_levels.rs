use std::path::{Path, PathBuf};

use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::task::JoinSet;

use crate::application_ui::labels::ticket as labels;
use crate::project::workspace::read_columns;
use crate::project::{
    CheckRecordDependencyInput, ProjectRecordDependency, ProjectSudoService, ReadCurrentScriptsInput,
    ReadLandingColumnsInput, RecordColumns, ResolveTicketCommitInput,
};
use crate::utils::database::open_local_db;

use super::actor::{Actor, OperationCompletion};
use super::messages::{TicketRequest, TicketRequestPayload, TicketResponse};
use super::types::{EntryStatus, Ticket, TicketError};
use super::{read_model, record_levels};

const SHAPE_PATH: &str = include_str!("queries/shape_path.sql");

/// Verify the roots and immediate parent identities actually referenced by this ticket.
pub(super) async fn dependency_reason(
    config_dir: &Path,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
) -> Result<Option<&'static str>, TicketError> {
    let mut previous = None;
    for entry in &ticket.entries {
        if entry.reopen_reason.is_some() {
            previous = None;
        }
        let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id) else {
            continue;
        };
        if entry.status == EntryStatus::Running
            && super::completion::flow_completion(config_dir, execution_id)
                .await?
                .is_none()
        {
            continue;
        }
        let columns = match project
            .read_landing_columns(ReadLandingColumnsInput { flow_id, execution_id })
            .await
        {
            Ok(output) => match output.columns {
                Some(columns) => columns,
                None => return Ok(Some(labels::RECORD_LANDING_MISSING)),
            },
            Err(_) => return Ok(Some(labels::RECORD_LANDING_UNREADABLE)),
        };
        let known = matches!(columns.schema_version.as_deref(), Some("4" | "5" | "6"));
        let work = if known {
            columns
                .columns
                .get("work_state_id")
                .and_then(|values| values.first())
                .and_then(Option::as_ref)
                .cloned()
        } else {
            None
        };
        if known
            && work.is_none()
            && entry.sequence_state.as_ref().is_some_and(|state| {
                matches!(
                    state.landing,
                    super::types::StageLandingState::Landed { has_work: true, .. }
                )
            })
        {
            return Ok(Some(labels::RECORD_LANDING_UNREADABLE));
        }
        let checked = project
            .check_record_dependency(CheckRecordDependencyInput {
                project_id: ticket.project_id.0.clone(),
                flow_id,
                execution_id,
                expected_parent: previous.clone(),
                work_state: work.clone(),
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        match checked.state {
            ProjectRecordDependency::Available => {}
            ProjectRecordDependency::RootUnavailable => return Ok(Some(labels::RECORD_ROOT_UNAVAILABLE)),
            ProjectRecordDependency::ObjectUnavailable => return Ok(Some(labels::RECORD_OBJECT_UNAVAILABLE)),
            ProjectRecordDependency::ChainUnavailable => return Ok(Some(labels::RECORD_CHAIN_UNAVAILABLE)),
        }
        if !known {
            previous = None;
        } else if work.is_some() {
            previous = work;
        }
    }
    Ok(None)
}

/// Availability of the ticket's persisted record on this read.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecordDisplayLevel {
    Full,
    Raw,
    GitOnly,
}

/// The facts actually loaded for one record display.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketRecordView {
    pub level: RecordDisplayLevel,
    pub reason: Option<String>,
    pub shape: Option<Value>,
    pub files: Vec<RecordColumns>,
    pub commits: Vec<String>,
    pub scripts: Option<Value>,
}

/// Re-read the indexed files and their individual schemas on every request.
pub(super) async fn read(
    config_dir: &Path,
    project: &dyn ProjectSudoService,
    ticket: Ticket,
) -> Result<TicketRecordView, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(SHAPE_PATH, (ticket.id.0.as_str(),))
        .await?;
    let location: String = rows.next().await?.ok_or(TicketError::NotFound)?.get(0)?;
    drop(rows);
    let path = PathBuf::from(location);
    let shape_dir = config_dir.join("ticket_shapes");
    let shape = if path.parent() == Some(shape_dir.as_path()) {
        tokio::task::spawn_blocking(move || read_columns(&path, "yach.ticket_shape.schema_version"))
            .await
            .ok()
            .and_then(Result::ok)
    } else {
        None
    };
    let mut files = Vec::new();
    let mut unavailable = shape.is_none().then_some(labels::RECORD_SHAPE_UNAVAILABLE);
    let mut unknown = false;
    let mut shape_value = None;
    if let Some(shape) = shape {
        if !shape.column_errors.is_empty() {
            unknown = true;
        }
        if shape.schema_version.as_deref() == Some("1") {
            shape_value = shape
                .columns
                .get("shape")
                .and_then(|values| values.first())
                .and_then(Option::as_ref)
                .and_then(|value| serde_json::from_str(value).ok());
            if shape_value.is_none() {
                unavailable = Some(labels::RECORD_SHAPE_UNAVAILABLE);
            }
        } else {
            unknown = true;
        }
        files.push(shape);
    }
    let mut commits = Vec::new();
    let mut scripts = None;
    let mut capture_missing = false;
    for entry in &ticket.entries {
        if let Some(commit_id) = entry.landed_commit()
            && project
                .resolve_ticket_commit(ResolveTicketCommitInput {
                    project_id: ticket.project_id.0.clone(),
                    expected_commit: Some(commit_id.to_owned()),
                })
                .await
                .is_ok()
            && !commits.iter().any(|known: &String| known == commit_id)
        {
            commits.push(commit_id.to_owned());
        }
        let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id) else {
            continue;
        };
        if entry.status == EntryStatus::Running
            && super::completion::flow_completion(config_dir, execution_id)
                .await?
                .is_none()
        {
            continue;
        }
        match project
            .read_landing_columns(ReadLandingColumnsInput { flow_id, execution_id })
            .await
        {
            Ok(output) => match output.columns {
                Some(record) => {
                    let version = record.schema_version.as_deref();
                    if !record.column_errors.is_empty() {
                        unknown = true;
                    }
                    if !matches!(version, Some("4" | "5" | "6")) {
                        unknown = true;
                    }
                    if matches!(version, Some("4" | "5" | "6"))
                        && let Some(commit_id) = record
                            .columns
                            .get("work_state_id")
                            .and_then(|values| values.first())
                            .and_then(Option::as_ref)
                        && project
                            .resolve_ticket_commit(ResolveTicketCommitInput {
                                project_id: ticket.project_id.0.clone(),
                                expected_commit: Some(commit_id.clone()),
                            })
                            .await
                            .is_ok()
                        && !commits.iter().any(|known: &String| known == commit_id)
                    {
                        commits.push(commit_id.clone());
                    }
                    if matches!(version, Some("5" | "6")) {
                        scripts = record
                            .columns
                            .get("canvas_scripts")
                            .and_then(|values| values.first())
                            .and_then(Option::as_ref)
                            .and_then(|value| serde_json::from_str(value).ok());
                        capture_missing |= !record
                            .columns
                            .get("capture_status")
                            .and_then(|values| values.first())
                            .and_then(Option::as_ref)
                            .is_some_and(|status| status == "captured")
                            || record
                                .columns
                                .get("slot_schemas")
                                .and_then(|values| values.first())
                                .and_then(Option::as_ref)
                                .is_none()
                            || record
                                .columns
                                .get("ticket_values")
                                .and_then(|values| values.first())
                                .and_then(Option::as_ref)
                                .is_none();
                    } else if version == Some("4") {
                        capture_missing = true;
                    }
                    files.push(record);
                }
                None => unavailable = Some(labels::RECORD_LANDING_MISSING),
            },
            Err(_) => unavailable = Some(labels::RECORD_LANDING_UNREADABLE),
        }
    }
    if unavailable.is_none() {
        unavailable = dependency_reason(config_dir, project, &ticket).await?;
    }
    if let Some(reason) = unavailable {
        let current = project
            .read_current_scripts(ReadCurrentScriptsInput {
                project_id: ticket.project_id.0,
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .scripts;
        return Ok(TicketRecordView {
            level: RecordDisplayLevel::GitOnly,
            reason: Some(reason.to_owned()),
            shape: None,
            files: Vec::new(),
            commits,
            scripts: current.map(serde_json::to_value).transpose()?,
        });
    }
    let (level, reason) = if unknown {
        (RecordDisplayLevel::Raw, Some(labels::RECORD_OLDER.to_owned()))
    } else if capture_missing {
        (RecordDisplayLevel::Full, Some(labels::RECORD_CAPTURE_ABSENT.to_owned()))
    } else {
        (RecordDisplayLevel::Full, None)
    };
    Ok(TicketRecordView {
        level,
        reason,
        shape: shape_value,
        files,
        commits,
        scripts,
    })
}

impl Actor {
    pub(super) async fn start_record_read(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let project = self.project.get();
        let gate = self.gate.get();
        let config_dir = self.config_dir.clone();
        let context = self.bus_context.clone();
        match &request.payload {
            TicketRequestPayload::GetTicketDetail { ticket_id } => {
                let ticket = self.get_ticket(ticket_id).await;
                operations.spawn(async move {
                    let result = async {
                        let ticket = ticket?;
                        let project = project.ok_or(TicketError::ProjectNotFound)?;
                        let gate = gate.ok_or(TicketError::NotFound)?;
                        read_model::detail(&config_dir, &context, gate.as_ref(), project.as_ref(), ticket)
                            .await
                            .map(|detail| TicketResponse::TicketDetailFound { detail })
                    }
                    .await;
                    let _ = request.reply_to.send(result);
                    OperationCompletion::Complete
                });
            }
            TicketRequestPayload::ListTicketViews { project_id } => {
                let tickets = self.tickets_for_project(project_id.as_deref()).await;
                operations.spawn(async move {
                    let result = async {
                        let project = project.ok_or(TicketError::ProjectNotFound)?;
                        let gate = gate.ok_or(TicketError::NotFound)?;
                        let mut views = Vec::new();
                        for ticket in tickets? {
                            views.push(
                                read_model::read(&config_dir, &context, gate.as_ref(), project.as_ref(), ticket)
                                    .await?,
                            );
                        }
                        Ok(TicketResponse::TicketViewsListed { tickets: views })
                    }
                    .await;
                    let _ = request.reply_to.send(result);
                    OperationCompletion::Complete
                });
            }
            TicketRequestPayload::GetTicketRecord { ticket_id } => {
                let ticket = self.get_ticket(ticket_id).await;
                operations.spawn(async move {
                    let result = match (ticket, project) {
                        (Ok(ticket), Some(project)) => record_levels::read(&config_dir, project.as_ref(), ticket)
                            .await
                            .map(|record| TicketResponse::TicketRecordFound { record }),
                        (Err(error), _) => Err(error),
                        (_, None) => Err(TicketError::ProjectNotFound),
                    };
                    let _ = request.reply_to.send(result);
                    OperationCompletion::Complete
                });
            }
            _ => unreachable!(),
        }
    }
}
