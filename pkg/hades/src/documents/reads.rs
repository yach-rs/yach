use aves::utils::database::connect_database;
use turso::Row;
use uuid::Uuid;

use super::actor::DocumentsActor;
use super::embedded;
use super::types::{
    BundlePinState, DocsResource, DocsResourceContents, DocumentId, DocumentSnapshot, DocumentSummary, DocumentVersion,
    DocumentsError, FiledDocumentText, GalleryImage, TicketBundle, TicketDocument, WorkbookEntry, WorkbookEntryRead,
};
use crate::ticket::TicketId;
use crate::utils::database::open_local_db;

const PIN: &str = include_str!("queries/reads_pin.sql");
const FILED_TEXT: &str = include_str!("queries/reads_filed_text.sql");
const SLOTS: &str = include_str!("queries/reads_slots.sql");
const DOCUMENTS: &str = include_str!("queries/reads_documents.sql");
const DOCUMENT: &str = include_str!("queries/reads_document.sql");
const VERSIONS: &str = include_str!("queries/reads_versions.sql");
const SNAPSHOT: &str = include_str!("queries/reads_snapshot.sql");
const DOCS_MIME_TYPE: &str = "text/markdown";

fn summary(row: &Row) -> Result<(String, DocumentSummary), DocumentsError> {
    let id: String = row.get(0)?;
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
            size_estimate: row.get(9)?,
        },
    ))
}

impl DocumentsActor {
    pub(super) fn list_docs_resources(&self) -> Vec<DocsResource> {
        embedded::inventory()
            .iter()
            .map(|entry| DocsResource {
                uri: entry.uri.to_owned(),
                name: entry.name.to_owned(),
                mime_type: DOCS_MIME_TYPE.to_owned(),
            })
            .collect()
    }

    pub(super) fn read_docs_resource(&self, uri: &str) -> Option<DocsResourceContents> {
        embedded::lookup(uri).map(|entry| DocsResourceContents {
            uri: entry.uri.to_owned(),
            mime_type: DOCS_MIME_TYPE.to_owned(),
            text: entry.text.to_owned(),
        })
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
        let content_type = serde_json::from_str(&row.get::<String>(0)?)?;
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
        Ok(TicketDocument { content_type, versions })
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
    /// The current text of every document filed in the ticket's workbook, when one of `workbook_ids` is it.
    pub(super) async fn resolve_ticket_workbook(
        &self,
        ticket_id: TicketId,
        workbook_ids: Vec<Uuid>,
    ) -> Result<(Vec<FiledDocumentText>, Vec<GalleryImage>), DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut documents = Vec::new();
        let mut pin = connection.query(PIN, (ticket_id.0.as_str(),)).await?;
        let workbook = match pin.next().await? {
            Some(row) => row
                .get::<Option<String>>(1)?
                .and_then(|id| Uuid::parse_str(&id).ok())
                .filter(|id| workbook_ids.contains(id))
                .map(|id| (id, row.get::<i64>(2))),
            None => None,
        };
        drop(pin);
        if let Some((id, gallery)) = workbook {
            let mut rows = connection
                .query(FILED_TEXT, (ticket_id.0.as_str(), id.to_string()))
                .await?;
            while let Some(row) = rows.next().await? {
                documents.push(FiledDocumentText {
                    kind: row.get(0)?,
                    title: row.get(1)?,
                    content: row.get(2)?,
                });
            }
            drop(rows);
            let gallery = if gallery? != 0 {
                super::gallery::list(&connection, &ticket_id).await?
            } else {
                Vec::new()
            };
            return Ok((documents, gallery));
        }
        Ok((documents, Vec::new()))
    }

    pub(super) async fn get_ticket_bundle(&self, ticket_id: TicketId) -> Result<TicketBundle, DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(PIN, (ticket_id.0.as_str(),)).await?;
        let (state, workbook_id, has_gallery) = match rows.next().await? {
            Some(row) => (
                Some(row.get::<String>(0)?),
                row.get::<Option<String>>(1)?,
                row.get::<i64>(2)? != 0,
            ),
            None => (None, None, false),
        };
        drop(rows);
        let workbook_id = workbook_id.and_then(|id| Uuid::parse_str(&id).ok());
        let pin_state = match state.as_deref() {
            None | Some("unattached") => BundlePinState::Unattached,
            Some("unavailable") => BundlePinState::Unavailable,
            Some("pinned") => BundlePinState::Pinned,
            _ => return Err(DocumentsError::WorkbookUnavailable),
        };
        let mut slots = Vec::new();
        if pin_state == BundlePinState::Pinned {
            let mut rows = connection.query(SLOTS, (ticket_id.0.as_str(),)).await?;
            while let Some(row) = rows.next().await? {
                slots.push(WorkbookEntryRead {
                    slot: WorkbookEntry {
                        kind: row.get(0)?,
                        enabled: row.get::<i64>(1)? != 0,
                        description: row.get(2)?,
                        repeats: row.get::<i64>(3)? != 0,
                        marked: row.get::<i64>(4)? != 0,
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
        drop(rows);
        Ok(TicketBundle {
            workbook_id,
            pin_state,
            slots,
            other,
            estimated_total,
            has_gallery,
            gallery: if has_gallery {
                super::gallery::list(&connection, &ticket_id).await?
            } else {
                Vec::new()
            },
        })
    }
}
