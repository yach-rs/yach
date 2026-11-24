use turso::{Connection, Error as TursoError};

use crate::ticket::{ProjectId, TicketId};

use super::types::BundleSlot;

const LOOKUP: &str = include_str!("queries/pin_lookup.sql");
const INSERT_PIN: &str = include_str!("queries/pin_insert.sql");
const INSERT_SLOT: &str = include_str!("queries/pin_slot.sql");

/// Snapshot the project's bundle schema in the caller's ticket transaction.
pub(crate) async fn pin_ticket_bundle(
    tx: &Connection,
    ticket_id: &TicketId,
    project_id: &ProjectId,
    now: i64,
) -> Result<(), TursoError> {
    let mut rows = tx.query(LOOKUP, (project_id.0.as_str(),)).await?;
    let attachment = if let Some(row) = rows.next().await? {
        Some((
            row.get::<String>(0)?,
            row.get::<Option<i64>>(1)?,
            row.get::<Option<String>>(2)?,
        ))
    } else {
        None
    };
    drop(rows);

    let (state, schema_id, revision, slots) = match attachment {
        None => ("unattached", None, None, None),
        Some((id, revision, json)) => {
            let slots = json.and_then(|value| serde_json::from_str::<Vec<BundleSlot>>(&value).ok());
            match (revision, slots) {
                (Some(revision), Some(slots)) => ("pinned", Some(id), Some(revision), Some(slots)),
                _ => ("unavailable", Some(id), None, None),
            }
        }
    };
    tx.execute(INSERT_PIN, (ticket_id.0.as_str(), state, schema_id, revision, now))
        .await?;
    if let Some(slots) = slots {
        for (position, slot) in slots.into_iter().enumerate() {
            tx.execute(
                INSERT_SLOT,
                (
                    ticket_id.0.as_str(),
                    slot.kind,
                    i64::from(slot.enabled),
                    slot.description,
                    i64::from(slot.repeats),
                    position as i64,
                ),
            )
            .await?;
        }
    }
    Ok(())
}
