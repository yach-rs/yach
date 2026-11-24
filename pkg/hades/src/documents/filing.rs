use aves::utils::database::connect_database;
use chrono::Utc;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use super::actor::DocumentsActor;
use super::estimate::estimate_tokens;
use super::messages::{DocumentsRequestPayload, DocumentsResponse};
use super::project_docs::ProjectDocumentWrite;
use super::types::{DocumentId, DocumentsError, FilingAttribution, StageFiling};
use crate::ticket::{GetTicketDetailInput, TicketState, dispatch_get_ticket_detail};
use crate::utils::database::open_local_db;

const PIN: &str = include_str!("queries/filing_pin.sql");
const SLOT: &str = include_str!("queries/filing_slot.sql");
const EXISTING: &str = include_str!("queries/filing_existing.sql");
const COUNT: &str = include_str!("queries/filing_count.sql");
const INSERT: &str = include_str!("queries/filing_insert.sql");
const UPDATE: &str = include_str!("queries/filing_update.sql");
const VERSION: &str = include_str!("queries/filing_version.sql");

pub(super) fn guard_ticket(archived: bool, state: TicketState) -> Result<(), DocumentsError> {
    if archived {
        return Err(DocumentsError::TicketArchived);
    }
    if state != TicketState::Active {
        return Err(DocumentsError::TicketNotActive);
    }
    Ok(())
}

impl DocumentsActor {
    pub(super) async fn file_document(
        &self,
        payload: DocumentsRequestPayload,
        attribution: FilingAttribution,
    ) -> Result<DocumentsResponse, DocumentsError> {
        let context = self
            .context
            .as_ref()
            .ok_or(DocumentsError::ChannelReceive)?;
        let detail = dispatch_get_ticket_detail(
            context,
            GetTicketDetailInput {
                ticket_id: attribution.ticket_id.clone(),
            },
        )
        .await
        .map_err(DocumentsError::from)?
        .detail;
        guard_ticket(detail.archived, detail.view.ticket.state)?;
        self.write_document(payload, attribution).await
    }

    pub(super) async fn write_document(
        &self,
        payload: DocumentsRequestPayload,
        attribution: FilingAttribution,
    ) -> Result<DocumentsResponse, DocumentsError> {
        let DocumentsRequestPayload::FileTicketDocument {
            kind,
            title,
            content,
            content_type,
            document_id,
            expected_version,
        } = payload
        else {
            return Err(DocumentsError::StageUnresolved(
                super::types::UnresolvedSessionClass::Unrecorded,
            ));
        };
        if content.trim().is_empty() {
            return Err(DocumentsError::ContentEmpty);
        }
        if content.len() > 1_048_576 {
            return Err(DocumentsError::ContentTooLarge);
        }

        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let ticket = attribution.ticket_id.0.as_str();
        let mut rows = tx.query(PIN, (ticket,)).await?;
        let pin = rows
            .next()
            .await?
            .map(|row| row.get::<String>(0))
            .transpose()?;
        drop(rows);
        match pin.as_deref() {
            Some("pinned") => (),
            Some("unavailable") => return Err(DocumentsError::SchemaUnavailable),
            _ => return Err(DocumentsError::NoSchemaSlots),
        }
        let mut rows = tx.query(SLOT, (ticket, kind.as_str())).await?;
        let row = rows.next().await?.ok_or(DocumentsError::UnknownSlot)?;
        let enabled: i64 = row.get(0)?;
        let repeats: i64 = row.get(1)?;
        drop(rows);
        if enabled == 0 {
            return Err(DocumentsError::SlotDisabled);
        }

        let id = document_id.unwrap_or_else(|| DocumentId(Uuid::new_v4()));
        let id_string = id.0.to_string();
        let (version, location) = if document_id.is_some() {
            let mut rows = tx
                .query(EXISTING, (id_string.as_str(), ticket, kind.as_str()))
                .await?;
            let row = rows.next().await?.ok_or(DocumentsError::DocumentNotFound)?;
            let current: i64 = row.get(0)?;
            let location: String = row.get(1)?;
            drop(rows);
            if expected_version != Some(current) {
                return Err(DocumentsError::VersionStale);
            }
            (current.checked_add(1).ok_or(DocumentsError::VersionStale)?, location)
        } else {
            if repeats == 0 {
                let mut rows = tx.query(COUNT, (ticket, kind.as_str())).await?;
                let row = rows.next().await?.ok_or(DocumentsError::NoSchemaSlots)?;
                if row.get::<i64>(0)? != 0 {
                    return Err(DocumentsError::SlotNotRepeatable);
                }
            }
            (
                1,
                match attribution.filing {
                    StageFiling::WithTicket => "with_ticket",
                    StageFiling::InProjectDocs => "in_project_docs",
                }
                .to_owned(),
            )
        };
        let now = Utc::now().timestamp_millis();
        let excerpt: String = content.chars().take(280).collect();
        let size = estimate_tokens(&content) as i64;
        let content_type_json = serde_json::to_string(&content_type)?;
        if document_id.is_none() {
            tx.execute(
                INSERT,
                turso::params![
                    id_string.as_str(),
                    ticket,
                    kind.as_str(),
                    title.as_str(),
                    content_type_json.as_str(),
                    location.as_str(),
                    attribution.agent.as_str(),
                    attribution.provider.as_str(),
                    attribution.session_id.as_str(),
                    i64::from(attribution.stage_number),
                    now,
                    excerpt.as_str(),
                    size
                ],
            )
            .await?;
        } else if tx
            .execute(
                UPDATE,
                turso::params![
                    title.as_str(),
                    content_type_json.as_str(),
                    now,
                    version,
                    excerpt.as_str(),
                    size,
                    attribution.agent.as_str(),
                    attribution.provider.as_str(),
                    attribution.session_id.as_str(),
                    i64::from(attribution.stage_number),
                    id_string.as_str(),
                    version - 1,
                ],
            )
            .await?
            != 1
        {
            return Err(DocumentsError::VersionStale);
        }
        if tx
            .execute(
                VERSION,
                (
                    id_string.as_str(),
                    version,
                    content.as_str(),
                    title.as_str(),
                    attribution.agent.as_str(),
                    attribution.provider.as_str(),
                    attribution.session_id.as_str(),
                    i64::from(attribution.stage_number),
                    now,
                    size,
                ),
            )
            .await?
            != 1
        {
            return Err(DocumentsError::VersionStale);
        }
        tx.commit().await?;
        if location == "in_project_docs" {
            self.project_docs_after_write(
                ProjectDocumentWrite {
                    ticket: &attribution.ticket_id,
                    id,
                    version,
                    kind,
                    title,
                    content,
                    content_type,
                },
                document_id.is_none(),
            )
            .await?;
        }
        Ok(DocumentsResponse::TicketDocumentFiled {
            document_id: id,
            version,
        })
    }
}
