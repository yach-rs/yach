use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::sync::Arc;

use arrow::array::{ArrayRef, StringArray};
use arrow::datatypes::{Field, Metadata, Schema};
use arrow::record_batch::RecordBatch;
use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use corv::DiscussSessionId;
use parquet::arrow::ArrowWriter;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::application_ui::labels::ticket as labels;
use crate::gate::{GatePolicySelection, ValidatePolicySelectionInput, dispatch_validate_policy_selection};
use crate::project::{
    ProjectLandingState, ProjectTicketCommit, ReadLandingColumnsInput, ReadStageLandingInput, ResolveTicketCommitInput,
};
use crate::utils::database::open_local_db;

use super::actor::{Actor, OperationCompletion, ShapeCompletion, shape_error};
use super::launch::LaunchRecovery;
use super::messages::{LaunchCurrentStageInput, TicketBroadcast, TicketRequest, TicketRequestPayload, TicketResponse};
use super::types::{
    ChildSource, EntryStatus, InteractiveSessionState, ProjectId, SequenceDefinition, SequenceState, Ticket,
    TicketEntry, TicketError, TicketId, TicketState,
};
use super::{launch, messages, record_levels, shape};

const SHAPE_PATH: &str = include_str!("queries/shape_path.sql");
const REPLACE_TICKET: &str = include_str!("queries/replace_shape_ticket.sql");
const GET_TICKET: &str = include_str!("queries/get_ticket.sql");
const LIST_STAGES: &str = include_str!("queries/list_stages.sql");

pub(super) fn write_shape(path: &Path, ticket: &Ticket) -> Result<(), TicketError> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(shape_error)?;
    let result = write_shape_file(file, ticket).and_then(|()| {
        OpenOptions::new()
            .read(true)
            .open(path)
            .and_then(|file| file.sync_all())
            .map_err(shape_error)
    });
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

fn write_shape_file(file: std::fs::File, ticket: &Ticket) -> Result<(), TicketError> {
    let shape = serde_json::to_string(ticket)?;
    let schema = Arc::new(Schema::new_with_metadata(
        vec![Field::new("shape", arrow::datatypes::DataType::Utf8, false)],
        Metadata::from([
            ("yach.ticket_shape.schema_version".to_owned(), "1".to_owned()),
            ("yach.record.kind".to_owned(), "ticket_shape".to_owned()),
        ]),
    ));
    let column: ArrayRef = Arc::new(StringArray::from(vec![shape]));
    let batch = RecordBatch::try_new(schema.clone(), vec![column]).map_err(shape_error)?;
    let mut writer = ArrowWriter::try_new(file, schema, None).map_err(shape_error)?;
    writer.write(&batch).map_err(shape_error)?;
    writer.close().map_err(shape_error)?;
    Ok(())
}
const DELETE_STAGE: &str = include_str!("queries/delete_unstarted_shape_stage.sql");
const CREATE_STAGE: &str = include_str!("queries/create_stage.sql");
const NEXT_REVISION: &str = include_str!("queries/shape_revision.sql");
const INSERT_HISTORY: &str = include_str!("queries/insert_shape_history.sql");
const MARK_REOPENED: &str = include_str!("queries/mark_reopened_interactive.sql");
const INSERT_REOPEN_SOURCE: &str = include_str!("queries/insert_reopen_source.sql");
const LATEST_REOPEN: &str = include_str!("queries/latest_reopen_stage.sql");
const DELETE_LAUNCH: &str = include_str!("queries/delete_unstarted_launch.sql");
const REPLACE_REOPEN_STAGE: &str = include_str!("queries/replace_reopen_stage.sql");

