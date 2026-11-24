//! User-approved changes to one project-owned target.
// --- project patch (subtask 13) ---
use std::path::{Component, Path};

use async_trait::async_trait;
use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use kea::{UpdateKnowledgeInput, VaultUpdateKnowledgeRequest, dispatch_update_knowledge};
use serde_json::Value;
use uuid::Uuid;

use super::actor::Actor;
use super::types::{
    Attribution, PlacementTarget, ProjectPatch, ProjectPatchRow, ProjectPatchStatus, WorkshopError, WorkshopRoom,
};
use crate::project::{
    ApplyTaskRevisionInput, HandOffProjectTaskInput, ListProjectSlotValuesInput, ListProjectTasksInput, ProjectError,
    ProjectSudoService, PromoteVaultNoteInput, UpsertProjectSlotValueInput, dispatch_list_project_slot_values,
    dispatch_list_project_tasks, dispatch_upsert_project_slot_value,
};
use crate::publishing::{ListProfilesInput, UpdateProfileInput, dispatch_list_profiles, dispatch_update_profile};
use crate::ticket::{
    EntryStatus, GetTicketDetailInput, SetStagePlacementInput, TicketId, dispatch_get_ticket_detail,
    dispatch_set_stage_placement,
};
use crate::utils::database::open_local_db;

const INSERT: &str = include_str!("queries/insert_project_patch.sql");
const FINISH: &str = include_str!("queries/finish_project_patch.sql");
const LIST: &str = include_str!("queries/list_project_patches.sql");
const LOAD: &str = include_str!("queries/load_project_patch.sql");
const CLAIM: &str = include_str!("queries/claim_project_patch.sql");
const DISMISS: &str = include_str!("queries/dismiss_project_patch.sql");

#[derive(Clone)]
pub(super) enum Current {
    TaskRevision,
    Profile { name: String, settings: Value },
    Placement { machine: Option<String> },
    Slot(Option<Value>),
    ContextDocument,
}

#[async_trait]
pub(super) trait PatchOwner: Send + Sync {
    async fn current(&self, patch: &ProjectPatch) -> Result<Current, WorkshopError>;
    async fn apply(&self, patch: &ProjectPatch, current: Current) -> Result<(), WorkshopError>;
}

struct BusOwner<'a> {
    context: &'a BusRpcContext,
    project: &'a ServiceReader<dyn ProjectSudoService>,
}

