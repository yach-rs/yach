//! Apply publication revisions without modifying existing profiles.
//!
//! Publishing records associations in its operation row when the Workshop pin
//! matches; publication does not write `workshop_launch_uses`.

use async_trait::async_trait;
use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use uuid::Uuid;

use super::actor::Actor;
use super::apply::{AppliedTarget, ApplyContext, ApplyFailure, RoomApplier};
use super::types::{LinkRow, PublicationPayload, RoomPayload, WorkRevision, WorkshopError};
use crate::publishing::{
    CreateProfileInput, DeleteProfileInput, MaterializeInput, PublishingError, SetProfileProjectsInput,
    dispatch_create_profile, dispatch_delete_profile, dispatch_materialize, dispatch_set_profile_projects,
};
use crate::ticket::{ProjectId, PublicationPin};
use crate::utils::database::open_local_db;

const LINKED_PIN: &str = include_str!("queries/linked_publication_pin.sql");

// --- publication apply (subtask 10) ---
pub(super) struct PublicationApplier;

#[async_trait]
impl RoomApplier for PublicationApplier {
    async fn apply(
        &self,
        ctx: &ApplyContext<'_>,
        link: &LinkRow,
        revision: &WorkRevision,
    ) -> Result<AppliedTarget, ApplyFailure> {
        apply_with(ctx.bus_context, link, revision).await
    }
}

#[async_trait]
trait PublicationWrites: Sync {
    async fn create(&self, name: String, payload: &PublicationPayload, project: &str) -> Result<Uuid, ApplyFailure>;
}

#[async_trait]
impl PublicationWrites for BusRpcContext {
    async fn create(&self, name: String, payload: &PublicationPayload, project: &str) -> Result<Uuid, ApplyFailure> {
        let profile = dispatch_create_profile(
            self,
            CreateProfileInput {
                name,
                provider: payload.provider.clone(),
                settings: payload.settings.clone(),
            },
        )
        .await
        .map_err(|error| match error {
            PublishingError::ProfileNameTaken => ApplyFailure::PublicationNameTaken,
            _ => ApplyFailure::PublicationUnavailable,
        })?
        .profile;
        if dispatch_set_profile_projects(
            self,
            SetProfileProjectsInput {
                profile_id: profile.id,
                project_ids: vec![ProjectId(project.to_owned())],
            },
        )
        .await
        .is_err()
        {
            if dispatch_delete_profile(self, DeleteProfileInput { id: profile.id })
                .await
                .is_err()
            {
                tracing::warn!(profile_id = %profile.id, "Failed to remove unassigned Workshop publication profile");
            }
            return Err(ApplyFailure::PublicationUnavailable);
        }
        Ok(profile.id)
    }
}

async fn apply_with(
    writes: &dyn PublicationWrites,
    link: &LinkRow,
    revision: &WorkRevision,
) -> Result<AppliedTarget, ApplyFailure> {
    let RoomPayload::Publication(payload) = &revision.payload else {
        return Err(ApplyFailure::InvalidPublication);
    };
    let item = link
        .work_item_id
        .get(..8)
        .ok_or(ApplyFailure::InvalidPublication)?;
    let id = link.id.get(..8).ok_or(ApplyFailure::InvalidPublication)?;
    let name = [
        "workshop-publication-",
        item,
        "-",
        id,
        "-",
        &revision.revision.to_string(),
    ]
    .concat();
    let profile_id = writes.create(name, payload, &link.project_id).await?;
    Ok(AppliedTarget::Publication { profile_id })
}

impl Actor {
    /// Returns the latest applied linked publication, if any. Publishing records
    /// matching operation associations; no Workshop launch-use row is written.
    pub(super) async fn get_linked_publication_pin(
        &self,
        project: &str,
    ) -> Result<Option<PublicationPin>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LINKED_PIN, (project,)).await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        let link: String = row.get(0)?;
        let item: String = row.get(1)?;
        let revision: i64 = row.get(2)?;
        let payload: String = row.get(3)?;
        let target: String = row.get(4)?;
        drop(rows);
        let RoomPayload::Publication(payload) = RoomPayload::decode(&payload)? else {
            return Err(WorkshopError::InvalidInput);
        };
        let AppliedTarget::Publication { profile_id } = serde_json::from_str(&target)? else {
            return Err(WorkshopError::InvalidInput);
        };
        let output = dispatch_materialize(
            &self.bus_context,
            MaterializeInput {
                profile_id,
                project_id: ProjectId(project.to_owned()),
            },
        )
        .await?;
        Ok(Some(PublicationPin {
            adoption_id: Uuid::parse_str(&link).map_err(|_| WorkshopError::InvalidInput)?,
            work_item_id: Uuid::parse_str(&item).map_err(|_| WorkshopError::InvalidInput)?,
            revision,
            destination: payload.destination,
            node_kind: output.materialized.node_kind,
            node_configuration: output.materialized.node_configuration,
        }))
    }
}

