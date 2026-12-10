//! Durable reservations for post-pair profile imports.
//!
//! The caller must check this ledger before checking for an existing local id,
//! and commit a reservation before invoking an owner's create operation.

mod catalog;

use std::path::Path;

use catalog::{import_review_schemas, import_saved_responses, import_task_lists, import_task_schemas};

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use kea::{GetKnowledgeInput, dispatch_get_knowledge};
use serde::{Deserialize, Serialize};
use turso::transaction::TransactionBehavior;

use crate::documents::WorkbookSchemaId;
use crate::documents::{
    GetWorkbookSchemaInput, ListWorkbookSchemasInput, SaveWorkbookSchemaInput, WorkbookSchema,
    WorkbookSchemaRetrievedOutput, dispatch_list_workbook_schemas, dispatch_save_workbook_schema,
};
use crate::reviews::ReviewSchemaId;
use crate::tasks::TaskSchemaId;
use crate::tasks::{StageTaskSetup, TaskListId};
use crate::user::WorkshopRoom;
use crate::utils::database::open_local_db;
use crate::workshop::{
    CreateWorkshopPermissionSetInput, ListWorkshopPermissionSetsInput, PermissionAssignment, PermissionDefinition,
    dispatch_create_workshop_permission_set, dispatch_list_workshop_permission_sets,
};
use crate::workshop::{
    ListWorkshopWorkInput, RoomPayload, SaveBuildInput, WorkItemRow, dispatch_list_workshop_work, dispatch_save_build,
};
use crate::workshop::{SaveStageSetInput, SetPayload, StagePayload, dispatch_save_stage_set};

use super::delegation::client::DelegationPeer;
use super::messages::{ListWorkbooksInput, SaveWorkbookInput, dispatch_list_workbooks, dispatch_save_workbook};
use super::types::ProjectError;
use super::workbooks::{Workbook, WorkbookFileRole, WorkbookLevel, WorkbookLocation};

const RESERVE: &str = include_str!("queries/profile_import_reserve.sql");
const READ: &str = include_str!("queries/profile_import_read.sql");
const COMPLETE: &str = include_str!("queries/profile_import_complete.sql");

/// One independently transferable portion of the profile.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProfileImportKind {
    StageSets,
    ReviewSchemas,
    Builds,
    PermissionSets,
    TaskSchemas,
    TaskLists,
    WorkbookSchemas,
    GlobalWorkbooks,
    SavedResponses,
    CustomAgents,
    CustomSkills,
    PortableSettings,
}

/// Why a profile portion could not be imported.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProfileImportFailure {
    /// The corresponding authenticated read and owner import are not yet available.
    Unavailable,
    PreviousAttemptInterrupted,
    TooLarge,
    ReadFailed,
    SaveFailed,
}

/// Result of attempting one profile portion.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProfileImportEntry {
    pub kind: ProfileImportKind,
    pub source_id: Option<String>,
    pub outcome: ProfileImportOutcome,
}

/// A transferable item is never reported as imported until its save completes.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProfileImportOutcome {
    Imported,
    ImportedWithNotes { notes: Vec<ProfileImportNote> },
    AlreadyPresent,
    Failed { reason: ProfileImportFailure },
    Declined,
}

/// A source reference omitted because it has no completed import mapping.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProfileImportNote {
    pub kind: String,
    pub source_id: String,
}

/// Results of a post-pair import, without changing pairing state.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProfileImportSummary {
    pub entries: Vec<ProfileImportEntry>,
    pub projects: Vec<super::profile_history_transfer::ProjectImportEntry>,
    pub projects_error: Option<ProfileImportFailure>,
}

#[derive(Deserialize, Serialize)]
struct PermissionSetsReply {
    definitions: Vec<PermissionDefinition>,
    assignments: Vec<PermissionAssignment>,
}

#[derive(Deserialize, Serialize)]
struct WorkbookSchemasReply {
    schemas: Vec<WorkbookSchema>,
}

#[derive(Deserialize, Serialize)]
struct WorkshopWorkReply {
    items: Vec<WorkItemRow>,
}

#[derive(Deserialize, Serialize)]
struct GlobalWorkbooksReply {
    workbooks: Vec<Workbook>,
}

