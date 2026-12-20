//! Durable ticket archive artifacts and lifecycle.

mod artifact;
pub(crate) mod collaborator;
mod collect_chats;
mod collect_sources;
mod collect_stores;
mod index;
pub(super) mod pipeline;
mod purge;
mod reader;
mod registration;

#[cfg(test)]
pub(super) use tests::{PurgeTest, write_test_artifact};

use std::path::Path;

use aves::utils::database::connect_database;
use serde::{Deserialize, de::IntoDeserializer};

use crate::ticket::read_model::{StageReceipt, StageReceiptsStatus, TicketField, artifact_detail};
use crate::ticket::types::{
    ArchivedBuild, ArchivedChat, ArchivedChatEvent, ArchivedChatEventKind, ArchivedDocument, ArchivedDocumentVersion,
    ArchivedGalleryImage, ArchivedLogAvailability, ArchivedTicketDetail, ArchivedTicketRead, Ticket, TicketError,
};
use crate::utils::database::open_local_db;

const FINISHED_BUILD_IDS: &str = include_str!("../queries/archive_finished_build_ids.sql");
const FINISHED_BUILD_TICKETS: &str = include_str!("../queries/archive_finished_build_tickets.sql");
const STAGE_BY_CHILD: &str = include_str!("../queries/stage_by_child.sql");

impl From<index::IndexError> for TicketError {
    fn from(error: index::IndexError) -> Self {
        Self::archive_source(error)
    }
}

impl From<artifact::ArtifactError> for TicketError {
    fn from(error: artifact::ArtifactError) -> Self {
        Self::archive_source(error)
    }
}

/// Resolve the owner of a stage flow for preserved-source release checks.
pub(crate) async fn ticket_for_stage_flow(root: &Path, flow: &str) -> Result<Option<String>, TicketError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(STAGE_BY_CHILD, (flow,)).await?;
    match rows.next().await? {
        Some(row) => Ok(Some(row.get(0)?)),
        None => Ok(None),
    }
}

/// Returns all finished build identities; an unindexed run is not settled.
pub(crate) async fn finished_build_ids(
    root: &Path,
    ticket: &str,
) -> Result<Vec<(String, Option<i64>, String, String, Option<String>)>, TicketError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(FINISHED_BUILD_IDS, (ticket,)).await?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await? {
        result.push((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?));
    }
    Ok(result)
}

/// Identifies tickets whose finished builds need a staging settlement check.
pub(crate) async fn finished_build_tickets(root: &Path) -> Result<Vec<String>, TicketError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(FINISHED_BUILD_TICKETS, ()).await?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await? {
        result.push(row.get(0)?);
    }
    Ok(result)
}

/// Select the archive format by its durable index, not by a file probe.
pub(crate) async fn is_indexed(root: &Path, ticket_id: &str) -> Result<bool, TicketError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    Ok(index::get(&connection, ticket_id).await?.is_some())
}

/// Build a collaborator export exclusively from the verified private artifact.
pub(super) async fn collaborator_export(
    root: &Path,
    ticket: &Ticket,
) -> Result<collaborator::CollaboratorArtifact, TicketError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let index = index::get(&connection, &ticket.id.0)
        .await?
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    let root = root.to_path_buf();
    let ticket_id = ticket.id.0.clone();
    let project_id = ticket.project_id.0.clone();
    tokio::task::spawn_blocking(move || collaborator::build(&root, &ticket_id, &project_id, &index))
        .await
        .map_err(TicketError::archive_source)?
        .map_err(TicketError::archive_source)
}

/// Read the index first; an indexed but unreadable artifact is never a legacy archive.
pub(super) async fn read_archived(
    root: &Path,
    ticket: Ticket,
    project_name: String,
) -> Result<ArchivedTicketRead, TicketError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let index = index::get(&connection, &ticket.id.0).await?;
    let index = index.ok_or(TicketError::ArchiveArtifactUnavailable)?;
    let root = root.to_path_buf();
    let ticket_id = ticket.id.0.clone();
    let project_id = ticket.project_id.0.clone();
    let artifact = tokio::task::spawn_blocking(move || reader::read(&root, &ticket_id, &project_id, &index))
        .await
        .map_err(TicketError::archive_source)??;
    project(artifact, ticket, project_name).map(|detail| ArchivedTicketRead::Artifact(Box::new(detail)))
}

