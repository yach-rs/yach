use aves::utils::database::connect_database;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::DocumentsActor;
use crate::documents::embedded::inventory;
use crate::documents::messages::{
    DocumentsRequestPayload, DocumentsResponse, documents_operation_descriptors_with_root_error,
};
use crate::documents::seam::pin_ticket_bundle;
use crate::documents::types::{DocumentsError, WorkbookEntry, WorkbookSchemaId};
use crate::ticket::TicketId;
use crate::utils::database::open_local_db;
use crate::utils::error::YachError;
use crate::utils::migrations::apply_all_migrations;

async fn setup() -> (tempfile::TempDir, DocumentsActor) {
    let directory = tempfile::tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let (sender, _receiver) = mpsc::channel(16);
    let actor = DocumentsActor::new(directory.path().to_owned(), sender);
    (directory, actor)
}

fn slot(kind: &str) -> WorkbookEntry {
    WorkbookEntry {
        kind: kind.to_owned(),
        enabled: true,
        description: String::new(),
        repeats: false,
        marked: false,
    }
}

fn marked_slot(kind: &str) -> WorkbookEntry {
    let mut entry = slot(kind);
    entry.marked = true;
    entry
}

#[test]
fn legacy_entry_defaults_to_unmarked() {
    let entry: WorkbookEntry =
        serde_json::from_str(r#"{"kind":"plan","enabled":true,"description":"","repeats":false}"#).unwrap();
    assert_eq!(entry, slot("plan"));
}

#[tokio::test]
async fn marked_schema_round_trips_and_rejects_multiple_markers() {
    let (_directory, actor) = setup().await;
    let entries = vec![slot("context"), marked_slot("plan")];
    let schema = actor
        .save_workbook_schema(None, "Marked".into(), entries.clone(), None)
        .await
        .unwrap();
    let (_, revisions) = actor.get_workbook_schema(schema.id).await.unwrap();
    assert_eq!(revisions[0].entries, entries);
    let error = actor
        .save_workbook_schema(None, "Invalid".into(), vec![marked_slot("a"), marked_slot("b")], None)
        .await
        .unwrap_err();
    assert!(matches!(error, DocumentsError::MultipleMarkedEntries));
    assert_eq!(error.to_string(), crate::labels::documents::MULTIPLE_MARKED_ENTRIES);
}

#[tokio::test]
async fn combined_pins_preserve_owner_and_first_marker() {
    let (_directory, actor) = setup().await;
    let first = actor
        .save_workbook_schema(None, "First".into(), vec![slot("shared"), marked_slot("first")], None)
        .await
        .unwrap();
    let second = actor
        .save_workbook_schema(None, "Second".into(), vec![marked_slot("shared"), slot("last")], None)
        .await
        .unwrap();
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    pin(&mut conn, &[first.id, second.id]).await;
    let bundle = actor
        .get_ticket_bundle(TicketId("ticket".into()))
        .await
        .unwrap();
    assert_eq!(
        bundle
            .slots
            .iter()
            .map(|entry| (entry.slot.kind.as_str(), entry.slot.marked))
            .collect::<Vec<_>>(),
        vec![("shared", false), ("first", true), ("last", false)]
    );
}

#[tokio::test]
async fn combined_pins_clear_later_distinct_marker() {
    let (_directory, actor) = setup().await;
    let first = actor
        .save_workbook_schema(None, "First".into(), vec![marked_slot("a")], None)
        .await
        .unwrap();
    let second = actor
        .save_workbook_schema(None, "Second".into(), vec![marked_slot("b")], None)
        .await
        .unwrap();
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    pin(&mut conn, &[first.id, second.id]).await;
    let bundle = actor
        .get_ticket_bundle(TicketId("ticket".into()))
        .await
        .unwrap();
    assert_eq!(
        bundle
            .slots
            .iter()
            .map(|entry| (entry.slot.kind.as_str(), entry.slot.marked))
            .collect::<Vec<_>>(),
        vec![("a", true), ("b", false)]
    );
}

#[tokio::test]
async fn marker_is_not_added_to_an_existing_pin() {
    let (_directory, actor) = setup().await;
    let schema = actor
        .save_workbook_schema(None, "Schema".into(), vec![slot("plan")], None)
        .await
        .unwrap();
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    pin(&mut conn, &[schema.id]).await;
    actor
        .save_workbook_schema(Some(schema.id), "Schema".into(), vec![marked_slot("plan")], None)
        .await
        .unwrap();
    let bundle = actor
        .get_ticket_bundle(TicketId("ticket".into()))
        .await
        .unwrap();
    assert!(!bundle.slots[0].slot.marked);
}

#[tokio::test]
async fn migration_defaults_existing_slots_to_unmarked() {
    let (_directory, actor) = setup().await;
    let conn = connection(&actor).await;
    conn.execute("CREATE TABLE old_slots (kind TEXT NOT NULL)", ())
        .await
        .unwrap();
    conn.execute("INSERT INTO old_slots (kind) VALUES ('plan')", ())
        .await
        .unwrap();
    // Apply the production migration against the pre-migration table shape.
    conn.execute("DROP TABLE ticket_bundle_slots", ())
        .await
        .unwrap();
    conn.execute("ALTER TABLE old_slots RENAME TO ticket_bundle_slots", ())
        .await
        .unwrap();
    conn.execute(
        include_str!("../../../../migrations/0131_ticket_bundle_slot_marked.sql"),
        (),
    )
    .await
    .unwrap();
    let mut rows = conn
        .query("SELECT marked FROM ticket_bundle_slots WHERE kind = 'plan'", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
}

async fn connection(actor: &DocumentsActor) -> turso::Connection {
    let db = open_local_db(&actor.config_dir).await.unwrap();
    connect_database(&db).await.unwrap()
}

async fn seed_ticket(connection: &turso::Connection) {
    connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'Ticket', '\"active\"', 1, 'shape')", ()).await.unwrap();
}

#[tokio::test]
async fn archive_purge_removes_owned_versions_and_gallery_only() {
    use crate::documents::purge_ticket_workbook;
    let (_dir, actor) = setup().await;
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    conn.execute("INSERT INTO project_workbooks (id, level, project_id, name, description, created_at, updated_at) VALUES ('shared', 'global', NULL, 'shared', '', 0, 0)", ()).await.unwrap();
    conn.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('other', 'project', 'Other', '\"active\"', 1, 'shape')", ()).await.unwrap();
    for id in ["ticket", "other"] {
        conn.execute(
            "INSERT INTO ticket_bundle_pins (ticket_id, pin_state, pinned_at) VALUES (?1, 'unattached', 0)",
            (id,),
        )
        .await
        .unwrap();
        conn.execute("INSERT INTO ticket_documents (id, ticket_id, kind, title, content_type, filer_agent_name, filer_provider, filer_session_id, stage_number, created_at, updated_at, current_version, excerpt, size_estimate) VALUES (?1, ?1, 'plan', 'title', 'text', 'agent', 'provider', 'session', 1, 0, 0, 1, '', 0)", (id,)).await.unwrap();
        conn.execute("INSERT INTO ticket_document_versions (document_id, version, content, title, filer_agent_name, filer_provider, filer_session_id, stage_number, created_at, size_estimate) VALUES (?1, 1, 'content', 'title', 'agent', 'provider', 'session', 1, 0, 0)", (id,)).await.unwrap();
        conn.execute("INSERT INTO ticket_gallery_images (id, ticket_id, label, caption, filer_agent, filer_provider, filer_session, stage_number, created_at, png) VALUES (?1, ?1, 'image', '', 'agent', 'provider', 'session', 1, 0, X'00')", (id,)).await.unwrap();
    }
    let tx = conn.transaction().await.unwrap();
    assert_eq!(
        purge_ticket_workbook(&tx, &TicketId("ticket".into()))
            .await
            .unwrap(),
        [1, 1, 1]
    );
    assert_eq!(
        purge_ticket_workbook(&tx, &TicketId("ticket".into()))
            .await
            .unwrap(),
        [0, 0, 0]
    );
    tx.commit().await.unwrap();
    let mut rows = conn
        .query("SELECT ticket_id FROM ticket_documents", ())
        .await
        .unwrap();
    assert_eq!(
        rows.next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
        "other"
    );
    drop(rows);
    let mut rows = conn
        .query("SELECT COUNT(*) FROM project_workbooks WHERE id = 'shared'", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
}

async fn pin(connection: &mut turso::Connection, workbooks: &[WorkbookSchemaId]) {
    let tx = connection.transaction().await.unwrap();
    pin_ticket_bundle(&tx, &TicketId("ticket".into()), workbooks, 42)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn pin_row(connection: &turso::Connection) -> (String, Option<String>, Option<i64>) {
    let mut rows = connection
        .query(
            "SELECT pin_state, schema_id, schema_revision FROM ticket_bundle_pins WHERE ticket_id = 'ticket'",
            (),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    (row.get(0).unwrap(), row.get(1).unwrap(), row.get(2).unwrap())
}

async fn pinned_slots(connection: &turso::Connection) -> Vec<(String, i64, String, i64, i64)> {
    let mut rows = connection.query("SELECT kind, enabled, description, repeats, position FROM ticket_bundle_slots WHERE ticket_id = 'ticket' ORDER BY position", ()).await.unwrap();
    let mut slots = Vec::new();
    while let Some(row) = rows.next().await.unwrap() {
        slots.push((
            row.get(0).unwrap(),
            row.get(1).unwrap(),
            row.get(2).unwrap(),
            row.get(3).unwrap(),
            row.get(4).unwrap(),
        ));
    }
    slots
}

#[tokio::test]
async fn ticket_without_workbooks_pins_empty() {
    let (_directory, actor) = setup().await;
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    pin(&mut conn, &[]).await;
    assert_eq!(pin_row(&conn).await, ("unattached".into(), None, None));
    assert!(pinned_slots(&conn).await.is_empty());
}

#[tokio::test]
async fn gallery_is_pinned_and_caps_filings_without_overwriting() {
    use crate::documents::types::FilingAttribution;

    let (_directory, actor) = setup().await;
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    let schema = actor
        .save_workbook_schema(None, "Design".into(), vec![], Some(true))
        .await
        .unwrap();
    pin(&mut conn, &[schema.id]).await;
    actor
        .save_workbook_schema(Some(schema.id), "Design".into(), vec![], Some(false))
        .await
        .unwrap();
    let ticket = TicketId("ticket".into());
    let origin = FilingAttribution {
        ticket_id: ticket.clone(),
        stage_number: 1,
        session_id: "session".into(),
        provider: "provider".into(),
        agent: "designer".into(),
    };
    for index in 0..40 {
        actor
            .store_gallery_image(origin.clone(), &format!("Comp {index}"), String::new(), vec![index])
            .await
            .unwrap();
    }
    assert!(matches!(
        actor
            .store_gallery_image(origin, "One more", String::new(), vec![99])
            .await,
        Err(DocumentsError::GalleryFull)
    ));
    let bundle = actor.get_ticket_bundle(ticket.clone()).await.unwrap();
    assert!(bundle.has_gallery);
    assert_eq!(bundle.gallery.len(), 40);
    let first = bundle
        .gallery
        .iter()
        .find(|image| image.label == "Comp 0")
        .unwrap();
    assert_eq!(first.filer_agent, "designer");
    assert_eq!(first.stage_number, 1);
    let id = first.id;
    assert_eq!(actor.gallery_png(&ticket, id).await.unwrap(), vec![0]);
    assert!(matches!(
        actor
            .gallery_png(&TicketId("another-ticket".into()), id)
            .await,
        Err(DocumentsError::GalleryUnavailable)
    ));
    let (documents, images) = actor
        .resolve_ticket_workbook(ticket, vec![bundle.workbook_id.unwrap()])
        .await
        .unwrap();
    assert!(documents.is_empty());
    assert_eq!(images.len(), 40);
}

#[tokio::test]
async fn pinned_slots_are_ordered_and_immutable_after_catalog_changes() {
    let (_directory, actor) = setup().await;
    let mut second = slot("plan");
    second.enabled = false;
    second.description = "Plan details".into();
    second.repeats = true;
    let schema = actor
        .save_workbook_schema(None, "Original".into(), vec![slot("requirements"), second], None)
        .await
        .unwrap();
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    pin(&mut conn, &[schema.id]).await;
    actor
        .save_workbook_schema(Some(schema.id), "Original".into(), vec![slot("changed")], None)
        .await
        .unwrap();
    assert_eq!(
        pin_row(&conn).await,
        ("pinned".into(), Some(schema.id.0.to_string()), None)
    );
    assert_eq!(
        pinned_slots(&conn).await,
        vec![
            ("requirements".into(), 1, "".into(), 0, 0),
            ("plan".into(), 0, "Plan details".into(), 1, 1)
        ]
    );
}

#[tokio::test]
async fn missing_schema_is_unavailable() {
    let (_directory, actor) = setup().await;
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    let missing = WorkbookSchemaId(Uuid::new_v4());
    pin(&mut conn, &[missing]).await;
    assert_eq!(
        pin_row(&conn).await,
        ("unavailable".into(), Some(missing.0.to_string()), None)
    );
    assert!(pinned_slots(&conn).await.is_empty());
}

#[tokio::test]
async fn malformed_slots_are_unavailable() {
    let (_directory, actor) = setup().await;
    let schema = actor
        .save_workbook_schema(None, "Schema".into(), vec![slot("plan")], None)
        .await
        .unwrap();
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    conn.execute(
        "UPDATE bundle_schema_revisions SET slots = 'invalid' WHERE schema_id = ?1",
        (schema.id.0.to_string(),),
    )
    .await
    .unwrap();
    pin(&mut conn, &[schema.id]).await;
    assert_eq!(
        pin_row(&conn).await,
        ("unavailable".into(), Some(schema.id.0.to_string()), None)
    );
    assert!(pinned_slots(&conn).await.is_empty());
}

#[tokio::test]
async fn storage_error_rolls_back_ticket_transaction() {
    let (_directory, actor) = setup().await;
    let mut conn = connection(&actor).await;
    conn.execute("DROP TABLE ticket_bundle_pins", ())
        .await
        .unwrap();
    let tx = conn.transaction().await.unwrap();
    seed_ticket(&tx).await;
    assert!(
        pin_ticket_bundle(&tx, &TicketId("ticket".into()), &[], 42)
            .await
            .is_err()
    );
    drop(tx);
    let mut rows = conn
        .query("SELECT id FROM tickets WHERE id = 'ticket'", ())
        .await
        .unwrap();
    assert!(rows.next().await.unwrap().is_none());
}

#[tokio::test]
async fn legacy_ticket_is_not_retroactively_pinned() {
    let (_directory, actor) = setup().await;
    let conn = connection(&actor).await;
    seed_ticket(&conn).await;
    let mut rows = conn
        .query(
            "SELECT ticket_id FROM ticket_bundle_pins WHERE ticket_id = 'ticket'",
            (),
        )
        .await
        .unwrap();
    assert!(rows.next().await.unwrap().is_none());
}

#[tokio::test]
async fn revisions_are_append_only() {
    let (_directory, actor) = setup().await;
    let first = actor
        .save_workbook_schema(None, "Planning".into(), vec![slot("requirements")], None)
        .await
        .unwrap();
    let second = actor
        .save_workbook_schema(Some(first.id), "Planning".into(), vec![slot("plan")], None)
        .await
        .unwrap();
    let (head, revisions) = actor.get_workbook_schema(first.id).await.unwrap();
    assert_eq!(second.current_revision, 2);
    assert_eq!(head, second);
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[0].entries, vec![slot("requirements")]);
    assert_eq!(revisions[1].entries, vec![slot("plan")]);
}

#[tokio::test]
async fn validates_kinds_and_names() {
    let (_directory, actor) = setup().await;
    assert!(
        actor
            .save_workbook_schema(None, "Good".into(), vec![slot("a-12")], None)
            .await
            .is_ok()
    );
    for kind in ["", "Upper", "a_b", "../x", "é", "a b"] {
        assert!(matches!(
            actor
                .save_workbook_schema(None, "Bad".into(), vec![slot(kind)], None)
                .await,
            Err(DocumentsError::InvalidEntryKind)
        ));
    }
    assert!(matches!(
        actor
            .save_workbook_schema(None, "Bad".into(), vec![slot("same"), slot("same")], None)
            .await,
        Err(DocumentsError::DuplicateEntryKind)
    ));
    assert!(matches!(
        actor
            .save_workbook_schema(None, "  ".into(), vec![], None)
            .await,
        Err(DocumentsError::WorkbookNameEmpty)
    ));
}

#[tokio::test]
async fn successful_catalog_write_emits_change() {
    let directory = tempfile::tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let (sender, mut receiver) = mpsc::channel(16);
    let actor = DocumentsActor::new(directory.path().to_owned(), sender);
    actor
        .handle_message(DocumentsRequestPayload::SaveWorkbookSchema {
            id: None,
            name: "A".into(),
            entries: vec![slot("a")],
            has_gallery: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        receiver.recv().await,
        Some(crate::documents::messages::DocumentsBroadcast::WorkbookCatalogChanged)
    ));
}

#[tokio::test]
async fn templates_are_listed() {
    let (_directory, actor) = setup().await;
    let response = actor
        .handle_message(DocumentsRequestPayload::ListWorkbookSchemaTemplates {})
        .await
        .unwrap();
    match response {
        crate::documents::messages::DocumentsResponse::WorkbookSchemaTemplatesListed { templates } => {
            assert_eq!(templates.len(), 2);
            assert!(
                templates
                    .iter()
                    .flat_map(|template| &template.entries)
                    .all(|entry| !entry.marked)
            );
            assert_eq!(
                templates[0]
                    .entries
                    .iter()
                    .map(|slot| slot.kind.as_str())
                    .collect::<Vec<_>>(),
                vec!["requirements", "context", "plan"]
            );
        }
        _ => panic!("unexpected response"),
    }
}

#[test]
fn workbook_schema_operations_are_published() {
    let descriptors = documents_operation_descriptors_with_root_error::<YachError>();
    for name in ["documents.listWorkbookSchemas", "documents.saveWorkbookSchema"] {
        assert!(
            descriptors
                .iter()
                .any(|descriptor| descriptor.qualified_operation == name)
        );
    }
}

#[test]
fn only_the_attributed_gallery_operations_are_published() {
    let descriptors = documents_operation_descriptors_with_root_error::<YachError>();
    for name in [
        "documents.addTicketGalleryImage",
        "documents.readTicketGalleryImage",
        "documents.exportTicketGalleryImage",
        "documents.exportTicketGallery",
    ] {
        assert!(
            descriptors
                .iter()
                .any(|operation| operation.qualified_operation == name)
        );
    }
    assert!(
        !descriptors
            .iter()
            .any(|operation| operation.qualified_operation == "documents.openTicketGalleryImage")
    );
}

#[tokio::test]
async fn embedded_resources_are_listed_in_inventory_order_and_read_verbatim() {
    let directory = tempfile::tempdir().unwrap();
    let (sender, _receiver) = mpsc::channel(1);
    let actor = DocumentsActor::new(directory.path().to_owned(), sender);
    let DocumentsResponse::DocsResourcesListed { resources } = actor
        .handle_message(DocumentsRequestPayload::ListDocsResources {})
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    let entries = inventory();
    assert!(!entries.is_empty());
    assert_eq!(resources.len(), entries.len());
    for (resource, entry) in resources.iter().zip(entries) {
        assert_eq!(resource.uri, entry.uri);
        assert_eq!(resource.name, entry.name);
        assert_eq!(resource.mime_type, "text/markdown");
        let json = serde_json::to_value(resource).unwrap();
        assert_eq!(json["mimeType"], "text/markdown");
        assert!(json.get("description").is_none());
    }
    assert!(
        resources
            .iter()
            .any(|resource| resource.uri.matches('/').count() > 3)
    );
    let DocumentsResponse::DocsResourceRead {
        contents: Some(contents),
    } = actor
        .handle_message(DocumentsRequestPayload::ReadDocsResource {
            uri: resources[0].uri.clone(),
        })
        .await
        .unwrap()
    else {
        panic!("missing resource")
    };
    assert_eq!(contents.uri, entries[0].uri);
    assert_eq!(contents.mime_type, "text/markdown");
    assert_eq!(contents.text, entries[0].text);
    let json = serde_json::to_value(&resources[0]).unwrap();
    assert_eq!(json["mimeType"], "text/markdown");
    assert!(json.get("mime_type").is_none());
    let json = serde_json::to_value(&contents).unwrap();
    assert_eq!(json["mimeType"], "text/markdown");
    assert_eq!(json["text"], entries[0].text);
}

#[tokio::test]
async fn missing_and_out_of_scheme_resources_have_no_contents() {
    let directory = tempfile::tempdir().unwrap();
    let (sender, _receiver) = mpsc::channel(1);
    let actor = DocumentsActor::new(directory.path().to_owned(), sender);
    for uri in ["yach-docs://not-a-document", "file:///etc/passwd"] {
        let response = actor
            .handle_message(DocumentsRequestPayload::ReadDocsResource { uri: uri.into() })
            .await
            .unwrap();
        assert!(matches!(
            response,
            DocumentsResponse::DocsResourceRead { contents: None }
        ));
    }
}

#[test]
fn resource_operations_are_published() {
    let descriptors = documents_operation_descriptors_with_root_error::<YachError>();
    for name in ["documents.listDocsResources", "documents.readDocsResource"] {
        assert!(
            descriptors
                .iter()
                .any(|descriptor| descriptor.qualified_operation == name)
        );
    }
}

fn filing_request(
    content: &str,
    document_id: Option<crate::documents::DocumentId>,
    expected_version: Option<i64>,
) -> DocumentsRequestPayload {
    DocumentsRequestPayload::FileTicketDocument {
        kind: "plan".into(),
        title: "Plan".into(),
        content: content.into(),
        content_type: kea::KnowledgeContentType::Markdown,
        document_id,
        expected_version,
    }
}

fn filing_origin() -> crate::documents::types::FilingAttribution {
    crate::documents::types::FilingAttribution {
        ticket_id: TicketId("ticket".into()),
        stage_number: 1,
        session_id: "session".into(),
        provider: "provider".into(),
        agent: "agent".into(),
    }
}

async fn prepare_filing(actor: &DocumentsActor, repeats: bool) {
    let mut value = slot("plan");
    value.repeats = repeats;
    let schema = actor
        .save_workbook_schema(None, "Filing".into(), vec![value], None)
        .await
        .unwrap();
    let mut conn = connection(actor).await;
    seed_ticket(&conn).await;
    pin(&mut conn, &[schema.id]).await;
}

#[tokio::test]
async fn filing_create_revise_stale_and_immutable_location() {
    use crate::documents::messages::DocumentsResponse;
    let (_directory, actor) = setup().await;
    prepare_filing(&actor, false).await;
    let first = actor
        .write_document(filing_request("first", None, None), filing_origin())
        .await
        .unwrap();
    let DocumentsResponse::TicketDocumentFiled { document_id, version } = first else {
        panic!("unexpected response")
    };
    assert_eq!(version, 1);
    let document = actor
        .get_ticket_document(filing_origin().ticket_id, document_id)
        .await
        .unwrap();
    assert!(matches!(document.content_type, kea::KnowledgeContentType::Markdown));
    let mut other_kind = filing_request("other kind", Some(document_id), Some(1));
    if let DocumentsRequestPayload::FileTicketDocument { kind, .. } = &mut other_kind {
        *kind = "other".into();
    }
    assert!(matches!(
        actor.write_document(other_kind, filing_origin()).await,
        Err(DocumentsError::UnknownSlot)
    ));
    assert!(matches!(
        actor
            .write_document(filing_request("other", None, None), filing_origin())
            .await,
        Err(DocumentsError::SlotNotRepeatable)
    ));
    assert!(matches!(
        actor
            .write_document(filing_request("stale", Some(document_id), Some(0)), filing_origin())
            .await,
        Err(DocumentsError::VersionStale)
    ));
    assert!(matches!(
        actor
            .write_document(
                filing_request("missing version", Some(document_id), None),
                filing_origin()
            )
            .await,
        Err(DocumentsError::VersionStale)
    ));
    assert!(matches!(
        actor
            .write_document(
                filing_request("unknown", Some(crate::documents::DocumentId(Uuid::new_v4())), Some(1)),
                filing_origin()
            )
            .await,
        Err(DocumentsError::DocumentNotFound)
    ));
    let second = actor
        .write_document(filing_request("revised", Some(document_id), Some(1)), filing_origin())
        .await
        .unwrap();
    assert!(matches!(
        second,
        DocumentsResponse::TicketDocumentFiled { version: 2, .. }
    ));
    let conn = connection(&actor).await;
    let mut rows = conn
        .query(
            "SELECT current_version FROM ticket_documents WHERE id = ?1",
            (document_id.0.to_string(),),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<i64>(0).unwrap(), 2);
    let mut rows = conn.query("SELECT content, filer_agent_name, filer_provider, filer_session_id, stage_number FROM ticket_document_versions WHERE document_id = ?1 AND version = 2", (document_id.0.to_string(),)).await.unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), "revised");
    assert_eq!(row.get::<String>(1).unwrap(), "agent");
    assert_eq!(row.get::<String>(2).unwrap(), "provider");
    assert_eq!(row.get::<String>(3).unwrap(), "session");
    assert_eq!(row.get::<i64>(4).unwrap(), 1);
}

#[tokio::test]
async fn repeatable_slot_accepts_two_documents_and_unicode_excerpt() {
    let (_directory, actor) = setup().await;
    prepare_filing(&actor, true).await;
    let text = "é".repeat(300);
    actor
        .write_document(filing_request(&text, None, None), filing_origin())
        .await
        .unwrap();
    actor
        .write_document(filing_request("another", None, None), filing_origin())
        .await
        .unwrap();
    let conn = connection(&actor).await;
    let mut rows = conn
        .query("SELECT excerpt FROM ticket_documents WHERE excerpt != 'another'", ())
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), "é".repeat(280));
}

