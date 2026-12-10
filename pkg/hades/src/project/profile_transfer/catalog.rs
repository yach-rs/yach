//! Imports of task and review schemas, task lists, and saved responses.

use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use serde::{Deserialize, Serialize};

use crate::reviews::{
    ListReviewSchemasInput, ReviewFinalizationMessage, ReviewSchema, SaveReviewSchemaInput,
    dispatch_list_review_schemas, dispatch_save_review_schema,
};
use crate::tasks::{
    ListTaskListsInput, ListTaskSchemasInput, SaveTaskListInput, SaveTaskSchemaInput, TaskList, TaskSchema,
    TaskSchemaId, dispatch_list_task_lists, dispatch_list_task_schemas, dispatch_save_task_list,
    dispatch_save_task_schema,
};
use crate::user::{
    CreateResponse, CreateSavedResponseInput, ListSavedResponsesInput, SavedResponse, dispatch_create_saved_response,
    dispatch_list_saved_responses,
};

use super::{
    DelegationPeer, ProfileImportEntry, ProfileImportFailure, ProfileImportKind, ProfileImportNote,
    ProfileImportOutcome, ProjectError, Reservation, complete, mapped_or_note, read_reservation, record_present,
    reserve,
};

#[derive(Deserialize, Serialize)]
struct TaskSchemasReply {
    schemas: Vec<TaskSchema>,
}

#[derive(Deserialize, Serialize)]
struct TaskListsReply {
    lists: Vec<TaskList>,
}

#[derive(Deserialize, Serialize)]
struct ReviewSchemasReply {
    schemas: Vec<ReviewSchema>,
}

#[derive(Deserialize, Serialize)]
struct SavedResponsesReply {
    responses: Vec<SavedResponse>,
}

pub(super) async fn import_saved_responses(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
    entries: &mut Vec<ProfileImportEntry>,
) {
    let remote = match transport {
        Some(transport) => transport
            .call_user::<_, SavedResponsesReply>(peer, "listSavedResponses", ListSavedResponsesInput {})
            .await
            .ok(),
        None => None,
    };
    let Some(remote) = remote else {
        entries.push(saved_response_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    if serde_json::to_vec(&remote).map_or(true, |bytes| bytes.len() > 1024 * 1024) {
        entries.push(saved_response_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        ));
        return;
    }
    let local = match dispatch_list_saved_responses(context, ListSavedResponsesInput {}).await {
        Ok(local) => local.responses,
        Err(_) => {
            entries.push(saved_response_result(
                None,
                ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                },
            ));
            return;
        }
    };
    for response in remote.responses {
        let source = response.id.to_string();
        let outcome = import_saved_response(context, root, &local, response).await;
        entries.push(saved_response_result(Some(source), outcome));
    }
}

fn saved_response_result(source_id: Option<String>, outcome: ProfileImportOutcome) -> ProfileImportEntry {
    ProfileImportEntry {
        kind: ProfileImportKind::SavedResponses,
        source_id,
        outcome,
    }
}

async fn import_saved_response(
    context: &BusRpcContext,
    root: &Path,
    local: &[SavedResponse],
    response: SavedResponse,
) -> ProfileImportOutcome {
    let source = response.id.to_string();
    let attempt = async {
        match read_reservation(root, "saved_response", &source).await? {
            Some(Reservation::AlreadyImported { .. }) => return Ok(ProfileImportOutcome::AlreadyPresent),
            Some(Reservation::PreviousAttemptInterrupted) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Some(Reservation::Reserved) => unreachable!(),
            None => {}
        }
        if local.iter().any(|item| item.id == response.id) {
            return record_present(root, "saved_response", &source).await;
        }
        match reserve(root, "saved_response", &source).await? {
            Reservation::AlreadyImported { .. } => return Ok(ProfileImportOutcome::AlreadyPresent),
            Reservation::PreviousAttemptInterrupted => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Reservation::Reserved => {}
        }
        let saved = match dispatch_create_saved_response(
            context,
            CreateSavedResponseInput {
                response: CreateResponse {
                    name: response.name,
                    message: response.message,
                    description: response.description,
                    source_session: None,
                },
            },
        )
        .await
        {
            Ok(saved) => saved.response,
            Err(_) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::SaveFailed,
                });
            }
        };
        if !complete(root, "saved_response", &source, &saved.id.to_string()).await? {
            return Ok(ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::SaveFailed,
            });
        }
        Ok::<_, ProjectError>(ProfileImportOutcome::Imported)
    }
    .await;
    attempt.unwrap_or(ProfileImportOutcome::Failed {
        reason: ProfileImportFailure::SaveFailed,
    })
}

