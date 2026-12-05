use std::path::Path;

use aves::utils::database::connect_database;
use turso::transaction::TransactionBehavior;

use crate::utils::database::open_local_db;

use super::types::{TicketError, TicketId};

const ARCHIVE_STATE: &str = include_str!("queries/archive_state.sql");
const GET_TICKET: &str = include_str!("queries/get_ticket.sql");
const UPDATE_TAGS: &str = include_str!("queries/update_ticket_tags.sql");

/// Merge one tag under the same write lock as the archive check and ticket read.
pub(super) async fn add(config_dir: &Path, id: &TicketId, tag: &str) -> Result<bool, TicketError> {
    change(config_dir, id, tag, true).await
}

/// Remove one tag under the same write lock as the archive check and ticket read.
pub(super) async fn remove(config_dir: &Path, id: &TicketId, tag: &str) -> Result<bool, TicketError> {
    change(config_dir, id, tag, false).await
}

async fn change(config_dir: &Path, id: &TicketId, tag: &str, adding: bool) -> Result<bool, TicketError> {
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let mut rows = tx.query(ARCHIVE_STATE, (id.0.as_str(),)).await?;
    if rows.next().await?.is_some() {
        return Err(TicketError::NotFound);
    }
    drop(rows);
    let mut rows = tx.query(GET_TICKET, (id.0.as_str(),)).await?;
    let row = rows.next().await?.ok_or(TicketError::NotFound)?;
    let mut tags: Vec<String> = serde_json::from_str(&row.get::<String>(7)?)?;
    drop(rows);
    let tag = tag.trim();
    if tag.is_empty() || tag.chars().count() > 64 || tag.chars().any(char::is_control) {
        return Err(TicketError::InvalidTag);
    }
    if adding {
        if tags.iter().any(|existing| existing == tag) {
            return Ok(false);
        }
        if tags.len() >= 32 {
            return Err(TicketError::TooManyTags);
        }
        tags.push(tag.to_owned());
    } else {
        let previous_len = tags.len();
        tags.retain(|existing| existing != tag);
        if tags.len() == previous_len {
            return Ok(false);
        }
    }
    tx.execute(UPDATE_TAGS, (serde_json::to_string(&tags)?, id.0.as_str()))
        .await?;
    tx.commit().await?;
    Ok(true)
}