/// Replace a ticket's unclaimed suffix, or append an interactive stage to a closed ticket.
pub(super) async fn replace(
    config_dir: &Path,
    context: &BusRpcContext,
    original: Ticket,
    from_stage: u32,
    definitions: Vec<SequenceDefinition>,
    reopen_source: Option<ProjectTicketCommit>,
    absent: &HashSet<FlowId>,
) -> Result<(), TicketError> {
    // A cancelling ticket is frozen until its settlement completes; shape mutations must not edit it.
    if matches!(original.state, TicketState::Cancelling { .. }) {
        return Err(TicketError::StageFrozen);
    }
    let closed = matches!(original.state, TicketState::Closed { .. });
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LATEST_REOPEN, (original.id.0.as_str(),))
        .await?;
    let active_start = rows
        .next()
        .await?
        .ok_or(TicketError::NotFound)?
        .get::<Option<i64>>(0)?
        .unwrap_or(1);
    drop(rows);
    validate_replacement(
        &original,
        from_stage,
        &definitions,
        reopen_source.as_ref(),
        absent,
        active_start,
    )?;
    validate_policies(context, &original.project_id.0, &definitions).await?;
    let retained = if closed {
        original.entries.len()
    } else {
        original
            .entries
            .iter()
            .take_while(|entry| entry.stage_number < from_stage)
            .count()
    };
    let preserve_reopen = !closed
        && i64::from(from_stage) == active_start
        && original
            .entries
            .get(retained)
            .is_some_and(|entry| entry.reopen_reason.is_some());
    if preserve_reopen
        && !matches!(definitions.first(), Some(SequenceDefinition::Stage { stage }) if matches!(stage.child, ChildSource::Interactive { .. }))
    {
        return Err(TicketError::ReopenInteractiveRequired);
    }
    let mut ticket = original.clone();
    ticket.entries.truncate(retained);
    for (index, definition) in definitions.into_iter().enumerate() {
        let offset = u32::try_from(index).map_err(|_| TicketError::StageNumberInvalid)?;
        let stage_number = from_stage
            .checked_add(offset)
            .ok_or(TicketError::StageNumberInvalid)?;
        ticket.entries.push(TicketEntry {
            stage_number,
            definition,
            status: EntryStatus::Upcoming,
            child_flow_id: None,
            execution_id: None,
            session_id: None,
            session_state: None,
            launch_failure: None,
            sequence_state: None,
            reopen_reason: if index == 0 && closed {
                reopen_source.as_ref().map(|source| source.reason.clone())
            } else if index == 0 && preserve_reopen {
                original.entries[retained].reopen_reason.clone()
            } else {
                None
            },
        });
    }
    let active_index = if closed {
        retained
    } else {
        ticket
            .entries
            .iter()
            .position(|entry| i64::from(entry.stage_number) >= active_start)
            .unwrap_or(ticket.entries.len())
    };
    let active = &ticket.entries[active_index..];
    if active.is_empty()
        || !active
            .iter()
            .any(|entry| matches!(entry.definition, SequenceDefinition::Stage { .. }))
    {
        return Err(TicketError::StageRequired);
    }
    for (index, entry) in active.iter().enumerate() {
        if matches!(entry.definition, SequenceDefinition::Publication { .. }) && index + 1 != active.len() {
            return Err(TicketError::PublicationPositionInvalid);
        }
    }
    if closed {
        ticket.state = TicketState::Active;
        ticket.current_stage = from_stage;
    }
    let mut rows = connection
        .query(SHAPE_PATH, (ticket.id.0.as_str(),))
        .await?;
    let previous_path: String = rows.next().await?.ok_or(TicketError::NotFound)?.get(0)?;
    drop(rows);
    let directory = config_dir.join("ticket_shapes");
    let path = directory.join([ticket.id.0.as_str(), "-", &Uuid::new_v4().to_string(), ".parquet"].concat());
    let write_path = path.clone();
    let write_ticket = ticket.clone();
    let result = tokio::task::spawn_blocking(move || {
        fs::create_dir_all(&directory).map_err(|error| TicketError::Shape(Box::new(error.into())))?;
        write_shape(&write_path, &write_ticket)
    })
    .await
    .map_err(|error| TicketError::Shape(Box::new(error.into())))?;
    result?;
    let result = async {
        let path_text = path.to_str().ok_or(TicketError::StageNumberInvalid)?;
        let transaction = connection.transaction().await?;
        let old_state = serde_json::to_string(&original.state)?;
        let new_state = serde_json::to_string(&ticket.state)?;
        if transaction
            .execute(
                REPLACE_TICKET,
                (
                    ticket.id.0.as_str(),
                    old_state.as_str(),
                    i64::from(original.current_stage),
                    new_state.as_str(),
                    i64::from(ticket.current_stage),
                    path_text,
                    previous_path.as_str(),
                ),
            )
            .await?
            != 1
        {
            return Err(TicketError::StageFrozen);
        }
        if !closed {
            for entry in &original.entries[retained..] {
                let status = serde_json::to_string(&entry.status)?;
                let definition = serde_json::to_string(&entry.definition)?;
                let flow = entry.child_flow_id.map(|id| id.to_string());
                if let Some(flow_id) = flow.as_deref()
                    && transaction
                        .execute(
                            DELETE_LAUNCH,
                            (ticket.id.0.as_str(), i64::from(entry.stage_number), flow_id),
                        )
                        .await?
                        != 1
                {
                    return Err(TicketError::StageFrozen);
                }
                let replacement = ticket
                    .entries
                    .iter()
                    .find(|item| item.stage_number == entry.stage_number);
                let retain_conversation =
                    replacement.is_some_and(|item| matches!(item.definition.child(), ChildSource::Conversation { .. }));
                if (preserve_reopen && entry.stage_number == from_stage) || retain_conversation {
                    let new_definition =
                        serde_json::to_string(&replacement.ok_or(TicketError::StageFrozen)?.definition)?;
                    if transaction
                        .execute(
                            REPLACE_REOPEN_STAGE,
                            (
                                ticket.id.0.as_str(),
                                i64::from(entry.stage_number),
                                status.as_str(),
                                definition.as_str(),
                                new_definition,
                                flow,
                            ),
                        )
                        .await?
                        != 1
                    {
                        return Err(TicketError::StageFrozen);
                    }
                } else if transaction
                    .execute(
                        DELETE_STAGE,
                        (
                            ticket.id.0.as_str(),
                            i64::from(entry.stage_number),
                            status.as_str(),
                            definition.as_str(),
                            flow,
                        ),
                    )
                    .await?
                    != 1
                {
                    return Err(TicketError::StageFrozen);
                }
            }
        }
        let insert_start = retained + usize::from(preserve_reopen);
        for entry in &ticket.entries[insert_start..] {
            if matches!(entry.definition.child(), ChildSource::Conversation { .. }) {
                continue;
            }
            transaction
                .execute(
                    CREATE_STAGE,
                    (
                        ticket.id.0.as_str(),
                        i64::from(entry.stage_number),
                        serde_json::to_string(&entry.definition)?,
                        serde_json::to_string(&entry.status)?,
                    ),
                )
                .await?;
        }
        if closed
            && transaction
                .execute(MARK_REOPENED, (ticket.id.0.as_str(), i64::from(from_stage)))
                .await?
                != 1
        {
            return Err(TicketError::StageFrozen);
        }
        if let Some(source) = reopen_source {
            transaction
                .execute(
                    INSERT_REOPEN_SOURCE,
                    (
                        ticket.id.0.as_str(),
                        i64::from(from_stage),
                        source.root_path,
                        source.commit_id,
                        source.reason,
                    ),
                )
                .await?;
        }
        let mut rows = transaction
            .query(NEXT_REVISION, (ticket.id.0.as_str(),))
            .await?;
        let revision: i64 = rows.next().await?.ok_or(TicketError::NotFound)?.get(0)?;
        drop(rows);
        transaction
            .execute(INSERT_HISTORY, (ticket.id.0.as_str(), revision, path_text))
            .await?;
        transaction.commit().await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = fs::remove_file(&path);
    }
    result
}