#[tokio::test]
async fn bundle_read_handles_pin_states_and_repeatable_documents() {
    use crate::documents::BundlePinState;
    let (_directory, actor) = setup().await;
    let conn = connection(&actor).await;
    seed_ticket(&conn).await;
    let ticket = TicketId("ticket".into());
    assert_eq!(
        actor
            .get_ticket_bundle(ticket.clone())
            .await
            .unwrap()
            .pin_state,
        BundlePinState::Unattached
    );
    conn.execute(
        "INSERT INTO ticket_bundle_pins (ticket_id, pin_state, pinned_at) VALUES ('ticket', 'unattached', 1)",
        (),
    )
    .await
    .unwrap();
    assert_eq!(
        actor
            .get_ticket_bundle(ticket.clone())
            .await
            .unwrap()
            .pin_state,
        BundlePinState::Unattached
    );
    conn.execute(
        "UPDATE ticket_bundle_pins SET pin_state = 'unavailable' WHERE ticket_id = 'ticket'",
        (),
    )
    .await
    .unwrap();
    assert_eq!(
        actor
            .get_ticket_bundle(ticket.clone())
            .await
            .unwrap()
            .pin_state,
        BundlePinState::Unavailable
    );
    conn.execute(
        "UPDATE ticket_bundle_pins SET pin_state = 'pinned' WHERE ticket_id = 'ticket'",
        (),
    )
    .await
    .unwrap();
    conn.execute("INSERT INTO ticket_bundle_slots (ticket_id, kind, enabled, description, repeats, position) VALUES ('ticket', 'plan', 1, '', 1, 0)", ()).await.unwrap();
    assert!(
        actor.get_ticket_bundle(ticket.clone()).await.unwrap().slots[0]
            .documents
            .is_empty()
    );
    actor
        .write_document(filing_request("1234", None, None), filing_origin())
        .await
        .unwrap();
    actor
        .write_document(filing_request("12345678", None, None), filing_origin())
        .await
        .unwrap();
    let bundle = actor.get_ticket_bundle(ticket).await.unwrap();
    assert_eq!(bundle.slots[0].documents.len(), 2);
    assert_eq!(bundle.estimated_total, 3);
}
#[tokio::test]
async fn reader_compares_only_versions_of_the_selected_document() {
    use crate::documents::messages::DocumentsResponse;
    let (_directory, actor) = setup().await;
    prepare_filing(&actor, true).await;
    let DocumentsResponse::TicketDocumentFiled { document_id, .. } = actor
        .write_document(filing_request("first", None, None), filing_origin())
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    actor
        .write_document(filing_request("second", Some(document_id), Some(1)), filing_origin())
        .await
        .unwrap();
    let DocumentsResponse::TicketDocumentFiled { document_id: other, .. } = actor
        .write_document(filing_request("other", None, None), filing_origin())
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    let ticket = TicketId("ticket".into());
    let detail = actor
        .get_ticket_document(ticket.clone(), document_id)
        .await
        .unwrap();
    assert_eq!(detail.versions.len(), 2);
    let (first, second) = actor
        .read_ticket_document_versions(ticket.clone(), document_id, 1, Some(2))
        .await
        .unwrap();
    assert_eq!(first.content, "first");
    assert_eq!(second.unwrap().content, "second");
    assert!(matches!(
        actor
            .read_ticket_document_versions(ticket.clone(), other, 1, Some(2))
            .await,
        Err(DocumentsError::DocumentNotFound)
    ));
    assert!(matches!(
        actor
            .get_ticket_document(TicketId("different".into()), document_id)
            .await,
        Err(DocumentsError::DocumentNotFound)
    ));
}

