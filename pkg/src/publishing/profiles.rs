use aves::utils::database::connect_database;
use serde_json::Value;
use turso::{Connection, Row, transaction::TransactionBehavior};
use uuid::Uuid;

use crate::enclave::{CredentialKind, CredentialMetadata, ListPublishingCredentialsInput};
use crate::ticket::ProjectId;
use crate::utils::database::open_local_db;

use super::actor::Actor;
use super::providers::{self, FactInputs, QueryContext};
use super::types::{
    ConfigurationFacts, CredentialGrant, CredentialSummary, Materialized, Profile, ProviderInfo, PublishingError,
};

const CREATE_PROFILE: &str = include_str!("queries/create_profile.sql");
const UPDATE_PROFILE: &str = include_str!("queries/update_profile.sql");
const DELETE_PROFILE: &str = include_str!("queries/delete_profile.sql");
const GET_PROFILE: &str = include_str!("queries/get_profile.sql");
const LIST_PROFILES: &str = include_str!("queries/list_profiles.sql");
const LIST_PROJECTS: &str = include_str!("queries/list_profile_projects.sql");
const DELETE_PROJECTS: &str = include_str!("queries/delete_profile_projects.sql");
const INSERT_PROJECT: &str = include_str!("queries/insert_profile_project.sql");
const SET_GRANT: &str = include_str!("queries/set_credential_grant.sql");
const REMOVE_GRANT: &str = include_str!("queries/remove_credential_grant.sql");
const LIST_GRANTS: &str = include_str!("queries/list_credential_grants.sql");

impl Actor {
    fn read_profile(row: &Row) -> Result<Profile, PublishingError> {
        let id: String = row.get(0)?;
        let settings: String = row.get(3)?;
        Ok(Profile {
            id: Uuid::parse_str(&id)?,
            name: row.get(1)?,
            provider: row.get(2)?,
            settings: serde_json::from_str(&settings)?,
            project_ids: Vec::new(),
        })
    }

    async fn get_profile(connection: &Connection, id: Uuid) -> Result<Profile, PublishingError> {
        let mut rows = connection.query(GET_PROFILE, (id.to_string(),)).await?;
        let row = rows.next().await?.ok_or(PublishingError::ProfileNotFound)?;
        Self::read_profile(&row)
    }

    async fn profile_projects(connection: &Connection, id: Uuid) -> Result<Vec<ProjectId>, PublishingError> {
        let mut rows = connection.query(LIST_PROJECTS, (id.to_string(),)).await?;
        let mut projects = Vec::new();
        while let Some(row) = rows.next().await? {
            projects.push(ProjectId(row.get(0)?));
        }
        Ok(projects)
    }

    async fn grants(
        connection: &Connection,
        credential: Option<Uuid>,
        project: Option<&ProjectId>,
    ) -> Result<Vec<(Uuid, ProjectId, i64)>, PublishingError> {
        let mut rows = connection
            .query(
                LIST_GRANTS,
                (credential.map(|id| id.to_string()), project.map(|id| id.0.as_str())),
            )
            .await?;
        let mut grants = Vec::new();
        while let Some(row) = rows.next().await? {
            let id: String = row.get(0)?;
            grants.push((Uuid::parse_str(&id)?, ProjectId(row.get(1)?), row.get(2)?));
        }
        Ok(grants)
    }

    pub(super) async fn list_providers(&self) -> Result<Vec<ProviderInfo>, PublishingError> {
        Ok(providers::PUBLISHING_PROVIDERS
            .iter()
            .map(|provider| ProviderInfo {
                identity: provider.identity().to_owned(),
                display_name: provider.display_name().to_owned(),
                schema: provider.schema(),
            })
            .collect())
    }

    pub(super) async fn create_profile(
        &self,
        name: String,
        provider: String,
        settings: Value,
    ) -> Result<Profile, PublishingError> {
        let descriptor = providers::provider(&provider).ok_or(PublishingError::ProviderUnknown)?;
        let settings = descriptor.validate(&settings)?;
        let encoded = serde_json::to_string(&settings)?;
        let id = Uuid::new_v4();
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let changed = connection
            .execute(
                CREATE_PROFILE,
                (id.to_string(), name.as_str(), provider.as_str(), encoded.as_str()),
            )
            .await?;
        if changed == 0 {
            return Err(PublishingError::ProfileNameTaken);
        }
        Ok(Profile {
            id,
            name,
            provider,
            settings,
            project_ids: Vec::new(),
        })
    }