/// Validate selected quorum policies against the ticket's project using Gate's registry.
pub(super) async fn validate_policies(
    context: &BusRpcContext,
    project_id: &str,
    definitions: &[SequenceDefinition],
) -> Result<(), TicketError> {
    for definition in definitions {
        if let SequenceDefinition::Stage { stage } = definition
            && matches!(stage.gate, GatePolicySelection::Quorum { .. })
        {
            dispatch_validate_policy_selection(
                context,
                ValidatePolicySelectionInput {
                    project_id: project_id.to_owned(),
                    selection: stage.gate.clone(),
                },
            )
            .await
            .map_err(TicketError::Gate)?;
        }
    }
    Ok(())
}

/// Check the existing suffix and reopen prerequisites before building a replacement.
fn validate_replacement(
    original: &Ticket,
    from_stage: u32,
    definitions: &[SequenceDefinition],
    reopen_source: Option<&ProjectTicketCommit>,
    absent: &HashSet<FlowId>,
    active_start: i64,
) -> Result<(), TicketError> {
    let closed = matches!(original.state, TicketState::Closed { .. });
    let next = original
        .entries
        .last()
        .map_or(1, |entry| entry.stage_number.saturating_add(1));
    if from_stage == 0 || from_stage > next {
        return Err(TicketError::StageNumberInvalid);
    }
    for (index, definition) in definitions.iter().enumerate() {
        if matches!(definition.child(), ChildSource::Conversation { .. }) {
            let offset = u32::try_from(index).map_err(|_| TicketError::StageNumberInvalid)?;
            let stage_number = from_stage
                .checked_add(offset)
                .ok_or(TicketError::StageNumberInvalid)?;
            let existing = original
                .entries
                .iter()
                .find(|entry| entry.stage_number == stage_number);
            if closed
                || !matches!(definition, SequenceDefinition::Stage { .. })
                || match existing {
                    Some(entry) => serde_json::to_value(&entry.definition)? != serde_json::to_value(definition)?,
                    None => true,
                }
            {
                return Err(TicketError::ConversationShapeCreationNotAllowed);
            }
        }
    }
    if !closed && i64::from(from_stage) < active_start {
        return Err(TicketError::StageFrozen);
    }
    if !closed && from_stage <= original.current_stage && definitions.is_empty() {
        return Err(TicketError::StageRequired);
    }
    if closed {
        if reopen_source.is_none() {
            return Err(TicketError::LandingRequired);
        }
        if from_stage != next
            || !matches!(definitions.first(), Some(SequenceDefinition::Stage { stage }) if matches!(stage.child, ChildSource::Interactive { .. }))
        {
            return Err(TicketError::ReopenInteractiveRequired);
        }
    } else {
        for entry in &original.entries {
            if i64::from(entry.stage_number) < active_start {
                continue;
            }
            let replaceable = entry.execution_id.is_none()
                && match (entry.status, entry.child_flow_id) {
                    (EntryStatus::Upcoming | EntryStatus::LaunchFailed, None) => true,
                    (EntryStatus::LaunchFailed, Some(flow_id)) => absent.contains(&flow_id),
                    _ => false,
                };
            if (entry.stage_number >= from_stage && !replaceable) || (entry.stage_number < from_stage && replaceable) {
                return Err(TicketError::StageFrozen);
            }
        }
    }
    Ok(())
}