pub(super) async fn import_review_schemas(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
    entries: &mut Vec<ProfileImportEntry>,
) {
    let remote = match transport {
        Some(transport) => transport
            .call_review::<_, ReviewSchemasReply>(peer, "listReviewSchemas", ListReviewSchemasInput {})
            .await
            .ok(),
        None => None,
    };
    let Some(remote) = remote else {
        entries.push(review_schema_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    if serde_json::to_vec(&remote).map_or(true, |bytes| bytes.len() > 1024 * 1024) {
        entries.push(review_schema_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        ));
        return;
    }
    let local = match dispatch_list_review_schemas(context, ListReviewSchemasInput {}).await {
        Ok(local) => local.schemas,
        Err(_) => {
            entries.push(review_schema_result(
                None,
                ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                },
            ));
            return;
        }
    };
    for schema in remote.schemas {
        let source = schema.id.0.to_string();
        let outcome = import_review_schema(context, root, &local, schema).await;
        entries.push(review_schema_result(Some(source), outcome));
    }
}

fn review_schema_result(source_id: Option<String>, outcome: ProfileImportOutcome) -> ProfileImportEntry {
    ProfileImportEntry {
        kind: ProfileImportKind::ReviewSchemas,
        source_id,
        outcome,
    }
}

async fn import_review_schema(
    context: &BusRpcContext,
    root: &Path,
    local: &[ReviewSchema],
    schema: ReviewSchema,
) -> ProfileImportOutcome {
    let source = schema.id.0.to_string();
    let attempt = async {
        match read_reservation(root, "review_schema", &source).await? {
            Some(Reservation::AlreadyImported { .. }) => return Ok(ProfileImportOutcome::AlreadyPresent),
            Some(Reservation::PreviousAttemptInterrupted) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Some(Reservation::Reserved) => unreachable!(),
            None => {}
        }
        if local.iter().any(|item| item.id == schema.id) {
            return record_present(root, "review_schema", &source).await;
        }
        let task_schema_id = match schema.task_schema_id {
            Some(id) => match read_reservation(root, "task_schema", &id.0.to_string()).await? {
                Some(Reservation::AlreadyImported { local_id }) => match uuid::Uuid::parse_str(&local_id) {
                    Ok(mapped) => Some(TaskSchemaId(mapped)),
                    Err(_) => {
                        return Ok(ProfileImportOutcome::Failed {
                            reason: ProfileImportFailure::ReadFailed,
                        });
                    }
                },
                Some(_) => {
                    return Ok(ProfileImportOutcome::Failed {
                        reason: ProfileImportFailure::PreviousAttemptInterrupted,
                    });
                }
                None => Some(id),
            },
            None => None,
        };
        let mut notes = Vec::new();
        let finalization_message = remap_finalization(root, schema.finalization_message, &mut notes).await?;
        match reserve(root, "review_schema", &source).await? {
            Reservation::AlreadyImported { .. } => return Ok(ProfileImportOutcome::AlreadyPresent),
            Reservation::PreviousAttemptInterrupted => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Reservation::Reserved => {}
        }
        let saved = match dispatch_save_review_schema(
            context,
            SaveReviewSchemaInput {
                id: None,
                name: schema.name,
                fields: schema.fields,
                task_schema_id,
                allow_parent: schema.allow_parent,
                finalization_message,
            },
        )
        .await
        {
            Ok(saved) => saved.schema,
            Err(_) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::SaveFailed,
                });
            }
        };
        if !complete(root, "review_schema", &source, &saved.id.0.to_string()).await? {
            return Ok(ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::SaveFailed,
            });
        }
        Ok::<_, ProjectError>(if notes.is_empty() {
            ProfileImportOutcome::Imported
        } else {
            ProfileImportOutcome::ImportedWithNotes { notes }
        })
    }
    .await;
    attempt.unwrap_or(ProfileImportOutcome::Failed {
        reason: ProfileImportFailure::SaveFailed,
    })
}