fn project(
    a: artifact::PrivateArtifact,
    mut ticket: Ticket,
    project_name: String,
) -> Result<ArchivedTicketDetail, TicketError> {
    ticket.title = a.ticket.title;
    ticket.current_stage = a.ticket.current_stage;
    ticket.state = serde_json::from_str(&a.ticket.final_state).map_err(TicketError::archive_source)?;
    let fields: Vec<_> = a
        .fields
        .into_iter()
        .map(|row| crate::ticket::types::ArchivedField {
            name: row.name,
            schema: row.schema,
            value: row.value,
        })
        .collect();
    let canvas_fields = fields
        .iter()
        .map(|field| TicketField {
            name: field.name.clone(),
            schema: field.schema.clone(),
            value: field.value.clone(),
        })
        .collect();
    let shapes: Vec<_> = a
        .shapes
        .into_iter()
        .map(|row| crate::ticket::types::ArchivedShape {
            revision: row.revision,
            created_at: row.created_at,
            shape: row.shape,
        })
        .collect();
    let shape = shapes
        .iter()
        .max_by_key(|shape| shape.revision)
        .map(|shape| shape.shape.clone());
    let mut detail = artifact_detail(ticket, project_name, canvas_fields, shape);
    let provenance: Vec<crate::ticket::types::ArchivedProvenance> = a
        .provenance
        .into_iter()
        .map(|row| crate::ticket::types::ArchivedProvenance {
            stage: row.stage,
            takeoff_branch: row.takeoff_branch,
            takeoff_commit: row.takeoff_commit,
            branch_override: row.branch_override,
            landing_destination_override: row.landing_destination_override,
            merge_back_destination: row.merge_back_destination,
            merge_back_outcome: row.merge_back_outcome,
            returned_commit: row.returned_commit,
        })
        .collect();
    let receipts: Vec<crate::ticket::types::ArchivedReceipt> = a
        .receipts
        .into_iter()
        .map(|row| crate::ticket::types::ArchivedReceipt {
            stage: row.stage,
            provider: row.provider,
            destination: row.destination,
            outcome: row.outcome,
            items: row.items,
        })
        .collect();
    for stage in detail.stages.iter_mut().flatten() {
        if let Some(facts) = provenance
            .iter()
            .find(|facts| facts.stage == stage.stage_number)
        {
            stage.known_base_commit = facts.takeoff_commit.clone();
            stage.merge_back_destination = facts.merge_back_destination.clone();
            stage.merge_back_returned_commit = facts.returned_commit.clone();
        }
        let mut operations = Vec::new();
        for receipt in receipts
            .iter()
            .filter(|receipt| receipt.stage == stage.stage_number)
        {
            operations.push(StageReceipt {
                provider: receipt.provider.clone(),
                destination: receipt.destination.clone(),
                status: Deserialize::deserialize(receipt.outcome.as_str().into_deserializer())
                    .map_err(|error: serde::de::value::Error| TicketError::archive_source(error))?,
                items: receipt
                    .items
                    .iter()
                    .map(|item| serde_json::from_str(item).map_err(TicketError::archive_source))
                    .collect::<Result<_, _>>()?,
            });
        }
        stage.receipts.status = StageReceiptsStatus::Available;
        stage.receipts.operations = operations;
    }
    let builds = a
        .builds
        .into_iter()
        .map(|build| ArchivedBuild {
            id: build.id,
            stage: build.stage,
            name: build.name,
            outcome: build.outcome,
            exit_code: build.exit_code,
            started_at: build.started_at,
            finished_at: build.finished_at,
            logs: build.logs.map(|logs| match logs {
                artifact::Availability::Present(logs) => ArchivedLogAvailability::Present {
                    stdout: logs.stdout,
                    stderr: logs.stderr,
                },
                artifact::Availability::Absent { reason } => ArchivedLogAvailability::Absent { reason },
            }),
        })
        .collect();
    let documents = a
        .documents
        .into_iter()
        .map(|document| ArchivedDocument {
            id: document.id,
            title: document.title,
            versions: document
                .versions
                .into_iter()
                .map(|version| ArchivedDocumentVersion {
                    version: version.version,
                    content: version.content,
                    created_at: version.created_at,
                })
                .collect(),
        })
        .collect();
    let gallery = a
        .gallery
        .into_iter()
        .map(|image| ArchivedGalleryImage {
            id: image.id,
            label: image.label,
            caption: image.caption,
            image: image.image,
        })
        .collect();
    let chats = a
        .chats
        .into_iter()
        .map(|chat| ArchivedChat {
            id: chat.id,
            parent_id: chat.parent_id,
            recovery: chat.recovery,
            provider: chat.provider,
            session_metadata: chat.session_metadata,
            messages: chat
                .messages
                .into_iter()
                .map(|event| ArchivedChatEvent {
                    kind: match event.kind {
                        artifact::ChatEventKind::Message => ArchivedChatEventKind::Message,
                        artifact::ChatEventKind::ToolActivity => ArchivedChatEventKind::ToolActivity,
                        artifact::ChatEventKind::Question => ArchivedChatEventKind::Question,
                        artifact::ChatEventKind::Permission => ArchivedChatEventKind::Permission,
                        artifact::ChatEventKind::ElicitationAnswer => ArchivedChatEventKind::ElicitationAnswer,
                    },
                    position: event.position,
                    timestamp: event.timestamp,
                    content: event.content,
                    attachments: event.attachments,
                })
                .collect(),
        })
        .collect();
    Ok(ArchivedTicketDetail {
        detail,
        fields,
        shapes,
        reopen_history: a
            .reopen_history
            .into_iter()
            .map(|row| crate::ticket::types::ArchivedReopen {
                stage: row.stage,
                reason: row.reason,
                created_at: row.created_at,
            })
            .collect(),
        provenance,
        receipts,
        tasks: a
            .tasks
            .into_iter()
            .map(|row| crate::ticket::types::ArchivedTask {
                id: row.id,
                stage: row.stage,
                title: row.title,
                fields: row.fields,
                progress: row.progress,
                dependencies: row.dependencies,
                created_at: row.created_at,
                updated_at: row.updated_at,
            })
            .collect(),
        stage_plans: a
            .stage_plans
            .into_iter()
            .map(|row| crate::ticket::types::ArchivedStagePlan {
                stage: row.stage,
                plan: row.plan,
            })
            .collect(),
        reviews: a
            .reviews
            .into_iter()
            .map(|row| crate::ticket::types::ArchivedReview {
                id: row.id,
                stage: row.stage,
                request: row.request,
                result: row.result,
                findings: row.findings,
                attempts: row.attempts,
                created_at: row.created_at,
                finalized_at: row.finalized_at,
            })
            .collect(),
        builds,
        documents,
        gallery,
        chats,
    })
}