#[derive(Deserialize, Serialize)]
struct AssetEntries {
    entries: Vec<AssetMetadata>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct AssetMetadata {
    id: String,
    name: String,
    description: String,
    job_title: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct AgentReply {
    agent: AgentDetail,
}
#[derive(Deserialize, Serialize)]
struct AgentDetail {
    metadata: AssetMetadata,
    body: String,
}
#[derive(Deserialize, Serialize)]
struct SkillReply {
    skill: SkillDetail,
}
#[derive(Deserialize, Serialize)]
struct SkillDetail {
    metadata: AssetMetadata,
    files: Vec<SkillFile>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SkillFile {
    relative_path: String,
    contents: String,
}

struct CustomAssetImport<'a> {
    peer: &'a MachineIssuerId,
    transport: &'a DelegationPeer,
    context: &'a BusRpcContext,
    root: &'a Path,
    local: &'a AssetEntries,
    agent: bool,
    ledger: &'a str,
    read_op: &'a str,
    create_op: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DependentCatalogKind {
    SavedResponses,
    ReviewSchemas,
}

const DEPENDENT_CATALOG_ORDER: [DependentCatalogKind; 2] = [
    DependentCatalogKind::SavedResponses,
    DependentCatalogKind::ReviewSchemas,
];

/// Report independent failures without letting one kind abort the other kinds.
pub(super) async fn import_paired_profile(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
) -> ProfileImportSummary {
    let mut summary = ProfileImportSummary {
        entries: Vec::new(),
        projects: Vec::new(),
        projects_error: None,
    };
    import_task_schemas(peer.clone(), transport, context, root, &mut summary.entries).await;
    import_task_lists(peer.clone(), transport, context, root, &mut summary.entries).await;
    for kind in DEPENDENT_CATALOG_ORDER {
        match kind {
            DependentCatalogKind::SavedResponses => {
                import_saved_responses(peer.clone(), transport, context, root, &mut summary.entries).await;
            }
            DependentCatalogKind::ReviewSchemas => {
                import_review_schemas(peer.clone(), transport, context, root, &mut summary.entries).await;
            }
        }
    }
    import_permission_sets(peer.clone(), transport, context, root, &mut summary.entries).await;
    import_workbook_schemas(peer.clone(), transport, context, root, &mut summary.entries).await;
    import_builds(peer.clone(), transport, context, root, &mut summary.entries).await;
    import_global_workbooks(peer.clone(), transport, context, root, &mut summary.entries).await;
    import_stage_sets(peer.clone(), transport, context, root, &mut summary.entries).await;
    import_custom_assets(peer.clone(), transport, context, root, true, &mut summary.entries).await;
    import_custom_assets(peer.clone(), transport, context, root, false, &mut summary.entries).await;
    summary
        .entries
        .extend(super::profile_settings_transfer::import_portable_settings(peer, transport, context).await);
    summary
}

async fn local_discuss(
    context: &BusRpcContext,
    operation: &str,
    input: serde_json::Value,
) -> Option<serde_json::Value> {
    let descriptor = crate::app::discuss_context_operation(operation)?;
    (descriptor.dispatch)(context.clone(), input).await.ok()
}

async fn import_custom_assets(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
    agent: bool,
    entries: &mut Vec<ProfileImportEntry>,
) {
    let (list_op, read_op, create_op, kind, ledger) = if agent {
        (
            "listCustomAgents",
            "getCustomAgent",
            "createCustomAgent",
            ProfileImportKind::CustomAgents,
            "custom_agent",
        )
    } else {
        (
            "listCustomSkills",
            "getCustomSkill",
            "createCustomSkill",
            ProfileImportKind::CustomSkills,
            "custom_skill",
        )
    };
    let result = |source_id, outcome| ProfileImportEntry {
        kind,
        source_id,
        outcome,
    };
    let Some(transport) = transport else {
        entries.push(result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    let remote = transport
        .call_discuss::<_, AssetEntries>(peer.clone(), list_op, serde_json::json!({}))
        .await;
    let Ok(remote) = remote else {
        entries.push(result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    let mut bytes = serde_json::to_vec(&remote).map_or(usize::MAX, |bytes| bytes.len());
    if bytes > 1024 * 1024 {
        entries.push(result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        ));
        return;
    }
    let local = local_discuss(context, list_op, serde_json::json!({}))
        .await
        .and_then(|value| serde_json::from_value::<AssetEntries>(value).ok());
    let Some(local) = local else {
        entries.push(result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    let run = CustomAssetImport {
        peer: &peer,
        transport,
        context,
        root,
        local: &local,
        agent,
        ledger,
        read_op,
        create_op,
    };
    for metadata in remote.entries {
        let source = metadata.id;
        let outcome = import_custom_asset(&run, &source, &mut bytes).await;
        entries.push(result(Some(source), outcome));
    }
}

async fn import_custom_asset(run: &CustomAssetImport<'_>, source: &str, bytes: &mut usize) -> ProfileImportOutcome {
    let attempt = async {
        match read_reservation(run.root, run.ledger, source).await? {
            Some(Reservation::AlreadyImported { .. }) => return Ok(ProfileImportOutcome::AlreadyPresent),
            Some(Reservation::PreviousAttemptInterrupted) => return Ok(ProfileImportOutcome::Failed { reason: ProfileImportFailure::PreviousAttemptInterrupted }),
            Some(Reservation::Reserved) => unreachable!(),
            None => {}
        }
        if run.local.entries.iter().any(|entry| entry.id == source) {
            return record_present(run.root, run.ledger, source).await;
        }
        let input = if run.agent { serde_json::json!({"agentId": source}) } else { serde_json::json!({"skillId": source}) };
        let read: serde_json::Value = match run.transport.call_discuss(run.peer.clone(), run.read_op, input).await {
            Ok(value) => value,
            Err(_) => return Ok(ProfileImportOutcome::Failed { reason: ProfileImportFailure::ReadFailed }),
        };
        *bytes = bytes.saturating_add(serde_json::to_vec(&read).map_or(usize::MAX, |bytes| bytes.len()));
        if *bytes > 1024 * 1024 {
            return Ok(ProfileImportOutcome::Failed { reason: ProfileImportFailure::TooLarge });
        }
        let payload = if run.agent {
            let Ok(detail) = serde_json::from_value::<AgentReply>(read) else { return Ok(ProfileImportOutcome::Failed { reason: ProfileImportFailure::ReadFailed }); };
            serde_json::json!({"agentId": source, "name": detail.agent.metadata.name, "jobTitle": detail.agent.metadata.job_title.unwrap_or_default(), "description": detail.agent.metadata.description, "body": detail.agent.body})
        } else {
            let Ok(detail) = serde_json::from_value::<SkillReply>(read) else { return Ok(ProfileImportOutcome::Failed { reason: ProfileImportFailure::ReadFailed }); };
            serde_json::json!({"skillId": source, "name": detail.skill.metadata.name, "description": detail.skill.metadata.description, "files": detail.skill.files})
        };
        match reserve(run.root, run.ledger, source).await? {
            Reservation::AlreadyImported { .. } => return Ok(ProfileImportOutcome::AlreadyPresent),
            Reservation::PreviousAttemptInterrupted => return Ok(ProfileImportOutcome::Failed { reason: ProfileImportFailure::PreviousAttemptInterrupted }),
            Reservation::Reserved => {}
        }
        if local_discuss(run.context, run.create_op, payload).await.is_none() || !complete(run.root, run.ledger, source, source).await? {
            return Ok(ProfileImportOutcome::Failed { reason: ProfileImportFailure::SaveFailed });
        }
        Ok::<_, ProjectError>(ProfileImportOutcome::Imported)
    }.await;
    attempt.unwrap_or(ProfileImportOutcome::Failed {
        reason: ProfileImportFailure::SaveFailed,
    })
}

async fn import_global_workbooks(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
    entries: &mut Vec<ProfileImportEntry>,
) {
    let input = ListWorkbooksInput {
        level: Some(WorkbookLevel::Global),
        project_id: None,
    };
    let remote = match transport {
        Some(transport) => transport
            .call::<_, GlobalWorkbooksReply>(peer, "listWorkbooks", input)
            .await
            .ok(),
        None => None,
    };
    let Some(remote) = remote else {
        entries.push(global_workbook_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    if serde_json::to_vec(&remote).map_or(true, |bytes| bytes.len() > 1024 * 1024) {
        entries.push(global_workbook_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        ));
        return;
    }
    let local = match dispatch_list_workbooks(
        context,
        ListWorkbooksInput {
            level: Some(WorkbookLevel::Global),
            project_id: None,
        },
    )
    .await
    {
        Ok(local) => local.workbooks,
        Err(_) => {
            entries.push(global_workbook_result(
                None,
                ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                },
            ));
            return;
        }
    };
    for workbook in remote.workbooks {
        let source = workbook.id.to_string();
        let outcome = import_global_workbook(context, root, &local, workbook).await;
        entries.push(global_workbook_result(Some(source), outcome));
    }
}

fn global_workbook_result(source_id: Option<String>, outcome: ProfileImportOutcome) -> ProfileImportEntry {
    ProfileImportEntry {
        kind: ProfileImportKind::GlobalWorkbooks,
        source_id,
        outcome,
    }
}

async fn import_global_workbook(
    context: &BusRpcContext,
    root: &Path,
    local: &[Workbook],
    workbook: Workbook,
) -> ProfileImportOutcome {
    let source = workbook.id.to_string();
    let attempt = async {
        match read_reservation(root, "global_workbook", &source).await? {
            Some(Reservation::AlreadyImported { .. }) => return Ok(ProfileImportOutcome::AlreadyPresent),
            Some(Reservation::PreviousAttemptInterrupted) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Some(Reservation::Reserved) => unreachable!(),
            None => {}
        }
        if local.iter().any(|item| item.id == workbook.id) {
            return record_present(root, "global_workbook", &source).await;
        }
        let mut files = Vec::new();
        for entry in workbook.files {
            let file = entry.file;
            if let (WorkbookFileRole::Doc, WorkbookLocation::Vault { vault }) = (&file.role, &file.location)
                && dispatch_get_knowledge(
                    context,
                    GetKnowledgeInput {
                        vault: vault.clone(),
                        request: file.path.clone(),
                    },
                )
                .await
                .is_ok()
            {
                files.push(file);
            }
        }
        match reserve(root, "global_workbook", &source).await? {
            Reservation::AlreadyImported { .. } => return Ok(ProfileImportOutcome::AlreadyPresent),
            Reservation::PreviousAttemptInterrupted => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Reservation::Reserved => {}
        }
        let saved = match dispatch_save_workbook(
            context,
            SaveWorkbookInput {
                project_id: None,
                workbook_id: None,
                name: workbook.name,
                description: workbook.description,
                files,
            },
        )
        .await
        {
            Ok(saved) => saved.workbook.id.to_string(),
            Err(_) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::SaveFailed,
                });
            }
        };
        if !complete(root, "global_workbook", &source, &saved).await? {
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

async fn import_stage_sets(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
    entries: &mut Vec<ProfileImportEntry>,
) {
    let remote = match transport {
        Some(transport) => transport
            .call_workshop::<_, WorkshopWorkReply>(
                peer,
                "listWorkshopWork",
                ListWorkshopWorkInput {
                    room: Some(WorkshopRoom::Stages),
                },
            )
            .await
            .ok(),
        None => None,
    };
    let Some(remote) = remote else {
        entries.push(stage_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    if serde_json::to_vec(&remote).map_or(true, |bytes| bytes.len() > 1024 * 1024) {
        entries.push(stage_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        ));
        return;
    }
    let local = match dispatch_list_workshop_work(
        context,
        ListWorkshopWorkInput {
            room: Some(WorkshopRoom::Stages),
        },
    )
    .await
    {
        Ok(local) => local.items,
        Err(_) => {
            entries.push(stage_result(
                None,
                ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                },
            ));
            return;
        }
    };
    for item in remote.items {
        let source = item.id.clone();
        let outcome = import_stage_set(context, root, &local, item).await;
        entries.push(stage_result(Some(source), outcome));
    }
}

fn stage_result(source_id: Option<String>, outcome: ProfileImportOutcome) -> ProfileImportEntry {
    ProfileImportEntry {
        kind: ProfileImportKind::StageSets,
        source_id,
        outcome,
    }
}

async fn mapped_id(root: &Path, kind: &str, id: uuid::Uuid) -> Result<Option<uuid::Uuid>, ProjectError> {
    match read_reservation(root, kind, &id.to_string()).await? {
        Some(Reservation::AlreadyImported { local_id }) => uuid::Uuid::parse_str(&local_id)
            .map(Some)
            .map_err(|_| ProjectError::TaskDataInvalid),
        Some(_) | None => Ok(None),
    }
}

async fn mapped_or_note(
    root: &Path,
    kind: &str,
    id: uuid::Uuid,
    notes: &mut Vec<ProfileImportNote>,
) -> Result<Option<uuid::Uuid>, ProjectError> {
    let mapped = mapped_id(root, kind, id).await?;
    if mapped.is_none() {
        notes.push(ProfileImportNote {
            kind: kind.to_owned(),
            source_id: id.to_string(),
        });
    }
    Ok(mapped)
}

async fn remap_stage_payload(root: &Path, payload: &mut StagePayload) -> Result<Vec<ProfileImportNote>, ProjectError> {
    let mut notes = Vec::new();
    for stage in &mut payload.stages {
        stage.task = match stage.task.clone() {
            StageTaskSetup::Unconfigured => StageTaskSetup::Unconfigured,
            StageTaskSetup::Dynamic { schema_id } => mapped_or_note(root, "task_schema", schema_id.0, &mut notes)
                .await?
                .map_or(StageTaskSetup::Unconfigured, |id| StageTaskSetup::Dynamic {
                    schema_id: TaskSchemaId(id),
                }),
            StageTaskSetup::Affixed { list_id } => mapped_or_note(root, "task_list", list_id.0, &mut notes)
                .await?
                .map_or(StageTaskSetup::Unconfigured, |id| StageTaskSetup::Affixed {
                    list_id: TaskListId(id),
                }),
            StageTaskSetup::Hybrid { schema_id, list_id } => {
                let schema = mapped_or_note(root, "task_schema", schema_id.0, &mut notes).await?;
                let list = mapped_or_note(root, "task_list", list_id.0, &mut notes).await?;
                match (schema, list) {
                    (Some(schema), Some(list)) => StageTaskSetup::Hybrid {
                        schema_id: TaskSchemaId(schema),
                        list_id: TaskListId(list),
                    },
                    (schema, list) => {
                        if schema.is_some() {
                            notes.push(ProfileImportNote {
                                kind: "task_schema".to_owned(),
                                source_id: schema_id.0.to_string(),
                            });
                        }
                        if list.is_some() {
                            notes.push(ProfileImportNote {
                                kind: "task_list".to_owned(),
                                source_id: list_id.0.to_string(),
                            });
                        }
                        StageTaskSetup::Unconfigured
                    }
                }
            }
        };
        if let Some(mut workbook) = stage.workbook.take()
            && let Some(id) = mapped_or_note(root, "workbook_schema", workbook.schema_id.0, &mut notes).await?
        {
            workbook.schema_id = WorkbookSchemaId(id);
            stage.workbook = Some(workbook);
        }
        let mut workbooks = Vec::new();
        for workbook in std::mem::take(&mut stage.global_workbooks) {
            if let Some(id) = mapped_or_note(root, "global_workbook", workbook, &mut notes).await? {
                workbooks.push(id);
            }
        }
        stage.global_workbooks = workbooks;
        if let Some(review) = stage.review_schema_id.take() {
            stage.review_schema_id = mapped_or_note(root, "review_schema", review.0, &mut notes)
                .await?
                .map(ReviewSchemaId);
        }
    }
    Ok(notes)
}

async fn import_stage_set(
    context: &BusRpcContext,
    root: &Path,
    local: &[WorkItemRow],
    item: WorkItemRow,
) -> ProfileImportOutcome {
    let source = item.id.clone();
    let attempt = async {
        match read_reservation(root, "stage_set", &source).await? {
            Some(Reservation::AlreadyImported { .. }) => return Ok(ProfileImportOutcome::AlreadyPresent),
            Some(Reservation::PreviousAttemptInterrupted) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Some(Reservation::Reserved) => unreachable!(),
            None => {}
        }
        if local.iter().any(|other| other.id == source) {
            return record_present(root, "stage_set", &source).await;
        }
        let Some(RoomPayload::Stages(mut payload)) = item
            .revisions
            .into_iter()
            .find(|revision| revision.revision == item.current_revision)
            .map(|revision| revision.payload)
        else {
            return Ok(ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            });
        };
        let notes = remap_stage_payload(root, &mut payload).await?;
        match reserve(root, "stage_set", &source).await? {
            Reservation::AlreadyImported { .. } => return Ok(ProfileImportOutcome::AlreadyPresent),
            Reservation::PreviousAttemptInterrupted => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Reservation::Reserved => {}
        }
        let saved = match dispatch_save_stage_set(
            context,
            SaveStageSetInput {
                draft_id: None,
                work_item_id: None,
                payload: SetPayload::Stages(payload),
                project_id: None,
            },
        )
        .await
        {
            Ok(saved) => saved.work_item_id.to_string(),
            Err(_) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::SaveFailed,
                });
            }
        };
        if !complete(root, "stage_set", &source, &saved).await? {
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

async fn import_builds(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
    entries: &mut Vec<ProfileImportEntry>,
) {
    let input = ListWorkshopWorkInput {
        room: Some(WorkshopRoom::Build),
    };
    let remote = match transport {
        Some(transport) => transport
            .call_workshop::<_, WorkshopWorkReply>(peer, "listWorkshopWork", input)
            .await
            .ok(),
        None => None,
    };
    let Some(remote) = remote else {
        entries.push(build_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    if serde_json::to_vec(&remote).map_or(true, |bytes| bytes.len() > 1024 * 1024) {
        entries.push(build_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        ));
        return;
    }
    let local = match dispatch_list_workshop_work(
        context,
        ListWorkshopWorkInput {
            room: Some(WorkshopRoom::Build),
        },
    )
    .await
    {
        Ok(local) => local.items,
        Err(_) => {
            entries.push(build_result(
                None,
                ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                },
            ));
            return;
        }
    };
    for item in remote.items {
        let source = item.id.clone();
        let outcome = import_build(context, root, &local, item).await;
        entries.push(build_result(Some(source), outcome));
    }
}

fn build_result(source_id: Option<String>, outcome: ProfileImportOutcome) -> ProfileImportEntry {
    ProfileImportEntry {
        kind: ProfileImportKind::Builds,
        source_id,
        outcome,
    }
}

async fn import_build(
    context: &BusRpcContext,
    root: &Path,
    local: &[WorkItemRow],
    item: WorkItemRow,
) -> ProfileImportOutcome {
    let source = item.id.clone();
    let attempt = async {
        match read_reservation(root, "build", &source).await? {
            Some(Reservation::AlreadyImported { .. }) => return Ok(ProfileImportOutcome::AlreadyPresent),
            Some(Reservation::PreviousAttemptInterrupted) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Some(Reservation::Reserved) => unreachable!(),
            None => {}
        }
        if local.iter().any(|other| other.id == source) {
            return record_present(root, "build", &source).await;
        }
        let Some(RoomPayload::Build(payload)) = item
            .revisions
            .into_iter()
            .find(|revision| revision.revision == item.current_revision)
            .map(|revision| revision.payload)
        else {
            return Ok(ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            });
        };
        match reserve(root, "build", &source).await? {
            Reservation::AlreadyImported { .. } => return Ok(ProfileImportOutcome::AlreadyPresent),
            Reservation::PreviousAttemptInterrupted => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Reservation::Reserved => {}
        }
        let saved = match dispatch_save_build(
            context,
            SaveBuildInput {
                work_item_id: None,
                payload,
            },
        )
        .await
        {
            Ok(saved) => saved.work_item_id.to_string(),
            Err(_) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::SaveFailed,
                });
            }
        };
        if !complete(root, "build", &source, &saved).await? {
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

async fn import_workbook_schemas(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
    entries: &mut Vec<ProfileImportEntry>,
) {
    let Some(transport) = transport else {
        entries.push(workbook_schema_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    let remote = transport
        .call_documents::<_, WorkbookSchemasReply>(peer.clone(), "listWorkbookSchemas", ListWorkbookSchemasInput {})
        .await;
    let Ok(remote) = remote else {
        entries.push(workbook_schema_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    if serde_json::to_vec(&remote).map_or(true, |bytes| bytes.len() > 1024 * 1024) {
        entries.push(workbook_schema_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        ));
        return;
    }
    let local = match dispatch_list_workbook_schemas(context, ListWorkbookSchemasInput {}).await {
        Ok(local) => local.schemas,
        Err(_) => {
            entries.push(workbook_schema_result(
                None,
                ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                },
            ));
            return;
        }
    };
    let mut bytes_read = serde_json::to_vec(&remote).map_or(1024 * 1024, |bytes| bytes.len());
    for schema in remote.schemas {
        let source = schema.id.0.to_string();
        let outcome =
            import_workbook_schema(peer.clone(), transport, context, root, &local, schema, &mut bytes_read).await;
        entries.push(workbook_schema_result(Some(source), outcome));
    }
}

fn workbook_schema_result(source_id: Option<String>, outcome: ProfileImportOutcome) -> ProfileImportEntry {
    ProfileImportEntry {
        kind: ProfileImportKind::WorkbookSchemas,
        source_id,
        outcome,
    }
}

async fn import_workbook_schema(
    peer: MachineIssuerId,
    transport: &DelegationPeer,
    context: &BusRpcContext,
    root: &Path,
    local: &[WorkbookSchema],
    schema: WorkbookSchema,
    bytes_read: &mut usize,
) -> ProfileImportOutcome {
    let source = schema.id.0.to_string();
    let attempt = async {
        match read_reservation(root, "workbook_schema", &source).await? {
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
            return record_present(root, "workbook_schema", &source).await;
        }
        let remote = match transport
            .call_documents::<_, WorkbookSchemaRetrievedOutput>(
                peer,
                "getWorkbookSchema",
                GetWorkbookSchemaInput { schema_id: schema.id },
            )
            .await
        {
            Ok(remote) => remote,
            Err(_) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                });
            }
        };
        *bytes_read = bytes_read.saturating_add(serde_json::to_vec(&remote).map_or(usize::MAX, |bytes| bytes.len()));
        if *bytes_read > 1024 * 1024 {
            return Ok(ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            });
        }
        let Some(revision) = remote
            .revisions
            .into_iter()
            .find(|revision| revision.revision == schema.current_revision)
        else {
            return Ok(ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            });
        };
        match reserve(root, "workbook_schema", &source).await? {
            Reservation::AlreadyImported { .. } => return Ok(ProfileImportOutcome::AlreadyPresent),
            Reservation::PreviousAttemptInterrupted => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Reservation::Reserved => {}
        }
        let saved = match dispatch_save_workbook_schema(
            context,
            SaveWorkbookSchemaInput {
                id: None,
                name: schema.name,
                entries: revision.entries,
                has_gallery: Some(revision.has_gallery),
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
        if !complete(root, "workbook_schema", &source, &saved.id.0.to_string()).await? {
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

async fn import_permission_sets(
    peer: MachineIssuerId,
    transport: Option<&DelegationPeer>,
    context: &BusRpcContext,
    root: &Path,
    entries: &mut Vec<ProfileImportEntry>,
) {
    let remote = match transport {
        Some(transport) => transport
            .call_workshop::<_, PermissionSetsReply>(
                peer,
                "listWorkshopPermissionSets",
                ListWorkshopPermissionSetsInput {},
            )
            .await
            .ok(),
        None => None,
    };
    let Some(remote) = remote else {
        entries.push(permission_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            },
        ));
        return;
    };
    if serde_json::to_vec(&remote).map_or(true, |bytes| bytes.len() > 1024 * 1024) {
        entries.push(permission_result(
            None,
            ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::TooLarge,
            },
        ));
        return;
    }
    let local = match dispatch_list_workshop_permission_sets(context, ListWorkshopPermissionSetsInput {}).await {
        Ok(local) => local.definitions,
        Err(_) => {
            entries.push(permission_result(
                None,
                ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::ReadFailed,
                },
            ));
            return;
        }
    };
    for definition in remote.definitions {
        let source = definition.id.clone();
        let outcome = import_permission(context, root, &local, definition).await;
        entries.push(permission_result(Some(source), outcome));
    }
}

fn permission_result(source_id: Option<String>, outcome: ProfileImportOutcome) -> ProfileImportEntry {
    ProfileImportEntry {
        kind: ProfileImportKind::PermissionSets,
        source_id,
        outcome,
    }
}

async fn import_permission(
    context: &BusRpcContext,
    root: &Path,
    local: &[PermissionDefinition],
    definition: PermissionDefinition,
) -> ProfileImportOutcome {
    let source = definition.id.clone();
    let attempt = async {
        match read_reservation(root, "permission_set", &source).await? {
            Some(Reservation::AlreadyImported { .. }) => return Ok(ProfileImportOutcome::AlreadyPresent),
            Some(Reservation::PreviousAttemptInterrupted) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Some(Reservation::Reserved) => unreachable!(),
            None => {}
        }
        if local.iter().any(|item| item.id == source) {
            return record_present(root, "permission_set", &source).await;
        }
        let Some(version) = definition
            .versions
            .into_iter()
            .max_by_key(|version| version.revision)
        else {
            return Ok(ProfileImportOutcome::Failed {
                reason: ProfileImportFailure::ReadFailed,
            });
        };
        match reserve(root, "permission_set", &source).await? {
            Reservation::AlreadyImported { .. } => return Ok(ProfileImportOutcome::AlreadyPresent),
            Reservation::PreviousAttemptInterrupted => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::PreviousAttemptInterrupted,
                });
            }
            Reservation::Reserved => {}
        }
        let saved = match dispatch_create_workshop_permission_set(
            context,
            CreateWorkshopPermissionSetInput {
                name: definition.name,
                harness: definition.harness,
                payload: version.payload,
            },
        )
        .await
        {
            Ok(saved) => saved.set_id,
            Err(_) => {
                return Ok(ProfileImportOutcome::Failed {
                    reason: ProfileImportFailure::SaveFailed,
                });
            }
        };
        if !complete(root, "permission_set", &source, &saved).await? {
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

/// A reservation is committed before the caller invokes the owner save.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reservation {
    Reserved,
    AlreadyImported { local_id: String },
    PreviousAttemptInterrupted,
}

/// Read an earlier attempt before deciding whether a local identity already exists.
pub(super) async fn read_reservation(
    root: &Path,
    kind: &str,
    source_id: &str,
) -> Result<Option<Reservation>, ProjectError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(READ, (kind, source_id)).await?;
    match rows.next().await? {
        Some(row) => Ok(Some(match row.get::<Option<String>>(0)? {
            Some(local_id) => Reservation::AlreadyImported { local_id },
            None => Reservation::PreviousAttemptInterrupted,
        })),
        None => Ok(None),
    }
}

/// Reserve one source identity, or report the prior durable outcome.
pub(super) async fn reserve(root: &Path, kind: &str, source_id: &str) -> Result<Reservation, ProjectError> {
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let inserted = tx.execute(RESERVE, (kind, source_id)).await?;
    let result = if inserted == 1 {
        Reservation::Reserved
    } else {
        let mut rows = tx.query(READ, (kind, source_id)).await?;
        let row = rows
            .next()
            .await?
            .expect("existing reservation must be readable in the same transaction");
        match row.get::<Option<String>>(0)? {
            Some(local_id) => Reservation::AlreadyImported { local_id },
            None => Reservation::PreviousAttemptInterrupted,
        }
    };
    tx.commit().await?;
    Ok(result)
}

/// Record the owner-created identity; false means the reservation was not pending.
pub(super) async fn complete(root: &Path, kind: &str, source_id: &str, local_id: &str) -> Result<bool, ProjectError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    Ok(connection
        .execute(COMPLETE, (kind, source_id, local_id))
        .await?
        == 1)
}

/// Record a same-identity local item without overwriting an existing reservation.
pub(super) async fn record_present(
    root: &Path,
    kind: &str,
    source: &str,
) -> Result<ProfileImportOutcome, ProjectError> {
    match reserve(root, kind, source).await? {
        Reservation::AlreadyImported { .. } => Ok(ProfileImportOutcome::AlreadyPresent),
        Reservation::PreviousAttemptInterrupted => Ok(ProfileImportOutcome::Failed {
            reason: ProfileImportFailure::PreviousAttemptInterrupted,
        }),
        Reservation::Reserved if complete(root, kind, source, source).await? => {
            Ok(ProfileImportOutcome::AlreadyPresent)
        }
        Reservation::Reserved => Ok(ProfileImportOutcome::Failed {
            reason: ProfileImportFailure::SaveFailed,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{AgentReply, Reservation, SkillReply, complete, mapped_id, mapped_or_note, read_reservation, reserve};
    use crate::utils::migrations::apply_all_migrations;

    #[test]
    fn saved_responses_precede_dependent_review_schemas() {
        use super::{DEPENDENT_CATALOG_ORDER, DependentCatalogKind};

        assert_eq!(
            DEPENDENT_CATALOG_ORDER,
            [
                DependentCatalogKind::SavedResponses,
                DependentCatalogKind::ReviewSchemas
            ]
        );
    }

    #[tokio::test]
    async fn interrupted_reservation_is_not_created_again() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        assert_eq!(
            read_reservation(root.path(), "build", "source")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            reserve(root.path(), "build", "source").await.unwrap(),
            Reservation::Reserved
        );
        assert_eq!(
            read_reservation(root.path(), "build", "source")
                .await
                .unwrap(),
            Some(Reservation::PreviousAttemptInterrupted)
        );
        assert_eq!(
            reserve(root.path(), "build", "source").await.unwrap(),
            Reservation::PreviousAttemptInterrupted
        );
        assert_eq!(
            reserve(root.path(), "schema", "source").await.unwrap(),
            Reservation::Reserved
        );
    }

    #[tokio::test]
    async fn completed_reservation_retains_the_first_local_identity() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        assert_eq!(
            reserve(root.path(), "build", "source").await.unwrap(),
            Reservation::Reserved
        );
        assert!(
            complete(root.path(), "build", "source", "local")
                .await
                .unwrap()
        );
        assert_eq!(
            read_reservation(root.path(), "build", "source")
                .await
                .unwrap(),
            Some(Reservation::AlreadyImported {
                local_id: "local".into()
            })
        );
        assert!(
            !complete(root.path(), "build", "source", "other")
                .await
                .unwrap()
        );
        assert_eq!(
            reserve(root.path(), "build", "source").await.unwrap(),
            Reservation::AlreadyImported {
                local_id: "local".into()
            }
        );
    }

    #[tokio::test]
    async fn stage_reference_mapping_uses_completed_identity_and_rejects_interruption() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let source = uuid::Uuid::from_u128(1);
        let local = uuid::Uuid::from_u128(2);
        assert_eq!(mapped_id(root.path(), "task_schema", source).await.unwrap(), None);
        assert_eq!(
            reserve(root.path(), "task_schema", &source.to_string())
                .await
                .unwrap(),
            Reservation::Reserved
        );
        assert_eq!(mapped_id(root.path(), "task_schema", source).await.unwrap(), None);
        assert!(
            complete(root.path(), "task_schema", &source.to_string(), &local.to_string())
                .await
                .unwrap()
        );
        assert_eq!(
            mapped_id(root.path(), "task_schema", source).await.unwrap(),
            Some(local)
        );
    }

    #[tokio::test]
    async fn missing_reference_is_omitted_and_recorded() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let source = uuid::Uuid::from_u128(7);
        let mut notes = Vec::new();
        assert_eq!(
            mapped_or_note(root.path(), "task_schema", source, &mut notes)
                .await
                .unwrap(),
            None
        );
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].kind, "task_schema");
        assert_eq!(notes[0].source_id, source.to_string());
    }

    #[test]
    fn custom_asset_peer_replies_preserve_contents() {
        let agent: AgentReply = serde_json::from_value(serde_json::json!({"agent": {"metadata": {"id": "agent-one", "name": "Agent", "description": "Guide", "jobTitle": "Helper"}, "body": "instructions"}})).unwrap();
        assert_eq!(agent.agent.metadata.id, "agent-one");
        assert_eq!(agent.agent.body, "instructions");
        let skill: SkillReply = serde_json::from_value(serde_json::json!({"skill": {"metadata": {"id": "skill-one", "name": "Skill", "description": "Guide"}, "files": [{"relativePath": "SKILL.md", "contents": "instructions"}]}})).unwrap();
        assert_eq!(skill.skill.files[0].relative_path, "SKILL.md");
        assert_eq!(skill.skill.files[0].contents, "instructions");
    }
}
