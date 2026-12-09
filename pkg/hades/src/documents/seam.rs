use turso::{Connection, Error as TursoError};
use uuid::Uuid;

use super::types::{WorkbookEntry, WorkbookSchemaId};
use crate::ticket::TicketId;

const INSERT_PIN: &str = include_str!("queries/pin_insert.sql");
const WORKBOOK_ENTRIES: &str = include_str!("queries/pin_workbook_entries.sql");
const INSERT_SLOT: &str = include_str!("queries/pin_insert_slot.sql");
const PURGE_TICKET_WORKBOOK: &str = include_str!("queries/purge_ticket_workbook.sql");

/// Remove only the ticket's filed versions, documents and gallery images in the caller's transaction.
pub(crate) async fn purge_ticket_workbook(tx: &Connection, ticket_id: &TicketId) -> Result<[u64; 3], TursoError> {
    let mut counts = [0; 3];
    for (count, statement) in counts.iter_mut().zip(
        PURGE_TICKET_WORKBOOK
            .split(';')
            .filter(|s| !s.trim().is_empty()),
    ) {
        *count = tx.execute(statement, (ticket_id.0.as_str(),)).await?;
    }
    Ok(counts)
}

/// Pins the current entries of every workbook the ticket's phases use, merged by kind (the first workbook naming
/// a kind wins), inside the caller's ticket transaction. A ticket whose phases use none stays unattached; a
/// workbook that no longer exists or has malformed entries leaves the pin unavailable. An attached ticket
/// workbook gets its own id, which tasks name to receive its filed documents.
pub(crate) async fn pin_ticket_bundle(
    tx: &Connection,
    ticket_id: &TicketId,
    workbooks: &[WorkbookSchemaId],
    now: i64,
) -> Result<(), TursoError> {
    let mut unique: Vec<WorkbookSchemaId> = Vec::new();
    for id in workbooks {
        if !unique.contains(id) {
            unique.push(*id);
        }
    }
    let Some(first) = unique.first() else {
        tx.execute(
            INSERT_PIN,
            (
                ticket_id.0.as_str(),
                "unattached",
                None::<String>,
                None::<i64>,
                now,
                None::<String>,
                0_i64,
            ),
        )
        .await?;
        return Ok(());
    };
    let mut entries: Vec<WorkbookEntry> = Vec::new();
    let mut available = true;
    let mut has_gallery = false;
    for id in &unique {
        let mut rows = tx.query(WORKBOOK_ENTRIES, (id.0.to_string(),)).await?;
        let parsed = match rows.next().await? {
            Some(row) => {
                has_gallery |= row.get::<i64>(1)? != 0;
                serde_json::from_str::<Vec<WorkbookEntry>>(&row.get::<String>(0)?).ok()
            }
            None => None,
        };
        drop(rows);
        let Some(parsed) = parsed else {
            available = false;
            continue;
        };
        for entry in parsed {
            if !entries.iter().any(|existing| existing.kind == entry.kind) {
                entries.push(entry);
            }
        }
    }
    let state = if available { "pinned" } else { "unavailable" };
    tx.execute(
        INSERT_PIN,
        (
            ticket_id.0.as_str(),
            state,
            Some(first.0.to_string()),
            None::<i64>,
            now,
            Some(Uuid::new_v4().to_string()),
            i64::from(available && has_gallery),
        ),
    )
    .await?;
    let mut marked = false;
    for (position, entry) in entries.iter().enumerate() {
        let slot_marked = entry.marked && !marked;
        marked |= slot_marked;
        tx.execute(
            INSERT_SLOT,
            (
                ticket_id.0.as_str(),
                entry.kind.as_str(),
                i64::from(entry.enabled),
                entry.description.as_str(),
                i64::from(entry.repeats),
                position as i64,
                i64::from(slot_marked),
            ),
        )
        .await?;
    }
    Ok(())
}
