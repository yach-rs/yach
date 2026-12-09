//! Ticket-owned store collection.

use arrow::array::{Array, StringArray};
use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use std::fs::File;
use std::future::Future;
use std::path::Path;

use crate::documents::{
    DocumentId, DocumentSnapshot, DocumentsSudoService, GetTicketBundleInput, GetTicketDocumentInput,
    OpenTicketGalleryImageInput, ReadTicketDocumentVersionsInput, TicketBundle, TicketDocument,
    dispatch_get_ticket_bundle, dispatch_get_ticket_document, dispatch_read_ticket_document_versions,
};
use crate::publishing::{ListOutcomesInput, dispatch_list_outcomes};
use crate::reviews::{ListReviewsInput, ReadReviewInput, dispatch_list_reviews, dispatch_read_review};
use crate::tasks::{ListStageTasksInput, dispatch_list_stage_tasks, read_ticket_stage_plans};
use crate::ticket::Ticket;
use crate::utils::database::open_local_db;

use super::artifact::{
    BuildRow, DocumentRow, DocumentVersionRow, FieldRow, GalleryRow, PrivateArtifact, ProvenanceRow, ReceiptRow,
    ReopenRow, ReviewRow, ShapeRow, StagePlanRow, TaskRow, TicketRow,
};

const VALUES: &str = include_str!("../queries/archive_collect_values.sql");
const PROVENANCE: &str = include_str!("../queries/archive_collect_provenance.sql");
const REOPEN: &str = include_str!("../queries/archive_collect_reopen.sql");
const SHAPES: &str = include_str!("../queries/archive_collect_shapes.sql");
const BUILDS: &str = include_str!("../queries/archive_collect_builds.sql");

/// Reads independent stores; returned names identify unavailable sources only in memory.
pub(super) async fn collect(
    root: &Path,
    context: &BusRpcContext,
    documents: Option<&dyn DocumentsSudoService>,
    ticket: &Ticket,
    artifact: &mut PrivateArtifact,
) -> Vec<&'static str> {
    let mut unavailable = Vec::new();
    if let Ok(state) = serde_json::to_string(&ticket.state) {
        artifact.ticket = TicketRow {
            id: ticket.id.0.clone(),
            project_id: ticket.project_id.0.clone(),
            title: ticket.title.clone(),
            final_state: state,
            current_stage: ticket.current_stage,
        };
    } else {
        unavailable.push("ticket");
    }
    if let Some(fields) = fields(root, ticket).await {
        artifact.fields = fields;
    } else {
        unavailable.push("fields");
    }
    if let Some(rows) = provenance(root, ticket).await {
        artifact.provenance = rows;
    } else {
        unavailable.push("provenance");
    }
    if let Some(rows) = reopen(root, ticket).await {
        artifact.reopen_history = rows;
    } else {
        unavailable.push("reopen");
    }
    if let Some(rows) = shapes(root, ticket).await {
        artifact.shapes = rows;
    } else {
        unavailable.push("shapes");
    }
    if let Some(rows) = builds(root, ticket).await {
        artifact.builds = rows;
    } else {
        unavailable.push("builds");
    }
    if !collect_tasks(context, ticket, artifact).await.is_empty() {
        unavailable.push("tasks");
    }
    if let Some(plans) = plans(root, ticket).await {
        artifact.stage_plans = plans;
    } else {
        unavailable.push("stage_plans");
    }
    if let Some(reviews) = reviews(context, ticket).await {
        artifact.reviews = reviews;
    } else {
        unavailable.push("reviews");
    }
    record_workbook_failure(&mut unavailable, workbook(context, documents, ticket, artifact).await);
    if let Some(receipts) = receipts(context, ticket).await {
        artifact.receipts = receipts;
    } else {
        unavailable.push("receipts");
    }
    unavailable
}

fn record_workbook_failure(unavailable: &mut Vec<&'static str>, failed: bool) {
    if failed {
        unavailable.push("workbook");
    }
}