#[tokio::test]
async fn a_document_from_another_ticket_is_not_visible() {
    use crate::documents::messages::DocumentsResponse;
    let (_directory, actor) = setup().await;
    prepare_filing(&actor, true).await;
    let DocumentsResponse::TicketDocumentFiled { document_id, .. } = actor
        .write_document(filing_request("private", None, None), filing_origin())
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    let conn = connection(&actor).await;
    conn.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('other', 'project', 'Other', '\"active\"', 1, 'shape')", ()).await.unwrap();
    conn.execute(
        "INSERT INTO ticket_bundle_pins (ticket_id, pin_state, pinned_at) VALUES ('other', 'pinned', 1)",
        (),
    )
    .await
    .unwrap();
    conn.execute("INSERT INTO ticket_bundle_slots (ticket_id, kind, enabled, description, repeats, position) VALUES ('other', 'plan', 1, '', 1, 0)", ()).await.unwrap();
    let mut origin = filing_origin();
    origin.ticket_id = TicketId("other".into());
    assert!(matches!(
        actor
            .write_document(filing_request("edit", Some(document_id), Some(1)), origin)
            .await,
        Err(DocumentsError::DocumentNotFound)
    ));
}

#[tokio::test]
async fn filing_rejects_empty_and_oversized_content() {
    let (_directory, actor) = setup().await;
    assert!(matches!(
        actor
            .write_document(filing_request("  ", None, None), filing_origin())
            .await,
        Err(DocumentsError::ContentEmpty)
    ));
    assert!(matches!(
        actor
            .write_document(filing_request(&"x".repeat(1_048_577), None, None), filing_origin())
            .await,
        Err(DocumentsError::ContentTooLarge)
    ));
    prepare_filing(&actor, false).await;
    assert!(
        actor
            .write_document(filing_request(&"x".repeat(1_048_576), None, None), filing_origin())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn attributed_failure_broadcasts_change() {
    use crate::documents::messages::DocumentsBroadcast;
    let directory = tempfile::tempdir().unwrap();
    let (sender, mut receiver) = mpsc::channel(16);
    let actor = DocumentsActor::new(directory.path().to_owned(), sender);
    let result = actor
        .handle_message(DocumentsRequestPayload::AttributedFiling {
            payload: Box::new(filing_request("body", None, None)),
            attribution: filing_origin(),
        })
        .await;
    assert!(result.is_err());
    assert!(
        matches!(receiver.recv().await, Some(DocumentsBroadcast::DocumentsChanged { ticket_id }) if ticket_id.0 == "ticket")
    );
}

#[test]
fn filing_rejects_archived_and_inactive_tickets() {
    use crate::documents::filing::guard_ticket;
    use crate::ticket::TicketState;
    let cancelling = TicketState::Cancelling {
        request_id: Uuid::nil(),
    };
    assert!(matches!(
        guard_ticket(true, TicketState::Active),
        Err(DocumentsError::TicketArchived)
    ));
    assert!(matches!(
        guard_ticket(false, cancelling),
        Err(DocumentsError::TicketNotActive)
    ));
    assert!(guard_ticket(false, TicketState::Active).is_ok());
}
#[tokio::test]
async fn filing_rejects_missing_unavailable_unknown_and_disabled_slots() {
    let (_directory, actor) = setup().await;
    let conn = connection(&actor).await;
    seed_ticket(&conn).await;
    let request = || filing_request("content", None, None);
    let origin = || filing_origin();
    assert!(matches!(
        actor.write_document(request(), origin()).await,
        Err(DocumentsError::NoWorkbookEntries)
    ));
    conn.execute(
        "INSERT INTO ticket_bundle_pins (ticket_id, pin_state, pinned_at) VALUES ('ticket', 'unattached', 1)",
        (),
    )
    .await
    .unwrap();
    assert!(matches!(
        actor.write_document(request(), origin()).await,
        Err(DocumentsError::NoWorkbookEntries)
    ));
    conn.execute("DELETE FROM ticket_bundle_pins WHERE ticket_id = 'ticket'", ())
        .await
        .unwrap();
    conn.execute(
        "INSERT INTO ticket_bundle_pins (ticket_id, pin_state, pinned_at) VALUES ('ticket', 'unavailable', 1)",
        (),
    )
    .await
    .unwrap();
    assert!(matches!(
        actor.write_document(request(), origin()).await,
        Err(DocumentsError::WorkbookUnavailable)
    ));
    conn.execute(
        "UPDATE ticket_bundle_pins SET pin_state = 'pinned' WHERE ticket_id = 'ticket'",
        (),
    )
    .await
    .unwrap();
    assert!(matches!(
        actor.write_document(request(), origin()).await,
        Err(DocumentsError::UnknownSlot)
    ));
    conn.execute("INSERT INTO ticket_bundle_slots (ticket_id, kind, enabled, description, repeats, position) VALUES ('ticket', 'plan', 0, '', 0, 0)", ()).await.unwrap();
    assert!(matches!(
        actor.write_document(request(), origin()).await,
        Err(DocumentsError::SlotDisabled)
    ));
}

mod filing_forwarder_tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use aves::auth::{AuthProjection, MachineIssuerId};
    use aves::runtime::ServiceReader;
    use corv::{
        DiscussError, DiscussIdentityService, DiscussSessionId, ResolveSessionIdentityInput,
        SessionIdentityResolvedOutput,
    };

    use super::filing_request;
    use crate::documents::forwarder::attribute_filing;
    use crate::documents::messages::DocumentsRequestPayload;
    use crate::documents::{DocumentsError, UnresolvedSessionClass};
    use crate::ticket::{SessionStageResolution, TicketError, TicketId};
    use crate::utils::session_attribution::StageResolver;

    const SESSION: &str = "00000000-0000-4000-8000-000000000001";

    struct Identity {
        reject: bool,
    }

    #[async_trait::async_trait]
    impl DiscussIdentityService for Identity {
        async fn resolve_session_identity(
            &self,
            input: ResolveSessionIdentityInput,
        ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
            assert_eq!(input.subject, "verified-subject");
            if self.reject {
                return Err(DiscussError::SessionIdentityUnknown);
            }
            Ok(SessionIdentityResolvedOutput {
                active_agent: None,
                discuss_session_id: SESSION.parse().unwrap(),
                agent_provider: "provider".into(),
                agent_name: "agent".into(),
                node_execution_id: None,
            })
        }
    }

    struct Stages {
        resolution: SessionStageResolution,
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl StageResolver for Stages {
        async fn resolve_stage(&self, session_id: DiscussSessionId) -> Result<SessionStageResolution, TicketError> {
            assert_eq!(session_id.to_string(), SESSION);
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.resolution.clone())
        }
    }

    fn projection() -> AuthProjection {
        AuthProjection::new(
            MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()),
            "verified-subject".into(),
            Vec::new(),
        )
    }

    fn identity(reject: bool) -> ServiceReader<dyn DiscussIdentityService> {
        ServiceReader::from_published_test_service(Arc::new(Identity { reject }))
    }

    #[tokio::test]
    async fn absent_session_classes_are_preserved() {
        for class in [
            UnresolvedSessionClass::WorkshopResearcher,
            UnresolvedSessionClass::ProjectOrApplicationSonya,
        ] {
            let stages = Stages {
                resolution: SessionStageResolution::Absent { class },
                calls: AtomicUsize::new(0),
            };
            let result = attribute_filing(
                filing_request("body", None, None),
                projection(),
                &identity(false),
                &stages,
            )
            .await;
            assert!(matches!(result, Err(DocumentsError::StageUnresolved(actual)) if actual == class));
            assert_eq!(stages.calls.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn resolved_stage_is_the_only_source_of_ticket_and_filing() {
        let stages = Stages {
            resolution: SessionStageResolution::Resolved {
                ticket_id: TicketId("resolved-ticket".into()),
                stage_number: 7,
            },
            calls: AtomicUsize::new(0),
        };
        let result = attribute_filing(
            filing_request("body", None, None),
            projection(),
            &identity(false),
            &stages,
        )
        .await
        .unwrap();
        let DocumentsRequestPayload::AttributedFiling { payload, attribution } = result else {
            panic!("unexpected request")
        };
        assert!(matches!(*payload, DocumentsRequestPayload::FileTicketDocument { .. }));
        assert_eq!(attribution.ticket_id.0, "resolved-ticket");
        assert_eq!(attribution.stage_number, 7);
        assert_eq!(attribution.session_id, SESSION);
        assert_eq!(attribution.provider, "provider");
        assert_eq!(attribution.agent, "agent");
    }

    #[tokio::test]
    async fn unresolvable_identity_fails_closed_before_ticket_lookup() {
        let stages = Stages {
            resolution: SessionStageResolution::Resolved {
                ticket_id: TicketId("ticket".into()),
                stage_number: 1,
            },
            calls: AtomicUsize::new(0),
        };
        let result = attribute_filing(
            filing_request("body", None, None),
            projection(),
            &identity(true),
            &stages,
        )
        .await;
        assert!(matches!(
            result,
            Err(DocumentsError::IdentityResolution(DiscussError::SessionIdentityUnknown))
        ));
        assert_eq!(stages.calls.load(Ordering::SeqCst), 0);
    }

    struct FailedStages;

    #[async_trait::async_trait]
    impl StageResolver for FailedStages {
        async fn resolve_stage(&self, _session_id: DiscussSessionId) -> Result<SessionStageResolution, TicketError> {
            Err(TicketError::StageRequired)
        }
    }

    #[tokio::test]
    async fn resolver_transport_failure_keeps_documents_conversion() {
        let result = attribute_filing(
            filing_request("body", None, None),
            projection(),
            &identity(false),
            &FailedStages,
        )
        .await;
        assert!(matches!(
            result,
            Err(DocumentsError::Ticket(TicketError::StageRequired))
        ));
    }
}

#[tokio::test]
async fn revised_bundle_summary_uses_current_version_attribution() {
    use crate::documents::messages::DocumentsResponse;

    let (_directory, actor) = setup().await;
    prepare_filing(&actor, false).await;
    let mut first_origin = filing_origin();
    first_origin.agent = "agent-a".into();
    first_origin.provider = "provider-a".into();
    first_origin.session_id = "session-a".into();
    let DocumentsResponse::TicketDocumentFiled { document_id, version } = actor
        .write_document(filing_request("first", None, None), first_origin)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(version, 1);

    let mut second_origin = filing_origin();
    second_origin.agent = "agent-b".into();
    second_origin.provider = "provider-b".into();
    second_origin.session_id = "session-b".into();
    second_origin.stage_number = 2;
    actor
        .write_document(filing_request("revised", Some(document_id), Some(1)), second_origin)
        .await
        .unwrap();

    let bundle = actor
        .get_ticket_bundle(TicketId("ticket".into()))
        .await
        .unwrap();
    let document = &bundle.slots[0].documents[0];
    assert_eq!(document.current_version, 2);
    assert_eq!(document.filer_agent, "agent-b");
    assert_eq!(document.filer_provider, "provider-b");
    assert_eq!(document.stage_number, 2);

    let conn = connection(&actor).await;
    let mut rows = conn
        .query(
            "SELECT filer_session_id FROM ticket_documents WHERE id = ?1",
            (document_id.0.to_string(),),
        )
        .await
        .unwrap();
    assert_eq!(
        rows.next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
        "session-b"
    );
}