/// Reads a ticket and its stages from durable storage, applying live provider readiness.
pub(super) async fn read_ticket(
    config_dir: &Path,
    id: &TicketId,
    ready_sessions: &HashSet<DiscussSessionId>,
) -> Result<Ticket, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(GET_TICKET, (id.0.as_str(),)).await?;
    let row = rows.next().await?.ok_or(TicketError::NotFound)?;
    let project_id = ProjectId(row.get(1)?);
    let title = row.get(2)?;
    let state = serde_json::from_str(&row.get::<String>(3)?)?;
    let current_stage = u32::try_from(row.get::<i64>(4)?).map_err(|_| TicketError::StageNumberInvalid)?;
    let work_instruction = row.get(5)?;
    let mut rows = connection.query(LIST_STAGES, (id.0.as_str(),)).await?;
    let mut entries = Vec::new();
    while let Some(row) = rows.next().await? {
        let stage_number = u32::try_from(row.get::<i64>(0)?).map_err(|_| TicketError::StageNumberInvalid)?;
        let child_flow_id = row
            .get::<Option<String>>(3)?
            .map(|value| Uuid::parse_str(&value).map(FlowId))
            .transpose()
            .map_err(shape_error)?;
        let execution_id = row
            .get::<Option<String>>(4)?
            .map(|value| Uuid::parse_str(&value).map(FlowExecutionId))
            .transpose()
            .map_err(shape_error)?;
        let session_id = row
            .get::<Option<String>>(5)?
            .map(|value| serde_json::from_value(serde_json::Value::String(value)))
            .transpose()?;
        let launch_failure = row
            .get::<Option<String>>(6)?
            .map(|value| serde_json::from_str(&value))
            .transpose()?;
        let sequence_state = row
            .get::<Option<String>>(7)?
            .map(|landing| -> Result<_, TicketError> {
                Ok(SequenceState {
                    landing: serde_json::from_str(&landing)?,
                    gate: serde_json::from_str(&row.get::<String>(8)?)?,
                    handoff_pending: row.get::<Option<String>>(9)?.as_deref() == Some("pending"),
                })
            })
            .transpose()?;
        let session_state = session_id.as_ref().map(|id| {
            if ready_sessions.contains(id) {
                InteractiveSessionState::Ready
            } else {
                InteractiveSessionState::UnknownInterrupted
            }
        });
        entries.push(TicketEntry {
            stage_number,
            definition: serde_json::from_str(&row.get::<String>(1)?)?,
            status: serde_json::from_str(&row.get::<String>(2)?)?,
            child_flow_id,
            execution_id,
            session_id,
            session_state,
            launch_failure,
            sequence_state,
            reopen_reason: row.get(10)?,
        });
    }
    Ok(Ticket {
        id: id.clone(),
        project_id,
        title,
        work_instruction,
        state,
        current_stage,
        entries,
    })
}

