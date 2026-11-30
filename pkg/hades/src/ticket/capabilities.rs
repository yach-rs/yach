use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::bus::BusRpcContext;
use aves::config::{
    GetConfigSectionInput, SaveConfigSectionInput, dispatch_get_config_section, dispatch_save_config_section,
};
use aves::flow::{FlowId, ListFlowsInput, dispatch_list_flows};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use crate::utils::database::open_local_db;

use super::actor::{Actor, OperationCompletion};
use super::messages::{TicketBroadcast, TicketRequest, TicketRequestPayload, TicketResponse};
use super::storage_error::TicketStorageError;
use super::types::TicketError;
use crate::project::{ListProjectPermissionSetsInput, dispatch_list_project_permission_sets};

pub struct CapabilityStore {
    pub(crate) config_dir: PathBuf,
    pub(crate) bus_requests: BusRpcContext,
}

impl Actor {
    pub(super) fn start_capability_operation(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let capabilities = self.capabilities();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let changed_global = matches!(
                &request.payload,
                TicketRequestPayload::SetGlobalCapabilityReferences { .. }
                    | TicketRequestPayload::SetCapabilityAssignment { .. }
                    | TicketRequestPayload::SetCapabilityReferences { .. }
            );
            let changed_flow = match &request.payload {
                TicketRequestPayload::SetFlowPermissionGrant { flow_id, .. }
                | TicketRequestPayload::GrantPermissionSetToFlow { flow_id, .. }
                | TicketRequestPayload::WithholdPermissionSetFromFlow { flow_id, .. }
                | TicketRequestPayload::AttachProjectCapabilities { flow_id, .. } => Some(*flow_id),
                _ => None,
            };
            let result = match request.payload {
                TicketRequestPayload::SetFlowPermissionGrant {
                    flow_id,
                    permission_set_id,
                    granted,
                } => capabilities
                    .set_flow_permission_grant(flow_id, permission_set_id, granted)
                    .await
                    .map(|grant| TicketResponse::FlowPermissionGrantSet { grant })
                    .map_err(TicketError::from),
                TicketRequestPayload::GrantPermissionSetToFlow {
                    flow_id,
                    permission_set_id,
                } => capabilities
                    .grant_permission_set_to_flow(flow_id, permission_set_id)
                    .await
                    .map(|grant| TicketResponse::FlowPermissionGranted { grant })
                    .map_err(TicketError::from),
                TicketRequestPayload::WithholdPermissionSetFromFlow {
                    flow_id,
                    permission_set_id,
                } => capabilities
                    .withhold_permission_set_from_flow(flow_id, permission_set_id)
                    .await
                    .map(|grant| TicketResponse::FlowPermissionWithheld { grant })
                    .map_err(TicketError::from),
                TicketRequestPayload::ResolveProjectCapabilities { project_id } => capabilities
                    .resolve_project(project_id)
                    .await
                    .map(|permission_sets| TicketResponse::ProjectCapabilitiesResolved { permission_sets }),
                TicketRequestPayload::SetCapabilityReferences {
                    project_id,
                    set_id,
                    references,
                } => capabilities
                    .set_references(CapabilityScope::Project(project_id), set_id, references)
                    .await
                    .map(|()| TicketResponse::CapabilityReferencesSet),
                TicketRequestPayload::SetGlobalCapabilityReferences { set_id, references } => capabilities
                    .set_references(CapabilityScope::Global, set_id, references)
                    .await
                    .map(|()| TicketResponse::GlobalCapabilityReferencesSet),
                TicketRequestPayload::SetCapabilityAssignment {
                    project_id,
                    subject,
                    set_ids,
                } => capabilities
                    .set_assignment(project_id, subject, set_ids)
                    .await
                    .map(|()| TicketResponse::CapabilityAssignmentSet),
                TicketRequestPayload::ResolveCapabilityAssignment { project_id, subject } => capabilities
                    .resolve_assignment_with_ids(project_id, subject)
                    .await
                    .map(
                        |(direct_set_ids, permission_sets)| TicketResponse::CapabilityAssignmentResolved {
                            permission_sets,
                            direct_set_ids,
                        },
                    ),
                TicketRequestPayload::AttachProjectCapabilities {
                    project_id,
                    flow_id,
                    permission_set_ids,
                } => capabilities
                    .attach_project(project_id, flow_id, permission_set_ids)
                    .await
                    .map(|grants| TicketResponse::ProjectCapabilitiesAttached { grants }),
                _ => unreachable!(),
            };
            if result.is_ok()
                && let Some(flow_id) = changed_flow
            {
                let _ = broadcasts
                    .send(TicketBroadcast::FlowCapabilitiesChanged { flow_id })
                    .await;
            }
            if result.is_ok() && changed_global {
                let _ = broadcasts
                    .send(TicketBroadcast::GlobalCapabilitiesChanged)
                    .await;
            }
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }
}

