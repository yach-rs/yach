use aves::utils::database::connect_database;
use turso::Row;
use uuid::Uuid;

use super::actor::DocumentsActor;
use super::types::{
    BundleMatrixCell, BundleMatrixRow, BundleMatrixSlot, BundlePinState, BundleSlot, BundleSlotRead, DocumentId,
    DocumentSnapshot, DocumentSummary, DocumentVersion, DocumentsError, StageFiling, TicketBundle, TicketDocument,
    WriteOutcome,
};
use crate::ticket::TicketId;
use crate::utils::database::open_local_db;

const PIN: &str = include_str!("queries/filing_pin.sql");
const SLOTS: &str = include_str!("queries/reads_slots.sql");
const DOCUMENTS: &str = include_str!("queries/reads_documents.sql");
const DOCUMENT: &str = include_str!("queries/reads_document.sql");
const VERSIONS: &str = include_str!("queries/reads_versions.sql");
const SNAPSHOT: &str = include_str!("queries/reads_snapshot.sql");

fn location(value: &str) -> Result<StageFiling, DocumentsError> {
    match value {
        "with_ticket" => Ok(StageFiling::WithTicket),
        "in_project_docs" => Ok(StageFiling::InProjectDocs),
        _ => Err(DocumentsError::SchemaUnavailable),
    }
}

fn outcome(value: &str, error: Option<String>, at: Option<i64>) -> Result<WriteOutcome, DocumentsError> {
    match value {
        "none" => Ok(WriteOutcome::None),
        "succeeded" => Ok(WriteOutcome::Succeeded),
        "failed" => Ok(WriteOutcome::Failed { error, at }),
        _ => Err(DocumentsError::SchemaUnavailable),
    }
}

fn summary(row: &Row) -> Result<(String, DocumentSummary), DocumentsError> {
    let id: String = row.get(0)?;
    let location: String = row.get(9)?;
    let outcome: String = row.get(11)?;
    let error: Option<String> = row.get(12)?;
    let at: Option<i64> = row.get(13)?;
    let write_outcome = self::outcome(&outcome, error, at)?;
    Ok((
        row.get(1)?,
        DocumentSummary {
            document_id: DocumentId(Uuid::parse_str(&id).map_err(|_| DocumentsError::DocumentNotFound)?),
            title: row.get(2)?,
            current_version: row.get(3)?,
            excerpt: row.get(4)?,
            filer_agent: row.get(5)?,
            filer_provider: row.get(6)?,
            stage_number: row.get(7)?,
            updated_at: row.get(8)?,
            filing_location: self::location(&location)?,
            size_estimate: row.get(10)?,
            last_project_revision: row.get(14)?,
            write_outcome,
        },
    ))
}

