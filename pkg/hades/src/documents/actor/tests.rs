use aves::utils::database::connect_database;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::DocumentsActor;
use crate::documents::ProjectDocsError;
use crate::documents::messages::{DocumentsRequestPayload, documents_operation_descriptors_with_root_error};
use crate::documents::seam::pin_ticket_bundle;
use crate::documents::types::{BundleSchemaId, BundleSchemaIssue, BundleSlot, DocumentsError};
use crate::ticket::{ProjectId, TicketId};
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

fn slot(kind: &str) -> BundleSlot {
    BundleSlot {
        kind: kind.to_owned(),
        enabled: true,
        description: String::new(),
        repeats: false,
    }
}

async fn connection(actor: &DocumentsActor) -> turso::Connection {
    let db = open_local_db(&actor.config_dir).await.unwrap();
    connect_database(&db).await.unwrap()
}

async fn seed_ticket(connection: &turso::Connection) {
    connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'Ticket', '\"active\"', 1, 'shape')", ()).await.unwrap();
}

async fn pin(connection: &mut turso::Connection) {
    let tx = connection.transaction().await.unwrap();
    pin_ticket_bundle(&tx, &TicketId("ticket".into()), &ProjectId("project".into()), 42)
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
async fn unattached_project_pins_empty() {
    let (_directory, actor) = setup().await;
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    pin(&mut conn).await;
    assert_eq!(pin_row(&conn).await, ("unattached".into(), None, None));
    assert!(pinned_slots(&conn).await.is_empty());
}

#[tokio::test]
async fn pinned_slots_are_ordered_and_immutable_after_catalog_changes() {
    let (_directory, actor) = setup().await;
    let mut second = slot("plan");
    second.enabled = false;
    second.description = "Plan details".into();
    second.repeats = true;
    let schema = actor
        .save_schema(None, "Original".into(), vec![slot("requirements"), second])
        .await
        .unwrap();
    let project = ProjectId("project".into());
    actor
        .apply_schema(project.clone(), schema.id)
        .await
        .unwrap();
    let mut conn = connection(&actor).await;
    seed_ticket(&conn).await;
    pin(&mut conn).await;
    actor
        .save_schema(Some(schema.id), "Original".into(), vec![slot("changed")])
        .await
        .unwrap();
    let replacement = actor
        .save_schema(None, "Replacement".into(), vec![slot("other")])
        .await
        .unwrap();
    actor.apply_schema(project, replacement.id).await.unwrap();
    assert_eq!(
        pin_row(&conn).await,
        ("pinned".into(), Some(schema.id.0.to_string()), Some(1))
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
    conn.execute("PRAGMA foreign_keys = OFF", ()).await.unwrap();
    conn.execute(
        "INSERT INTO bundle_schema_projects (project_id, schema_id, attached_at) VALUES ('project', 'missing', 1)",
        (),
    )
    .await
    .unwrap();
    pin(&mut conn).await;
    assert_eq!(
        pin_row(&conn).await,
        ("unavailable".into(), Some("missing".into()), None)
    );
    assert!(pinned_slots(&conn).await.is_empty());
}

#[tokio::test]
async fn malformed_slots_are_unavailable() {
    let (_directory, actor) = setup().await;
    let schema = actor
        .save_schema(None, "Schema".into(), vec![slot("plan")])
        .await
        .unwrap();
    actor
        .apply_schema(ProjectId("project".into()), schema.id)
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
    pin(&mut conn).await;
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
        pin_ticket_bundle(&tx, &TicketId("ticket".into()), &ProjectId("project".into()), 42)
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
        .save_schema(None, "Planning".into(), vec![slot("requirements")])
        .await
        .unwrap();
    let second = actor
        .save_schema(Some(first.id), "Planning".into(), vec![slot("plan")])
        .await
        .unwrap();
    let (head, revisions) = actor.get_schema(first.id).await.unwrap();
    assert_eq!(second.current_revision, 2);
    assert_eq!(head, second);
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[0].slots, vec![slot("requirements")]);
    assert_eq!(revisions[1].slots, vec![slot("plan")]);
}

#[tokio::test]
async fn validates_kinds_and_names() {
    let (_directory, actor) = setup().await;
    assert!(
        actor
            .save_schema(None, "Good".into(), vec![slot("a-12")])
            .await
            .is_ok()
    );
    for kind in ["", "Upper", "a_b", "../x", "é", "a b"] {
        assert!(matches!(
            actor
                .save_schema(None, "Bad".into(), vec![slot(kind)])
                .await,
            Err(DocumentsError::InvalidSlotKind)
        ));
    }
    assert!(matches!(
        actor
            .save_schema(None, "Bad".into(), vec![slot("same"), slot("same")])
            .await,
        Err(DocumentsError::DuplicateSlotKind)
    ));
    assert!(matches!(
        actor.save_schema(None, "  ".into(), vec![]).await,
        Err(DocumentsError::SchemaNameEmpty)
    ));
}

#[tokio::test]
async fn project_attachments_can_be_replaced_and_detached() {
    let (_directory, actor) = setup().await;
    let a = actor
        .save_schema(None, "A".into(), vec![slot("a")])
        .await
        .unwrap();
    let b = actor
        .save_schema(None, "B".into(), vec![slot("b")])
        .await
        .unwrap();
    let project = ProjectId("project".into());
    assert_eq!(
        actor.check_eligibility(project.clone()).await.unwrap(),
        vec![BundleSchemaIssue::NoAttachment]
    );
    actor.apply_schema(project.clone(), a.id).await.unwrap();
    actor.apply_schema(project.clone(), b.id).await.unwrap();
    let attachments = actor.list_attachments().await.unwrap();
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].schema_id, b.id);
    assert!(
        actor
            .check_eligibility(project.clone())
            .await
            .unwrap()
            .is_empty()
    );
    actor.detach_schema(project.clone()).await.unwrap();
    assert!(actor.list_attachments().await.unwrap().is_empty());
    assert_eq!(
        actor.check_eligibility(project).await.unwrap(),
        vec![BundleSchemaIssue::NoAttachment]
    );
}