async fn shapes(root: &Path, ticket: &Ticket) -> Option<Vec<ShapeRow>> {
    let db = open_local_db(root).await.ok()?;
    let conn = connect_database(&db).await.ok()?;
    let mut rows = conn.query(SHAPES, (ticket.id.0.as_str(),)).await.ok()?;
    let mut paths = Vec::new();
    while let Some(row) = rows.next().await.ok()? {
        paths.push((row.get::<i64>(0).ok()?, row.get::<String>(1).ok()?));
    }
    drop(rows);
    if paths.is_empty() {
        return Some(Vec::new());
    }
    let directory = std::fs::canonicalize(root.join("ticket_shapes")).ok()?;
    let mut result = Vec::new();
    for (revision, path) in paths {
        let path = std::fs::canonicalize(path).ok()?;
        if path.parent() != Some(directory.as_path()) {
            return None;
        }
        let reader = ParquetRecordBatchReaderBuilder::try_new(File::open(path).ok()?)
            .ok()?
            .build()
            .ok()?;
        let mut shape = None;
        for batch in reader {
            let batch = batch.ok()?;
            if batch.num_columns() != 1 || batch.schema().field(0).name() != "shape" {
                return None;
            }
            let column = batch.column(0).as_any().downcast_ref::<StringArray>()?;
            for index in 0..column.len() {
                if column.is_null(index) || shape.is_some() {
                    return None;
                }
                shape = Some(serde_json::from_str(column.value(index)).ok()?);
            }
        }
        result.push(ShapeRow {
            revision,
            created_at: None,
            shape: shape?,
        });
    }
    Some(result)
}

async fn builds(root: &Path, ticket: &Ticket) -> Option<Vec<BuildRow>> {
    let db = open_local_db(root).await.ok()?;
    let conn = connect_database(&db).await.ok()?;
    let mut rows = conn.query(BUILDS, (ticket.id.0.as_str(),)).await.ok()?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await.ok()? {
        let exit_code = row
            .get::<Option<i64>>(4)
            .ok()?
            .map(i32::try_from)
            .transpose()
            .ok()?;
        let stage = row
            .get::<Option<i64>>(1)
            .ok()?
            .map(u32::try_from)
            .transpose()
            .ok()?;
        result.push(BuildRow {
            id: row.get(0).ok()?,
            stage,
            name: row.get(2).ok()?,
            outcome: row.get(3).ok()?,
            exit_code,
            started_at: row.get(5).ok()?,
            finished_at: row.get(6).ok()?,
            logs: None,
        });
    }
    Some(result)
}

async fn fields(root: &Path, ticket: &Ticket) -> Option<Vec<FieldRow>> {
    let db = open_local_db(root).await.ok()?;
    let conn = connect_database(&db).await.ok()?;
    let mut rows = conn.query(VALUES, (ticket.id.0.as_str(),)).await.ok()?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await.ok()? {
        result.push(FieldRow {
            name: row.get(0).ok()?,
            schema: serde_json::from_str(&row.get::<String>(1).ok()?).ok()?,
            value: serde_json::from_str(&row.get::<String>(2).ok()?).ok()?,
        });
    }
    Some(result)
}

async fn provenance(root: &Path, ticket: &Ticket) -> Option<Vec<ProvenanceRow>> {
    let db = open_local_db(root).await.ok()?;
    let conn = connect_database(&db).await.ok()?;
    let mut rows = conn.query(PROVENANCE, (ticket.id.0.as_str(),)).await.ok()?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await.ok()? {
        let branch: Option<String> = row.get(1).ok()?;
        let overridden: Option<i64> = row.get(3).ok()?;
        result.push(ProvenanceRow {
            stage: u32::try_from(row.get::<i64>(0).ok()?).ok()?,
            branch_override: (overridden == Some(1)).then(|| branch.clone()).flatten(),
            takeoff_branch: branch,
            takeoff_commit: row.get(2).ok()?,
            landing_destination_override: row.get(4).ok()?,
            merge_back_destination: row.get(5).ok()?,
            merge_back_outcome: row.get(6).ok()?,
            returned_commit: row.get(7).ok()?,
        });
    }
    Some(result)
}

async fn reopen(root: &Path, ticket: &Ticket) -> Option<Vec<ReopenRow>> {
    let db = open_local_db(root).await.ok()?;
    let conn = connect_database(&db).await.ok()?;
    let mut rows = conn.query(REOPEN, (ticket.id.0.as_str(),)).await.ok()?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await.ok()? {
        result.push(ReopenRow {
            stage: u32::try_from(row.get::<i64>(0).ok()?).ok()?,
            reason: row.get(1).ok()?,
            created_at: None,
        });
    }
    Some(result)
}