pub const CAPABILITIES_SECTION: &str = "ticket_capabilities";

/// A harness-neutral operation covered by a permission rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PermissionOperation {
    Read,
    Write,
    Execute,
}

/// A rule's effect; absent rules do not grant an operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PermissionEffect {
    Allow,
    Ask,
    Deny,
}

/// An explicit, whole-operation permission rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PermissionRule {
    pub operation: PermissionOperation,
    pub effect: PermissionEffect,
}

/// User-owned global definitions and project-specific rules.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CapabilitySettings {
    pub(crate) definitions: Vec<PermissionSet>,
    pub(crate) project_rules: BTreeMap<String, BTreeMap<String, Vec<PermissionRule>>>,
}

const LIST_PERMISSION_SETS_SQL: &str = include_str!("queries/list_permission_sets.sql");
const INSERT_PERMISSION_SET_SQL: &str = include_str!("queries/insert_permission_set.sql");
const FIND_PERMISSION_SET_SQL: &str = include_str!("queries/find_permission_set.sql");
const UPSERT_FLOW_GRANT_SQL: &str = include_str!("queries/upsert_flow_permission_grant.sql");
const LIST_FLOW_GRANTS_SQL: &str = include_str!("queries/list_flow_permission_grants.sql");
const REFERENCES_LIST: &str = include_str!("queries/capability_references_list.sql");
const REFERENCES_DELETE: &str = include_str!("queries/capability_references_delete.sql");
const REFERENCES_INSERT: &str = include_str!("queries/capability_references_insert.sql");
const GLOBAL_COMPOSITION_OWNER: &str = "\0global";
const ASSIGNMENTS_LIST: &str = include_str!("queries/capability_assignments_list.sql");
const ASSIGNMENTS_DELETE: &str = include_str!("queries/capability_assignments_delete.sql");
const ASSIGNMENTS_INSERT: &str = include_str!("queries/capability_assignments_insert.sql");

/// The owner of a permission-set composition graph.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityScope {
    Global,
    Project(String),
}

impl CapabilityScope {
    fn owner_key(&self) -> &str {
        match self {
            Self::Global => GLOBAL_COMPOSITION_OWNER,
            Self::Project(project_id) => project_id,
        }
    }
}

/// A direct assignment to an agent or to a team, without a synthetic team.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySubject {
    Agent(String),
    Team(String),
}

impl CapabilitySubject {
    fn parts(&self) -> (&str, &str) {
        match self {
            Self::Agent(id) => ("agent", id),
            Self::Team(id) => ("team", id),
        }
    }
}

fn resolve_sets(
    sets: &[PermissionSet],
    edges: &BTreeMap<String, Vec<String>>,
    roots: &[String],
) -> Result<Vec<PermissionSet>, TicketStorageError> {
    let mut output = Vec::new();
    let mut active = BTreeSet::new();
    let mut done = BTreeSet::new();
    let mut stack: Vec<(&str, bool)> = roots.iter().rev().map(|id| (id.as_str(), false)).collect();
    while let Some((id, exit)) = stack.pop() {
        if exit {
            active.remove(id);
            done.insert(id);
            continue;
        }
        if active.contains(id) {
            return Err(TicketStorageError::PermissionSetCycle);
        }
        if done.contains(id) {
            continue;
        }
        let set = sets
            .iter()
            .find(|set| set.id == id)
            .ok_or(TicketStorageError::PermissionSetNotFound)?;
        output.push(set.clone());
        active.insert(id);
        stack.push((id, true));
        if let Some(children) = edges.get(id) {
            stack.extend(children.iter().rev().map(|child| (child.as_str(), false)));
        }
    }
    Ok(output)
}

