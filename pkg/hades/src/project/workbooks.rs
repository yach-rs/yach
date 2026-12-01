use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use aves::config::{GetConfigSectionInput, dispatch_get_config_section};
use aves::utils::database::connect_database;
use chrono::Utc;
use kea::{GetKnowledgeInput, KnowledgeConfig, dispatch_get_knowledge};
use serde::{Deserialize, Serialize};
use turso::Connection;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use super::actor::Actor;
use super::instructions::{confined, read_text};
use super::messages::{ProjectBroadcast, ProjectResponse};
use super::types::ProjectError;
use crate::documents::estimate_tokens;
use crate::utils::database::open_local_db;

const LIST: &str = include_str!("queries/workbooks_list.sql");
const GET: &str = include_str!("queries/workbook_get.sql");
const FILES: &str = include_str!("queries/workbook_files.sql");
const INSERT: &str = include_str!("queries/workbook_insert.sql");
const UPDATE: &str = include_str!("queries/workbook_update.sql");
const CLEAR_FILES: &str = include_str!("queries/workbook_clear_files.sql");
const INSERT_FILE: &str = include_str!("queries/workbook_insert_file.sql");
const DELETE: &str = include_str!("queries/workbook_delete.sql");
const REMOVE_DOC: &str = include_str!("queries/workbook_remove_doc.sql");
const NEXT_POSITION: &str = include_str!("queries/workbook_next_position.sql");
const LIST_BOUND: &str = include_str!("queries/list_bound_vaults.sql");
pub(super) const KNOWLEDGE_SECTION: &str = "knowledge";
const GLOBAL_EVENT: &str = "";

/// Where a workbook is defined and which tasks may name it: global workbooks anywhere, project workbooks in their
/// project's dynamic tasks. A ticket's own workbook lives with the ticket in Documents.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbookLevel {
    Global,
    Project,
}

impl WorkbookLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
        }
    }

    fn from_db(value: &str) -> Result<Self, ProjectError> {
        match value {
            "global" => Ok(Self::Global),
            "project" => Ok(Self::Project),
            _ => Err(ProjectError::ContextUnavailable),
        }
    }
}

/// Whether a workbook file is a standard to follow (a vault doc) or code shaped the way the work should be
/// (a project file).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbookFileRole {
    Doc,
    Exemplar,
}

impl WorkbookFileRole {
    fn as_str(self) -> &'static str {
        match self {
            Self::Doc => "doc",
            Self::Exemplar => "exemplar",
        }
    }

    fn outside(self) -> ProjectError {
        match self {
            Self::Doc => ProjectError::WorkbookDocOutsideVaults,
            Self::Exemplar => ProjectError::WorkbookExemplarOutsideRepo,
        }
    }

    fn from_db(value: &str) -> Result<Self, ProjectError> {
        match value {
            "doc" => Ok(Self::Doc),
            "exemplar" => Ok(Self::Exemplar),
            _ => Err(ProjectError::ContextUnavailable),
        }
    }
}

/// What a workbook file's path is relative to: a vault (none for the personal vault) or a project's folder.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbookLocation {
    Vault {
        #[serde(default)]
        vault: Option<String>,
    },
    Project {
        project_id: String,
    },
}

impl WorkbookLocation {
    fn stored(&self) -> (&'static str, &str) {
        match self {
            Self::Vault { vault } => ("vault", vault.as_deref().unwrap_or("")),
            Self::Project { project_id } => ("project", project_id),
        }
    }

    fn from_db(location: &str, owner: String) -> Result<Self, ProjectError> {
        match location {
            "vault" => Ok(Self::Vault {
                vault: (!owner.is_empty()).then_some(owner),
            }),
            "project" => Ok(Self::Project { project_id: owner }),
            _ => Err(ProjectError::ContextUnavailable),
        }
    }
}