    pub(super) async fn update_profile(
        &self,
        id: Uuid,
        name: String,
        settings: Value,
    ) -> Result<Profile, PublishingError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut profile = Self::get_profile(&connection, id).await?;
        let descriptor = providers::provider(&profile.provider).ok_or(PublishingError::ProviderUnknown)?;
        let settings = descriptor.validate(&settings)?;
        let encoded = serde_json::to_string(&settings)?;
        let changed = connection
            .execute(UPDATE_PROFILE, (id.to_string(), name.as_str(), encoded.as_str()))
            .await?;
        if changed == 0 {
            Self::get_profile(&connection, id).await?;
            return Err(PublishingError::ProfileNameTaken);
        }
        profile.name = name;
        profile.settings = settings;
        profile.project_ids = Self::profile_projects(&connection, id).await?;
        Ok(profile)
    }

    pub(super) async fn delete_profile(&self, id: Uuid) -> Result<(), PublishingError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        if connection
            .execute(DELETE_PROFILE, (id.to_string(),))
            .await?
            == 0
        {
            return Err(PublishingError::ProfileNotFound);
        }
        Ok(())
    }

    pub(super) async fn list_profiles(
        &self,
        project_id: Option<ProjectId>,
    ) -> Result<(Vec<Profile>, Vec<ConfigurationFacts>), PublishingError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_PROFILES, (project_id.as_ref().map(|id| id.0.as_str()),))
            .await?;
        let mut profiles = Vec::new();
        while let Some(row) = rows.next().await? {
            profiles.push(Self::read_profile(&row)?);
        }
        drop(rows);
        for profile in &mut profiles {
            profile.project_ids = Self::profile_projects(&connection, profile.id).await?;
        }
        let mut facts = Vec::new();
        if let Some(project) = project_id {
            let inputs = FactInputs {
                credentials: self.credential_metadata().await?,
                granted: Self::grants(&connection, None, Some(&project))
                    .await?
                    .into_iter()
                    .map(|grant| grant.0)
                    .collect(),
            };
            let context = QueryContext {
                project_id: Some(project.clone()),
                bus: self.bus.clone(),
            };
            for profile in &profiles {
                let descriptor = providers::provider(&profile.provider).ok_or(PublishingError::ProviderUnknown)?;
                let (credential, unavailable) = descriptor.facts(&profile.settings, &inputs, &context).await;
                facts.push(ConfigurationFacts {
                    profile_id: profile.id,
                    provider: profile.provider.clone(),
                    credential,
                    unavailable,
                });
            }
        }
        Ok((profiles, facts))
    }

    pub(super) async fn set_profile_projects(
        &self,
        profile_id: Uuid,
        project_ids: Vec<ProjectId>,
    ) -> Result<(), PublishingError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        Self::get_profile(&tx, profile_id).await?;
        let id = profile_id.to_string();
        tx.execute(DELETE_PROJECTS, (id.as_str(),)).await?;
        for project in project_ids {
            tx.execute(INSERT_PROJECT, (id.as_str(), project.0.as_str()))
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub(super) async fn list_profile_projects(&self, profile_id: Uuid) -> Result<Vec<ProjectId>, PublishingError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        Self::get_profile(&connection, profile_id).await?;
        Self::profile_projects(&connection, profile_id).await
    }

    pub(super) async fn materialize(
        &self,
        profile_id: Uuid,
        project_id: ProjectId,
    ) -> Result<Materialized, PublishingError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let profile = Self::get_profile(&connection, profile_id).await?;
        if !Self::profile_projects(&connection, profile_id)
            .await?
            .contains(&project_id)
        {
            return Err(PublishingError::AssignmentMissing);
        }
        let descriptor = providers::provider(&profile.provider).ok_or(PublishingError::ProviderUnknown)?;
        Ok(Materialized {
            node_kind: descriptor.identity().to_owned(),
            node_configuration: descriptor.materialize(&profile.settings)?,
        })
    }

    async fn credential_metadata(&self) -> Result<Vec<CredentialMetadata>, PublishingError> {
        let service = self
            .credentials
            .get()
            .ok_or(PublishingError::ServiceUnavailable)?;
        Ok(service
            .list_publishing_credentials(ListPublishingCredentialsInput {})
            .await
            .map_err(|_| PublishingError::ServiceUnavailable)?
            .credentials)
    }

    pub(super) async fn list_credential_metadata(&self) -> Result<Vec<CredentialSummary>, PublishingError> {
        Ok(self
            .credential_metadata()
            .await?
            .into_iter()
            .map(|credential| CredentialSummary {
                id: credential.id,
                name: credential.display_name,
                kind: match credential.kind {
                    CredentialKind::Https => "https".to_owned(),
                },
                origin: credential.origin.as_origin_string(),
                created_at: credential.created_at,
                updated_at: credential.updated_at,
            })
            .collect())
    }

    pub(super) async fn set_credential_grant(
        &self,
        credential_id: Uuid,
        project_id: ProjectId,
    ) -> Result<(), PublishingError> {
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(SET_GRANT, (credential_id.to_string(), project_id.0.as_str()))
            .await?;
        Ok(())
    }

    pub(super) async fn remove_credential_grant(
        &self,
        credential_id: Uuid,
        project_id: ProjectId,
    ) -> Result<(), PublishingError> {
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(REMOVE_GRANT, (credential_id.to_string(), project_id.0.as_str()))
            .await?;
        Ok(())
    }

    pub(super) async fn list_credential_grants(
        &self,
        credential_id: Option<Uuid>,
        project_id: Option<ProjectId>,
    ) -> Result<Vec<CredentialGrant>, PublishingError> {
        let credentials = self.credential_metadata().await?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        Ok(Self::grants(&connection, credential_id, project_id.as_ref())
            .await?
            .into_iter()
            .map(|(credential_id, project_id, granted_at)| CredentialGrant {
                credential_id,
                project_id,
                granted_at,
                credential_present: credentials
                    .iter()
                    .any(|credential| credential.id == credential_id),
            })
            .collect())
    }
}
