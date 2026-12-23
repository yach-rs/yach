use std::collections::HashSet;
use std::path::{Path, PathBuf};

use aves::utils::database::connect_database;
use futures_util::future::try_join_all;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::task::JoinSet;

use crate::project::workspace::read_columns;
use crate::project::{
    CheckRecordDependencyInput, FileEvidenceAttempt, ProjectRecordDependency, ProjectSudoService,
    ReadCurrentScriptsInput, ReadLandingColumnsInput, ReadReviewBasisInput, RecordColumns, ResolveTicketCommitInput,
    ReviewBasisState,
};
use crate::tasks::{ListStageTasksInput, dispatch_list_stage_tasks};
use crate::utils::database::open_local_db;

use super::actor::{Actor, OperationCompletion};
use super::file_review::{FileReviewTaskTitle, compose_review};
use super::files::{FilesSources, TicketFilesSubject, read_ticket_files};
use super::messages::{TicketRequest, TicketRequestPayload, TicketResponse};
use super::types::{ArchivedTicketRead, EntryStatus, RecordNote, Ticket, TicketError};
use super::{archive, archived, read_model, record_levels, shape};

const SHAPE_PATH: &str = include_str!("queries/shape_path.sql");
const LIST_TICKETS: &str = include_str!("queries/list_tickets.sql");