/// One workbook file: docs live in a vault, exemplars in a project's folder; `path` is relative to either.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookFileRef {
    pub role: WorkbookFileRole,
    pub location: WorkbookLocation,
    pub path: String,
}

/// A workbook file with its current size; a broken file can no longer be read.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookFile {
    pub file: WorkbookFileRef,
    pub byte_size: u64,
    pub estimated_tokens: usize,
    pub broken: bool,
}

/// A global or project workbook: its Yach-assigned id, name, description and files.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Workbook {
    pub id: Uuid,
    pub level: WorkbookLevel,
    /// The defining project; none for a global workbook.
    pub project_id: Option<String>,
    pub name: String,
    pub description: String,
    pub files: Vec<WorkbookFile>,
    pub byte_size_total: u64,
    pub estimated_tokens_total: usize,
    /// Last saved time in Unix milliseconds.
    #[serde(default)]
    pub updated_at: Option<i64>,
}

/// One resolved file's full text.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookText {
    pub file: WorkbookFileRef,
    pub text: String,
}

/// The full text behind a task's workbooks: docs to follow and exemplars to copy, each file once.
#[derive(Clone, Debug, Default, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedWorkbooks {
    pub docs: Vec<WorkbookText>,
    pub exemplars: Vec<WorkbookText>,
}

struct Row {
    id: Uuid,
    level: WorkbookLevel,
    project_id: Option<String>,
    name: String,
    description: String,
    updated_at: i64,
}