#[async_trait]
impl PatchOwner for BusOwner<'_> {
    async fn current(&self, patch: &ProjectPatch) -> Result<Current, WorkshopError> {
        match patch {
            ProjectPatch::Task { .. } => Ok(Current::TaskRevision),
            ProjectPatch::ContextDocFix { .. } | ProjectPatch::ContextDocPromotion { .. } => {
                Ok(Current::ContextDocument)
            }
            ProjectPatch::Profile {
                project_id, profile_id, ..
            } => {
                let profiles = dispatch_list_profiles(self.context, ListProfilesInput { project_id: None })
                    .await?
                    .profiles;
                let profile = profiles
                    .into_iter()
                    .find(|profile| {
                        profile.id == *profile_id && profile.project_ids.iter().any(|id| id.0 == *project_id)
                    })
                    .ok_or(WorkshopError::InvalidInput)?;
                Ok(Current::Profile {
                    name: profile.name,
                    settings: profile.settings,
                })
            }
            ProjectPatch::Placement {
                project_id,
                target: PlacementTarget::Task { task_flow_id },
                ..
            } => {
                let tasks = dispatch_list_project_tasks(
                    self.context,
                    ListProjectTasksInput {
                        project_id: project_id.clone(),
                    },
                )
                .await?
                .tasks;
                let task = tasks
                    .into_iter()
                    .find(|task| task.flow_id == *task_flow_id)
                    .ok_or(WorkshopError::StaleTarget)?;
                Ok(Current::Placement {
                    machine: task.owner_machine,
                })
            }
            ProjectPatch::Placement {
                project_id,
                target: PlacementTarget::Stage { ticket_id, stage },
                ..
            } => {
                let detail = dispatch_get_ticket_detail(
                    self.context,
                    GetTicketDetailInput {
                        ticket_id: TicketId(ticket_id.clone()),
                    },
                )
                .await?
                .detail;
                if detail.view.ticket.project_id.0 != *project_id
                    || !detail.view.ticket.entries.iter().any(|entry| {
                        entry.stage_number == *stage
                            && entry.status == EntryStatus::Upcoming
                            && entry.execution_id.is_none()
                    })
                {
                    return Err(WorkshopError::StaleTarget);
                }
                let stage = detail
                    .stages
                    .as_ref()
                    .and_then(|stages| stages.iter().find(|item| item.stage_number == *stage))
                    .ok_or(WorkshopError::StaleTarget)?;
                Ok(Current::Placement {
                    machine: stage.placement_machine.as_ref().map(ToString::to_string),
                })
            }
            ProjectPatch::ContextSlot {
                project_id, slot_name, ..
            } => {
                let values = dispatch_list_project_slot_values(
                    self.context,
                    ListProjectSlotValuesInput {
                        project_id: project_id.clone(),
                    },
                )
                .await?
                .values;
                Ok(Current::Slot(values.get(slot_name).cloned()))
            }
        }
    }

    async fn apply(&self, patch: &ProjectPatch, current: Current) -> Result<(), WorkshopError> {
        match (patch, current) {
            (
                ProjectPatch::ContextDocFix {
                    project_id,
                    path,
                    content,
                    title,
                },
                Current::ContextDocument,
            ) => {
                dispatch_update_knowledge(
                    self.context,
                    UpdateKnowledgeInput {
                        vault: Some(project_id.clone()),
                        request: VaultUpdateKnowledgeRequest {
                            backend_id: path.clone(),
                            path: None,
                            title: title.clone(),
                            content: Some(content.clone()),
                            content_type: None,
                            frontmatter: None,
                            tags: None,
                        },
                    },
                )
                .await?;
            }
            (
                ProjectPatch::ContextDocPromotion {
                    project_id,
                    source,
                    path,
                    target,
                },
                Current::ContextDocument,
            ) => {
                self.project
                    .get()
                    .ok_or(WorkshopError::ResearcherUnavailable)?
                    .promote_vault_note(PromoteVaultNoteInput {
                        project_id: project_id.clone(),
                        source: *source,
                        path: path.clone(),
                        target: *target,
                    })
                    .await?;
            }
            (
                ProjectPatch::Task {
                    project_id,
                    task_flow_id,
                    expected_revision,
                    schedule,
                    definition,
                },
                Current::TaskRevision,
            ) => {
                self.project
                    .get()
                    .ok_or(WorkshopError::ResearcherUnavailable)?
                    .apply_task_revision(ApplyTaskRevisionInput {
                        project_id: project_id.clone(),
                        task_flow_id: *task_flow_id,
                        expected_revision: *expected_revision,
                        schedule: schedule.clone(),
                        definition: definition.clone(),
                    })
                    .await
                    .map_err(|error| match error {
                        ProjectError::StaleTaskRevision => WorkshopError::StaleTarget,
                        other => WorkshopError::Project(other),
                    })?;
            }
            (
                ProjectPatch::Profile {
                    profile_id, settings, ..
                },
                Current::Profile { name, .. },
            ) => {
                dispatch_update_profile(
                    self.context,
                    UpdateProfileInput {
                        id: *profile_id,
                        name,
                        settings: settings.clone(),
                    },
                )
                .await?;
            }
            (
                ProjectPatch::Placement {
                    project_id,
                    target: PlacementTarget::Task { task_flow_id },
                    machine,
                    ..
                },
                Current::Placement { .. },
            ) => {
                let target = machine.clone().ok_or(WorkshopError::InvalidInput)?;
                self.project
                    .get()
                    .ok_or(WorkshopError::ResearcherUnavailable)?
                    .hand_off_project_task(HandOffProjectTaskInput {
                        project_id: project_id.clone(),
                        task_id: *task_flow_id,
                        target,
                    })
                    .await?;
            }
            (
                ProjectPatch::Placement {
                    target: PlacementTarget::Stage { ticket_id, stage },
                    machine,
                    ..
                },
                Current::Placement { .. },
            ) => {
                dispatch_set_stage_placement(
                    self.context,
                    SetStagePlacementInput {
                        ticket_id: TicketId(ticket_id.clone()),
                        stage_number: *stage,
                        machine: machine.clone(),
                    },
                )
                .await?;
            }
            (
                ProjectPatch::ContextSlot {
                    project_id,
                    slot_name,
                    value,
                    ..
                },
                Current::Slot(_),
            ) => {
                dispatch_upsert_project_slot_value(
                    self.context,
                    UpsertProjectSlotValueInput {
                        project_id: project_id.clone(),
                        name: slot_name.clone(),
                        value: value.clone(),
                    },
                )
                .await?;
            }
            _ => return Err(WorkshopError::InvalidInput),
        }
        Ok(())
    }
}

