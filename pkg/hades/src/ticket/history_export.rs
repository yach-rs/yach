use std::collections::HashSet;
use std::path::Path;

use aves::flow::FlowExecutionStatus;
use aves::utils::database::connect_database;

use crate::gate::DecisionKind;
use crate::utils::database::open_local_db;

use super::completion::flow_completion;
use super::shape;
use super::storage_error::TicketStorageError;
use super::types::{
    CloseReason, EntryStatus, ProjectId, SequenceDefinition, TicketError, TicketHistoryDefinitionKind,
    TicketHistoryOutcome, TicketHistoryRecord, TicketHistoryStage, TicketId, TicketState,
};

const PAGE: &str = include_str!("queries/history_export_page.sql");
const DECISION: &str = include_str!("queries/history_export_decision.sql");

/// Read a stable ID-ordered page without exposing execution identities.
pub(super) async fn export(
    root: &Path,
    project_id: &ProjectId,
    after: Option<TicketId>,
    limit: u32,
) -> Result<(Vec<TicketHistoryRecord>, Option<TicketId>), TicketError> {
    let limit = limit.min(100) as usize;
    if limit == 0 {
        return Ok((Vec::new(), None));
    }
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(
            PAGE,
            (
                project_id.0.as_str(),
                after.as_ref().map(|id| id.0.as_str()),
                (limit + 1) as i64,
            ),
        )
        .await?;
    let mut candidates = Vec::new();
    while let Some(row) = rows.next().await? {
        candidates.push((
            TicketId(row.get(0)?),
            row.get::<i64>(1)? != 0,
            row.get::<Option<String>>(2)?,
        ));
    }
    drop(rows);
    let has_more = candidates.len() > limit;
    candidates.truncate(limit);
    let mut records = Vec::with_capacity(candidates.len());
    for (id, history_only, snapshot) in candidates {
        if history_only {
            let snapshot = snapshot.ok_or(TicketError::NotFound)?;
            records.push(serde_json::from_str(&snapshot)?);
            continue;
        }
        let ticket = shape::read_ticket(root, &id, &HashSet::new()).await?;
        let TicketState::Closed { reason } = ticket.state else {
            return Err(TicketError::NotFound);
        };
        let closed_at = ticket.closed_at;
        let mut stages = Vec::with_capacity(ticket.entries.len());
        for entry in ticket.entries {
            let execution = entry.execution_id.map(|id| id.to_string());
            let mut decisions = connection
                .query(
                    DECISION,
                    (id.0.as_str(), i64::from(entry.stage_number), execution.as_deref()),
                )
                .await?;
            let decision = match decisions.next().await? {
                Some(row) => Some(serde_json::from_value::<DecisionKind>(serde_json::Value::String(
                    row.get(0)?,
                ))?),
                None => None,
            };
            drop(decisions);
            let outcome = if let Some(execution_id) = entry.execution_id {
                match flow_completion(root, execution_id).await? {
                    Some(completion) if Some(completion.flow_id) == entry.child_flow_id => match completion.status {
                        FlowExecutionStatus::Succeeded => TicketHistoryOutcome::Succeeded,
                        FlowExecutionStatus::Failed => TicketHistoryOutcome::Failed,
                        FlowExecutionStatus::Aborted => TicketHistoryOutcome::Aborted,
                        _ => return Err(TicketStorageError::InvalidFlowCompletion.into()),
                    },
                    None if reason == CloseReason::Cancelled => TicketHistoryOutcome::Cancelled,
                    _ => return Err(TicketStorageError::InvalidFlowCompletion.into()),
                }
            } else if matches!(entry.status, EntryStatus::LaunchFailed) {
                TicketHistoryOutcome::Failed
            } else {
                TicketHistoryOutcome::NeverStarted
            };
            stages.push(TicketHistoryStage {
                number: entry.stage_number,
                step_name: entry.definition.step_name(entry.stage_number),
                definition_kind: match entry.definition {
                    SequenceDefinition::Stage { .. } => TicketHistoryDefinitionKind::Stage,
                    SequenceDefinition::Publication { .. } => TicketHistoryDefinitionKind::Publication,
                },
                outcome,
                decision,
            });
        }
        records.push(TicketHistoryRecord {
            id: ticket.id,
            project_id: ticket.project_id,
            title: ticket.title,
            work_instruction: ticket.work_instruction,
            created_at: None,
            closed_at,
            close_reason: reason,
            stages,
        });
    }
    let next = has_more.then(|| records.last().expect("nonzero page").id.clone());
    Ok((records, next))
}