#[cfg(test)]
mod tests {
    use super::{artifact, project, purge};
    use crate::ticket::types::TicketError;
    use std::path::Path;

    pub(in crate::ticket) struct PurgeTest;

    impl PurgeTest {
        pub(in crate::ticket) async fn sessions(
            root: &Path,
            ticket: &crate::ticket::TicketId,
        ) -> Result<bool, TicketError> {
            purge::purge_sessions(root, None, ticket, "project-1").await
        }
        pub(in crate::ticket) async fn data(root: &Path, ticket: &crate::ticket::TicketId) -> Result<(), TicketError> {
            purge::purge_ticket_data(root, ticket, "project-1").await
        }
        pub(in crate::ticket) async fn stores(
            root: &Path,
            ticket: &crate::ticket::TicketId,
        ) -> Result<(), TicketError> {
            for step in [
                purge::StoreStep::Reviews,
                purge::StoreStep::Tasks,
                purge::StoreStep::Documents,
            ] {
                purge::purge_store(root, ticket, "project-1", step).await?;
            }
            Ok(())
        }
        pub(in crate::ticket) async fn store(
            root: &Path,
            ticket: &crate::ticket::TicketId,
            number: usize,
        ) -> Result<(), TicketError> {
            let step = [
                purge::StoreStep::Reviews,
                purge::StoreStep::Tasks,
                purge::StoreStep::Documents,
            ][number];
            purge::purge_store(root, ticket, "project-1", step).await
        }
        pub(in crate::ticket) async fn builds(
            root: &Path,
            context: &aves::bus::BusRpcContext,
            ticket: &crate::ticket::TicketId,
        ) -> Result<(), TicketError> {
            purge::purge_builds(root, context, ticket, "project-1").await
        }
        pub(in crate::ticket) async fn staging(
            root: &Path,
            service: &dyn crate::project::ProjectSudoService,
            ticket: &crate::ticket::TicketId,
        ) -> Result<(), TicketError> {
            purge::purge_staging(root, service, ticket, "project-1").await
        }
        pub(in crate::ticket) async fn clear(root: &Path, ticket: &crate::ticket::TicketId) -> Result<(), TicketError> {
            purge::clear_destructive_failure(root, ticket, "project-1").await
        }
    }