async fn remap_finalization(
    root: &Path,
    message: Option<ReviewFinalizationMessage>,
    notes: &mut Vec<ProfileImportNote>,
) -> Result<Option<ReviewFinalizationMessage>, ProjectError> {
    match message {
        Some(ReviewFinalizationMessage::Command(id)) => Ok(mapped_or_note(root, "saved_response", id, notes)
            .await?
            .map(ReviewFinalizationMessage::Command)),
        other => Ok(other),
    }
}

pub(super) async fn import_task_lists(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
    entries: &mut Vec<ProfileImportEntry>,
) {
    let remote = match transport {
        Some(transport) => transport
            .call_task::<_, TaskListsReply>(peer, "listTaskLists", ListTaskListsInput {})
            .await
            .ok(),
        None => None,
    };
    let Some(remote) = remote else {
        entries.push(task_list_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    if serde_json::to_vec(&remote).map_or(true, |bytes| bytes.len() > 1024 * 1024) {
        entries.push(task_list_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        ));
        return;
    }
    let local = match dispatch_list_task_lists(context, ListTaskListsInput {}).await {
        Ok(local) => local.lists,
        Err(_) => {
            entries.push(task_list_result(
                None,
                ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                },
            ));
            return;
        }
    };
    for list in remote.lists {
        let source = list.id.0.to_string();
        let outcome = import_task_list(context, root, &local, list).await;
        entries.push(task_list_result(Some(source), outcome));
    }
}

fn task_list_result(source_id: Option<String>, outcome: ProfileImportOutcome) -> ProfileImportEntry {
    ProfileImportEntry {
        kind: ProfileImportKind::TaskLists,
        source_id,
        outcome,
    }
}

async fn import_task_list(
    context: &BusRpcContext,
    root: &Path,
    local: &[TaskList],
    list: TaskList,
) -> ProfileImportOutcome {
    let source = list.id.0.to_string();
    let attempt = async {
        match read_reservation(root, "task_list", &source).await? {
            Some(Reservation::AlreadyImported { .. }) => return Ok(ProfileImportOutcome::AlreadyPresent),
            Some(Reservation::PreviousAttemptInterrupted) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Some(Reservation::Reserved) => unreachable!(),
            None => {}
        }
        if local.iter().any(|item| item.id == list.id) {
            return record_present(root, "task_list", &source).await;
        }
        let schema_id = match read_reservation(root, "task_schema", &list.schema_id.0.to_string()).await? {
            Some(Reservation::AlreadyImported { local_id }) => match uuid::Uuid::parse_str(&local_id) {
                Ok(id) => TaskSchemaId(id),
                Err(_) => {
                    return Ok(ProfileImportOutcome::Failed {
                        reason: ProfileImportFailure::ReadFailed,
                    });
                }
            },
            Some(_) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            None => list.schema_id,
        };
        match reserve(root, "task_list", &source).await? {
            Reservation::AlreadyImported { .. } => return Ok(ProfileImportOutcome::AlreadyPresent),
            Reservation::PreviousAttemptInterrupted => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Reservation::Reserved => {}
        }
        let saved = match dispatch_save_task_list(
            context,
            SaveTaskListInput {
                id: None,
                name: list.name,
                schema_id,
                entries: list.entries,
                dependencies: list.dependencies,
            },
        )
        .await
        {
            Ok(saved) => saved.list,
            Err(_) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::SaveFailed,
                });
            }
        };
        if !complete(root, "task_list", &source, &saved.id.0.to_string()).await? {
            return Ok(ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::SaveFailed,
            });
        }
        Ok::<_, ProjectError>(ProfileImportOutcome::Imported)
    }
    .await;
    attempt.unwrap_or(ProfileImportOutcome::Failed {
        reason: ProfileImportFailure::SaveFailed,
    })
}

