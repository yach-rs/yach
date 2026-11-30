use std::collections::BTreeMap;

use aves::utils::database::connect_database;
use serde_json::Value;

use crate::ticket::ListProjectTicketIdsInput;
use crate::utils::database::open_local_db;

use super::actor::Actor;
use super::messages::ProjectResponse;
use super::types::{
    CommitInstructions, ProjectError, ProjectPermissionSet, ProjectSlotDefinition, created_at, validate_slot_value,
};

const UPSERT_SLOT_DEFINITION_SQL: &str = include_str!("queries/upsert_slot_definition.sql");
const UPSERT_PROJECT_SLOT_VALUE_SQL: &str = include_str!("queries/upsert_project_slot_value.sql");
const LIST_PROJECT_SLOT_VALUES_SQL: &str = include_str!("queries/list_project_slot_values.sql");
const UPSERT_PROJECT_PERMISSION_SET_SQL: &str = include_str!("queries/upsert_project_permission_set.sql");
const LIST_PROJECT_PERMISSION_SETS_SQL: &str = include_str!("queries/list_project_permission_sets.sql");
const FIND_PROJECT_PERMISSION_SET_SQL: &str = include_str!("queries/find_project_permission_set.sql");
const LIST_SLOT_DEFINITIONS_SQL: &str = include_str!("queries/list_slot_definitions.sql");
const COMMIT_INSTRUCTIONS_GET_SQL: &str = include_str!("queries/commit_instructions_get.sql");
const COMMIT_INSTRUCTIONS_SET_SQL: &str = include_str!("queries/commit_instructions_set.sql");

impl Actor {
    pub(super) async fn get_commit_instructions(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(COMMIT_INSTRUCTIONS_GET_SQL, (project_id.as_str(),))
            .await?;
        let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
        let text: Option<String> = row.get(0)?;
        Ok(ProjectResponse::CommitInstructionsRead {
            instructions: CommitInstructions {
                text: text.filter(|text| !text.is_empty()),
            },
        })
    }

    pub(super) async fn set_commit_instructions(
        &self,
        project_id: String,
        text: String,
    ) -> Result<ProjectResponse, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let count = connection
            .execute(COMMIT_INSTRUCTIONS_SET_SQL, (text.as_str(), project_id.as_str()))
            .await?;
        if count == 0 {
            return Err(ProjectError::NotFound);
        }
        Ok(ProjectResponse::CommitInstructionsSet)
    }

    pub(super) async fn list_slot_definitions(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_SLOT_DEFINITIONS_SQL, (project_id.as_str(),))
            .await?;
        let mut definitions = Vec::new();
        while let Some(row) = rows.next().await? {
            definitions.push(ProjectSlotDefinition {
                name: row.get(0)?,
                schema: serde_json::from_str(&row.get::<String>(1)?)?,
            });
        }
        Ok(ProjectResponse::ProjectSlotDefinitionsListed { definitions })
    }

    pub(super) async fn upsert_slot_definition(
        &self,
        project_id: String,
        name: String,
        schema: Value,
    ) -> Result<ProjectResponse, ProjectError> {
        if name.trim().is_empty() {
            return Err(ProjectError::SlotNameRequired);
        }
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        jsonschema::options()
            .offline()
            .build(&schema)
            .map_err(|error| ProjectError::InvalidSchema(Box::new(error)))?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(
                UPSERT_SLOT_DEFINITION_SQL,
                (project_id.as_str(), name.as_str(), schema.to_string()),
            )
            .await?;
        Ok(ProjectResponse::ProjectSlotDefinitionUpserted {
            definition: ProjectSlotDefinition { name, schema },
        })
    }

    pub(super) async fn upsert_project_slot_value(
        &self,
        project_id: String,
        name: String,
        value: Value,
    ) -> Result<ProjectResponse, ProjectError> {
        let ProjectResponse::ProjectSlotDefinitionsListed { definitions } =
            self.list_slot_definitions(project_id.clone()).await?
        else {
            unreachable!()
        };
        let definition = definitions
            .iter()
            .find(|definition| definition.name == name)
            .ok_or(ProjectError::SlotNotFound)?;
        validate_slot_value(&definition.schema, &value)?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(
                UPSERT_PROJECT_SLOT_VALUE_SQL,
                (project_id.as_str(), name.as_str(), value.to_string()),
            )
            .await?;
        Ok(ProjectResponse::ProjectSlotValueUpserted { name, value })
    }

    pub(super) async fn list_project_slot_values(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_PROJECT_SLOT_VALUES_SQL, (project_id.as_str(),))
            .await?;
        let mut values = BTreeMap::new();
        while let Some(row) = rows.next().await? {
            values.insert(row.get(0)?, serde_json::from_str(&row.get::<String>(1)?)?);
        }
        Ok(ProjectResponse::ProjectSlotValuesListed { values })
    }

    pub(super) async fn define_permission_set(
        &self,
        project_id: String,
        id: String,
        name: String,
    ) -> Result<ProjectResponse, ProjectError> {
        if id.trim().is_empty() || name.trim().is_empty() {
            return Err(ProjectError::PermissionSetRequired);
        }
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                UPSERT_PROJECT_PERMISSION_SET_SQL,
                (project_id.as_str(), id.as_str(), name.as_str(), created_at()?),
            )
            .await?;
        let mut rows = connection
            .query(FIND_PROJECT_PERMISSION_SET_SQL, (project_id.as_str(), id.as_str()))
            .await?;
        let row = rows
            .next()
            .await?
            .ok_or(ProjectError::PermissionSetNotFound)?;
        let permission_set = ProjectPermissionSet {
            id: row.get(0)?,
            name: row.get(1)?,
            created_at: row.get(2)?,
        };
        Ok(ProjectResponse::ProjectPermissionSetDefined { permission_set })
    }

    pub(super) async fn list_permission_sets(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_PROJECT_PERMISSION_SETS_SQL, (project_id.as_str(),))
            .await?;
        let mut permission_sets = Vec::new();
        while let Some(row) = rows.next().await? {
            permission_sets.push(ProjectPermissionSet {
                id: row.get(0)?,
                name: row.get(1)?,
                created_at: row.get(2)?,
            });
        }
        Ok(ProjectResponse::ProjectPermissionSetsListed { permission_sets })
    }

    /// Reads ticket identities through the Ticket-owned service.
    pub(super) async fn list_project_tickets(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let service = self
            .tickets
            .get()
            .ok_or(ProjectError::TicketServiceUnavailable)?;
        let output = service
            .list_project_ticket_ids(ListProjectTicketIdsInput { project_id })
            .await?;
        Ok(ProjectResponse::ProjectTicketsListed {
            ticket_ids: output.ticket_ids,
        })
    }
}