#[tokio::test]
async fn unknown_schema_does_not_replace_attachment() {
    let (_directory, actor) = setup().await;
    let schema = actor
        .save_schema(None, "A".into(), vec![slot("a")])
        .await
        .unwrap();
    let project = ProjectId("project".into());
    actor
        .apply_schema(project.clone(), schema.id)
        .await
        .unwrap();
    assert!(matches!(
        actor
            .apply_schema(project, BundleSchemaId(Uuid::new_v4()))
            .await,
        Err(DocumentsError::SchemaUnavailable)
    ));
    assert_eq!(actor.list_attachments().await.unwrap()[0].schema_id, schema.id);
}

#[tokio::test]
async fn successful_catalog_write_emits_change() {
    let directory = tempfile::tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let (sender, mut receiver) = mpsc::channel(16);
    let actor = DocumentsActor::new(directory.path().to_owned(), sender);
    actor
        .handle_message(DocumentsRequestPayload::SaveBundleSchema {
            id: None,
            name: "A".into(),
            slots: vec![slot("a")],
        })
        .await
        .unwrap();
    assert!(matches!(
        receiver.recv().await,
        Some(crate::documents::messages::DocumentsBroadcast::BundleSchemaCatalogChanged)
    ));
}

#[tokio::test]
async fn templates_are_listed() {
    let (_directory, actor) = setup().await;
    let response = actor
        .handle_message(DocumentsRequestPayload::ListBundleSchemaTemplates {})
        .await
        .unwrap();
    match response {
        crate::documents::messages::DocumentsResponse::BundleSchemaTemplatesListed { templates } => {
            assert_eq!(templates.len(), 2);
            assert_eq!(
                templates[0]
                    .slots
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
fn schema_writes_are_privileged_and_not_published() {
    let id = BundleSchemaId(Uuid::nil());
    let project_id = ProjectId("project".into());
    for request in [
        DocumentsRequestPayload::SaveBundleSchema {
            id: None,
            name: "Schema".into(),
            slots: vec![],
        },
        DocumentsRequestPayload::ApplyBundleSchemaToProject {
            project_id: project_id.clone(),
            schema_id: id,
        },
        DocumentsRequestPayload::DetachBundleSchema { project_id },
    ] {
        assert!(serde_json::to_string(&request).is_err());
    }
    let descriptors = documents_operation_descriptors_with_root_error::<YachError>();
    for name in [
        "documents.saveBundleSchema",
        "documents.applyBundleSchemaToProject",
        "documents.detachBundleSchema",
    ] {
        assert!(
            !descriptors
                .iter()
                .any(|descriptor| descriptor.qualified_operation == name)
        );
    }
    assert!(
        descriptors
            .iter()
            .any(|descriptor| descriptor.qualified_operation == "documents.listBundleSchemas")
    );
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

fn filing_origin(filing: crate::documents::StageFiling) -> crate::documents::types::FilingAttribution {
    crate::documents::types::FilingAttribution {
        ticket_id: TicketId("ticket".into()),
        stage_number: 1,
        filing,
        session_id: "session".into(),
        provider: "provider".into(),
        agent: "agent".into(),
    }
}

async fn prepare_filing(actor: &DocumentsActor, repeats: bool) {
    let mut value = slot("plan");
    value.repeats = repeats;
    let schema = actor
        .save_schema(None, "Filing".into(), vec![value])
        .await
        .unwrap();
    actor
        .apply_schema(ProjectId("project".into()), schema.id)
        .await
        .unwrap();
    let mut conn = connection(actor).await;
    seed_ticket(&conn).await;
    pin(&mut conn).await;
}

#[tokio::test]
async fn filing_create_revise_stale_and_immutable_location() {
    use crate::documents::StageFiling;
    use crate::documents::messages::DocumentsResponse;
    let (_directory, actor) = setup().await;
    prepare_filing(&actor, false).await;
    let first = actor
        .write_document(
            filing_request("first", None, None),
            filing_origin(StageFiling::WithTicket),
        )
        .await
        .unwrap();
    let DocumentsResponse::TicketDocumentFiled { document_id, version } = first else {
        panic!("unexpected response")
    };
    assert_eq!(version, 1);
    let mut other_kind = filing_request("other kind", Some(document_id), Some(1));
    if let DocumentsRequestPayload::FileTicketDocument { kind, .. } = &mut other_kind {
        *kind = "other".into();
    }
    assert!(matches!(
        actor
            .write_document(other_kind, filing_origin(StageFiling::WithTicket))
            .await,
        Err(DocumentsError::UnknownSlot)
    ));
    assert!(matches!(
        actor
            .write_document(
                filing_request("other", None, None),
                filing_origin(StageFiling::WithTicket)
            )
            .await,
        Err(DocumentsError::SlotNotRepeatable)
    ));
    assert!(matches!(
        actor
            .write_document(
                filing_request("stale", Some(document_id), Some(0)),
                filing_origin(StageFiling::WithTicket)
            )
            .await,
        Err(DocumentsError::VersionStale)
    ));
    assert!(matches!(
        actor
            .write_document(
                filing_request("missing version", Some(document_id), None),
                filing_origin(StageFiling::WithTicket)
            )
            .await,
        Err(DocumentsError::VersionStale)
    ));
    assert!(matches!(
        actor
            .write_document(
                filing_request("unknown", Some(crate::documents::DocumentId(Uuid::new_v4())), Some(1)),
                filing_origin(StageFiling::WithTicket)
            )
            .await,
        Err(DocumentsError::DocumentNotFound)
    ));
    let second = actor
        .write_document(
            filing_request("revised", Some(document_id), Some(1)),
            filing_origin(StageFiling::InProjectDocs),
        )
        .await
        .unwrap();
    assert!(matches!(
        second,
        DocumentsResponse::TicketDocumentFiled { version: 2, .. }
    ));
    let conn = connection(&actor).await;
    let mut rows = conn
        .query(
            "SELECT filing_location, current_version FROM ticket_documents WHERE id = ?1",
            (document_id.0.to_string(),),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), "with_ticket");
    assert_eq!(row.get::<i64>(1).unwrap(), 2);
    drop(rows);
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
    use crate::documents::StageFiling;
    let (_directory, actor) = setup().await;
    prepare_filing(&actor, true).await;
    let text = "é".repeat(300);
    actor
        .write_document(
            filing_request(&text, None, None),
            filing_origin(StageFiling::WithTicket),
        )
        .await
        .unwrap();
    actor
        .write_document(
            filing_request("another", None, None),
            filing_origin(StageFiling::WithTicket),
        )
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
    use crate::documents::{BundlePinState, StageFiling, WriteOutcome};
    let (_directory, mut actor) = setup().await;
    actor.project_docs = Some(std::sync::Arc::new(ProjectDocsMock::new(
        _directory.path().join("vault"),
    )));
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
        .write_document(
            filing_request("1234", None, None),
            filing_origin(StageFiling::InProjectDocs),
        )
        .await
        .unwrap();
    actor
        .write_document(
            filing_request("12345678", None, None),
            filing_origin(StageFiling::WithTicket),
        )
        .await
        .unwrap();
    conn.execute("UPDATE ticket_documents SET last_project_revision = 1, latest_write_outcome = 'failed', latest_write_error = 'error', latest_write_at = 42 WHERE filing_location = 'in_project_docs'", ()).await.unwrap();
    let bundle = actor.get_ticket_bundle(ticket).await.unwrap();
    assert_eq!(bundle.slots[0].documents.len(), 2);
    assert_eq!(bundle.estimated_total, 3);
    let failed = bundle.slots[0]
        .documents
        .iter()
        .find(|doc| doc.filing_location == StageFiling::InProjectDocs)
        .unwrap();
    assert_eq!(failed.last_project_revision, Some(1));
    assert_eq!(
        failed.write_outcome,
        WriteOutcome::Failed {
            error: Some("error".into()),
            at: Some(42)
        }
    );
}

struct ProjectDocsMock {
    root: std::path::PathBuf,
    calls: std::sync::Mutex<Vec<String>>,
    suffix: bool,
    failure: std::sync::Mutex<Option<kea::KnowledgeError>>,
}

impl ProjectDocsMock {
    fn new(root: std::path::PathBuf) -> Self {
        Self {
            root,
            calls: std::sync::Mutex::new(Vec::new()),
            suffix: false,
            failure: std::sync::Mutex::new(None),
        }
    }
}

#[async_trait::async_trait]
impl crate::documents::project_docs::ProjectDocsWriter for ProjectDocsMock {
    async fn vault_root(&self, _: &str) -> Result<(String, std::path::PathBuf), ProjectDocsError> {
        Ok(("project".into(), self.root.clone()))
    }
    async fn create(&self, _: String, request: kea::VaultCreateKnowledgeRequest) -> Result<String, ProjectDocsError> {
        let path = request.backend_id.unwrap();
        self.calls.lock().unwrap().push(path.clone());
        if let Some(error) = self.failure.lock().unwrap().take() {
            return Err(error.into());
        }
        Ok(if self.suffix {
            path.replace(".md", "-1.md")
        } else {
            path
        })
    }
    async fn update(&self, _: String, request: kea::VaultUpdateKnowledgeRequest) -> Result<(), ProjectDocsError> {
        self.calls.lock().unwrap().push(request.backend_id);
        if let Some(error) = self.failure.lock().unwrap().take() {
            return Err(error.into());
        }
        Ok(())
    }
}

#[tokio::test]
async fn project_filing_stores_collision_path_and_updates_it_from_another_stage() {
    use crate::documents::{StageFiling, messages::DocumentsResponse};
    let (directory, mut actor) = setup().await;
    prepare_filing(&actor, false).await;
    let mut mock = ProjectDocsMock::new(directory.path().join("vault"));
    mock.suffix = true;
    let mock = std::sync::Arc::new(mock);
    actor.project_docs = Some(mock.clone());
    let DocumentsResponse::TicketDocumentFiled { document_id, .. } = actor
        .write_document(
            filing_request("first", None, None),
            filing_origin(StageFiling::InProjectDocs),
        )
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    let expected = ["tickets/ticket/plan-", &document_id.0.to_string(), ".md"].concat();
    let stored = expected.replace(".md", "-1.md");
    actor
        .write_document(
            filing_request("second", Some(document_id), Some(1)),
            filing_origin(StageFiling::WithTicket),
        )
        .await
        .unwrap();
    assert_eq!(*mock.calls.lock().unwrap(), vec![expected, stored.clone()]);
    let conn = connection(&actor).await;
    let mut rows = conn
        .query(
            "SELECT vault_backend_id, last_project_revision, latest_write_outcome FROM ticket_documents WHERE id = ?1",
            (document_id.0.to_string(),),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), stored);
    assert_eq!(row.get::<i64>(1).unwrap(), 2);
    assert_eq!(row.get::<String>(2).unwrap(), "succeeded");
}

#[tokio::test]
async fn project_filing_stores_unsuffixed_convention_path() {
    use crate::documents::{StageFiling, messages::DocumentsResponse};
    let (directory, mut actor) = setup().await;
    prepare_filing(&actor, false).await;
    let mock = std::sync::Arc::new(ProjectDocsMock::new(directory.path().join("vault")));
    actor.project_docs = Some(mock.clone());
    let DocumentsResponse::TicketDocumentFiled { document_id, .. } = actor
        .write_document(
            filing_request("first", None, None),
            filing_origin(StageFiling::InProjectDocs),
        )
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    let expected = ["tickets/ticket/plan-", &document_id.0.to_string(), ".md"].concat();
    let conn = connection(&actor).await;
    let mut rows = conn
        .query(
            "SELECT vault_backend_id FROM ticket_documents WHERE id = ?1",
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
        expected
    );
    assert_eq!(*mock.calls.lock().unwrap(), vec![expected]);
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_vault_root_is_rejected_and_version_is_retained() {
    use crate::documents::StageFiling;
    let (directory, mut actor) = setup().await;
    prepare_filing(&actor, false).await;
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), directory.path().join("link")).unwrap();
    let mock = std::sync::Arc::new(ProjectDocsMock::new(directory.path().join("link").join("vault")));
    actor.project_docs = Some(mock.clone());
    assert!(matches!(
        actor
            .write_document(
                filing_request("first", None, None),
                filing_origin(StageFiling::InProjectDocs)
            )
            .await,
        Err(DocumentsError::ProjectWriteFailed { version: 1, .. })
    ));
    assert!(mock.calls.lock().unwrap().is_empty());
    let conn = connection(&actor).await;
    let mut rows = conn
        .query("SELECT current_version, latest_write_outcome FROM ticket_documents", ())
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<i64>(0).unwrap(), 1);
    assert_eq!(row.get::<String>(1).unwrap(), "failed");
}

#[tokio::test]
async fn missing_note_and_unavailable_vault_leave_versions_and_last_success() {
    use crate::documents::{StageFiling, messages::DocumentsResponse};
    let (directory, mut actor) = setup().await;
    prepare_filing(&actor, false).await;
    let mock = std::sync::Arc::new(ProjectDocsMock::new(directory.path().join("vault")));
    actor.project_docs = Some(mock.clone());
    let DocumentsResponse::TicketDocumentFiled { document_id, .. } = actor
        .write_document(
            filing_request("first", None, None),
            filing_origin(StageFiling::InProjectDocs),
        )
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    *mock.failure.lock().unwrap() = Some(kea::KnowledgeError::KnowledgeNotFound {
        backend: "vault".into(),
        identifier: "missing".into(),
    });
    assert!(matches!(
        actor
            .write_document(
                filing_request("second", Some(document_id), Some(1)),
                filing_origin(StageFiling::WithTicket)
            )
            .await,
        Err(DocumentsError::ProjectWriteFailed {
            version: 2,
            source: ProjectDocsError::Knowledge(kea::KnowledgeError::KnowledgeNotFound { .. })
        })
    ));
    *mock.failure.lock().unwrap() = Some(kea::KnowledgeError::VaultUnavailable {
        vault_id: "project".into(),
        message: "unavailable".into(),
    });
    assert!(matches!(
        actor
            .write_document(
                filing_request("third", Some(document_id), Some(2)),
                filing_origin(StageFiling::WithTicket)
            )
            .await,
        Err(DocumentsError::ProjectWriteFailed {
            version: 3,
            source: ProjectDocsError::Knowledge(kea::KnowledgeError::VaultUnavailable { .. })
        })
    ));
    let conn = connection(&actor).await;
    let mut rows = conn
        .query(
            "SELECT current_version, last_project_revision, latest_write_outcome FROM ticket_documents WHERE id = ?1",
            (document_id.0.to_string(),),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<i64>(0).unwrap(), 3);
    assert_eq!(row.get::<i64>(1).unwrap(), 1);
    assert_eq!(row.get::<String>(2).unwrap(), "failed");
}

#[tokio::test]
async fn with_ticket_never_calls_project_docs() {
    use crate::documents::StageFiling;
    let (directory, mut actor) = setup().await;
    prepare_filing(&actor, false).await;
    let mock = std::sync::Arc::new(ProjectDocsMock::new(directory.path().join("vault")));
    actor.project_docs = Some(mock.clone());
    actor
        .write_document(
            filing_request("first", None, None),
            filing_origin(StageFiling::WithTicket),
        )
        .await
        .unwrap();
    assert!(mock.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn project_write_broadcast_follows_persisted_success_and_failure() {
    use crate::documents::{
        StageFiling,
        messages::{DocumentsBroadcast, DocumentsResponse},
    };
    let directory = tempfile::tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let (sender, mut receiver) = mpsc::channel(16);
    let mut actor = DocumentsActor::new(directory.path().to_owned(), sender);
    prepare_filing(&actor, false).await;
    let mock = std::sync::Arc::new(ProjectDocsMock::new(directory.path().join("vault")));
    actor.project_docs = Some(mock.clone());
    let result = actor
        .write_document(
            filing_request("first", None, None),
            filing_origin(StageFiling::InProjectDocs),
        )
        .await;
    let DocumentsResponse::TicketDocumentFiled { document_id, .. } = actor
        .finish_filing(TicketId("ticket".into()), result)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(matches!(
        receiver.recv().await,
        Some(DocumentsBroadcast::DocumentsChanged { .. })
    ));
    *mock.failure.lock().unwrap() = Some(kea::KnowledgeError::VaultUnavailable {
        vault_id: "project".into(),
        message: "unavailable".into(),
    });
    let result = actor
        .write_document(
            filing_request("second", Some(document_id), Some(1)),
            filing_origin(StageFiling::WithTicket),
        )
        .await;
    assert!(
        actor
            .finish_filing(TicketId("ticket".into()), result)
            .await
            .is_err()
    );
    assert!(matches!(
        receiver.recv().await,
        Some(DocumentsBroadcast::DocumentsChanged { .. })
    ));
    let conn = connection(&actor).await;
    let mut rows = conn
        .query(
            "SELECT latest_write_outcome FROM ticket_documents WHERE id = ?1",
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
        "failed"
    );
}

#[tokio::test]
async fn reader_compares_only_versions_of_the_selected_document() {
    use crate::documents::StageFiling;
    use crate::documents::messages::DocumentsResponse;
    let (_directory, actor) = setup().await;
    prepare_filing(&actor, true).await;
    let DocumentsResponse::TicketDocumentFiled { document_id, .. } = actor
        .write_document(
            filing_request("first", None, None),
            filing_origin(StageFiling::WithTicket),
        )
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    actor
        .write_document(
            filing_request("second", Some(document_id), Some(1)),
            filing_origin(StageFiling::WithTicket),
        )
        .await
        .unwrap();
    let DocumentsResponse::TicketDocumentFiled { document_id: other, .. } = actor
        .write_document(
            filing_request("other", None, None),
            filing_origin(StageFiling::WithTicket),
        )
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
async fn project_matrix_keeps_absent_slots_distinct_from_empty_and_counts_all_cells() {
    use crate::documents::{BundlePinState, StageFiling};
    let (_directory, actor) = setup().await;
    prepare_filing(&actor, true).await;
    let conn = connection(&actor).await;
    conn.execute("INSERT INTO ticket_bundle_slots (ticket_id, kind, enabled, description, repeats, position) VALUES ('ticket', 'empty', 1, 'Empty', 0, 1)", ()).await.unwrap();
    conn.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('other', 'project', 'Other', '\"active\"', 1, 'shape')", ()).await.unwrap();
    conn.execute(
        "INSERT INTO ticket_bundle_pins (ticket_id, pin_state, pinned_at) VALUES ('other', 'pinned', 1)",
        (),
    )
    .await
    .unwrap();
    conn.execute("INSERT INTO ticket_bundle_slots (ticket_id, kind, enabled, description, repeats, position) VALUES ('other', 'different', 1, '', 0, 0)", ()).await.unwrap();
    actor
        .write_document(
            filing_request("1234", None, None),
            filing_origin(StageFiling::WithTicket),
        )
        .await
        .unwrap();
    actor
        .write_document(
            filing_request("12345678", None, None),
            filing_origin(StageFiling::WithTicket),
        )
        .await
        .unwrap();
    let rows = actor
        .get_project_bundle_matrix(vec![
            (TicketId("ticket".into()), "Ticket".into()),
            (TicketId("other".into()), "Other".into()),
        ])
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].pin_state, BundlePinState::Pinned);
    assert_eq!(rows[0].slots[0].slot.kind, "plan");
    assert_eq!(rows[0].slots[0].cells.len(), 2);
    assert_eq!(rows[0].slots[1].slot.kind, "empty");
    assert!(rows[0].slots[1].cells.is_empty());
    assert_eq!(rows[0].estimated_total, 3);
    assert_eq!(rows[1].slots.len(), 1);
    assert_eq!(rows[1].slots[0].slot.kind, "different");
    assert!(rows[1].slots[0].cells.is_empty());
    assert_eq!(rows[1].estimated_total, 0);
}

#[tokio::test]
async fn a_document_from_another_ticket_is_not_visible() {
    use crate::documents::StageFiling;
    use crate::documents::messages::DocumentsResponse;
    let (_directory, actor) = setup().await;
    prepare_filing(&actor, true).await;
    let DocumentsResponse::TicketDocumentFiled { document_id, .. } = actor
        .write_document(
            filing_request("private", None, None),
            filing_origin(StageFiling::WithTicket),
        )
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
    let mut origin = filing_origin(StageFiling::WithTicket);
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
    use crate::documents::StageFiling;
    let (_directory, actor) = setup().await;
    assert!(matches!(
        actor
            .write_document(filing_request("  ", None, None), filing_origin(StageFiling::WithTicket))
            .await,
        Err(DocumentsError::ContentEmpty)
    ));
    assert!(matches!(
        actor
            .write_document(
                filing_request(&"x".repeat(1_048_577), None, None),
                filing_origin(StageFiling::WithTicket)
            )
            .await,
        Err(DocumentsError::ContentTooLarge)
    ));
    prepare_filing(&actor, false).await;
    assert!(
        actor
            .write_document(
                filing_request(&"x".repeat(1_048_576), None, None),
                filing_origin(StageFiling::WithTicket)
            )
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn attributed_failure_broadcasts_change() {
    use crate::documents::StageFiling;
    use crate::documents::messages::DocumentsBroadcast;
    let directory = tempfile::tempdir().unwrap();
    let (sender, mut receiver) = mpsc::channel(16);
    let actor = DocumentsActor::new(directory.path().to_owned(), sender);
    let result = actor
        .handle_message(DocumentsRequestPayload::AttributedFiling {
            payload: Box::new(filing_request("body", None, None)),
            attribution: filing_origin(StageFiling::WithTicket),
        })
        .await;
    assert!(result.is_err());
    assert!(
        matches!(receiver.recv().await, Some(DocumentsBroadcast::DocumentsChanged { ticket_id }) if ticket_id.0 == "ticket")
    );
}

#[test]
fn flow_node_identity_is_rejected_before_ticket_resolution() {
    assert!(matches!(
        crate::documents::forwarder::reject_flow_node(true),
        Err(DocumentsError::StageUnresolved(
            crate::documents::UnresolvedSessionClass::ReviewerFlowAgent
        ))
    ));
    assert!(crate::documents::forwarder::reject_flow_node(false).is_ok());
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

#[test]
fn project_write_failure_preserves_recorded_version_and_knowledge_identity() {
    let error = DocumentsError::ProjectWriteFailed {
        version: 2,
        source: ProjectDocsError::Knowledge(kea::KnowledgeError::KnowledgeNotFound {
            backend: "vault".into(),
            identifier: "tickets/ticket/plan.md".into(),
        }),
    };
    assert_eq!(error.rpc_code(), "KnowledgeNotFound");
    assert!(matches!(
        error,
        DocumentsError::ProjectWriteFailed {
            version: 2,
            source: ProjectDocsError::Knowledge(kea::KnowledgeError::KnowledgeNotFound { .. })
        }
    ));
}

#[tokio::test]
async fn project_vault_lookup_failure_retains_version_and_rpc_code() {
    use crate::documents::{StageFiling, project_docs::ProjectDocsWriter};
    use crate::project::ProjectError;
    use aves::runtime::GeneratedCallError;

    struct FailedVaultLookup;

    #[async_trait::async_trait]
    impl ProjectDocsWriter for FailedVaultLookup {
        async fn vault_root(&self, _: &str) -> Result<(String, std::path::PathBuf), ProjectDocsError> {
            let error: GeneratedCallError<ProjectError> = GeneratedCallError::InputClosed;
            Err(ProjectDocsError::Project(error.into()))
        }

        async fn create(&self, _: String, _: kea::VaultCreateKnowledgeRequest) -> Result<String, ProjectDocsError> {
            panic!("vault lookup must precede create")
        }

        async fn update(&self, _: String, _: kea::VaultUpdateKnowledgeRequest) -> Result<(), ProjectDocsError> {
            panic!("vault lookup must precede update")
        }
    }

    let (_directory, mut actor) = setup().await;
    prepare_filing(&actor, false).await;
    actor.project_docs = Some(std::sync::Arc::new(FailedVaultLookup));
    let error = actor
        .write_document(
            filing_request("first", None, None),
            filing_origin(StageFiling::InProjectDocs),
        )
        .await
        .unwrap_err();

    assert_eq!(error.rpc_code(), "project_vault_lookup_failed");
    assert!(matches!(
        error,
        DocumentsError::ProjectWriteFailed {
            version: 1,
            source: ProjectDocsError::Project(ProjectError::ChannelSend),
        }
    ));
    let conn = connection(&actor).await;
    let mut rows = conn
        .query("SELECT current_version, latest_write_outcome FROM ticket_documents", ())
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<i64>(0).unwrap(), 1);
    assert_eq!(row.get::<String>(1).unwrap(), "failed");
}

#[tokio::test]
async fn filing_rejects_missing_unavailable_unknown_and_disabled_slots() {
    use crate::documents::StageFiling;
    let (_directory, actor) = setup().await;
    let conn = connection(&actor).await;
    seed_ticket(&conn).await;
    let request = || filing_request("content", None, None);
    let origin = || filing_origin(StageFiling::WithTicket);
    assert!(matches!(
        actor.write_document(request(), origin()).await,
        Err(DocumentsError::NoSchemaSlots)
    ));
    conn.execute(
        "INSERT INTO ticket_bundle_pins (ticket_id, pin_state, pinned_at) VALUES ('ticket', 'unattached', 1)",
        (),
    )
    .await
    .unwrap();
    assert!(matches!(
        actor.write_document(request(), origin()).await,
        Err(DocumentsError::NoSchemaSlots)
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
        Err(DocumentsError::SchemaUnavailable)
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
    use crate::documents::forwarder::{StageResolver, attribute_filing};
    use crate::documents::messages::DocumentsRequestPayload;
    use crate::documents::{DocumentsError, StageFiling, UnresolvedSessionClass};
    use crate::ticket::{SessionStageResolution, TicketId};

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
        async fn resolve_stage(&self, session_id: DiscussSessionId) -> Result<SessionStageResolution, DocumentsError> {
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
                filing: StageFiling::InProjectDocs,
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
        assert_eq!(attribution.filing, StageFiling::InProjectDocs);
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
                filing: StageFiling::WithTicket,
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
}

#[tokio::test]
async fn revised_bundle_summary_uses_current_version_attribution() {
    use crate::documents::{StageFiling, messages::DocumentsResponse};

    let (_directory, actor) = setup().await;
    prepare_filing(&actor, false).await;
    let mut first_origin = filing_origin(StageFiling::WithTicket);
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

    let mut second_origin = filing_origin(StageFiling::InProjectDocs);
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
    assert_eq!(document.filing_location, StageFiling::WithTicket);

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