// --- publication apply (subtask 10) ---
#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::{ApplyFailure, PublicationPayload, PublicationWrites, apply_with};
    use crate::workshop::types::{AppliedTarget, LinkMode, LinkRow, RoomPayload, WorkRevision};

    struct Fake {
        calls: Mutex<Vec<(String, String, Value)>>,
        result: Result<Uuid, ()>,
    }

    #[async_trait]
    impl PublicationWrites for Fake {
        async fn create(
            &self,
            name: String,
            payload: &PublicationPayload,
            project: &str,
        ) -> Result<Uuid, ApplyFailure> {
            self.calls
                .lock()
                .unwrap()
                .push((name, project.to_owned(), payload.settings.clone()));
            self.result.map_err(|()| ApplyFailure::PublicationNameTaken)
        }
    }

    fn link() -> LinkRow {
        LinkRow {
            id: "11111111-1111-1111-1111-111111111111".into(),
            work_item_id: "22222222-2222-2222-2222-222222222222".into(),
            project_id: "project".into(),
            mode: LinkMode::Linked,
            detached: false,
            last_applied_revision: Some(1),
            current_revision: 2,
            pending_revision: Some(2),
            pending_reason: None,
            pending_reason_code: None,
            journal_step: None,
            journal: None,
            target: Some(AppliedTarget::Publication {
                profile_id: Uuid::parse_str("33333333-3333-3333-3333-333333333333").unwrap(),
            }),
            created_at: 0,
            updated_at: 0,
        }
    }

    fn revision() -> WorkRevision {
        WorkRevision {
            id: "revision".into(),
            work_item_id: link().work_item_id,
            revision: 2,
            payload: RoomPayload::Publication(PublicationPayload {
                payload_version: 1,
                provider: "test".into(),
                destination: "remote".into(),
                settings: json!({"key":"value"}),
            }),
            payload_version: 1,
            trial_id: None,
            created_at: 0,
        }
    }

    #[tokio::test]
    async fn application_creates_new_project_scoped_profile() {
        let profile = Uuid::parse_str("44444444-4444-4444-4444-444444444444").unwrap();
        let fake = Fake {
            calls: Mutex::new(Vec::new()),
            result: Ok(profile),
        };
        let target = apply_with(&fake, &link(), &revision()).await.unwrap();
        assert_eq!(target, AppliedTarget::Publication { profile_id: profile });
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, "project");
        assert_eq!(calls[0].2, json!({"key":"value"}));
    }

    #[tokio::test]
    async fn name_collision_does_not_replace_previous_target() {
        let fake = Fake {
            calls: Mutex::new(Vec::new()),
            result: Err(()),
        };
        let link = link();
        assert!(matches!(
            apply_with(&fake, &link, &revision()).await,
            Err(ApplyFailure::PublicationNameTaken)
        ));
        assert_eq!(
            link.target,
            Some(AppliedTarget::Publication {
                profile_id: Uuid::parse_str("33333333-3333-3333-3333-333333333333").unwrap()
            })
        );
    }

    #[tokio::test]
    async fn linked_pin_query_uses_last_applied_revision() {
        use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
        use aves::utils::database::connect_database;

        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
            .await
            .unwrap();
        connection.execute("INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES ('item', 'publication', 2, 1)", ()).await.unwrap();
        connection.execute("INSERT INTO workshop_work_revisions (id, work_item_id, revision, payload_json, payload_version, created_at) VALUES ('old', 'item', 1, 'old payload', 1, 1), ('new', 'item', 2, 'new payload', 1, 2)", ()).await.unwrap();
        connection.execute("INSERT INTO workshop_links (id, work_item_id, project_id, mode, last_applied_revision, applied_at, target_json, created_at, updated_at) VALUES ('link', 'item', 'project', 'linked', 1, 4, '{}', 1, 1)", ()).await.unwrap();
        let mut rows = connection
            .query(super::LINKED_PIN, ("project",))
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<i64>(2).unwrap(), 1);
        assert_eq!(row.get::<String>(3).unwrap(), "old payload");
    }
}