fn validate_global_compositions(
    global_sets: &[PermissionSet],
    global_edges: &BTreeMap<String, Vec<String>>,
    resolved: &[PermissionSet],
) -> Result<(), TicketStorageError> {
    let roots: Vec<String> = resolved
        .iter()
        .filter(|set| global_edges.contains_key(&set.id))
        .map(|set| set.id.clone())
        .collect();
    resolve_sets(global_sets, global_edges, &roots)?;
    Ok(())
}

/// A harness-neutral permission-set definition stored by Yach.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PermissionSet {
    pub id: String,
    pub name: String,
    pub is_platform_default: bool,
    pub created_at: i64,
    /// Empty rules represent an unresolved definition, not unrestricted access.
    #[serde(default)]
    pub rules: Vec<PermissionRule>,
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
    /// Identify built-in sets without embedding interface wording in stored names.
    pub fn platform_permission(&self) -> Option<super::types::PlatformPermission> {
        use super::types::PlatformPermission;
        if !self.is_platform_default {
            return None;
        }
        PlatformPermission::from_id(&self.id)
    }
}

impl CapabilityStore {
    async fn references(
        connection: &turso::Connection,
        project_id: &str,
    ) -> Result<BTreeMap<String, Vec<String>>, TicketError> {
        let mut rows = connection.query(REFERENCES_LIST, (project_id,)).await?;
        let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
        while let Some(row) = rows.next().await? {
            edges.entry(row.get(0)?).or_default().push(row.get(1)?);
        }
        Ok(edges)
    }

    async fn project_references(
        connection: &turso::Connection,
        project_id: &str,
    ) -> Result<BTreeMap<String, Vec<String>>, TicketError> {
        let mut edges = Self::references(connection, GLOBAL_COMPOSITION_OWNER).await?;
        for (id, children) in Self::references(connection, project_id).await? {
            // Project composition adds constraints; it cannot replace global references.
            edges.entry(id).or_default().extend(children);
        }
        Ok(edges)
    }