/// Verify the roots and immediate parent identities actually referenced by this ticket.
pub(super) async fn dependency_reason(
    config_dir: &Path,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
) -> Result<Option<RecordNote>, TicketError> {
    let mut previous = None;
    for entry in &ticket.entries {
        if entry.reopen_reason.is_some() {
            previous = None;
        }
        if entry.definition.user_workspace() {
            continue;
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
                None => return Ok(Some(RecordNote::LandingMissing)),
            },
            Err(_) => return Ok(Some(RecordNote::LandingUnreadable)),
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
            return Ok(Some(RecordNote::LandingUnreadable));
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
            ProjectRecordDependency::RootUnavailable => return Ok(Some(RecordNote::RootUnavailable)),
            ProjectRecordDependency::ObjectUnavailable => return Ok(Some(RecordNote::ObjectUnavailable)),
            ProjectRecordDependency::ChainUnavailable => return Ok(Some(RecordNote::ChainUnavailable)),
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
    pub reason: Option<RecordNote>,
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
    let mut unavailable = shape.is_none().then_some(RecordNote::ShapeUnavailable);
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
                unavailable = Some(RecordNote::ShapeUnavailable);
            }
        } else {
            unknown = true;
        }
        files.push(shape);
    }
    // Each phase's commit checks and landing record are independent reads; fetch them together, then fold
    // them in phase order exactly as before.
    let project_id = ticket.project_id.0.clone();
    let committed = |commit: String| {
        let project_id = project_id.clone();
        async move {
            project
                .resolve_ticket_commit(ResolveTicketCommitInput {
                    project_id,
                    expected_commit: Some(commit.clone()),
                })
                .await
                .is_ok()
                .then_some(commit)
        }
    };
    let committed = &committed;
    let phases = try_join_all(ticket.entries.iter().map(|entry| async move {
        let landed = match entry.landed_commit() {
            Some(commit) => committed(commit.to_owned()).await,
            None => None,
        };
        if entry.definition.user_workspace() {
            return Ok((landed, None));
        }
        let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id) else {
            return Ok::<_, TicketError>((landed, None));
        };
        if entry.status == EntryStatus::Running
            && super::completion::flow_completion(config_dir, execution_id)
                .await?
                .is_none()
        {
            return Ok((landed, None));
        }
        let columns = project
            .read_landing_columns(ReadLandingColumnsInput { flow_id, execution_id })
            .await
            .map(|output| output.columns);
        let work = match &columns {
            Ok(Some(record)) if matches!(record.schema_version.as_deref(), Some("4" | "5" | "6")) => {
                match record
                    .columns
                    .get("work_state_id")
                    .and_then(|values| values.first())
                    .and_then(Option::as_ref)
                {
                    Some(commit) => committed(commit.clone()).await,
                    None => None,
                }
            }
            _ => None,
        };
        Ok((landed, Some((columns, work))))
    }))
    .await?;
    let mut commits: Vec<String> = Vec::new();
    let mut scripts = None;
    let mut capture_missing = false;
    for (landed, record) in phases {
        if let Some(commit_id) = landed
            && !commits.contains(&commit_id)
        {
            commits.push(commit_id);
        }
        let Some((columns, work)) = record else { continue };
        match columns {
            Ok(Some(record)) => {
                let version = record.schema_version.as_deref();
                if !record.column_errors.is_empty() || !matches!(version, Some("4" | "5" | "6")) {
                    unknown = true;
                }
                if let Some(commit_id) = work
                    && !commits.contains(&commit_id)
                {
                    commits.push(commit_id);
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
            Ok(None) => unavailable = Some(RecordNote::LandingMissing),
            Err(_) => unavailable = Some(RecordNote::LandingUnreadable),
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
            reason: Some(reason),
            shape: None,
            files: Vec::new(),
            commits,
            scripts: current.map(serde_json::to_value).transpose()?,
        });
    }
    let (level, reason) = if unknown {
        (RecordDisplayLevel::Raw, Some(RecordNote::Older))
    } else if capture_missing {
        (RecordDisplayLevel::Full, Some(RecordNote::CaptureAbsent))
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
            TicketRequestPayload::ReadTicketFileReview { ticket_id } => {
                let ticket = self.get_ticket(ticket_id).await;
                operations.spawn(async move {
                    let result =
                        async {
                            let ticket = ticket?;
                            let project = project.ok_or(TicketError::ProjectNotFound)?;
                            let landed = project
                                .read_review_basis(ReadReviewBasisInput {
                                    ticket_id: ticket.id.clone(),
                                    project_id: ticket.project_id.0.clone(),
                                    attempts: Vec::new(),
                                })
                                .await
                                .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
                            let attempts: Vec<_> = ticket
                                .entries
                                .iter()
                                .filter(|entry| entry.status == EntryStatus::Running)
                                .filter_map(|entry| {
                                    Some(FileEvidenceAttempt {
                                        stage_number: entry.stage_number,
                                        flow_id: entry.child_flow_id?.to_string(),
                                        execution_id: entry.execution_id?.to_string(),
                                    })
                                })
                                .collect();
                            let (live, verified_attempt) = if attempts.len() == 1 {
                                let output = project
                                    .read_review_basis(ReadReviewBasisInput {
                                        ticket_id: ticket.id.clone(),
                                        project_id: ticket.project_id.0.clone(),
                                        attempts,
                                    })
                                    .await
                                    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
                                (
                                    match output.basis {
                                        ReviewBasisState::Live(live) => Some(live),
                                        _ => None,
                                    },
                                    output.verified_attempt,
                                )
                            } else {
                                (None, None)
                            };
                            let state = super::file_review::read(&config_dir, &ticket.id).await?;
                            let mut task_titles = Vec::new();
                            for entry in &ticket.entries {
                                if let Ok(output) = dispatch_list_stage_tasks(
                                    &context,
                                    ListStageTasksInput {
                                        ticket_id: ticket.id.clone(),
                                        stage_number: entry.stage_number,
                                    },
                                )
                                .await
                                {
                                    task_titles.extend(output.tasks.tasks.into_iter().map(|task| {
                                        FileReviewTaskTitle {
                                            task_id: task.id.0.to_string(),
                                            stage_number: entry.stage_number,
                                            title: task.title,
                                        }
                                    }));
                                }
                            }
                            let basis = match (&landed.basis, &live) {
                                (ReviewBasisState::Unavailable(_), Some(live)) => ReviewBasisState::Live(live.clone()),
                                _ => landed.basis,
                            };
                            Ok(TicketResponse::TicketFileReviewRead {
                                review: compose_review(basis, live, verified_attempt, state, task_titles),
                            })
                        }
                        .await;
                    let _ = request.reply_to.send(result);
                    OperationCompletion::Complete
                });
            }
            TicketRequestPayload::ReadTicketFiles { ticket_id } => {
                let ticket_id = ticket_id.clone();
                let subject = async {
                    if archive::status(&config_dir, &ticket_id).await?.is_some() {
                        let ticket = shape::read_ticket(&config_dir, &ticket_id, &self.ready_sessions).await?;
                        Ok(TicketFilesSubject::Legacy(Box::new(ticket)))
                    } else {
                        self.get_ticket(&ticket_id)
                            .await
                            .map(|ticket| TicketFilesSubject::Live(Box::new(ticket)))
                    }
                }
                .await;
                let sources = FilesSources {
                    config_dir: config_dir.clone(),
                    tasks: self.tasks.clone(),
                    project: self.project.clone(),
                };
                operations.spawn(async move {
                    let subject = match subject {
                        Ok(TicketFilesSubject::Legacy(ticket)) => {
                            match archived::read(&config_dir, (*ticket).clone()).await {
                                Ok(ArchivedTicketRead::Artifact(archive)) => Ok(TicketFilesSubject::Archived(archive)),
                                _ => Ok(TicketFilesSubject::Legacy(ticket)),
                            }
                        }
                        other => other,
                    };
                    let result = match subject {
                        Ok(subject) => read_ticket_files(sources, subject, ticket_id)
                            .await
                            .map(|files| TicketResponse::TicketFilesRead { files }),
                        Err(error) => Err(error),
                    };
                    let _ = request.reply_to.send(result);
                    OperationCompletion::Complete
                });
            }
            TicketRequestPayload::GetTicketDetail { ticket_id } => {
                let ticket = self.get_ticket_with_revision(ticket_id).await;
                operations.spawn(async move {
                    let result = async {
                        let (ticket, next_shape_revision) = ticket?;
                        let id = ticket.id.clone();
                        let project = project.ok_or(TicketError::ProjectNotFound)?;
                        let gate = gate.ok_or(TicketError::NotFound)?;
                        let detail = read_model::detail_with_revision(
                            &config_dir,
                            &context,
                            gate.as_ref(),
                            project.as_ref(),
                            ticket,
                            Some(next_shape_revision),
                        )
                        .await?;
                        if super::archive::hidden(&config_dir, &id).await? {
                            return Err(TicketError::NotFound);
                        }
                        Ok(TicketResponse::TicketDetailFound { detail })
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
                        // Archived tickets are never shown, so they are never read.
                        let database = open_local_db(&config_dir).await?;
                        let connection = connect_database(&database).await?;
                        let mut rows = connection.query(LIST_TICKETS, (None::<String>,)).await?;
                        let mut visible = HashSet::new();
                        while let Some(row) = rows.next().await? {
                            visible.insert(row.get::<String>(0)?);
                        }
                        drop(rows);
                        let tickets: Vec<_> = tickets?
                            .into_iter()
                            .filter(|ticket| visible.contains(&ticket.id.0))
                            .collect();
                        // Each ticket's view is independent; build them together.
                        let views = try_join_all(tickets.into_iter().map(|ticket| {
                            let (config_dir, context, gate, project) = (&config_dir, &context, &gate, &project);
                            async move {
                                let id = ticket.id.clone();
                                match read_model::read(config_dir, context, gate.as_ref(), project.as_ref(), ticket)
                                    .await
                                {
                                    Ok(mut view) => {
                                        super::arrangement::apply_stage_display_names(config_dir, &mut view.ticket)
                                            .await?;
                                        Ok(Some(view))
                                    }
                                    Err(error) => {
                                        if super::archive::hidden(config_dir, &id).await? {
                                            Ok(None)
                                        } else {
                                            Err(error)
                                        }
                                    }
                                }
                            }
                        }))
                        .await?
                        .into_iter()
                        .flatten()
                        .collect();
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
                        (Ok(ticket), Some(project)) => {
                            async {
                                let id = ticket.id.clone();
                                let record = record_levels::read(&config_dir, project.as_ref(), ticket).await?;
                                if super::archive::hidden(&config_dir, &id).await? {
                                    return Err(TicketError::NotFound);
                                }
                                Ok(TicketResponse::TicketRecordFound { record })
                            }
                            .await
                        }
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