fn project_id(patch: &ProjectPatch) -> &str {
    match patch {
        ProjectPatch::Task { project_id, .. }
        | ProjectPatch::Profile { project_id, .. }
        | ProjectPatch::Placement { project_id, .. }
        | ProjectPatch::ContextSlot { project_id, .. }
        | ProjectPatch::ContextDocFix { project_id, .. }
        | ProjectPatch::ContextDocPromotion { project_id, .. } => project_id,
    }
}

async fn apply_patch(owner: &dyn PatchOwner, patch: &ProjectPatch) -> Result<(), WorkshopError> {
    if matches!(
        patch,
        ProjectPatch::Placement {
            target: PlacementTarget::Task { .. },
            machine: None,
            ..
        }
    ) {
        return Err(WorkshopError::InvalidInput);
    }
    let current = owner.current(patch).await?;
    let stale = match (patch, &current) {
        (ProjectPatch::Task { .. }, Current::TaskRevision) => false,
        (ProjectPatch::ContextDocFix { .. } | ProjectPatch::ContextDocPromotion { .. }, Current::ContextDocument) => {
            false
        }
        (ProjectPatch::Profile { expected_settings, .. }, Current::Profile { settings, .. }) => {
            expected_settings != settings
        }
        (ProjectPatch::Placement { expected_machine, .. }, Current::Placement { machine }) => {
            expected_machine.as_ref().map(ToString::to_string) != *machine
        }
        (ProjectPatch::ContextSlot { expected_value, .. }, Current::Slot(value)) => expected_value != value,
        _ => return Err(WorkshopError::InvalidInput),
    };
    if stale {
        return Err(WorkshopError::StaleTarget);
    }
    owner.apply(patch, current).await
}