impl DocumentsActor {
    pub(super) async fn get_project_bundle_matrix(
        &self,
        tickets: Vec<(TicketId, String)>,
    ) -> Result<Vec<BundleMatrixRow>, DocumentsError> {
        let mut rows = Vec::with_capacity(tickets.len());
        for (ticket_id, title) in tickets {
            let bundle = self.get_ticket_bundle(ticket_id.clone()).await?;
            let slots = bundle
                .slots
                .into_iter()
                .map(|slot| BundleMatrixSlot {
                    slot: slot.slot,
                    cells: slot
                        .documents
                        .into_iter()
                        .map(|document| BundleMatrixCell {
                            document_id: document.document_id,
                            current_version: document.current_version,
                            filer_agent: document.filer_agent,
                            filer_provider: document.filer_provider,
                            updated_at: document.updated_at,
                            size_estimate: document.size_estimate,
                        })
                        .collect(),
                })
                .collect();
            rows.push(BundleMatrixRow {
                ticket_id,
                title,
                pin_state: bundle.pin_state,
                slots,
                estimated_total: bundle.estimated_total,
            });
        }
        Ok(rows)
    }
    pub(super) async fn get_ticket_document(
        &self,
        ticket_id: TicketId,
        document_id: DocumentId,
    ) -> Result<TicketDocument, DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let id = document_id.0.to_string();
        let mut rows = connection
            .query(DOCUMENT, (ticket_id.0.as_str(), id.as_str()))
            .await?;
        let row = rows.next().await?.ok_or(DocumentsError::DocumentNotFound)?;
        let filing_location = location(&row.get::<String>(0)?)?;
        let vault_backend_id = row.get(1)?;
        let last_project_revision = row.get(2)?;
        let write_outcome = outcome(&row.get::<String>(3)?, row.get(4)?, row.get(5)?)?;
        drop(rows);
        let mut rows = connection.query(VERSIONS, (id.as_str(),)).await?;
        let mut versions = Vec::new();
        while let Some(row) = rows.next().await? {
            versions.push(DocumentVersion {
                version: row.get(0)?,
                title: row.get(1)?,
                filer_agent: row.get(2)?,
                filer_provider: row.get(3)?,
                stage_number: row.get(4)?,
                created_at: row.get(5)?,
                size_estimate: row.get(6)?,
            });
        }
        Ok(TicketDocument {
            filing_location,
            vault_backend_id,
            last_project_revision,
            write_outcome,
            versions,
        })
    }

    pub(super) async fn read_ticket_document_versions(
        &self,
        ticket_id: TicketId,
        document_id: DocumentId,
        version: i64,
        compare_with: Option<i64>,
    ) -> Result<(DocumentSnapshot, Option<DocumentSnapshot>), DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let id = document_id.0.to_string();
        let mut snapshots = Vec::new();
        for number in [Some(version), compare_with].into_iter().flatten() {
            let mut rows = connection
                .query(SNAPSHOT, (ticket_id.0.as_str(), id.as_str(), number))
                .await?;
            let row = rows.next().await?.ok_or(DocumentsError::DocumentNotFound)?;
            snapshots.push(DocumentSnapshot {
                version: number,
                content: row.get(0)?,
            });
        }
        let compare = if compare_with.is_some() { snapshots.pop() } else { None };
        let first = snapshots.pop().ok_or(DocumentsError::DocumentNotFound)?;
        Ok((first, compare))
    }
    pub(super) async fn get_ticket_bundle(&self, ticket_id: TicketId) -> Result<TicketBundle, DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(PIN, (ticket_id.0.as_str(),)).await?;
        let state = rows
            .next()
            .await?
            .map(|row| row.get::<String>(0))
            .transpose()?;
        drop(rows);
        let pin_state = match state.as_deref() {
            None | Some("unattached") => BundlePinState::Unattached,
            Some("unavailable") => BundlePinState::Unavailable,
            Some("pinned") => BundlePinState::Pinned,
            _ => return Err(DocumentsError::SchemaUnavailable),
        };
        let mut slots = Vec::new();
        if pin_state == BundlePinState::Pinned {
            let mut rows = connection.query(SLOTS, (ticket_id.0.as_str(),)).await?;
            while let Some(row) = rows.next().await? {
                slots.push(BundleSlotRead {
                    slot: BundleSlot {
                        kind: row.get(0)?,
                        enabled: row.get::<i64>(1)? != 0,
                        description: row.get(2)?,
                        repeats: row.get::<i64>(3)? != 0,
                    },
                    documents: Vec::new(),
                });
            }
        }
        let mut rows = connection.query(DOCUMENTS, (ticket_id.0.as_str(),)).await?;
        let mut other = Vec::new();
        let mut estimated_total = 0;
        while let Some(row) = rows.next().await? {
            let (kind, document) = summary(&row)?;
            estimated_total += document.size_estimate;
            if let Some(slot) = slots.iter_mut().find(|slot| slot.slot.kind == kind) {
                slot.documents.push(document);
            } else {
                other.push(document);
            }
        }
        Ok(TicketBundle {
            pin_state,
            slots,
            other,
            estimated_total,
        })
    }
}
