use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::bus::BusRpcContext;
use aves::config::{
    GetConfigSectionInput, SaveConfigSectionInput, dispatch_get_config_section, dispatch_save_config_section,
};
use aves::flow::{FlowId, ListFlowsInput, dispatch_list_flows};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::application_ui::labels::ticket as labels;
use crate::utils::database::open_local_db;

use super::storage_error::TicketStorageError as ReadinessError;
use super::types::TicketError;
use crate::project::{ListProjectPermissionSetsInput, dispatch_list_project_permission_sets};

pub(crate) struct CapabilityStore {
    pub(crate) config_dir: PathBuf,
    pub(crate) bus_requests: BusRpcContext,
}

pub(crate) const CAPABILITIES_SECTION: &str = "ticket_capabilities";

/// User-owned global custom definitions; seeded identities remain in migration 0002.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct CapabilitySettings {
    pub(crate) definitions: Vec<PermissionSet>,
}

const LIST_PERMISSION_SETS_SQL: &str = include_str!("queries/list_permission_sets.sql");
const INSERT_PERMISSION_SET_SQL: &str = include_str!("queries/insert_permission_set.sql");
const FIND_PERMISSION_SET_SQL: &str = include_str!("queries/find_permission_set.sql");
const UPSERT_FLOW_GRANT_SQL: &str = include_str!("queries/upsert_flow_permission_grant.sql");
const LIST_FLOW_GRANTS_SQL: &str = include_str!("queries/list_flow_permission_grants.sql");

/// A harness-neutral permission-set definition stored by Yach.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PermissionSet {
    pub id: String,
    pub name: String,
    pub is_platform_default: bool,
    pub created_at: i64,
}

/// A flow's explicit granted or withheld state for one permission set.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FlowPermissionGrant {
    #[schemars(with = "String")]
    pub flow_id: FlowId,
    pub permission_set_id: String,
    pub granted: bool,
}

impl PermissionSet {
    fn display_name(&self) -> &str {
        if !self.is_platform_default {
            return &self.name;
        }
        match self.id.as_str() {
            "read-only" => labels::PERMISSION_READ_ONLY,
            "build" => labels::PERMISSION_BUILD,
            "forge-write" => labels::PERMISSION_FORGE_WRITE,
            "registry-publish" => labels::PERMISSION_REGISTRY_PUBLISH,
            "destructive-git" => labels::PERMISSION_DESTRUCTIVE_GIT,
            _ => &self.name,
        }
    }
}

impl CapabilityStore {
    /// Resolve project overrides over global and seeded definitions without applying policy.
    pub(crate) async fn resolve_project(&self, project_id: String) -> Result<Vec<PermissionSet>, TicketError> {
        let mut sets = self.list_permission_sets().await?;
        let overrides =
            dispatch_list_project_permission_sets(&self.bus_requests, ListProjectPermissionSetsInput { project_id })
                .await
                .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        for override_set in overrides.permission_sets {
            let definition = PermissionSet {
                id: override_set.id,
                name: override_set.name,
                is_platform_default: false,
                created_at: override_set.created_at,
            };
            if let Some(existing) = sets.iter_mut().find(|set| set.id == definition.id) {
                *existing = definition;
            } else {
                sets.push(definition);
            }
        }
        Ok(sets)
    }