impl Actor {
    pub(super) async fn propose_project_patch(
        &self,
        room: WorkshopRoom,
        patch: ProjectPatch,
        rationale: String,
        attribution: Attribution,
    ) -> Result<Uuid, WorkshopError> {
        if rationale.trim().is_empty() {
            return Err(WorkshopError::InvalidInput);
        }
        let (path, valid) = match &patch {
            ProjectPatch::ContextDocFix { path, content, .. } => (Some(path), content.len() <= 1024 * 1024),
            ProjectPatch::ContextDocPromotion {
                path, source, target, ..
            } => (Some(path), source != target),
            _ => (None, true),
        };
        if !valid
            || path.is_some_and(|path| {
                path.trim().is_empty()
                    || Path::new(path)
                        .components()
                        .any(|part| !matches!(part, Component::Normal(_)))
            })
        {
            return Err(WorkshopError::InvalidInput);
        }
        let id = Uuid::new_v4();
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                INSERT,
                (
                    id.to_string(),
                    project_id(&patch),
                    serde_json::to_string(&patch)?,
                    room.as_str(),
                    rationale,
                    serde_json::to_string(&attribution)?,
                    chrono::Utc::now().timestamp(),
                ),
            )
            .await?;
        Ok(id)
    }

    pub(super) async fn list_project_patches(
        &self,
        project: Option<&str>,
        status: Option<ProjectPatchStatus>,
    ) -> Result<Vec<ProjectPatchRow>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST, (project, status.map(ProjectPatchStatus::as_str)))
            .await?;
        let mut patches = Vec::new();
        while let Some(row) = rows.next().await? {
            patches.push(ProjectPatchRow {
                id: Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| WorkshopError::InvalidInput)?,
                project_id: row.get(1)?,
                patch: serde_json::from_str(&row.get::<String>(2)?)?,
                room: WorkshopRoom::from_db(&row.get::<String>(3)?)?,
                rationale: row.get(4)?,
                attribution: serde_json::from_str(&row.get::<String>(5)?)?,
                status: ProjectPatchStatus::from_db(&row.get::<String>(6)?)?,
                reason: row.get(7)?,
                created_at: row.get(8)?,
            });
        }
        Ok(patches)
    }

    pub(super) async fn dismiss_project_patch(&self, id: Uuid) -> Result<(), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        if connection.execute(DISMISS, (id.to_string(),)).await? != 1 {
            return Err(WorkshopError::InvalidTransition);
        }
        Ok(())
    }

    pub(super) async fn approve_project_patch(&self, id: Uuid) -> Result<Uuid, WorkshopError> {
        let owner = BusOwner {
            context: &self.bus_context,
            project: &self._project,
        };
        self.approve_project_patch_with(&owner, id).await
    }

    pub(super) async fn approve_project_patch_with(
        &self,
        owner: &dyn PatchOwner,
        id: Uuid,
    ) -> Result<Uuid, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LOAD, (id.to_string(),)).await?;
        let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
        let patch: ProjectPatch = serde_json::from_str(&row.get::<String>(0)?)?;
        if row.get::<String>(1)? != "proposed" {
            return Err(WorkshopError::InvalidTransition);
        }
        drop(rows);
        if connection.execute(CLAIM, (id.to_string(),)).await? != 1 {
            return Err(WorkshopError::InvalidTransition);
        }
        let result = apply_patch(owner, &patch).await;
        let (status, reason) = match &result {
            Ok(()) => ("applied", None),
            Err(WorkshopError::StaleTarget) => ("stale", Some("stale_target")),
            Err(error) => ("failed", Some(error.rpc_code())),
        };
        connection
            .execute(FINISH, (id.to_string(), status, reason))
            .await?;
        result.map(|()| id)
    }
}

// --- project patch (subtask 13) ---
#[cfg(test)]
mod tests {
    use super::{Actor, Attribution, Current, PatchOwner, PlacementTarget, ProjectPatch, WorkshopError, WorkshopRoom};
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use async_trait::async_trait;
    use aves::bus::BusRpcContext;
    use aves::flow::{FlowDefinition, FlowId};
    use aves::runtime::ServiceReader;
    use aves::utils::database::connect_database;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::mpsc;
    use uuid::Uuid;