impl Actor {
    pub(super) async fn start_shape(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
        launching: &mut HashSet<TicketId>,
    ) {
        let TicketRequestPayload::SetUpcomingStages { ticket_id, .. } = &request.payload else {
            unreachable!()
        };
        if !launching.insert(ticket_id.clone()) {
            let _ = request.reply_to.send(Err(TicketError::LaunchBusy));
            return;
        }
        let ticket = self.get_ticket(ticket_id).await;
        let context = self.bus_context.clone();
        let project = self.project.get();
        let config_dir = self.config_dir.clone();
        operations.spawn(async move {
            let TicketRequestPayload::SetUpcomingStages {
                ticket_id,
                from_stage,
                entries,
            } = request.payload
            else {
                unreachable!()
            };
            let result = async {
                let ticket = ticket?;
                let mut absent = HashSet::new();
                for entry in &ticket.entries {
                    if entry.stage_number >= from_stage
                        && entry.status == EntryStatus::LaunchFailed
                        && entry.execution_id.is_none()
                        && let Some(flow_id) = entry.child_flow_id
                        && matches!(launch::recover_child(&context, flow_id).await?, LaunchRecovery::Absent)
                    {
                        absent.insert(flow_id);
                    }
                }
                let source = if matches!(ticket.state, TicketState::Closed { .. }) {
                    let project = project.ok_or(TicketError::ProjectNotFound)?;
                    let mut commit_id = None;
                    let mut reason = None;
                    for entry in ticket.entries.iter().rev() {
                        if let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id)
                            && let Ok(result) = project
                                .read_stage_landing(ReadStageLandingInput { flow_id, execution_id })
                                .await
                            && let ProjectLandingState::Landed { landing } = result.state
                            && let Some(work) = landing.work
                        {
                            commit_id = Some(work.state);
                            reason = match project
                                .read_landing_columns(ReadLandingColumnsInput { flow_id, execution_id })
                                .await
                            {
                                Ok(output) => match output.columns {
                                    Some(columns) if columns.schema_version.as_deref() == Some("4") => {
                                        Some(labels::REOPEN_SCHEMA_MISSING)
                                    }
                                    Some(columns) if matches!(columns.schema_version.as_deref(), Some("5" | "6")) => {
                                        if columns
                                            .columns
                                            .get("slot_schemas")
                                            .and_then(|values| values.first())
                                            .and_then(Option::as_ref)
                                            .is_none()
                                        {
                                            Some(labels::REOPEN_SCHEMA_MISSING)
                                        } else {
                                            None
                                        }
                                    }
                                    Some(_) => Some(labels::REOPEN_SCHEMA_UNKNOWN),
                                    None => Some(labels::REOPEN_RECORD_MISSING),
                                },
                                Err(_) => Some(labels::REOPEN_RECORD_MISSING),
                            };
                            break;
                        }
                        if let Some(id) = entry.landed_commit() {
                            commit_id = Some(id.to_owned());
                            reason = Some(labels::REOPEN_RECORD_MISSING);
                            break;
                        }
                    }
                    let mut source = project
                        .resolve_ticket_commit(ResolveTicketCommitInput {
                            project_id: ticket.project_id.0.clone(),
                            expected_commit: commit_id,
                        })
                        .await
                        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
                        .commit;
                    if let Some(reason) = reason {
                        source.reason = reason.to_owned();
                    }
                    if let Some(dependency) =
                        record_levels::dependency_reason(&config_dir, project.as_ref(), &ticket).await?
                    {
                        source.reason = labels::reopen_dependency(&source.reason, dependency);
                    }
                    Some(source)
                } else {
                    None
                };
                shape::replace(&config_dir, &context, ticket, from_stage, entries, source, &absent).await?;
                Ok(())
            }
            .await;
            OperationCompletion::Shape((ticket_id, request.reply_to, result))
        });
    }

    pub(super) async fn complete_shape(
        &self,
        (ticket_id, reply, result): ShapeCompletion,
        launching: &mut HashSet<TicketId>,
    ) {
        launching.remove(&ticket_id);
        if result.is_ok() {
            let _ = self
                .broadcasts
                .send(TicketBroadcast::TicketChanged {
                    ticket_id: ticket_id.clone(),
                })
                .await;
        }
        let result = match result {
            Ok(()) => match self.get_ticket(&ticket_id).await {
                Ok(ticket) => {
                    if ticket.entries.iter().any(|entry| {
                        entry.stage_number == ticket.current_stage
                            && entry.reopen_reason.is_some()
                            && entry.status == EntryStatus::Upcoming
                    }) {
                        let context = self.bus_context.clone();
                        let ticket_id = ticket_id.clone();
                        tokio::spawn(async move {
                            if let Err(error) =
                                messages::dispatch_launch_current_stage(&context, LaunchCurrentStageInput { ticket_id })
                                    .await
                            {
                                tracing::error!(%error, "Reopened ticket stage launch failed");
                            }
                        });
                    }
                    Ok(TicketResponse::UpcomingStagesSet { ticket })
                }
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        let _ = reply.send(result);
    }
}