    /// Record resolved grants against a newly composed child Flow.
    pub(crate) async fn attach_project(
        &self,
        project_id: String,
        flow_id: FlowId,
        ids: Vec<String>,
    ) -> Result<Vec<FlowPermissionGrant>, TicketError> {
        let definitions = self.resolve_project(project_id).await?;
        for id in &ids {
            if !definitions.iter().any(|set| set.id == *id) {
                return Err(ReadinessError::PermissionSetNotFound.into());
            }
        }
        let flows = dispatch_list_flows(&self.bus_requests, ListFlowsInput {})
            .await
            .map_err(ReadinessError::from)?;
        if !flows.flows.iter().any(|flow| flow.flow_id == flow_id) {
            return Err(ReadinessError::FlowNotFound.into());
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let mut grants = Vec::with_capacity(ids.len());
        for id in ids {
            let definition = definitions
                .iter()
                .find(|set| set.id == id)
                .ok_or(ReadinessError::PermissionSetNotFound)?;
            transaction
                .execute(
                    INSERT_PERMISSION_SET_SQL,
                    (definition.id.as_str(), definition.id.as_str(), -1_i64),
                )
                .await?;
            transaction
                .execute(UPSERT_FLOW_GRANT_SQL, (flow_id.to_string(), id.as_str(), 1_i64))
                .await?;
            grants.push(FlowPermissionGrant {
                flow_id,
                permission_set_id: id,
                granted: true,
            });
        }
        transaction.commit().await?;
        Ok(grants)
    }
    /// Lists the stored definitions, using catalog display names for platform defaults.
    pub(crate) async fn list_permission_sets(&self) -> Result<Vec<PermissionSet>, ReadinessError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_PERMISSION_SETS_SQL, ()).await?;
        let mut sets = Vec::new();
        while let Some(row) = rows.next().await? {
            let mut set = PermissionSet {
                id: row.get(0)?,
                name: row.get(1)?,
                is_platform_default: row.get::<i64>(2)? != 0,
                created_at: row.get(3)?,
            };
            if !set.is_platform_default && set.created_at == -1 {
                continue;
            }
            if set.is_platform_default {
                set.name = set.display_name().to_owned();
            }
            sets.push(set);
        }
        let settings = self.global_settings().await?;
        for definition in settings.definitions {
            if let Some(existing) = sets
                .iter_mut()
                .find(|set| set.id == definition.id && !set.is_platform_default)
            {
                *existing = definition;
            } else if !sets.iter().any(|set| set.id == definition.id) {
                sets.push(definition);
            }
        }
        Ok(sets)
    }

    async fn global_settings(&self) -> Result<CapabilitySettings, ReadinessError> {
        let section = dispatch_get_config_section(
            &self.bus_requests,
            GetConfigSectionInput {
                section: CAPABILITIES_SECTION.to_owned(),
            },
        )
        .await?;
        Ok(serde_json::from_value(section.value)?)
    }

    /// Adds one user-defined set without introducing code-level policy.
    pub(crate) async fn add_permission_set(&self, id: String, name: String) -> Result<PermissionSet, ReadinessError> {
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ReadinessError::Clock)?
            .as_secs();
        let created_at = i64::try_from(created_at).map_err(|_| ReadinessError::Clock)?;
        if self
            .list_permission_sets()
            .await?
            .iter()
            .any(|set| set.id == id)
        {
            return Err(ReadinessError::PermissionSetExists);
        }
        let permission_set = PermissionSet {
            id,
            name,
            is_platform_default: false,
            created_at,
        };
        let mut settings = self.global_settings().await?;
        settings.definitions.push(permission_set.clone());
        dispatch_save_config_section(
            &self.bus_requests,
            SaveConfigSectionInput {
                section: CAPABILITIES_SECTION.to_owned(),
                value: serde_json::to_value(settings)?,
            },
        )
        .await?;
        Ok(permission_set)
    }

    /// Grants or withholds a set for an existing Flow, replacing its prior state.
    pub(crate) async fn set_flow_permission_grant(
        &self,
        flow_id: FlowId,
        permission_set_id: String,
        granted: bool,
    ) -> Result<FlowPermissionGrant, ReadinessError> {
        let flows = dispatch_list_flows(&self.bus_requests, ListFlowsInput {}).await?;
        if !flows.flows.iter().any(|flow| flow.flow_id == flow_id) {
            return Err(ReadinessError::FlowNotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(FIND_PERMISSION_SET_SQL, (permission_set_id.as_str(),))
            .await?;
        let stored = rows.next().await?;
        if stored.as_ref().map(|row| row.get::<i64>(1)).transpose()? == Some(-1) || stored.is_none() {
            let settings = self.global_settings().await?;
            let definition = settings
                .definitions
                .iter()
                .find(|set| set.id == permission_set_id)
                .ok_or(ReadinessError::PermissionSetNotFound)?;
            connection
                .execute(
                    INSERT_PERMISSION_SET_SQL,
                    (definition.id.as_str(), definition.id.as_str(), -1_i64),
                )
                .await?;
        }
        connection
            .execute(
                UPSERT_FLOW_GRANT_SQL,
                (flow_id.to_string(), permission_set_id.as_str(), i64::from(granted)),
            )
            .await?;
        Ok(FlowPermissionGrant {
            flow_id,
            permission_set_id,
            granted,
        })
    }

    /// Marks one permission set as granted for an existing Flow.
    pub(crate) async fn grant_permission_set_to_flow(
        &self,
        flow_id: FlowId,
        permission_set_id: String,
    ) -> Result<FlowPermissionGrant, ReadinessError> {
        self.set_flow_permission_grant(flow_id, permission_set_id, true)
            .await
    }

    /// Marks one permission set as withheld for an existing Flow.
    pub(crate) async fn withhold_permission_set_from_flow(
        &self,
        flow_id: FlowId,
        permission_set_id: String,
    ) -> Result<FlowPermissionGrant, ReadinessError> {
        self.set_flow_permission_grant(flow_id, permission_set_id, false)
            .await
    }

    /// Lists a Flow's persisted grant and withhold decisions.
    pub(crate) async fn flow_permission_grants(
        &self,
        flow_id: FlowId,
    ) -> Result<Vec<FlowPermissionGrant>, ReadinessError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_FLOW_GRANTS_SQL, (flow_id.to_string(),))
            .await?;
        let mut grants = Vec::new();
        while let Some(row) = rows.next().await? {
            grants.push(FlowPermissionGrant {
                flow_id: FlowId(
                    Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ReadinessError::InvalidFlowPermissionGrant)?,
                ),
                permission_set_id: row.get(1)?,
                granted: row.get::<i64>(2)? != 0,
            });
        }
        Ok(grants)
    }
}

