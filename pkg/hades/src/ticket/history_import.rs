use std::path::Path;

use aves::utils::database::connect_database;
use turso::transaction::TransactionBehavior;

use crate::utils::database::open_local_db;

use super::types::{
    TicketError, TicketHistoryImportOutcome, TicketHistoryImportResult, TicketHistoryRecord, TicketHistoryRejection,
    TicketId, TicketState,
};

const IMPORT: &str = include_str!("queries/import_history.sql");
const READ: &str = include_str!("queries/read_history.sql");
const PROJECT: &str = include_str!("queries/history_project_exists.sql");

/// Import independent records without replacing local identities.
pub(super) async fn import(
    root: &Path,
    records: Vec<TicketHistoryRecord>,
) -> Result<Vec<TicketHistoryImportResult>, TicketError> {
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;
    let mut results = Vec::with_capacity(records.len());
    for record in records {
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut rows = transaction.query(READ, (record.id.0.as_str(),)).await?;
        let exists = rows.next().await?.is_some();
        drop(rows);
        let valid = !record.id.0.trim().is_empty()
            && !record.project_id.0.trim().is_empty()
            && !record.title.trim().is_empty()
            && record
                .created_at
                .zip(record.closed_at)
                .is_none_or(|(created, closed)| closed >= created)
            && !record.stages.is_empty()
            && record
                .stages
                .iter()
                .enumerate()
                .all(|(index, stage)| stage.number as usize == index + 1 && !stage.step_name.trim().is_empty());
        let outcome = if exists {
            TicketHistoryImportOutcome::AlreadyPresent
        } else if !valid {
            TicketHistoryImportOutcome::Rejected(TicketHistoryRejection::InvalidRecord)
        } else {
            let mut rows = transaction
                .query(PROJECT, (record.project_id.0.as_str(),))
                .await?;
            let project_exists = rows.next().await?.is_some();
            drop(rows);
            if !project_exists {
                TicketHistoryImportOutcome::Rejected(TicketHistoryRejection::ProjectNotFound)
            } else {
                let state = serde_json::to_string(&TicketState::Closed {
                    reason: record.close_reason,
                })?;
                let snapshot = serde_json::to_string(&record)?;
                transaction
                    .execute(
                        IMPORT,
                        turso::params![
                            record.id.0.as_str(),
                            record.project_id.0.as_str(),
                            record.title.as_str(),
                            state,
                            i64::from(record.stages.last().expect("validated nonempty").number),
                            record.work_instruction.as_deref(),
                            record.closed_at,
                            snapshot
                        ],
                    )
                    .await?;
                TicketHistoryImportOutcome::Imported
            }
        };
        transaction.commit().await?;
        results.push(TicketHistoryImportResult {
            ticket_id: record.id,
            outcome,
        });
    }
    Ok(results)
}

/// Read an imported snapshot, returning none for ordinary tickets.
pub(super) async fn read(root: &Path, id: &TicketId) -> Result<Option<TicketHistoryRecord>, TicketError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(READ, (id.0.as_str(),)).await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    if row.get::<i64>(0)? == 0 {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&row.get::<String>(1)?)?))
}