pub(super) async fn import_task_schemas(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
    entries: &mut Vec<ProfileImportEntry>,
) {
    let remote = match transport {
        Some(transport) => transport
            .call_task::<_, TaskSchemasReply>(peer, "listTaskSchemas", ListTaskSchemasInput {})
            .await
            .ok(),
        None => None,
    };
    let Some(remote) = remote else {
        entries.push(task_schema_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    import_task_schemas_reply(remote, context, root, entries).await;
}

async fn import_task_schemas_reply(
    remote: TaskSchemasReply,
    context: &BusRpcContext,
    root: &Path,
    entries: &mut Vec<ProfileImportEntry>,
) {
    if serde_json::to_vec(&remote).map_or(true, |bytes| bytes.len() > 1024 * 1024) {
        entries.push(task_schema_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        ));
        return;
    }
    let local = match dispatch_list_task_schemas(context, ListTaskSchemasInput {}).await {
        Ok(local) => local.schemas,
        Err(_) => {
            entries.push(task_schema_result(
                None,
                ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                },
            ));
            return;
        }
    };
    for schema in remote.schemas {
        let source = schema.id.0.to_string();
        let outcome = import_task_schema(context, root, &local, schema).await;
        entries.push(task_schema_result(Some(source), outcome));
    }
}

fn task_schema_result(source_id: Option<String>, outcome: ProfileImportOutcome) -> ProfileImportEntry {
    ProfileImportEntry {
        kind: ProfileImportKind::TaskSchemas,
        source_id,
        outcome,
    }
}