#[cfg(test)]
mod tests {
    use aves::utils::database::connect_database;
    use tempfile::tempdir;

    use crate::utils::database::{apply_all_migrations, open_local_db};

    use super::{LIST_FLOW_GRANTS_SQL, UPSERT_FLOW_GRANT_SQL};

    #[tokio::test]
    async fn migration_seeds_the_five_stable_permission_set_ids() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query("SELECT id FROM permission_sets ORDER BY id", ())
            .await
            .unwrap();
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await.unwrap() {
            ids.push(row.get::<String>(0).unwrap());
        }

        assert_eq!(
            ids,
            vec![
                "build".to_owned(),
                "destructive-git".to_owned(),
                "forge-write".to_owned(),
                "read-only".to_owned(),
                "registry-publish".to_owned(),
            ]
        );
    }

    #[tokio::test]
    async fn flow_permission_decisions_survive_reopening_the_database() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        {
            let database = open_local_db(directory.path()).await.unwrap();
            let connection = connect_database(&database).await.unwrap();
            connection
                .execute(UPSERT_FLOW_GRANT_SQL, ("flow-1", "build", 0_i64))
                .await
                .unwrap();
        }
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(LIST_FLOW_GRANTS_SQL, ("flow-1",))
            .await
            .unwrap();
        let grant = rows.next().await.unwrap().unwrap();

        assert_eq!(grant.get::<String>(0).unwrap(), "flow-1");
        assert_eq!(grant.get::<String>(1).unwrap(), "build");
        assert_eq!(grant.get::<i64>(2).unwrap(), 0);
        assert!(rows.next().await.unwrap().is_none());
    }
}