    struct Fake {
        current: Current,
        stale_task: bool,
        calls: AtomicUsize,
        reject: bool,
    }
    #[async_trait]
    impl PatchOwner for Fake {
        async fn current(&self, _: &ProjectPatch) -> Result<Current, WorkshopError> {
            if self.reject {
                return Err(WorkshopError::InvalidInput);
            }
            Ok(self.current.clone())
        }
        async fn apply(&self, _: &ProjectPatch, _: Current) -> Result<(), WorkshopError> {
            if self.stale_task {
                return Err(WorkshopError::StaleTarget);
            }
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn actor(path: &std::path::Path) -> Actor {
        let (_, requests) = mpsc::channel(1);
        let (broadcasts, _) = mpsc::channel(1);
        let (_, observer) = mpsc::channel(1);
        Actor::new(
            path.to_path_buf(),
            BusRpcContext::unavailable(),
            requests,
            broadcasts,
            ServiceReader::from_published_test_service(crate::user::unavailable_test_service()),
            ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
            observer,
        )
    }

    fn patches() -> Vec<(ProjectPatch, Current, Current)> {
        let flow_id = FlowId(Uuid::from_u128(1));
        let definition = FlowDefinition {
            flow_id, name: "candidate".into(), revision: 1,
            graph: serde_json::from_value(json!({"version":1,"root":{"type":"Leaf","node":{"node_kind":"EchoNode","id":Uuid::from_u128(2),"label":"echo","constraints":{"runtime":{},"capabilities":[]},"data_space":{"code_paths":[],"state_paths":[]},"configuration":{},"inputs":[],"outputs":[]}}})).unwrap(),
            blackboard_defaults: json!({}), editor_metadata: json!({}), automatic_enabled: false, workspace_mappings: Vec::new(),
        };
        let machine = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
        vec![
            (
                ProjectPatch::Task {
                    project_id: "p".into(),
                    task_flow_id: flow_id,
                    expected_revision: 1,
                    schedule: "* * * * *".into(),
                    definition,
                },
                Current::TaskRevision,
                Current::TaskRevision,
            ),
            (
                ProjectPatch::Profile {
                    project_id: "p".into(),
                    profile_id: Uuid::from_u128(3),
                    expected_settings: json!({"a":1}),
                    settings: json!({"a":2}),
                },
                Current::Profile {
                    name: "name".into(),
                    settings: json!({"a":1}),
                },
                Current::Profile {
                    name: "name".into(),
                    settings: json!({"a":3}),
                },
            ),
            (
                ProjectPatch::Placement {
                    project_id: "p".into(),
                    target: PlacementTarget::Task { task_flow_id: flow_id },
                    expected_machine: None,
                    machine: Some(machine),
                },
                Current::Placement { machine: None },
                Current::Placement {
                    machine: Some("other".into()),
                },
            ),
            (
                ProjectPatch::Placement {
                    project_id: "p".into(),
                    target: PlacementTarget::Stage {
                        ticket_id: "t".into(),
                        stage: 0,
                    },
                    expected_machine: None,
                    machine: None,
                },
                Current::Placement { machine: None },
                Current::Placement {
                    machine: Some("other".into()),
                },
            ),
            (
                ProjectPatch::ContextSlot {
                    project_id: "p".into(),
                    slot_name: "slot".into(),
                    expected_value: None,
                    value: json!(2),
                },
                Current::Slot(None),
                Current::Slot(Some(json!(1))),
            ),
        ]
    }

    async fn propose(actor: &Actor, patch: ProjectPatch) -> Uuid {
        actor
            .propose_project_patch(
                WorkshopRoom::Tasks,
                patch,
                "reason".into(),
                Attribution {
                    session_id: None,
                    provider: None,
                    agent: None,
                },
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn approved_and_stale_patches_record_outcomes_without_extra_mutations() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        for (patch, current, stale) in patches() {
            let fake = Fake {
                current,
                stale_task: false,
                calls: AtomicUsize::new(0),
                reject: false,
            };
            let id = propose(&actor, patch.clone()).await;
            assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
            actor.approve_project_patch_with(&fake, id).await.unwrap();
            assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
            assert!(matches!(
                actor.approve_project_patch_with(&fake, id).await,
                Err(WorkshopError::InvalidTransition)
            ));
            assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
            let db = open_local_db(dir.path()).await.unwrap();
            let connection = connect_database(&db).await.unwrap();
            let mut rows = connection
                .query(
                    "SELECT status FROM workshop_project_patches WHERE id = ?1",
                    (id.to_string(),),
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
                "applied"
            );
            let fake = Fake {
                current: stale,
                stale_task: matches!(patch, ProjectPatch::Task { .. }),
                calls: AtomicUsize::new(0),
                reject: false,
            };
            let stale_id = propose(&actor, patch).await;
            assert!(matches!(
                actor.approve_project_patch_with(&fake, stale_id).await,
                Err(WorkshopError::StaleTarget)
            ));
            assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test]
    async fn unassigned_profile_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let (patch, current, _) = patches().remove(1);
        let fake = Fake {
            current,
            stale_task: false,
            calls: AtomicUsize::new(0),
            reject: true,
        };
        let actor = actor(dir.path());
        let id = propose(&actor, patch).await;
        assert!(matches!(
            actor.approve_project_patch_with(&fake, id).await,
            Err(WorkshopError::InvalidInput)
        ));
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    }
}