    pub(in crate::ticket) fn write_test_artifact(root: &Path) -> (String, String) {
        let artifact = artifact::PrivateArtifact {
            ticket: artifact::TicketRow {
                id: "ticket-1".into(),
                project_id: "project-1".into(),
                title: "Frozen".into(),
                final_state: "\"active\"".into(),
                current_stage: 1,
            },
            fields: vec![artifact::FieldRow {
                name: "issue".into(),
                schema: serde_json::json!({}),
                value: serde_json::json!("archived"),
            }],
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
        };
        let location = artifact::adopt_or_write(root, &artifact).unwrap();
        (
            location
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            location.digest,
        )
    }

    use crate::ticket::types::ArchivedLogAvailability;

    fn receipt_projection_error(outcome: &str, items: Vec<String>) -> TicketError {
        let ticket = serde_json::from_value(serde_json::json!({
            "id": "ticket-1", "projectId": "project-1", "title": "old",
            "state": "active", "currentStage": 1, "entries": [{
                "stageNumber": 1,
                "definition": {"stage": {"stage": {"child": {"referenced": {
                    "flow_id": "00000000-0000-0000-0000-000000000001"
                }}, "gate": "userOpen"}}},
                "status": "upcoming", "childFlowId": null, "executionId": null, "sessionId": null
            }]
        }))
        .unwrap();
        let archive = artifact::PrivateArtifact {
            ticket: artifact::TicketRow {
                id: "ticket-1".into(),
                project_id: "project-1".into(),
                title: "frozen".into(),
                final_state: "\"active\"".into(),
                current_stage: 1,
            },
            fields: vec![],
            shapes: vec![],
            reopen_history: vec![],
            provenance: vec![],
            receipts: vec![artifact::ReceiptRow {
                stage: 1,
                provider: "provider".into(),
                destination: "destination".into(),
                outcome: outcome.into(),
                items,
            }],
            tasks: vec![],
            stage_plans: vec![],
            reviews: vec![],
            builds: vec![],
            documents: vec![],
            gallery: vec![],
            chats: vec![],
            patches: vec![],
            accepted_tree: None,
        };
        project(archive, ticket, "Project".into()).unwrap_err()
    }

    #[test]
    fn invalid_receipt_outcome_preserves_deserializer_source() {
        use std::error::Error;

        let error = receipt_projection_error("invalid", vec![]);
        assert!(error.source().unwrap().is::<serde::de::value::Error>());
        assert_eq!(error.rpc_code(), "archive_artifact_unavailable");
    }

    #[test]
    fn invalid_receipt_item_preserves_json_source() {
        use std::error::Error;

        let error = receipt_projection_error("succeeded", vec!["{".into()]);
        assert!(error.source().unwrap().is::<serde_json::Error>());
        assert_eq!(error.rpc_code(), "archive_artifact_unavailable");
    }

    #[tokio::test]
    async fn archive_failures_preserve_distinct_sources() {
        use std::error::Error;

        let root = tempfile::tempdir().unwrap();
        let database = crate::utils::database::open_local_db(root.path())
            .await
            .unwrap();
        let connection = aves::utils::database::connect_database(&database)
            .await
            .unwrap();
        let database_error = connection
            .query("SELECT * FROM missing_archive_test_table", ())
            .await
            .err()
            .unwrap();
        let index_error: TicketError = super::index::IndexError::Database(database_error).into();
        let json_error = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        let artifact_error: TicketError = artifact::ArtifactError::Json(json_error).into();
        assert!(
            index_error
                .source()
                .unwrap()
                .is::<super::index::IndexError>()
        );
        assert!(matches!(
            index_error
                .source()
                .unwrap()
                .downcast_ref::<super::index::IndexError>(),
            Some(super::index::IndexError::Database(_))
        ));
        assert!(
            artifact_error
                .source()
                .unwrap()
                .is::<artifact::ArtifactError>()
        );
        assert!(
            artifact_error
                .source()
                .unwrap()
                .source()
                .unwrap()
                .is::<serde_json::Error>()
        );
        assert_eq!(index_error.rpc_code(), "archive_artifact_unavailable");
        assert_eq!(artifact_error.rpc_code(), "archive_artifact_unavailable");
    }

