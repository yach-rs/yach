//! Durable index of verified artifacts and completed purge steps.

use turso::Connection;

use crate::labels::ticket_archive as labels;

const GET: &str = include_str!("../queries/archive_index_get.sql");
const INSERT: &str = include_str!("../queries/archive_index_insert.sql");
const ADVANCE: &str = include_str!("../queries/archive_index_advance.sql");

#[derive(Debug, thiserror::Error)]
pub(super) enum IndexError {
    #[error(transparent)]
    Database(#[from] turso::Error),
    #[error("{}", labels::INDEX_CONFLICT)]
    Conflict,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct PurgeProgress {
    pub source_unreadable: bool,
    pub destructive_failed: bool,
    pub sessions: bool,
    pub ticket_data: bool,
    pub documents: bool,
    pub tasks: bool,
    pub reviews: bool,
    pub builds: bool,
    pub staging: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ArchiveIndex {
    pub locator: String,
    pub digest: String,
    pub change_id: String,
    pub progress: PurgeProgress,
}

pub(super) async fn get(connection: &Connection, ticket: &str) -> Result<Option<ArchiveIndex>, IndexError> {
    let mut rows = connection.query(GET, (ticket,)).await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    Ok(Some(ArchiveIndex {
        locator: row.get(0)?,
        digest: row.get(1)?,
        change_id: row.get(2)?,
        progress: PurgeProgress {
            source_unreadable: row.get::<i64>(3)? != 0,
            destructive_failed: row.get::<i64>(4)? != 0,
            sessions: row.get::<i64>(5)? != 0,
            ticket_data: row.get::<i64>(6)? != 0,
            documents: row.get::<i64>(7)? != 0,
            tasks: row.get::<i64>(8)? != 0,
            reviews: row.get::<i64>(9)? != 0,
            builds: row.get::<i64>(10)? != 0,
            staging: row.get::<i64>(11)? != 0,
        },
    }))
}

pub(super) async fn insert(connection: &Connection, ticket: &str, index: &ArchiveIndex) -> Result<(), IndexError> {
    connection
        .execute(
            INSERT,
            (
                ticket,
                index.locator.as_str(),
                index.digest.as_str(),
                index.change_id.as_str(),
            ),
        )
        .await?;
    let stored = get(connection, ticket).await?.ok_or(IndexError::Conflict)?;
    if (stored.locator, stored.digest, stored.change_id)
        != (index.locator.clone(), index.digest.clone(), index.change_id.clone())
    {
        return Err(IndexError::Conflict);
    }
    Ok(())
}

pub(super) async fn advance(connection: &Connection, ticket: &str, progress: &PurgeProgress) -> Result<(), IndexError> {
    let changed = connection
        .execute(
            ADVANCE,
            turso::params![
                ticket,
                i64::from(progress.source_unreadable),
                i64::from(progress.destructive_failed),
                i64::from(progress.sessions),
                i64::from(progress.ticket_data),
                i64::from(progress.documents),
                i64::from(progress.tasks),
                i64::from(progress.reviews),
                i64::from(progress.builds),
                i64::from(progress.staging)
            ],
        )
        .await?;
    if changed != 1 {
        return Err(IndexError::Conflict);
    }
    Ok(())
}