    /// Replace explicit set references in the selected scope after validating the graph.
    pub(crate) async fn set_references(
        &self,
        scope: CapabilityScope,
        set_id: String,
        references: Vec<String>,
    ) -> Result<(), TicketError> {
        let sets = match &scope {
            CapabilityScope::Global => self.list_permission_sets().await?,
            CapabilityScope::Project(project_id) => self.resolve_project(project_id.clone()).await?,
        };
        let global_sets = if matches!(&scope, CapabilityScope::Project(_)) {
            Some(self.list_permission_sets().await?)
        } else {
            None
        };
        let owner = scope.owner_key();
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut edges = match &scope {
            CapabilityScope::Global => Self::references(&tx, owner).await?,
            CapabilityScope::Project(_) => Self::references(&tx, GLOBAL_COMPOSITION_OWNER).await?,
        };
        if let CapabilityScope::Project(_) = &scope {
            let mut project_edges = Self::references(&tx, owner).await?;
            project_edges.insert(set_id.clone(), references.clone());
            for (id, children) in project_edges {
                edges.entry(id).or_default().extend(children);
            }
        } else {
            edges.insert(set_id.clone(), references.clone());
        }
        let resolved = resolve_sets(&sets, &edges, std::slice::from_ref(&set_id))?;
        if let Some(global_sets) = &global_sets {
            let global_edges = Self::references(&tx, GLOBAL_COMPOSITION_OWNER).await?;
            validate_global_compositions(global_sets, &global_edges, &resolved)?;
        }
        tx.execute(REFERENCES_DELETE, (owner, set_id.as_str()))
            .await?;
        for reference in references {
            tx.execute(REFERENCES_INSERT, (owner, set_id.as_str(), reference.as_str()))
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Replace the sets assigned directly to one named agent or team.
    pub(crate) async fn set_assignment(
        &self,
        project_id: String,
        subject: CapabilitySubject,
        ids: Vec<String>,
    ) -> Result<(), TicketError> {
        let sets = self.resolve_project(project_id.clone()).await?;
        let global_sets = self.list_permission_sets().await?;
        let (kind, subject_id) = subject.parts();
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let edges = Self::project_references(&tx, &project_id).await?;
        let resolved = resolve_sets(&sets, &edges, &ids)?;
        let global_edges = Self::references(&tx, GLOBAL_COMPOSITION_OWNER).await?;
        validate_global_compositions(&global_sets, &global_edges, &resolved)?;
        tx.execute(ASSIGNMENTS_DELETE, (project_id.as_str(), kind, subject_id))
            .await?;
        for id in ids {
            tx.execute(ASSIGNMENTS_INSERT, (project_id.as_str(), kind, subject_id, id.as_str()))
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Explicit assignment identities for one subject, read without resolving the project.
    async fn assignment_ids(&self, project_id: &str, subject: &CapabilitySubject) -> Result<Vec<String>, TicketError> {
        let (kind, subject_id) = subject.parts();
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(ASSIGNMENTS_LIST, (project_id, kind, subject_id))
            .await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(row.get(0)?);
        }
        Ok(ids)
    }

    /// Resolve only explicitly assigned sets; absence never adds a default.
    pub(crate) async fn resolve_assignment(
        &self,
        project_id: String,
        subject: CapabilitySubject,
    ) -> Result<Vec<PermissionSet>, TicketError> {
        self.resolve_assignment_with_ids(project_id, subject)
            .await
            .map(|(_, sets)| sets)
    }

    async fn resolve_assignment_with_ids(
        &self,
        project_id: String,
        subject: CapabilitySubject,
    ) -> Result<(Vec<String>, Vec<PermissionSet>), TicketError> {
        // An unassigned subject resolves to nothing without a project lookup.
        let ids = self.assignment_ids(&project_id, &subject).await?;
        if ids.is_empty() {
            return Ok((ids, Vec::new()));
        }
        let database = open_local_db(&self.config_dir).await?;
        let sets = self.resolve_project(project_id.clone()).await?;
        let global_sets = self.list_permission_sets().await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection.transaction().await?;
        let edges = Self::project_references(&tx, &project_id).await?;
        let resolved = resolve_sets(&sets, &edges, &ids)?;
        let global_edges = Self::references(&tx, GLOBAL_COMPOSITION_OWNER).await?;
        validate_global_compositions(&global_sets, &global_edges, &resolved)?;
        tx.commit().await?;
        Ok((ids, resolved))
    }

    pub(super) async fn global_references(&self) -> Result<BTreeMap<String, Vec<String>>, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let conn = connect_database(&database).await?;
        Self::references(&conn, GLOBAL_COMPOSITION_OWNER).await
    }

    /// Resolve explicit roots and their references using project overrides.
    pub(crate) async fn resolve_roots(
        &self,
        project_id: String,
        ids: &[String],
    ) -> Result<Vec<PermissionSet>, TicketError> {
        let sets = self.resolve_project(project_id.clone()).await?;
        let global_sets = self.list_permission_sets().await?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection.transaction().await?;
        let edges = Self::project_references(&tx, &project_id).await?;
        let resolved = resolve_sets(&sets, &edges, ids)?;
        let global_edges = Self::references(&tx, GLOBAL_COMPOSITION_OWNER).await?;
        validate_global_compositions(&global_sets, &global_edges, &resolved)?;
        tx.commit().await?;
        Ok(resolved)
    }
    /// Resolve project overrides over global and seeded definitions without applying policy.
    pub(crate) async fn resolve_project(&self, project_id: String) -> Result<Vec<PermissionSet>, TicketError> {
        let mut sets = self.list_permission_sets().await?;
        let settings = self.global_settings().await?;
        let overrides = dispatch_list_project_permission_sets(
            &self.bus_requests,
            ListProjectPermissionSetsInput {
                project_id: project_id.clone(),
            },
        )
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        for override_set in overrides.permission_sets {
            let definition = PermissionSet {
                rules: settings
                    .project_rules
                    .get(&project_id)
                    .and_then(|sets| sets.get(&override_set.id))
                    .cloned()
                    .or_else(|| {
                        sets.iter()
                            .find(|set| set.id == override_set.id)
                            .map(|set| set.rules.clone())
                    })
                    .unwrap_or_default(),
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

    /// Record resolved grants against a claimed child Flow identity.
    pub(crate) async fn attach_project(
        &self,
        project_id: String,
        flow_id: FlowId,
        ids: Vec<String>,
    ) -> Result<Vec<FlowPermissionGrant>, TicketError> {
        let definitions = self.resolve_project(project_id).await?;
        for id in &ids {
            if !definitions.iter().any(|set| set.id == *id) {
                return Err(TicketStorageError::PermissionSetNotFound.into());
            }
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let mut grants = Vec::with_capacity(ids.len());
        for id in ids {
            let definition = definitions
                .iter()
                .find(|set| set.id == id)
                .ok_or(TicketStorageError::PermissionSetNotFound)?;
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
    pub(crate) async fn list_permission_sets(&self) -> Result<Vec<PermissionSet>, TicketStorageError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_PERMISSION_SETS_SQL, ()).await?;
        let mut sets = Vec::new();
        while let Some(row) = rows.next().await? {
            let set = PermissionSet {
                id: row.get(0)?,
                name: row.get(1)?,
                is_platform_default: row.get::<i64>(2)? != 0,
                created_at: row.get(3)?,
                rules: Vec::new(),
            };
            if !set.is_platform_default && set.created_at == -1 {
                continue;
            }
            sets.push(set);
        }
        let settings = self.global_settings().await?;
        for definition in settings.definitions {
            if let Some(existing) = sets.iter_mut().find(|set| set.id == definition.id) {
                if existing.is_platform_default {
                    existing.rules = definition.rules;
                } else {
                    *existing = definition;
                }
            } else if !sets.iter().any(|set| set.id == definition.id) {
                sets.push(definition);
            }
        }
        Ok(sets)
    }

    async fn global_settings(&self) -> Result<CapabilitySettings, TicketStorageError> {
        let section = dispatch_get_config_section(
            &self.bus_requests,
            GetConfigSectionInput {
                section: CAPABILITIES_SECTION.to_owned(),
            },
        )
        .await?;
        Ok(serde_json::from_value(section.value)?)
    }

    /// Replace explicit rules for an existing custom global or project definition.
    pub(crate) async fn set_permission_rules(
        &self,
        project_id: Option<String>,
        id: String,
        rules: Vec<PermissionRule>,
    ) -> Result<PermissionSet, TicketError> {
        let mut settings = self.global_settings().await?;
        let result = if let Some(project_id) = project_id {
            let definitions = dispatch_list_project_permission_sets(
                &self.bus_requests,
                ListProjectPermissionSetsInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
            let definition = definitions
                .permission_sets
                .into_iter()
                .find(|set| set.id == id)
                .ok_or(TicketStorageError::PermissionSetNotFound)?;
            settings
                .project_rules
                .entry(project_id)
                .or_default()
                .insert(id.clone(), rules.clone());
            PermissionSet {
                id,
                name: definition.name,
                is_platform_default: false,
                created_at: definition.created_at,
                rules,
            }
        } else {
            let mut definition = self
                .list_permission_sets()
                .await?
                .into_iter()
                .find(|set| set.id == id)
                .ok_or(TicketStorageError::PermissionSetNotFound)?;
            definition.rules = rules;
            if let Some(existing) = settings.definitions.iter_mut().find(|set| set.id == id) {
                *existing = definition.clone();
            } else {
                settings.definitions.push(definition.clone());
            }
            definition
        };
        dispatch_save_config_section(
            &self.bus_requests,
            SaveConfigSectionInput {
                section: CAPABILITIES_SECTION.to_owned(),
                value: serde_json::to_value(settings).map_err(TicketStorageError::from)?,
            },
        )
        .await
        .map_err(TicketStorageError::from)?;
        Ok(result)
    }

    /// Adds one user-defined set without introducing code-level policy.
    pub(crate) async fn add_permission_set(
        &self,
        id: String,
        name: String,
    ) -> Result<PermissionSet, TicketStorageError> {
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| TicketStorageError::Clock)?
            .as_secs();
        let created_at = i64::try_from(created_at).map_err(|_| TicketStorageError::Clock)?;
        if self
            .list_permission_sets()
            .await?
            .iter()
            .any(|set| set.id == id)
        {
            return Err(TicketStorageError::PermissionSetExists);
        }
        let permission_set = PermissionSet {
            id,
            name,
            is_platform_default: false,
            created_at,
            rules: Vec::new(),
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
    ) -> Result<FlowPermissionGrant, TicketStorageError> {
        let flows = dispatch_list_flows(&self.bus_requests, ListFlowsInput {}).await?;
        if !flows.flows.iter().any(|flow| flow.flow_id == flow_id) {
            return Err(TicketStorageError::FlowNotFound);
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
                .ok_or(TicketStorageError::PermissionSetNotFound)?;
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
    ) -> Result<FlowPermissionGrant, TicketStorageError> {
        self.set_flow_permission_grant(flow_id, permission_set_id, true)
            .await
    }

    /// Marks one permission set as withheld for an existing Flow.
    pub(crate) async fn withhold_permission_set_from_flow(
        &self,
        flow_id: FlowId,
        permission_set_id: String,
    ) -> Result<FlowPermissionGrant, TicketStorageError> {
        self.set_flow_permission_grant(flow_id, permission_set_id, false)
            .await
    }

    /// Lists a Flow's persisted grant and withhold decisions.
    pub(crate) async fn flow_permission_grants(
        &self,
        flow_id: FlowId,
    ) -> Result<Vec<FlowPermissionGrant>, TicketStorageError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_FLOW_GRANTS_SQL, (flow_id.to_string(),))
            .await?;
        let mut grants = Vec::new();
        while let Some(row) = rows.next().await? {
            grants.push(FlowPermissionGrant {
                flow_id: FlowId(
                    Uuid::parse_str(&row.get::<String>(0)?)
                        .map_err(|_| TicketStorageError::InvalidFlowPermissionGrant)?,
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

    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    use super::{LIST_FLOW_GRANTS_SQL, UPSERT_FLOW_GRANT_SQL};

    #[test]
    fn composition_resolves_reuse_and_rejects_cycles_and_missing_sets() {
        use super::{PermissionSet, resolve_sets};
        use crate::ticket::storage_error::TicketStorageError;
        use std::collections::BTreeMap;
        let set = |id: &str| PermissionSet {
            id: id.to_owned(),
            name: id.to_owned(),
            is_platform_default: false,
            created_at: 0,
            rules: Vec::new(),
        };
        let sets = [set("a"), set("b"), set("c")];
        let mut edges = BTreeMap::from([
            ("a".into(), vec!["b".into(), "c".into()]),
            ("b".into(), vec!["c".into()]),
        ]);
        assert_eq!(resolve_sets(&sets, &edges, &["a".into()]).unwrap().len(), 3);
        edges.insert("c".into(), vec!["a".into()]);
        assert!(matches!(
            resolve_sets(&sets, &edges, &["a".into()]),
            Err(TicketStorageError::PermissionSetCycle)
        ));
        edges.insert("c".into(), vec!["missing".into()]);
        assert!(matches!(
            resolve_sets(&sets, &edges, &["a".into()]),
            Err(TicketStorageError::PermissionSetNotFound)
        ));
    }

    #[tokio::test]
    async fn fresh_migration_has_no_permission_sets() {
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

        assert!(ids.is_empty());
    }

    #[tokio::test]
    async fn project_resolution_combines_global_and_project_edges() {
        use super::{CapabilityStore, GLOBAL_COMPOSITION_OWNER, PermissionSet, REFERENCES_INSERT, resolve_sets};
        use crate::ticket::storage_error::TicketStorageError;

        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(REFERENCES_INSERT, (GLOBAL_COMPOSITION_OWNER, "root", "global"))
            .await
            .unwrap();
        connection
            .execute(REFERENCES_INSERT, ("project", "root", "project-child"))
            .await
            .unwrap();
        let edges = CapabilityStore::project_references(&connection, "project")
            .await
            .unwrap();
        let set = |id: &str| PermissionSet {
            id: id.into(),
            name: id.into(),
            is_platform_default: false,
            created_at: 0,
            rules: Vec::new(),
        };
        let sets = [set("root"), set("global"), set("project-child")];
        let resolved = resolve_sets(&sets, &edges, &["root".into()]).unwrap();
        assert_eq!(
            resolved
                .iter()
                .map(|set| set.id.as_str())
                .collect::<Vec<_>>(),
            ["root", "global", "project-child"]
        );
        assert!(resolve_sets(&sets, &edges, &[]).unwrap().is_empty());
        connection
            .execute(REFERENCES_INSERT, ("project", "global", "root"))
            .await
            .unwrap();
        let edges = CapabilityStore::project_references(&connection, "project")
            .await
            .unwrap();
        assert!(matches!(
            resolve_sets(&sets, &edges, &["root".into()]),
            Err(TicketStorageError::PermissionSetCycle)
        ));
        assert!(matches!(
            resolve_sets(&sets[..1], &edges, &["root".into()]),
            Err(TicketStorageError::PermissionSetNotFound)
        ));
    }

    #[tokio::test]
    async fn flow_permission_decisions_survive_reopening_the_database() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        {
            let database = open_local_db(directory.path()).await.unwrap();
            let connection = connect_database(&database).await.unwrap();
            connection
                .execute("INSERT INTO permission_sets VALUES ('build', 'build', 0, 0)", ())
                .await
                .unwrap();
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

    #[tokio::test]
    async fn assignments_are_read_per_subject_and_unassigned_subjects_skip_the_project_lookup() {
        use aves::bus::BusRpcContext;

        use super::{ASSIGNMENTS_INSERT, CapabilityStore, CapabilitySubject};

        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        {
            let database = open_local_db(directory.path()).await.unwrap();
            let connection = connect_database(&database).await.unwrap();
            connection
                .execute("INSERT INTO permission_sets VALUES ('writer', 'writer', 0, 0)", ())
                .await
                .unwrap();
            connection
                .execute(ASSIGNMENTS_INSERT, ("project", "agent", "leader", "writer"))
                .await
                .unwrap();
        }
        // An unavailable bus proves that unassigned subjects never reach the project lookup.
        let store = CapabilityStore {
            config_dir: directory.path().to_owned(),
            bus_requests: BusRpcContext::unavailable(),
        };

        let leader = store
            .assignment_ids("project", &CapabilitySubject::Agent("leader".to_owned()))
            .await
            .unwrap();
        assert_eq!(leader, vec!["writer".to_owned()]);

        let other_agent = store
            .assignment_ids("project", &CapabilitySubject::Agent("other".to_owned()))
            .await
            .unwrap();
        assert!(other_agent.is_empty());

        let same_name_team = store
            .assignment_ids("project", &CapabilitySubject::Team("leader".to_owned()))
            .await
            .unwrap();
        assert!(same_name_team.is_empty());

        let unassigned = store
            .resolve_assignment("project".to_owned(), CapabilitySubject::Agent("other".to_owned()))
            .await
            .unwrap();
        assert!(unassigned.is_empty());
    }
}