async fn plans(root: &Path, ticket: &Ticket) -> Option<Vec<StagePlanRow>> {
    let db = open_local_db(root).await.ok()?;
    let connection = connect_database(&db).await.ok()?;
    Some(
        read_ticket_stage_plans(&connection, &ticket.id)
            .await
            .ok()?
            .into_iter()
            .map(|(stage, plan)| StagePlanRow { stage, plan })
            .collect(),
    )
}

async fn reviews(context: &BusRpcContext, ticket: &Ticket) -> Option<Vec<ReviewRow>> {
    let summaries = dispatch_list_reviews(
        context,
        ListReviewsInput {
            ticket_id: ticket.id.clone(),
        },
    )
    .await
    .ok()?
    .reviews;
    let mut rows = Vec::new();
    for summary in summaries {
        let detail = dispatch_read_review(context, ReadReviewInput { review_id: summary.id })
            .await
            .ok()?
            .detail;
        let result = serde_json::to_value(detail.result)
            .ok()?
            .as_str()?
            .to_owned();
        rows.push(ReviewRow {
            id: detail.id.0.to_string(),
            stage: detail.stage_number,
            request: detail.request,
            result,
            findings: serde_json::to_value(detail.findings).ok()?,
            attempts: serde_json::Value::Array(Vec::new()),
            created_at: detail.requested_at,
            finalized_at: detail.finalized_at,
        });
    }
    Some(rows)
}

async fn workbook(
    context: &BusRpcContext,
    service: Option<&dyn DocumentsSudoService>,
    ticket: &Ticket,
    artifact: &mut PrivateArtifact,
) -> bool {
    let Ok(output) = dispatch_get_ticket_bundle(
        context,
        GetTicketBundleInput {
            ticket_id: ticket.id.clone(),
        },
    )
    .await
    else {
        return true;
    };
    let id = ticket.id.clone();
    workbook_items(
        output.bundle,
        artifact,
        |document_id| {
            let ticket_id = id.clone();
            async move {
                dispatch_get_ticket_document(context, GetTicketDocumentInput { ticket_id, document_id })
                    .await
                    .ok()
                    .map(|output| output.document)
            }
        },
        |document_id, version| {
            let ticket_id = id.clone();
            async move {
                dispatch_read_ticket_document_versions(
                    context,
                    ReadTicketDocumentVersionsInput {
                        ticket_id,
                        document_id,
                        version,
                        compare_with: None,
                    },
                )
                .await
                .ok()
                .map(|output| output.version)
            }
        },
        |image_id| {
            let ticket_id = id.clone();
            async move {
                service?
                    .open_ticket_gallery_image(OpenTicketGalleryImageInput { ticket_id, image_id })
                    .await
                    .ok()
                    .map(|output| output.png)
            }
        },
    )
    .await
}

async fn workbook_items<D, V, G, DF, VF, GF>(
    bundle: TicketBundle,
    artifact: &mut PrivateArtifact,
    document: D,
    version: V,
    image_bytes: G,
) -> bool
where
    D: Fn(DocumentId) -> DF,
    V: Fn(DocumentId, i64) -> VF,
    G: Fn(uuid::Uuid) -> GF,
    DF: Future<Output = Option<TicketDocument>>,
    VF: Future<Output = Option<DocumentSnapshot>>,
    GF: Future<Output = Option<Vec<u8>>>,
{
    let mut unavailable = false;
    let summaries = bundle
        .slots
        .into_iter()
        .flat_map(|slot| slot.documents)
        .chain(bundle.other);
    for summary in summaries {
        let id = summary.document_id;
        let Some(metadata) = document(id).await else {
            unavailable = true;
            continue;
        };
        let mut versions = Vec::new();
        for metadata in metadata.versions {
            let Some(snapshot) = version(id, metadata.version).await else {
                unavailable = true;
                continue;
            };
            versions.push(DocumentVersionRow {
                version: snapshot.version,
                content: snapshot.content.into_bytes(),
                created_at: metadata.created_at,
            });
        }
        artifact.documents.push(DocumentRow {
            id: id.0.to_string(),
            title: summary.title,
            versions,
        });
    }
    for image in bundle.gallery {
        let Some(png) = image_bytes(image.id).await else {
            unavailable = true;
            continue;
        };
        artifact.gallery.push(GalleryRow {
            id: image.id.to_string(),
            label: image.label,
            caption: image.caption,
            image: png,
        });
    }
    unavailable
}