    #[test]
    fn projection_keeps_binary_sections_without_an_execution_record() {
        let ticket = serde_json::from_value(serde_json::json!({
            "id": "ticket-1", "projectId": "project-1", "title": "old",
            "state": "active", "currentStage": 1, "entries": []
        }))
        .unwrap();
        let archive = artifact::PrivateArtifact {
            ticket: artifact::TicketRow {
                id: "ticket-1".into(),
                project_id: "project-1".into(),
                title: "frozen".into(),
                final_state: "\"active\"".into(),
                current_stage: 1,
            },
            fields: vec![artifact::FieldRow {
                name: "issue".into(),
                schema: serde_json::json!({}),
                value: serde_json::json!("value"),
            }],
            shapes: vec![artifact::ShapeRow {
                revision: 2,
                created_at: Some(3),
                shape: serde_json::json!({"entries": []}),
            }],
            reopen_history: vec![artifact::ReopenRow {
                stage: 1,
                reason: "reason".into(),
                created_at: Some(4),
            }],
            provenance: vec![artifact::ProvenanceRow {
                stage: 1,
                takeoff_branch: Some("branch".into()),
                takeoff_commit: Some("base".into()),
                branch_override: None,
                landing_destination_override: None,
                merge_back_destination: None,
                merge_back_outcome: None,
                returned_commit: None,
            }],
            receipts: vec![artifact::ReceiptRow {
                stage: 1,
                provider: "provider".into(),
                destination: "destination".into(),
                outcome: "passed".into(),
                items: vec!["item".into()],
            }],
            tasks: vec![artifact::TaskRow {
                id: "task".into(),
                stage: Some(1),
                title: "title".into(),
                fields: serde_json::json!({"key": 1}),
                progress: "done".into(),
                dependencies: vec!["other".into()],
                created_at: 5,
                updated_at: 6,
            }],
            stage_plans: vec![artifact::StagePlanRow {
                stage: 1,
                plan: serde_json::json!({"mode": "dynamic"}),
            }],
            reviews: vec![artifact::ReviewRow {
                id: "review".into(),
                stage: Some(1),
                request: "request".into(),
                result: "pass".into(),
                findings: serde_json::json!([1]),
                attempts: serde_json::json!([2]),
                created_at: 7,
                finalized_at: Some(8),
            }],
            builds: vec![artifact::BuildRow {
                id: "build".into(),
                stage: None,
                name: "check".into(),
                outcome: "ok".into(),
                exit_code: Some(0),
                started_at: 1,
                finished_at: 2,
                logs: Some(artifact::Availability::Present(artifact::BuildLogs {
                    stdout: Some(vec![0, 255]),
                    stderr: None,
                })),
            }],
            documents: vec![artifact::DocumentRow {
                id: "doc".into(),
                title: "doc".into(),
                versions: vec![artifact::DocumentVersionRow {
                    version: 1,
                    content: vec![1, 2],
                    created_at: 3,
                }],
            }],
            gallery: vec![artifact::GalleryRow {
                id: "image".into(),
                label: "label".into(),
                caption: "caption".into(),
                image: vec![3, 4],
            }],
            chats: vec![artifact::ChatRow {
                id: "chat".into(),
                parent_id: None,
                recovery: false,
                provider: "provider".into(),
                session_metadata: serde_json::json!({}),
                messages: vec![artifact::ChatEventRow {
                    kind: artifact::ChatEventKind::Message,
                    position: 0,
                    timestamp: None,
                    content: serde_json::json!({}),
                    attachments: vec![vec![5, 6]],
                }],
            }],
            patches: vec![],
            accepted_tree: None,
        };
        let result = project(archive, ticket, "Project".into()).unwrap();
        assert_eq!(result.detail.view.ticket.title, "frozen");
        assert_eq!(result.fields[0].value, "value");
        assert_eq!(result.shapes[0].revision, 2);
        assert_eq!(result.reopen_history[0].reason, "reason");
        assert_eq!(result.provenance[0].takeoff_commit.as_deref(), Some("base"));
        assert_eq!(result.receipts[0].items, ["item"]);
        assert_eq!(result.tasks[0].fields, serde_json::json!({"key": 1}));
        assert_eq!(result.stage_plans[0].plan, serde_json::json!({"mode": "dynamic"}));
        assert_eq!(result.reviews[0].attempts, serde_json::json!([2]));
        assert!(
            matches!(&result.builds[0].logs, Some(ArchivedLogAvailability::Present { stdout: Some(bytes), .. }) if bytes == &[0, 255])
        );
        assert_eq!(result.documents[0].versions[0].content, [1, 2]);
        assert_eq!(result.gallery[0].image, [3, 4]);
        assert_eq!(result.chats[0].messages[0].attachments[0], [5, 6]);
    }
}