fn row_from(row: &turso::Row) -> Result<Row, ProjectError> {
    Ok(Row {
        id: Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::WorkbookNotFound)?,
        level: WorkbookLevel::from_db(&row.get::<String>(1)?)?,
        project_id: row.get(2)?,
        name: row.get(3)?,
        description: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

fn relative_slash(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?.to_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

impl Actor {
    async fn workbook_rows(
        connection: &Connection,
        level: Option<WorkbookLevel>,
        project_id: Option<&str>,
    ) -> Result<Vec<Row>, ProjectError> {
        let mut rows = connection
            .query(LIST, (level.map(WorkbookLevel::as_str), project_id))
            .await?;
        let mut result = Vec::new();
        while let Some(row) = rows.next().await? {
            result.push(row_from(&row)?);
        }
        Ok(result)
    }

    async fn workbook_row(connection: &Connection, id: Uuid) -> Result<Row, ProjectError> {
        let mut rows = connection.query(GET, (id.to_string(),)).await?;
        let row = rows.next().await?.ok_or(ProjectError::WorkbookNotFound)?;
        row_from(&row)
    }

    async fn workbook_files(connection: &Connection, id: Uuid) -> Result<Vec<WorkbookFileRef>, ProjectError> {
        let mut rows = connection.query(FILES, (id.to_string(),)).await?;
        let mut files = Vec::new();
        while let Some(row) = rows.next().await? {
            files.push(WorkbookFileRef {
                role: WorkbookFileRole::from_db(&row.get::<String>(0)?)?,
                location: WorkbookLocation::from_db(&row.get::<String>(1)?, row.get(2)?)?,
                path: row.get(3)?,
            });
        }
        Ok(files)
    }

    /// Reads one file's text, or None when it is broken.
    async fn workbook_file_text(&self, file: &WorkbookFileRef) -> Option<String> {
        match &file.location {
            WorkbookLocation::Vault { vault } => dispatch_get_knowledge(
                &self.context,
                GetKnowledgeInput {
                    vault: vault.clone(),
                    request: file.path.clone(),
                },
            )
            .await
            .ok()
            .map(|output| output.knowledge.content),
            WorkbookLocation::Project { project_id } => {
                let root = self.context_root(project_id).await.ok()?;
                let path = PathBuf::from(&file.path);
                tokio::task::spawn_blocking(move || {
                    let resolved = confined(&root, &path).ok()?;
                    if !resolved.is_file() {
                        return None;
                    }
                    read_text(&root, &path).ok().map(|text| text.text)
                })
                .await
                .ok()
                .flatten()
            }
        }
    }

    async fn describe_workbook(&self, connection: &Connection, row: Row) -> Result<Workbook, ProjectError> {
        let mut files = Vec::new();
        for file in Self::workbook_files(connection, row.id).await? {
            let text = self.workbook_file_text(&file).await;
            files.push(WorkbookFile {
                byte_size: text.as_ref().map_or(0, |text| text.len() as u64),
                estimated_tokens: text.as_deref().map_or(0, estimate_tokens),
                broken: text.is_none(),
                file,
            });
        }
        Ok(Workbook {
            byte_size_total: files.iter().map(|file| file.byte_size).sum(),
            estimated_tokens_total: files.iter().map(|file| file.estimated_tokens).sum(),
            id: row.id,
            level: row.level,
            project_id: row.project_id,
            name: row.name,
            description: row.description,
            updated_at: Some(row.updated_at),
            files,
        })
    }

    /// Lists workbooks, narrowed to one level and/or one defining project when given.
    pub(super) async fn list_workbooks(
        &self,
        level: Option<WorkbookLevel>,
        project_id: Option<String>,
    ) -> Result<Vec<Workbook>, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut workbooks = Vec::new();
        for row in Self::workbook_rows(&connection, level, project_id.as_deref()).await? {
            workbooks.push(self.describe_workbook(&connection, row).await?);
        }
        Ok(workbooks)
    }

    /// Docs must be readable vault files; exemplars readable files in a project folder — the workbook's own
    /// project for a project workbook, any project for a global one.
    async fn validate_workbook_file(&self, owner: Option<&str>, file: &WorkbookFileRef) -> Result<(), ProjectError> {
        let relative = relative_slash(Path::new(&file.path)).is_some_and(|path| path == file.path);
        let placed = match (&file.role, &file.location) {
            (WorkbookFileRole::Doc, WorkbookLocation::Vault { .. }) => true,
            (WorkbookFileRole::Exemplar, WorkbookLocation::Project { project_id }) => {
                owner.is_none_or(|owner| owner == project_id)
            }
            _ => false,
        };
        if relative && placed && self.workbook_file_text(file).await.is_some() {
            Ok(())
        } else {
            Err(file.role.outside())
        }
    }

    /// Creates or edits a workbook and replaces its files in the given order. A project workbook names its
    /// project; a global workbook names none.
    pub(super) async fn save_workbook(
        &self,
        project_id: Option<String>,
        workbook_id: Option<Uuid>,
        name: String,
        description: String,
        files: Vec<WorkbookFileRef>,
    ) -> Result<Workbook, ProjectError> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err(ProjectError::WorkbookNameRequired);
        }
        if let Some(project_id) = &project_id {
            self.load_project(project_id)
                .await?
                .ok_or(ProjectError::NotFound)?;
        }
        let level = if project_id.is_some() {
            WorkbookLevel::Project
        } else {
            WorkbookLevel::Global
        };
        let mut unique = Vec::new();
        let mut seen = HashSet::new();
        for file in files {
            if seen.insert(file.clone()) {
                self.validate_workbook_file(project_id.as_deref(), &file)
                    .await?;
                unique.push(file);
            }
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let now = Utc::now().timestamp_millis();
        let id = match workbook_id {
            Some(id) => {
                let row = Self::workbook_row(&tx, id).await?;
                if row.project_id != project_id {
                    return Err(ProjectError::WorkbookNotFound);
                }
                tx.execute(UPDATE, (id.to_string(), name.as_str(), description.as_str(), now))
                    .await?;
                tx.execute(CLEAR_FILES, (id.to_string(),)).await?;
                id
            }
            None => {
                let id = Uuid::new_v4();
                tx.execute(
                    INSERT,
                    (
                        id.to_string(),
                        level.as_str(),
                        project_id.as_deref(),
                        name.as_str(),
                        description.as_str(),
                        now,
                    ),
                )
                .await?;
                id
            }
        };
        for (position, file) in unique.iter().enumerate() {
            let (location, owner) = file.location.stored();
            tx.execute(
                INSERT_FILE,
                (
                    id.to_string(),
                    file.role.as_str(),
                    location,
                    owner,
                    file.path.as_str(),
                    position as i64,
                ),
            )
            .await?;
        }
        tx.commit().await?;
        self.announce_workbooks(project_id.clone()).await;
        let row = Row {
            id,
            level,
            project_id,
            name,
            description,
            updated_at: now,
        };
        self.describe_workbook(&connection, row).await
    }

    /// Deletes a workbook; tasks still naming it then resolve to nothing.
    pub(super) async fn delete_workbook(&self, workbook_id: Uuid) -> Result<(), ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let row = Self::workbook_row(&tx, workbook_id).await?;
        tx.execute(CLEAR_FILES, (workbook_id.to_string(),)).await?;
        tx.execute(DELETE, (workbook_id.to_string(),)).await?;
        tx.commit().await?;
        self.announce_workbooks(row.project_id).await;
        Ok(())
    }

    /// Sets which workbooks hold one vault document, among one project's workbooks or, when none is named, every
    /// global and project workbook.
    pub(super) async fn set_document_workbooks(
        &self,
        project_id: Option<String>,
        vault: Option<String>,
        path: String,
        workbook_ids: Vec<Uuid>,
    ) -> Result<(), ProjectError> {
        let doc = WorkbookFileRef {
            role: WorkbookFileRole::Doc,
            location: WorkbookLocation::Vault { vault },
            path,
        };
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let level = project_id.as_ref().map(|_| WorkbookLevel::Project);
        let scope = Self::workbook_rows(&connection, level, project_id.as_deref()).await?;
        if workbook_ids
            .iter()
            .any(|id| !scope.iter().any(|row| row.id == *id))
        {
            return Err(ProjectError::WorkbookNotFound);
        }
        if !workbook_ids.is_empty() {
            self.validate_workbook_file(None, &doc).await?;
        }
        let (_, owner) = doc.location.stored();
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut touched = HashSet::new();
        for row in &scope {
            let holds = Self::workbook_files(&tx, row.id).await?.contains(&doc);
            let wanted = workbook_ids.contains(&row.id);
            if holds && !wanted {
                tx.execute(REMOVE_DOC, (row.id.to_string(), owner, doc.path.as_str()))
                    .await?;
                touched.insert(row.project_id.clone());
            } else if wanted && !holds {
                let mut rows = tx
                    .query(NEXT_POSITION, (row.id.to_string(), WorkbookFileRole::Doc.as_str()))
                    .await?;
                let position: i64 = rows.next().await?.map_or(Ok(0), |row| row.get(0))?;
                drop(rows);
                tx.execute(
                    INSERT_FILE,
                    (
                        row.id.to_string(),
                        WorkbookFileRole::Doc.as_str(),
                        "vault",
                        owner,
                        doc.path.as_str(),
                        position,
                    ),
                )
                .await?;
                touched.insert(row.project_id.clone());
            }
        }
        tx.commit().await?;
        for project_id in touched {
            self.announce_workbooks(project_id).await;
        }
        Ok(())
    }

    /// Resolves workbook id strings and returns every file's full text, each file once. Global workbooks always
    /// resolve; project workbooks only when `project_id` names their project. Other ids and broken files add
    /// nothing.
    pub(super) async fn resolve_workbooks(
        &self,
        project_id: Option<String>,
        workbook_ids: Vec<String>,
    ) -> Result<ResolvedWorkbooks, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut resolved = ResolvedWorkbooks::default();
        let mut seen = HashSet::new();
        for id in workbook_ids
            .iter()
            .filter_map(|id| Uuid::parse_str(id.trim()).ok())
        {
            let Ok(row) = Self::workbook_row(&connection, id).await else {
                continue;
            };
            if row.level == WorkbookLevel::Project && row.project_id != project_id {
                continue;
            }
            for file in Self::workbook_files(&connection, row.id).await? {
                if !seen.insert(file.clone()) {
                    continue;
                }
                let Some(text) = self.workbook_file_text(&file).await else {
                    continue;
                };
                let target = match file.role {
                    WorkbookFileRole::Doc => &mut resolved.docs,
                    WorkbookFileRole::Exemplar => &mut resolved.exemplars,
                };
                target.push(WorkbookText { file, text });
            }
        }
        Ok(resolved)
    }

    /// Roots a picked file may sit under: every known vault for docs; for exemplars the named project's folder,
    /// or every project's when none is named.
    async fn workbook_roots(
        &self,
        project_id: Option<&str>,
        role: WorkbookFileRole,
    ) -> Result<Vec<(WorkbookLocation, PathBuf)>, ProjectError> {
        let mut roots = Vec::new();
        match role {
            WorkbookFileRole::Exemplar => {
                let ids = match project_id {
                    Some(id) => vec![id.to_owned()],
                    None => match self.list_projects().await? {
                        ProjectResponse::ProjectsListed { projects } => {
                            projects.into_iter().map(|project| project.id).collect()
                        }
                        _ => Vec::new(),
                    },
                };
                for id in ids {
                    if let Ok(root) = self.context_root(&id).await {
                        roots.push((WorkbookLocation::Project { project_id: id }, root));
                    }
                }
            }
            WorkbookFileRole::Doc => {
                let database = open_local_db(&self.config_dir).await?;
                let connection = connect_database(&database).await?;
                let mut rows = connection.query(LIST_BOUND, ()).await?;
                let mut ids = Vec::new();
                while let Some(row) = rows.next().await? {
                    ids.push(row.get::<String>(0)?);
                }
                for id in ids {
                    if let Ok(root) = self.vault_root(&id).await {
                        roots.push((WorkbookLocation::Vault { vault: Some(id) }, root));
                    }
                }
                if let Ok(output) = dispatch_get_config_section(
                    &self.context,
                    GetConfigSectionInput {
                        section: KNOWLEDGE_SECTION.to_owned(),
                    },
                )
                .await
                    && let Ok(config) = serde_json::from_value::<KnowledgeConfig>(output.value)
                    && let Some(root) = config.root
                {
                    roots.push((WorkbookLocation::Vault { vault: None }, root));
                }
            }
        }
        Ok(roots)
    }

    /// Maps a picked absolute path onto a workbook file: docs into whichever known vault holds them, exemplars
    /// into the named project's folder (any project's when none is named).
    pub(super) async fn locate_workbook_file(
        &self,
        project_id: Option<String>,
        role: WorkbookFileRole,
        path: PathBuf,
    ) -> Result<WorkbookFileRef, ProjectError> {
        let picked = tokio::task::spawn_blocking(move || {
            std::fs::canonicalize(path)
                .ok()
                .filter(|path| path.is_file())
        })
        .await
        .map_err(|_| ProjectError::ContextUnavailable)?
        .ok_or_else(|| role.outside())?;
        for (location, root) in self.workbook_roots(project_id.as_deref(), role).await? {
            let Ok(root) = std::fs::canonicalize(&root) else {
                continue;
            };
            if let Ok(relative) = picked.strip_prefix(&root)
                && let Some(path) = relative_slash(relative)
            {
                return Ok(WorkbookFileRef { role, location, path });
            }
        }
        Err(role.outside())
    }

    /// Announces a workbook change on its project, or with an empty project id for a global workbook.
    async fn announce_workbooks(&self, project_id: Option<String>) {
        let project_id = project_id.unwrap_or_else(|| GLOBAL_EVENT.to_owned());
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectChanged { project_id })
            .await;
    }
}