async fn receipts(context: &BusRpcContext, ticket: &Ticket) -> Option<Vec<ReceiptRow>> {
    let operations = dispatch_list_outcomes(
        context,
        ListOutcomesInput {
            ticket_id: ticket.id.clone(),
        },
    )
    .await
    .ok()?
    .operations;
    let mut rows = Vec::new();
    for entry in &ticket.entries {
        let Some(execution) = entry.execution_id else { continue };
        for operation in operations
            .iter()
            .filter(|operation| operation.flow_execution_id == execution)
        {
            let outcome = serde_json::to_value(operation.status)
                .ok()?
                .as_str()?
                .to_owned();
            let items = operation
                .result
                .as_ref()
                .map(|r| {
                    r.items
                        .iter()
                        .map(serde_json::to_string)
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()
                .ok()?
                .unwrap_or_default();
            rows.push(ReceiptRow {
                stage: entry.stage_number,
                provider: operation.provider.clone(),
                destination: operation.destination.clone(),
                outcome,
                items,
            });
        }
    }
    Some(rows)
}

/// Collect each stage independently, leaving a failed stage untouched.
pub(super) async fn collect_tasks(
    context: &BusRpcContext,
    ticket: &Ticket,
    artifact: &mut PrivateArtifact,
) -> Vec<u32> {
    let mut unavailable = Vec::new();
    for entry in &ticket.entries {
        let stage = entry.stage_number;
        let result = dispatch_list_stage_tasks(
            context,
            ListStageTasksInput {
                ticket_id: ticket.id.clone(),
                stage_number: stage,
            },
        )
        .await;
        let Ok(output) = result else {
            unavailable.push(stage);
            continue;
        };
        let data = output.tasks;
        let mut tasks = Vec::with_capacity(data.tasks.len());
        let mut valid = true;
        for task in data.tasks {
            let Ok(fields) = serde_json::to_value(&task.payload) else {
                valid = false;
                break;
            };
            let Ok(progress) = serde_json::to_value(task.progress) else {
                valid = false;
                break;
            };
            let Some(progress) = progress.as_str() else {
                valid = false;
                break;
            };
            tasks.push(TaskRow {
                id: task.id.0.to_string(),
                stage: Some(stage),
                title: task.title,
                fields,
                progress: progress.to_owned(),
                dependencies: data
                    .dependencies
                    .iter()
                    .filter(|dependency| dependency.task_id == task.id)
                    .map(|dependency| dependency.depends_on.0.to_string())
                    .collect(),
                created_at: task.created_at,
                updated_at: task.updated_at,
            });
        }
        if !valid {
            unavailable.push(stage);
            continue;
        }
        artifact.tasks.extend(tasks);
    }
    unavailable
}

#[cfg(test)]
mod tests {
    use aves::bus::BusRpcContext;
    use aves::utils::database::connect_database;
    use serde_json::json;

    use super::{PrivateArtifact, Ticket, TicketRow, collect, record_workbook_failure, workbook_items};
    use crate::documents::{DocumentSnapshot, TicketBundle, TicketDocument};
    use crate::ticket::shape::write_shape;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    #[tokio::test]
    async fn collects_seeded_stores_despite_unavailable_bus() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        apply_all_migrations(root).await.unwrap();
        let db = open_local_db(root).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        for sql in [
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket-1', 'project-1', 'Ticket', '\"active\"', 1, '')",
            "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 1, '{}', '\"upcoming\"')",
            "INSERT INTO project_slot_definitions (project_id, name, schema_json) VALUES ('project-1', 'field', '{}')",
            "INSERT INTO ticket_values (ticket_id, name, value) VALUES ('ticket-1', 'field', '\"value\"')",
            "INSERT INTO ticket_takeoff_records (ticket_id, stage_number, branch, commit_oid, overridden) VALUES ('ticket-1', 1, 'branch', 'base', 1)",
            "INSERT INTO todo_stage_plans (ticket_id, stage_number, plan_id, mode, created_at) VALUES ('ticket-1', 1, 'plan-1', 'dynamic', 42)",
            "INSERT INTO ticket_build_runs (run_id, ticket_id, stage_number, machine_id, workspace_identity, build_work_item_id, build_name, state, exit_code, started_at, finished_at) VALUES ('build-1', 'ticket-1', 1, 'machine', 'workspace', 'build', 'check', 'succeeded', 0, 1, 2)",
        ] {
            conn.execute(sql, ()).await.unwrap();
        }
        let ticket: Ticket = serde_json::from_value(json!({
            "id": "ticket-1", "projectId": "project-1", "title": "Ticket",
            "state": "active", "currentStage": 1, "entries": []
        }))
        .unwrap();
        let shapes = root.join("ticket_shapes");
        std::fs::create_dir_all(&shapes).unwrap();
        let path = shapes.join("shape.parquet");
        write_shape(&path, &ticket).unwrap();
        conn.execute(
            "INSERT INTO ticket_shape_history (ticket_id, revision, shape_path) VALUES ('ticket-1', 1, ?1)",
            (path.to_string_lossy().into_owned(),),
        )
        .await
        .unwrap();
        let mut artifact = empty_artifact();
        let unavailable = collect(root, &BusRpcContext::unavailable(), None, &ticket, &mut artifact).await;
        assert!(unavailable.contains(&"workbook"));
        assert_eq!(artifact.fields[0].value, json!("value"));
        assert_eq!(artifact.shapes[0].revision, 1);
        assert_eq!(artifact.shapes[0].shape["title"], "Ticket");
        assert_eq!(artifact.provenance[0].branch_override.as_deref(), Some("branch"));
        assert_eq!(artifact.provenance[0].takeoff_commit.as_deref(), Some("base"));
        assert_eq!(artifact.builds[0].id, "build-1");
        assert_eq!(artifact.builds[0].exit_code, Some(0));
        assert_eq!(artifact.stage_plans[0].plan["plan_id"], "plan-1");
    }

    fn empty_artifact() -> PrivateArtifact {
        PrivateArtifact {
            ticket: TicketRow {
                id: String::new(),
                project_id: String::new(),
                title: String::new(),
                final_state: String::new(),
                current_stage: 0,
            },
            fields: vec![],
            shapes: vec![],
            reopen_history: vec![],
            provenance: vec![],
            receipts: vec![],
            tasks: vec![],
            stage_plans: vec![],
            reviews: vec![],
            builds: vec![],
            documents: vec![],
            gallery: vec![],
            chats: vec![],
            patches: vec![],
            accepted_tree: None,
        }
    }

    #[tokio::test]
    async fn workbook_keeps_readable_items_after_individual_failures() {
        let first = uuid::Uuid::from_u128(1);
        let second = uuid::Uuid::from_u128(2);
        let summary = |id| {
            json!({
                "documentId": id, "title": "document", "currentVersion": 2,
                "excerpt": "", "filerAgent": "agent", "filerProvider": "provider",
                "stageNumber": 1, "updatedAt": 1, "sizeEstimate": 1
            })
        };
        let image = |id| {
            json!({
                "id": id, "label": "image", "caption": "", "filerAgent": "agent",
                "filerProvider": "provider", "stageNumber": 1, "createdAt": 1
            })
        };
        let bundle: TicketBundle = serde_json::from_value(json!({
            "workbookId": null, "pinState": "pinned", "slots": [],
            "other": [summary(first), summary(second)], "estimatedTotal": 2,
            "hasGallery": true, "gallery": [image(first), image(second)]
        }))
        .unwrap();
        let mut artifact = empty_artifact();
        let failed = workbook_items(
            bundle,
            &mut artifact,
            |_| async {
                let versions = [1, 2].map(|version| {
                    json!({
                        "version": version, "title": "document", "filerAgent": "agent",
                        "filerProvider": "provider", "stageNumber": 1, "createdAt": version,
                        "sizeEstimate": 1
                    })
                });
                let document = TicketDocument {
                    content_type: kea::KnowledgeContentType::Markdown,
                    versions: serde_json::from_value(json!(versions)).unwrap(),
                };
                Some(document)
            },
            move |id, version| async move {
                if id.0 == first && version == 2 {
                    None
                } else {
                    Some(DocumentSnapshot {
                        version,
                        content: "readable".into(),
                    })
                }
            },
            move |id| async move { if id == first { None } else { Some(vec![1, 2, 3]) } },
        )
        .await;
        let mut unavailable = Vec::new();
        record_workbook_failure(&mut unavailable, failed);
        assert_eq!(unavailable, ["workbook"]);
        assert_eq!(artifact.documents.len(), 2);
        assert_eq!(artifact.documents[0].versions.len(), 1);
        assert_eq!(artifact.documents[1].versions.len(), 2);
        assert_eq!(artifact.documents[1].versions[1].content, b"readable");
        assert_eq!(artifact.gallery.len(), 1);
        assert_eq!(artifact.gallery[0].id, second.to_string());
        assert_eq!(artifact.gallery[0].image, [1, 2, 3]);
    }
}