async fn import_task_schema(
    context: &BusRpcContext,
    root: &Path,
    local: &[TaskSchema],
    schema: TaskSchema,
) -> ProfileImportOutcome {
    let source = schema.id.0.to_string();
    let attempt = async {
        match read_reservation(root, "task_schema", &source).await? {
            Some(Reservation::AlreadyImported { .. }) => return Ok(ProfileImportOutcome::AlreadyPresent),
            Some(Reservation::PreviousAttemptInterrupted) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Some(Reservation::Reserved) => unreachable!(),
            None => {}
        }
        if local.iter().any(|item| item.id == schema.id) {
            return record_present(root, "task_schema", &source).await;
        }
        match reserve(root, "task_schema", &source).await? {
            Reservation::AlreadyImported { .. } => return Ok(ProfileImportOutcome::AlreadyPresent),
            Reservation::PreviousAttemptInterrupted => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Reservation::Reserved => {}
        }
        let saved = match dispatch_save_task_schema(
            context,
            SaveTaskSchemaInput {
                id: None,
                name: schema.name,
                fields: schema.fields,
            },
        )
        .await
        {
            Ok(saved) => saved.schema,
            Err(_) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::SaveFailed,
                });
            }
        };
        if !complete(root, "task_schema", &source, &saved.id.0.to_string()).await? {
            return Ok(ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::SaveFailed,
            });
        }
        Ok::<_, ProjectError>(ProfileImportOutcome::Imported)
    }
    .await;
    attempt.unwrap_or(ProfileImportOutcome::Failed {
        reason: ProfileImportFailure::SaveFailed,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        ProfileImportFailure, ProfileImportOutcome, Reservation, import_saved_response, import_task_schemas,
        read_reservation, reserve,
    };
    use crate::utils::migrations::apply_all_migrations;

    #[tokio::test]
    async fn owner_save_is_not_repeated_for_existing_or_interrupted_entries() {
        use crate::user::{SavedResponse, UserDomain, UserRequest, UserRequestPayload, UserResponse};
        use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let (sender, mut bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("profile-test".into()));
        let calls = Arc::new(AtomicUsize::new(0));
        let recorded = calls.clone();
        let local_id = uuid::Uuid::from_u128(12);
        let worker = tokio::spawn(async move {
            while let Some(envelope) = bus.recv_request().await {
                assert_eq!(envelope.test_target(), std::any::TypeId::of::<UserDomain>());
                let request = envelope.test_downcast::<UserRequest>().ok().unwrap();
                let UserRequestPayload::CreateSavedResponse { response } = request.payload else {
                    panic!("unexpected owner request")
                };
                recorded.fetch_add(1, Ordering::SeqCst);
                assert!(response.source_session.is_none());
                request
                    .reply_to
                    .send(Ok(UserResponse::SavedResponseCreated {
                        response: SavedResponse {
                            id: local_id,
                            name: response.name,
                            message: response.message,
                            description: response.description,
                            source_session: None,
                            created_at: 1,
                            updated_at: 1,
                        },
                    }))
                    .unwrap();
            }
        });
        let make = |id| SavedResponse {
            id,
            name: "Response".into(),
            message: "Text".into(),
            description: None,
            source_session: None,
            created_at: 1,
            updated_at: 1,
        };
        let mut failures = Vec::new();
        import_task_schemas(
            iroh::SecretKey::generate().public().into(),
            None,
            &context,
            root.path(),
            &mut failures,
        )
        .await;
        assert!(matches!(
            &failures[0].outcome,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed
            }
        ));
        let source = uuid::Uuid::from_u128(11);
        assert!(matches!(
            import_saved_response(&context, root.path(), &[], make(source)).await,
            ProfileImportOutcome::Imported
        ));
        assert_eq!(
            read_reservation(root.path(), "saved_response", &source.to_string())
                .await
                .unwrap(),
            Some(Reservation::AlreadyImported {
                local_id: local_id.to_string()
            })
        );
        assert!(matches!(
            import_saved_response(&context, root.path(), &[], make(source)).await,
            ProfileImportOutcome::AlreadyPresent
        ));
        let existing = uuid::Uuid::from_u128(13);
        assert!(matches!(
            import_saved_response(&context, root.path(), &[make(existing)], make(existing)).await,
            ProfileImportOutcome::AlreadyPresent
        ));
        let interrupted = uuid::Uuid::from_u128(14);
        assert_eq!(
            reserve(root.path(), "saved_response", &interrupted.to_string())
                .await
                .unwrap(),
            Reservation::Reserved
        );
        assert!(matches!(
            import_saved_response(&context, root.path(), &[], make(interrupted)).await,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::PreviousAttemptInterrupted
            }
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        worker.abort();
    }

    #[tokio::test]
    async fn oversized_schema_kind_fails_before_local_reads_or_saves() {
        use super::{ProfileImportKind, TaskSchemasReply, import_task_schemas_reply};
        use crate::tasks::{TaskSchema, TaskSchemaId};
        use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};

        let root = tempfile::tempdir().unwrap();
        let (sender, mut bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("profile-test".into()));
        let remote = TaskSchemasReply {
            schemas: vec![TaskSchema {
                id: TaskSchemaId(uuid::Uuid::from_u128(1)),
                name: "x".repeat(1024 * 1024),
                revision: 1,
                fields: Vec::new(),
                project_ids: Vec::new(),
                created_at: 0,
                updated_at: 0,
            }],
        };
        let mut entries = Vec::new();
        import_task_schemas_reply(remote, &context, root.path(), &mut entries).await;
        assert_eq!(entries.len(), 1);
        assert!(matches!(entries[0].kind, ProfileImportKind::TaskSchemas));
        assert!(matches!(
            &entries[0].outcome,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge
            }
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), bus.recv_request())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn existing_task_schema_records_identity_for_stage_references() {
        use super::import_task_schema;
        use crate::gate::GatePolicySelection;
        use crate::project::profile_transfer::remap_stage_payload;
        use crate::tasks::{StageTaskSetup, TaskSchema, TaskSchemaId};
        use crate::workshop::{StagePayload, StageStep};
        use aves::flow::{FlowDefinition, FlowId};
        use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};

        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let (sender, _bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("profile-test".into()));
        let id = uuid::Uuid::from_u128(41);
        let schema = TaskSchema {
            id: TaskSchemaId(id),
            name: "Tasks".into(),
            revision: 1,
            fields: vec![],
            project_ids: vec![],
            created_at: 0,
            updated_at: 0,
        };
        assert!(matches!(
            import_task_schema(&context, root.path(), &[schema.clone()], schema).await,
            ProfileImportOutcome::AlreadyPresent
        ));
        let child = FlowDefinition {
            flow_id: FlowId(uuid::Uuid::from_u128(42)), name: "fixture".into(), revision: 1,
            graph: serde_json::from_value(serde_json::json!({"version":1,"root":{"type":"Leaf","node":{"node_kind":"EchoNode","id":uuid::Uuid::from_u128(43),"label":"echo","constraints":{"runtime":{},"capabilities":[]},"data_space":{"code_paths":[],"state_paths":[]},"configuration":{},"inputs":[],"outputs":[]}}})).unwrap(),
            blackboard_defaults: serde_json::json!({}), editor_metadata: serde_json::json!({}), automatic_enabled: true, workspace_mappings: vec![],
        };
        let mut payload = StagePayload {
            payload_version: 1,
            name: "Stages".into(),
            stages: vec![StageStep {
                name: None,
                child,
                gate: GatePolicySelection::UserOpen,
                task: StageTaskSetup::Dynamic {
                    schema_id: TaskSchemaId(id),
                },
                workspace: Default::default(),
                workbook: None,
                global_workbooks: vec![],
                review_schema_id: None,
                merge_back: None,
                commit_preparation: None,
            }],
            publication: None,
        };
        assert!(
            remap_stage_payload(root.path(), &mut payload)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            matches!(&payload.stages[0].task, StageTaskSetup::Dynamic { schema_id } if *schema_id == TaskSchemaId(id))
        );
    }

    #[tokio::test]
    async fn review_commands_are_mapped_or_reported() {
        use super::{ReviewFinalizationMessage, remap_finalization};
        use crate::utils::database::open_local_db;
        use aves::utils::database::connect_database;

        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let source = uuid::Uuid::from_u128(51);
        let local = uuid::Uuid::from_u128(52);
        assert_eq!(
            reserve(root.path(), "saved_response", &source.to_string())
                .await
                .unwrap(),
            Reservation::Reserved
        );
        assert!(
            super::complete(root.path(), "saved_response", &source.to_string(), &local.to_string())
                .await
                .unwrap()
        );
        let mut notes = Vec::new();
        assert_eq!(
            remap_finalization(
                root.path(),
                Some(ReviewFinalizationMessage::Command(source)),
                &mut notes
            )
            .await
            .unwrap(),
            Some(ReviewFinalizationMessage::Command(local))
        );
        assert!(notes.is_empty());
        assert_eq!(
            remap_finalization(
                root.path(),
                Some(ReviewFinalizationMessage::Command(source)),
                &mut notes
            )
            .await
            .unwrap(),
            Some(ReviewFinalizationMessage::Command(local))
        );
        assert!(notes.is_empty());
        let database = open_local_db(root.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query("SELECT COUNT(*) FROM profile_import_ledger", ())
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
        let missing = uuid::Uuid::from_u128(54);
        assert_eq!(
            remap_finalization(
                root.path(),
                Some(ReviewFinalizationMessage::Command(missing)),
                &mut notes
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].kind, "saved_response");
        assert_eq!(notes[0].source_id, missing.to_string());
    }
}
