use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use aves::flow::{
    FlowAppCheckpoint, FlowAppCheckpointFuture, FlowAppHookContext, FlowAppHookError, FlowAppHookFuture,
    FlowAppLandingContext, FlowAppWorkspaceHook, FlowExecutionId, FlowExecutionStatus,
};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt, OpenOptionsSyncExt};
use cap_std::{ambient_authority, fs::Dir};
use jj_lib::backend::{ChangeId, CommitId};
use jj_lib::object_id::ObjectId as _;
use jj_lib::settings::UserSettings;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use super::jj::{JjLanding, recover_landing, validate_cache_destinations};
use super::record::{CaptureAbsentReason, LandingCapture};
use super::roots::{CacheLandingStatus, ExecutionCache};
use super::{
    AgentIdentity, DELETE_CHECKPOINT_SQL, JobRecord, JobRecordStore, LOAD_CHECKPOINT_SQL, LOAD_EXECUTION_ROOT_SQL,
    NodeCorrelation, RootAssemblyRecord, RootStore, SAVE_CHECKPOINT_SQL, WorkIdentity, WorkspaceCancelMode,
    WorkspaceError, WorkspaceIntent, WorkspaceIntentSource, archive_landing, checkpoint_jj, discard_workspace,
    takeoff_jj,
};
use crate::project::caches::{CacheMapping, CacheMode, authorized_source, load_mappings, validate_destination};
use crate::project::{GET_PROJECT_SQL, ProjectBroadcast, scripts::read_resolved_scripts, types::ProjectError};
use crate::ticket::{CaptureLandingInput, TicketSudoService};
use crate::utils::database::open_local_db;

pub(crate) struct YachWorkspaceHook {
    config_dir: PathBuf,
    settings: UserSettings,
    tickets: OnceLock<ServiceReader<dyn TicketSudoService>>,
    project_broadcasts: OnceLock<mpsc::Sender<ProjectBroadcast>>,
}

impl YachWorkspaceHook {
    pub(crate) fn new(config_dir: PathBuf, settings: UserSettings) -> Self {
        Self {
            config_dir,
            settings,
            tickets: OnceLock::new(),
            project_broadcasts: OnceLock::new(),
        }
    }

    pub(crate) fn set_ticket_reader(&self, tickets: ServiceReader<dyn TicketSudoService>) {
        let _ = self.tickets.set(tickets);
    }

    pub(crate) fn set_project_broadcasts(&self, broadcasts: mpsc::Sender<ProjectBroadcast>) {
        let _ = self.project_broadcasts.set(broadcasts);
    }

    async fn capture_landing(&self, flow_id: aves::flow::FlowId, execution_id: FlowExecutionId) -> LandingCapture {
        let Some(service) = self.tickets.get().and_then(ServiceReader::get) else {
            return LandingCapture::Absent {
                reason: CaptureAbsentReason::TicketServiceUnavailable,
            };
        };
        let capture = match service
            .capture_landing(CaptureLandingInput { flow_id, execution_id })
            .await
        {
            Ok(output) => match output.capture {
                Some(capture) => capture,
                None => {
                    return LandingCapture::Absent {
                        reason: CaptureAbsentReason::NoTicketAssociation,
                    };
                }
            },
            Err(_) => {
                return LandingCapture::Absent {
                    reason: CaptureAbsentReason::TicketCaptureFailed,
                };
            }
        };
        match self.capture_project(&capture.project_id).await {
            Ok((scripts, schemas)) => LandingCapture::Captured {
                scripts: scripts.map(Box::new),
                schemas: Box::new(schemas),
                values: Box::new(serde_json::Value::Object(capture.values.into_iter().collect())),
            },
            Err(_) => LandingCapture::Absent {
                reason: CaptureAbsentReason::ProjectCaptureFailed,
            },
        }
    }

    async fn capture_project(
        &self,
        project_id: &str,
    ) -> Result<(Option<serde_json::Value>, serde_json::Value), ProjectError> {
        const SLOTS: &str = include_str!("../queries/list_slot_definitions.sql");
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut projects = connection.query(GET_PROJECT_SQL, (project_id,)).await?;
        if projects.next().await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let mut rows = connection.query(SLOTS, (project_id,)).await?;
        let mut schemas = serde_json::Map::new();
        while let Some(row) = rows.next().await? {
            schemas.insert(row.get(0)?, serde_json::from_str(&row.get::<String>(1)?)?);
        }
        let scripts = read_resolved_scripts(&self.config_dir, project_id)
            .await?
            .map(serde_json::to_value)
            .transpose()?;
        Ok((scripts, serde_json::Value::Object(schemas)))
    }

    async fn takeoff_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(());
        };
        let roots = RootStore::new(&self.config_dir);
        let (project_root, commit_hex, scope, kind, prior_root) = match intent.source {
            WorkspaceIntentSource::Project { root } => {
                let path = root.as_path().to_path_buf();
                let commit = tokio::task::spawn_blocking(move || git_head(&path))
                    .await
                    .map_err(WorkspaceError::JobRecordWorker)?
                    .ok_or(WorkspaceError::ProjectNotGit)?;
                (
                    root.as_path().to_path_buf(),
                    commit,
                    intent.scope.clone().unwrap_or_default(),
                    false,
                    None,
                )
            }
            WorkspaceIntentSource::RecordedRoot { reference } => {
                let prior = roots.load(&reference).await?;
                let scope = intent.scope.clone().unwrap_or_else(|| prior.scope.clone());
                RootStore::ensure_narrower(&prior.scope, &scope)?;
                (
                    prior.project_root.clone(),
                    prior.commit_id.clone(),
                    scope,
                    true,
                    Some(prior),
                )
            }
            WorkspaceIntentSource::RecordedLanding { flow_id, execution_id } => {
                let landing = JobRecordStore::new(&self.config_dir)
                    .read_landing(flow_id, execution_id)
                    .await?;
                let crate::project::ProjectLandingState::Landed { landing } = landing else {
                    return Err(WorkspaceError::RootRecordNotFound);
                };
                let work = landing.work.ok_or(WorkspaceError::RootRecordNotFound)?;
                let prior = roots.load(&landing.root_id).await?;
                let scope = intent.scope.clone().unwrap_or_else(|| prior.scope.clone());
                RootStore::ensure_narrower(&prior.scope, &scope)?;
                if prior.execution_id != execution_id || prior.flow_id != flow_id {
                    return Err(WorkspaceError::JobRecordExecutionMismatch);
                }
                (prior.project_root.clone(), work.state, scope, true, Some(prior))
            }
            WorkspaceIntentSource::GitCommit { root, commit_id } => (
                root.as_path().to_path_buf(),
                commit_id,
                intent.scope.clone().unwrap_or_default(),
                false,
                None,
            ),
        };
        let commit = CommitId::try_from_hex(&commit_hex).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
        let mut record = RootStore::record(
            context.flow_id,
            context.execution_id,
            &project_root,
            &context.execution_root,
            Some(&scope),
            commit_hex,
            kind,
        )?;
        let settings = self.settings.clone();
        let destination = context.execution_root.clone();
        let scope_for_jj = scope.clone();
        tokio::task::spawn_blocking(move || takeoff_jj(&settings, &project_root, &destination, commit, &scope_for_jj))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        // Team assets go only into this execution root, never the central homebase or the user's project.
        if let Some(team) = intent.team.clone() {
            let leader = corv::AgentId::try_from(team.agent.clone())
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            let root = context.execution_root.clone();
            let library = crate::utils::agents::library();
            tokio::task::spawn_blocking(move || corv::install_team_at_root(&team.provider, library, &root, &leader))
                .await
                .map_err(WorkspaceError::JobRecordWorker)?
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        }
        if let Some(project_id) = &intent.project_id {
            let mappings = load_mappings(&self.config_dir, &project_id.0)
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            record.caches = mappings
                .into_iter()
                .map(|mapping| ExecutionCache {
                    mapping,
                    applied: false,
                    landing_status: None,
                })
                .collect();
        }
        roots.save(&record).await?;
        let settings = self.settings.clone();
        let root = context.execution_root.clone();
        let destinations = record
            .caches
            .iter()
            .map(|cache| cache.mapping.destination.clone())
            .collect::<Vec<_>>();
        tokio::task::spawn_blocking(move || {
            Handle::current().block_on(validate_cache_destinations(&settings, &root, &destinations))
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)??;
        for index in 0..record.caches.len() {
            let root = context.execution_root.clone();
            let mapping = record.caches[index].mapping.clone();
            let prior = prior_root.as_ref().and_then(|prior| {
                prior
                    .caches
                    .iter()
                    .find(|cache| cache.mapping.id == mapping.id)
                    .map(|cache| (prior.execution_id, cache.clone()))
            });
            let config = self.config_dir.clone();
            let mut outcomes = tokio::task::spawn_blocking(move || match prior {
                Some((execution_id, cache)) if cache.mapping == mapping => {
                    restore_recorded_cache(&root, &config, execution_id, cache).map(|cache| vec![cache])
                }
                Some(_) => Ok(vec![ExecutionCache {
                    mapping,
                    applied: false,
                    landing_status: Some(CacheLandingStatus::Failed),
                }]),
                None => materialize_caches(&root, vec![mapping]),
            })
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
            record.caches[index] = outcomes.remove(0);
            roots.save(&record).await?;
        }
        // Start-time notification so project task Running state refreshes when a run begins, not only at landing.
        if let (Some(project_id), Some(broadcasts)) = (intent.project_id, self.project_broadcasts.get()) {
            let _ = broadcasts
                .send(ProjectBroadcast::ProjectChanged {
                    project_id: project_id.0,
                })
                .await;
        }
        Ok(())
    }

    async fn landing_inner(&self, context: FlowAppLandingContext) -> Result<(), WorkspaceError> {
        let execution = context.execution;
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, execution.flow_id).await? else {
            return Ok(());
        };
        let execution_id = execution.execution_id.to_string();
        let execution_root = execution.execution_root.clone();
        let config_dir = self.config_dir.clone();
        let mut root = load_execution_root(&self.config_dir, execution.execution_id).await?;
        for cache in &mut root.caches {
            cache.landing_status = Some(if !cache.applied {
                CacheLandingStatus::SourceGone
            } else if cache.mapping.mode == CacheMode::Link {
                CacheLandingStatus::Mapped
            } else {
                CacheLandingStatus::Failed
            });
        }
        let landed = if context.status == FlowExecutionStatus::Aborted {
            if intent.cancel_mode == WorkspaceCancelMode::Archive {
                if let Some(identity) = recover_landing(&execution_root, &config_dir, &execution_id).await? {
                    Some(identity)
                } else {
                    let caches = RootStore::new(&self.config_dir)
                        .load_execution(execution.flow_id, execution.execution_id)
                        .await?
                        .ok_or(WorkspaceError::RootRecordNotFound)?
                        .caches
                        .into_iter()
                        .map(|cache| cache.mapping.destination)
                        .collect::<Vec<_>>();
                    let settings = self.settings.clone();
                    let root = execution_root.clone();
                    let runtime = Handle::current();
                    let identity =
                        tokio::task::spawn_blocking(move || runtime.block_on(checkpoint_jj(&settings, &root, &caches)))
                            .await
                            .map_err(WorkspaceError::JobRecordWorker)??;
                    let database = open_local_db(&self.config_dir).await?;
                    connect_database(&database)
                        .await?
                        .execute(
                            SAVE_CHECKPOINT_SQL,
                            (
                                execution.execution_id.to_string(),
                                identity.change_id.hex(),
                                identity.commit_id.hex(),
                            ),
                        )
                        .await
                        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
                    archive_landing(&execution_root, &config_dir, &execution_id, &identity).await?;
                    Some(identity)
                }
            } else {
                discard_workspace(&execution_root).await?;
                None
            }
        } else {
            let identity = load_checkpoint(&self.config_dir, execution.execution_id)
                .await?
                .ok_or(WorkspaceError::WorkingCopyCommitMissing)?;
            archive_landing(&execution_root, &config_dir, &execution_id, &identity).await?;
            Some(identity)
        };
        if landed.is_some() && !root.caches.is_empty() {
            let archive = config_dir.join("work").join(&execution_id);
            let source_root = execution_root.clone();
            let caches = root.caches.clone();
            match tokio::task::spawn_blocking(move || archive_caches(&source_root, &archive, caches)).await {
                Ok(caches) => {
                    let archive = config_dir.join("work").join(&execution_id);
                    match tokio::task::spawn_blocking(move || copy_back_caches(&archive, caches)).await {
                        Ok(caches) => root.caches = caches,
                        Err(error) => tracing::warn!(%error, "cache copy-back worker failed"),
                    }
                }
                Err(error) => tracing::warn!(%error, "cache archive worker failed"),
            }
        }
        let capture = self
            .capture_landing(execution.flow_id, execution.execution_id)
            .await;
        let node_correlations = context
            .correlations
            .into_iter()
            .map(|correlation| NodeCorrelation {
                flow_node_id: correlation.flow_node_id,
                node_execution_id: correlation.node_execution_id,
            })
            .collect::<Vec<_>>();
        let agents = intent
            .agent_identity
            .map(|identity| {
                vec![AgentIdentity {
                    provider: identity.provider,
                    agent: identity.agent,
                    nodes: node_correlations.clone(),
                }]
            })
            .unwrap_or_default();
        JobRecordStore::new(&self.config_dir)
            .land(&JobRecord {
                execution_id: execution.execution_id,
                flow_id: execution.flow_id,
                outcome: context.status,
                agent_identity_available: !agents.is_empty(),
                agents,
                node_correlations,
                scope: root.scope.clone(),
                root,
                capture,
                work: landed.map(|landed| WorkIdentity {
                    logical: landed.change_id.hex(),
                    state: landed.commit_id.hex(),
                    physical: execution.execution_id.to_string(),
                }),
            })
            .await?;
        if let (Some(project_id), Some(broadcasts)) = (intent.project_id, self.project_broadcasts.get()) {
            let _ = broadcasts
                .send(ProjectBroadcast::ProjectChanged {
                    project_id: project_id.0,
                })
                .await;
        }
        Ok(())
    }

    async fn release_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        if WorkspaceIntent::load(&self.config_dir, context.flow_id)
            .await?
            .is_none()
        {
            return Ok(());
        }
        JobRecordStore::new(&self.config_dir)
            .delete(context.execution_id)
            .await?;
        let db = open_local_db(&self.config_dir).await?;
        connect_database(&db)
            .await?
            .execute(DELETE_CHECKPOINT_SQL, (context.execution_id.to_string(),))
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        RootStore::new(&self.config_dir)
            .release_execution(context.execution_id)
            .await?;
        let archive = self
            .config_dir
            .join("work")
            .join(context.execution_id.to_string());
        match tokio::fs::remove_dir_all(&archive).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(source) => Err(WorkspaceError::WorkspaceIo { path: archive, source }),
        }
    }
}

/// Restore only a still-selected mapping from its recorded execution's completed archive.
fn restore_recorded_cache(
    root: &Path,
    config: &Path,
    execution_id: FlowExecutionId,
    mut cache: ExecutionCache,
) -> Result<ExecutionCache, WorkspaceError> {
    cache.landing_status = None;
    if !cache.applied {
        cache.landing_status = Some(CacheLandingStatus::SourceGone);
        return Ok(cache);
    }
    if cache.mapping.mode == CacheMode::Link {
        return Ok(materialize_caches(root, vec![cache.mapping])?.remove(0));
    }
    let source = authorized_source(&cache.mapping).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let Some(source) = source else {
        cache.applied = false;
        cache.landing_status = Some(CacheLandingStatus::SourceGone);
        return Ok(cache);
    };
    open_authorized_cache(&source).map_err(|source_error| WorkspaceError::WorkspaceIo {
        path: source,
        source: source_error,
    })?;
    let archive = config.join("work").join(execution_id.to_string());
    let manifest = std::fs::read(archive.join("caches.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<ExecutionCache>>(&bytes).ok());
    let id = &cache.mapping.id;
    let safe_id = !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    let complete = safe_id
        && std::fs::read(archive.join("caches").join([".", id, ".complete"].concat()))
            .is_ok_and(|bytes| bytes == b"complete");
    let recorded = manifest
        .as_ref()
        .and_then(|entries| entries.iter().find(|entry| entry.mapping == cache.mapping));
    if !complete || !recorded.is_some_and(|entry| entry.applied) {
        cache.applied = false;
        cache.landing_status = Some(CacheLandingStatus::Failed);
        return Ok(cache);
    }
    let archive_path = archive.join("caches").join(id);
    let copy = (|| -> std::io::Result<()> {
        let source = open_authorized_cache(&archive_path)?;
        let root_dir = open_authorized_cache(root)?;
        let destination = Path::new(&cache.mapping.destination);
        validate_destination(&root_dir, destination).map_err(std::io::Error::other)?;
        let parent = cache_parent(&root_dir, destination.parent().unwrap_or(Path::new("")), true)?;
        let name = destination.file_name().ok_or(ErrorKind::InvalidInput)?;
        parent.create_dir(name)?;
        let target = parent.open_dir_nofollow(name)?;
        copy_cache(&source, &target)
    })();
    copy.map_err(|source| WorkspaceError::WorkspaceIo {
        path: root.join(&cache.mapping.destination),
        source,
    })?;
    Ok(cache)
}

fn materialize_caches(root: &Path, mappings: Vec<CacheMapping>) -> Result<Vec<ExecutionCache>, WorkspaceError> {
    let dir = Dir::open_ambient_dir(root, ambient_authority()).map_err(|source| WorkspaceError::WorkspaceIo {
        path: root.to_path_buf(),
        source,
    })?;
    let mut outcomes = Vec::new();
    for mapping in mappings {
        let source = authorized_source(&mapping).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let Some(source) = source else {
            outcomes.push(ExecutionCache {
                mapping,
                applied: false,
                landing_status: None,
            });
            continue;
        };
        let destination = Path::new(&mapping.destination);
        validate_destination(&dir, destination).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let parent = destination.parent().unwrap_or(Path::new(""));
        if !parent.as_os_str().is_empty() {
            dir.create_dir_all(parent)
                .map_err(|source| WorkspaceError::WorkspaceIo {
                    path: root.join(parent),
                    source,
                })?;
        }
        let parent_dir = if parent.as_os_str().is_empty() {
            dir.try_clone()
        } else {
            dir.open_dir(parent)
        }
        .map_err(|source| WorkspaceError::WorkspaceIo {
            path: root.join(parent),
            source,
        })?;
        let name = destination
            .file_name()
            .ok_or_else(|| WorkspaceError::RootRecord(Box::new(ProjectError::InvalidCacheDestination)))?;
        if mapping.mode == CacheMode::Copy {
            let source_dir = open_authorized_cache(&source).map_err(|source_error| WorkspaceError::WorkspaceIo {
                path: source.clone(),
                source: source_error,
            })?;
            parent_dir
                .create_dir(name)
                .map_err(|source| WorkspaceError::WorkspaceIo {
                    path: root.join(destination),
                    source,
                })?;
            let target = parent_dir
                .open_dir_nofollow(name)
                .map_err(|source| WorkspaceError::WorkspaceIo {
                    path: root.join(destination),
                    source,
                })?;
            copy_cache(&source_dir, &target).map_err(|source| WorkspaceError::WorkspaceIo {
                path: root.join(destination),
                source,
            })?;
            outcomes.push(ExecutionCache {
                mapping,
                applied: true,
                landing_status: None,
            });
            continue;
        }
        #[cfg(not(windows))]
        parent_dir
            .symlink_contents(&source, name)
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: root.join(destination),
                source,
            })?;
        #[cfg(windows)]
        return Err(WorkspaceError::WorkspaceIo {
            path: root.join(destination),
            source: std::io::Error::from(ErrorKind::Unsupported),
        });
        #[cfg(not(windows))]
        outcomes.push(ExecutionCache {
            mapping,
            applied: true,
            landing_status: None,
        });
    }
    Ok(outcomes)
}

/// Acquires each canonical path component without following replacement symlinks.
fn open_authorized_cache(path: &Path) -> std::io::Result<Dir> {
    let root = path
        .ancestors()
        .last()
        .filter(|root| root.is_absolute())
        .ok_or(ErrorKind::InvalidInput)?;
    let mut dir = Dir::open_ambient_dir(root, ambient_authority())?;
    let relative = path
        .strip_prefix(root)
        .map_err(|_| ErrorKind::InvalidInput)?;
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(ErrorKind::InvalidInput.into());
        };
        dir = dir.open_dir_nofollow(name)?;
    }
    Ok(dir)
}

/// Archive applied copies without publishing them back to their source.
fn archive_caches(root: &Path, archive: &Path, mut caches: Vec<ExecutionCache>) -> Vec<ExecutionCache> {
    for cache in &mut caches {
        if cache.applied && cache.mapping.mode == CacheMode::Copy {
            cache.landing_status = Some(match archive_cache(root, archive, cache) {
                Ok(()) => CacheLandingStatus::Archived,
                Err(error) => {
                    tracing::warn!(cache_id = %cache.mapping.id, %error, "cache archive failed");
                    CacheLandingStatus::Failed
                }
            });
        }
    }
    // The job record also carries these outcomes; this manifest keeps them beside the archive.
    if let Err(error) = save_outcomes(archive, &caches) {
        tracing::warn!(%error, "cache archive manifest failed");
        for cache in &mut caches {
            if cache.landing_status == Some(CacheLandingStatus::Archived) {
                cache.landing_status = Some(CacheLandingStatus::Failed);
            }
        }
    }
    caches
}

fn archive_cache(root: &Path, archive: &Path, cache: &ExecutionCache) -> std::io::Result<()> {
    let id = &cache.mapping.id;
    if id.is_empty()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let caches = archive.join("caches");
    std::fs::create_dir_all(&caches)?;
    let target = caches.join(id);
    let marker = caches.join([".", id, ".complete"].concat());
    if std::fs::read(&marker).is_ok_and(|contents| contents == b"complete") && target.is_dir() {
        return Ok(());
    }
    // Never overwrite an unmarked archive: it may be a completed copy interrupted before the marker.
    if target.exists() {
        return Err(ErrorKind::AlreadyExists.into());
    }
    let destination = Path::new(&cache.mapping.destination);
    let root_dir = open_authorized_cache(root)?;
    validate_destination(&root_dir, destination).map_err(std::io::Error::other)?;
    let mut source = root_dir;
    for component in destination.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(ErrorKind::InvalidInput.into());
        };
        source = source.open_dir_nofollow(name)?;
    }
    let temporary = caches.join([".", id, ".", &uuid::Uuid::new_v4().to_string(), ".tmp"].concat());
    std::fs::create_dir(&temporary)?;
    let result = (|| -> std::io::Result<()> {
        let target_dir = open_authorized_cache(&temporary)?;
        copy_cache(&source, &target_dir)?;
        std::fs::create_dir(&target)?;
        let final_dir = open_authorized_cache(&target)?;
        copy_cache(&target_dir, &final_dir)?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)?;
        file.write_all(b"complete")?;
        file.sync_all()
    })();
    let _ = std::fs::remove_dir_all(&temporary);
    result
}

/// Copies each archived Copy-mode cache back into its authorized source, overwriting files in place.
fn copy_back_caches(archive: &Path, mut caches: Vec<ExecutionCache>) -> Vec<ExecutionCache> {
    for cache in &mut caches {
        if cache.landing_status != Some(CacheLandingStatus::Archived) {
            continue;
        }
        cache.landing_status = Some(match copy_back_cache(archive, cache) {
            Ok(status) => status,
            Err(error) => {
                tracing::warn!(cache_id = %cache.mapping.id, %error, "cache copy-back failed");
                CacheLandingStatus::Failed
            }
        });
    }
    if let Err(error) = save_outcomes(archive, &caches) {
        tracing::warn!(%error, "cache outcome manifest failed");
    }
    caches
}

fn copy_back_cache(archive: &Path, cache: &ExecutionCache) -> std::io::Result<CacheLandingStatus> {
    let Some(source_path) = authorized_source(&cache.mapping).map_err(std::io::Error::other)? else {
        return Ok(CacheLandingStatus::SourceGone);
    };
    let source = match open_authorized_cache(&source_path) {
        Ok(dir) => dir,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(CacheLandingStatus::SourceGone),
        Err(error) => return Err(error),
    };
    let landed = open_authorized_cache(&archive.join("caches").join(&cache.mapping.id))?;
    copy_cache(&landed, &source)?;
    Ok(CacheLandingStatus::Mapped)
}

/// Writes the cache outcome manifest beside the archive through a temporary file.
fn save_outcomes(archive: &Path, caches: &[ExecutionCache]) -> std::io::Result<()> {
    let manifest = archive.join("caches.json");
    let temporary = archive.join("caches.json.tmp");
    let bytes = serde_json::to_vec(caches).map_err(std::io::Error::other)?;
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    std::fs::rename(&temporary, &manifest)
}

fn cache_parent(root: &Dir, path: &Path, create: bool) -> std::io::Result<Dir> {
    let mut dir = root.try_clone()?;
    for component in path.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(ErrorKind::InvalidInput.into());
        };
        if create {
            match dir.create_dir(name) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        dir = dir.open_dir_nofollow(name)?;
    }
    Ok(dir)
}

/// Copies a cache tree, reusing existing directories and overwriting files; symlinks and special files are rejected.
fn copy_cache(source: &Dir, target: &Dir) -> std::io::Result<()> {
    for entry in source.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            match target.create_dir(&name) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            let child = source.open_dir_nofollow(&name)?;
            let dest = target.open_dir_nofollow(&name)?;
            copy_cache(&child, &dest)?;
        } else if kind.is_file() {
            let mut options = cap_std::fs::OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No).nonblock(true);
            let mut input = source.open_with(&name, &options)?;
            if !input.metadata()?.is_file() {
                return Err(ErrorKind::InvalidData.into());
            }
            let mut output_options = cap_std::fs::OpenOptions::new();
            output_options
                .write(true)
                .create(true)
                .truncate(true)
                .follow(FollowSymlinks::No);
            let mut output = target.open_with(&name, &output_options)?;
            std::io::copy(&mut input, &mut output)?;
        } else {
            return Err(ErrorKind::InvalidData.into());
        }
    }
    Ok(())
}

impl FlowAppWorkspaceHook for YachWorkspaceHook {
    fn checkpoint(&self, context: FlowAppHookContext) -> FlowAppCheckpointFuture<'_> {
        Box::pin(async move { self.checkpoint_inner(context).await.map_err(hook_error) })
    }
    fn restore(&self, context: FlowAppHookContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move { self.restore_inner(context).await.map_err(hook_error) })
    }
    fn takeoff(&self, context: FlowAppHookContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move { self.takeoff_inner(context).await.map_err(hook_error) })
    }
    fn landing(&self, context: FlowAppLandingContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move { self.landing_inner(context).await.map_err(hook_error) })
    }
    fn release_artifacts(&self, context: FlowAppHookContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move { self.release_inner(context).await.map_err(hook_error) })
    }
}

impl YachWorkspaceHook {
    async fn checkpoint_inner(&self, context: FlowAppHookContext) -> Result<FlowAppCheckpoint, WorkspaceError> {
        if WorkspaceIntent::load(&self.config_dir, context.flow_id)
            .await?
            .is_none()
        {
            return Ok(FlowAppCheckpoint::Flow);
        }
        let caches = RootStore::new(&self.config_dir)
            .load_execution(context.flow_id, context.execution_id)
            .await?
            .ok_or(WorkspaceError::RootRecordNotFound)?
            .caches
            .into_iter()
            .map(|cache| cache.mapping.destination)
            .collect::<Vec<_>>();
        let settings = self.settings.clone();
        let root = context.execution_root.clone();
        let runtime = Handle::current();
        let identity = tokio::task::spawn_blocking(move || runtime.block_on(checkpoint_jj(&settings, &root, &caches)))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        let db = open_local_db(&self.config_dir).await?;
        connect_database(&db)
            .await?
            .execute(
                SAVE_CHECKPOINT_SQL,
                (
                    context.execution_id.to_string(),
                    identity.change_id.hex(),
                    identity.commit_id.hex(),
                ),
            )
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        Ok(FlowAppCheckpoint::App)
    }

    async fn restore_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(());
        };
        let root = load_execution_root(&self.config_dir, context.execution_id).await?;
        let commit = load_checkpoint(&self.config_dir, context.execution_id)
            .await?
            .map(|id| id.commit_id.hex())
            .unwrap_or(root.commit_id);
        let parent = CommitId::try_from_hex(&commit).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
        let scope = intent.scope.unwrap_or(root.scope);
        let project = root.project_root;
        let destination = context.execution_root;
        let settings = self.settings.clone();
        tokio::task::spawn_blocking(move || takeoff_jj(&settings, &project, &destination, parent, &scope))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        Ok(())
    }
}

async fn load_checkpoint(
    config_dir: &Path,
    execution_id: FlowExecutionId,
) -> Result<Option<JjLanding>, WorkspaceError> {
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(LOAD_CHECKPOINT_SQL, (execution_id.to_string(),))
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let Some(row) = rows
        .next()
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
    else {
        return Ok(None);
    };
    let change = row
        .get::<String>(0)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let commit = row
        .get::<String>(1)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let change_id = ChangeId::try_from_hex(&change).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
    let commit_id = CommitId::try_from_hex(&commit).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
    Ok(Some(JjLanding { change_id, commit_id }))
}

fn hook_error(error: WorkspaceError) -> FlowAppHookError {
    Box::new(error)
}

pub(crate) fn git_head(root: &Path) -> Option<String> {
    gix::open(root)
        .ok()?
        .head_id()
        .ok()
        .map(|id| id.to_string())
}

async fn load_execution_root(
    config_dir: &Path,
    execution_id: FlowExecutionId,
) -> Result<RootAssemblyRecord, WorkspaceError> {
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(LOAD_EXECUTION_ROOT_SQL, (execution_id.to_string(),))
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let row = rows
        .next()
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
        .ok_or(WorkspaceError::RootRecordNotFound)?;
    let json = row
        .get::<String>(0)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    serde_json::from_str(&json).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))
}

#[cfg(test)]
mod tests {
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::super::roots::{CacheLandingStatus, ExecutionCache, RootStore};
    #[cfg(unix)]
    use super::open_authorized_cache;
    use super::{
        YachWorkspaceHook, archive_cache, archive_caches, copy_back_cache, copy_back_caches, load_execution_root,
        materialize_caches, restore_recorded_cache,
    };
    use crate::project::ProjectBroadcast;
    #[cfg(unix)]
    use crate::project::caches::authorized_source;
    use crate::project::caches::{CacheMapping, CacheMode};
    use crate::project::workspace::{
        HandedOverProjectRoot, WorkspaceCancelMode, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource,
        WorkspaceService,
    };
    use crate::ticket::ProjectId;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use arrow::array::Array as _;
    use aves::flow::{
        FlowAppCheckpoint, FlowAppHookContext, FlowAppLandingContext, FlowAppWorkspaceHook, FlowExecutionId,
        FlowExecutionStatus, FlowId, FlowInvocationKind,
    };
    use aves::utils::database::connect_database;
    use gix::config::tree::Committer;
    use gix::object::tree::EntryKind;
    use gix::refs::transaction::PreviousValue;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::object_id::ObjectId as _;
    use jj_lib::settings::UserSettings;
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

    struct CacheFixture {
        temp: TempDir,
        source: PathBuf,
        root: PathBuf,
        archive: PathBuf,
        execution: FlowExecutionId,
        cache: ExecutionCache,
    }

    impl CacheFixture {
        fn new() -> Self {
            let temp = TempDir::new().unwrap();
            let source = temp.path().join("source");
            let root = temp.path().join("root");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&root).unwrap();
            fs::write(source.join("existing"), b"original").unwrap();
            let execution = FlowExecutionId(Uuid::new_v4());
            let archive = temp.path().join("work").join(execution.to_string());
            fs::create_dir_all(&archive).unwrap();
            let mapping = CacheMapping {
                id: "cache-one".into(),
                label: "cache".into(),
                source: source.to_str().unwrap().into(),
                authorized_source: source.canonicalize().unwrap().to_str().unwrap().into(),
                destination: "build/cache".into(),
                mode: CacheMode::Copy,
            };
            let cache = materialize_caches(&root, vec![mapping]).unwrap().remove(0);
            Self {
                temp,
                source,
                root,
                archive,
                execution,
                cache,
            }
        }

        fn archive(&self) -> ExecutionCache {
            let mut cache = self.cache.clone();
            archive_cache(&self.root, &self.archive, &cache).unwrap();
            cache.landing_status = Some(CacheLandingStatus::Archived);
            cache
        }
    }

    #[test]
    fn copy_back_with_authorized_source_succeeds() {
        let fixture = CacheFixture::new();
        fs::write(fixture.root.join("build/cache/existing"), b"updated").unwrap();
        let archived = fixture.archive();
        assert_eq!(
            copy_back_cache(&fixture.archive, &archived).unwrap(),
            CacheLandingStatus::Mapped
        );
        assert_eq!(fs::read(fixture.source.join("existing")).unwrap(), b"updated");
    }

    #[test]
    fn landing_copies_modified_file_back_to_source() {
        let fixture = CacheFixture::new();
        fs::write(fixture.root.join("build/cache/existing"), b"updated").unwrap();
        let archived = fixture.archive();
        let result = copy_back_caches(&fixture.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Mapped));
        assert_eq!(fs::read(fixture.source.join("existing")).unwrap(), b"updated");
        assert_eq!(
            fs::read(fixture.archive.join("caches/cache-one/existing")).unwrap(),
            b"updated"
        );
    }

    #[test]
    fn landing_overwrites_changed_source_from_archive() {
        let fixture = CacheFixture::new();
        fs::write(fixture.root.join("build/cache/existing"), b"workspace").unwrap();
        let archived = fixture.archive();
        fs::write(fixture.source.join("existing"), b"user change").unwrap();
        let result = copy_back_caches(&fixture.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Mapped));
        assert_eq!(fs::read(fixture.source.join("existing")).unwrap(), b"workspace");
        assert_eq!(
            fs::read(fixture.archive.join("caches/cache-one/existing")).unwrap(),
            b"workspace"
        );
        let manifest: Vec<ExecutionCache> =
            serde_json::from_slice(&fs::read(fixture.archive.join("caches.json")).unwrap()).unwrap();
        assert_eq!(manifest[0].landing_status, Some(CacheLandingStatus::Mapped));
    }

    #[test]
    fn landing_records_a_missing_source_directory() {
        let fixture = CacheFixture::new();
        let archived = fixture.archive();
        fs::remove_dir_all(&fixture.source).unwrap();
        let result = copy_back_caches(&fixture.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::SourceGone));
        assert_eq!(
            fs::read(fixture.archive.join("caches/cache-one/existing")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn landing_publishes_new_files_and_overwrites_collisions() {
        let fixture = CacheFixture::new();
        fs::write(fixture.root.join("build/cache/new"), b"generated").unwrap();
        let archived = fixture.archive();
        let result = copy_back_caches(&fixture.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Mapped));
        assert_eq!(fs::read(fixture.source.join("new")).unwrap(), b"generated");

        let other = CacheFixture::new();
        fs::write(other.root.join("build/cache/new"), b"generated").unwrap();
        let archived = other.archive();
        fs::write(other.source.join("new"), b"user file").unwrap();
        let result = copy_back_caches(&other.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Mapped));
        assert_eq!(fs::read(other.source.join("new")).unwrap(), b"generated");
    }

    #[test]
    fn copied_back_cache_restores_from_recorded_archive() {
        let fixture = CacheFixture::new();
        fs::write(fixture.root.join("build/cache/existing"), b"updated").unwrap();
        fs::write(fixture.root.join("build/cache/new"), b"new bytes").unwrap();
        let archived = fixture.archive();
        let result = copy_back_caches(&fixture.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Mapped));
        assert_eq!(fs::read(fixture.source.join("existing")).unwrap(), b"updated");
        assert_eq!(fs::read(fixture.source.join("new")).unwrap(), b"new bytes");

        let restored_root = fixture.temp.path().join("restored");
        fs::create_dir(&restored_root).unwrap();
        let restored = restore_recorded_cache(
            &restored_root,
            fixture.temp.path(),
            fixture.execution,
            fixture.cache.clone(),
        )
        .unwrap();
        assert!(restored.applied);
        assert_eq!(
            fs::read(restored_root.join("build/cache/existing")).unwrap(),
            b"updated"
        );
        assert_eq!(fs::read(restored_root.join("build/cache/new")).unwrap(), b"new bytes");
    }

    #[test]
    fn changed_mapping_does_not_restore_another_mapping_archive() {
        let fixture = CacheFixture::new();
        fixture.archive();
        let root = fixture.temp.path().join("changed-root");
        fs::create_dir(&root).unwrap();
        let mut cache = fixture.cache.clone();
        cache.mapping.destination = "different".into();
        let result = restore_recorded_cache(&root, fixture.temp.path(), fixture.execution, cache).unwrap();
        assert!(!result.applied);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Failed));
        assert!(!root.join("different").exists());
    }

    #[tokio::test]
    async fn recorded_takeoff_does_not_restore_removed_or_changed_mappings() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        let source = temp.path().join("cache-source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("file"), b"cache data").unwrap();
        let mapping = CacheMapping {
            id: "changed".into(),
            label: "cache".into(),
            source: source.to_str().unwrap().into(),
            authorized_source: source.canonicalize().unwrap().to_str().unwrap().into(),
            destination: "changed-cache".into(),
            mode: CacheMode::Copy,
        };
        let mut removed = mapping.clone();
        removed.id = "removed".into();
        removed.destination = "removed-cache".into();
        let prior_caches = materialize_caches(&context.execution_root, vec![mapping.clone(), removed]).unwrap();
        let roots = RootStore::new(temp.path());
        let mut prior = load_execution_root(temp.path(), context.execution_id)
            .await
            .unwrap();
        prior.caches = prior_caches.clone();
        roots.save(&prior).await.unwrap();
        let archive = temp
            .path()
            .join("work")
            .join(context.execution_id.to_string());
        fs::create_dir_all(&archive).unwrap();
        let archived = archive_caches(&context.execution_root, &archive, prior_caches);
        assert!(
            archived
                .iter()
                .all(|cache| cache.landing_status == Some(CacheLandingStatus::Archived))
        );

        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, root_path, created_at) VALUES (?1, ?2, ?3, ?4)",
                ("project-test", "Project", project_root.to_str().unwrap(), 1_i64),
            )
            .await
            .unwrap();
        connection.execute(
            "INSERT INTO project_caches (id, project_id, label, source, authorized_source, destination, mode) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("changed", "project-test", "cache", mapping.source.as_str(), mapping.authorized_source.as_str(), "new-destination", "copy"),
        ).await.unwrap();
        let next = FlowAppHookContext {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            definition_revision: 1,
            execution_root: temp.path().join("next-root"),
            invocation_kind: FlowInvocationKind::Manual,
        };
        fs::create_dir(&next.execution_root).unwrap();
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: next.flow_id,
                project_id: Some(ProjectId("project-test".into())),
                source: WorkspaceIntentSource::RecordedRoot {
                    reference: prior.root_id,
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
            },
        )
        .await
        .unwrap();
        hook.takeoff(next.clone()).await.unwrap();
        let result = load_execution_root(temp.path(), next.execution_id)
            .await
            .unwrap();
        assert_eq!(result.caches.len(), 1);
        assert_eq!(result.caches[0].mapping.id, "changed");
        assert!(!result.caches[0].applied);
        assert_eq!(result.caches[0].landing_status, Some(CacheLandingStatus::Failed));
        assert!(!next.execution_root.join("changed-cache").exists());
        assert!(!next.execution_root.join("new-destination").exists());
        assert!(!next.execution_root.join("removed-cache").exists());
        assert_eq!(fs::read(archive.join("caches/removed/file")).unwrap(), b"cache data");
    }

    #[test]
    fn copy_cache_materializes_files_and_records_missing_source() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("source");
        let root = temp.path().join("root");
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(source.join("nested/file"), b"cache content").unwrap();
        let mapping = CacheMapping {
            id: "one".into(),
            label: "cache".into(),
            source: source.to_str().unwrap().into(),
            authorized_source: source.canonicalize().unwrap().to_str().unwrap().into(),
            destination: "build/cache".into(),
            mode: CacheMode::Copy,
        };
        let result = materialize_caches(&root, vec![mapping.clone()]).unwrap();
        assert!(result[0].applied);
        assert_eq!(
            fs::read(root.join("build/cache/nested/file")).unwrap(),
            b"cache content"
        );
        fs::remove_dir_all(source).unwrap();
        let cold = materialize_caches(&root, vec![mapping]).unwrap();
        assert!(!cold[0].applied);
    }

    #[cfg(unix)]
    #[test]
    fn copy_cache_rejects_symlinks() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("source");
        let root = temp.path().join("root");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&root).unwrap();
        symlink("/etc", source.join("escape")).unwrap();
        let mapping = CacheMapping {
            id: "one".into(),
            label: "cache".into(),
            source: source.to_str().unwrap().into(),
            authorized_source: source.canonicalize().unwrap().to_str().unwrap().into(),
            destination: "cache".into(),
            mode: CacheMode::Copy,
        };
        assert!(materialize_caches(&root, vec![mapping]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn copy_source_acquisition_rejects_replaced_root_and_ancestor() {
        let temp = TempDir::new().unwrap();
        let parent = temp.path().join("parent");
        let source = parent.join("source");
        let outside = temp.path().join("outside");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir(&outside).unwrap();
        let mapping = CacheMapping {
            id: "one".into(),
            label: "cache".into(),
            source: source.to_str().unwrap().into(),
            authorized_source: source.canonicalize().unwrap().to_str().unwrap().into(),
            destination: "cache".into(),
            mode: CacheMode::Copy,
        };
        let authorized = authorized_source(&mapping).unwrap().unwrap();
        fs::rename(&source, parent.join("original")).unwrap();
        symlink(&outside, &source).unwrap();
        assert!(open_authorized_cache(&authorized).is_err());
        fs::remove_file(&source).unwrap();
        fs::rename(parent.join("original"), &source).unwrap();
        fs::rename(&parent, temp.path().join("original-parent")).unwrap();
        symlink(&outside, &parent).unwrap();
        assert!(open_authorized_cache(&authorized).is_err());
    }

    fn project(root: &Path) -> String {
        let repo = gix::init(root).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), "committed\n").unwrap();
        let blob = repo.write_blob(b"committed\n").unwrap().detach();
        let ignore = repo.write_blob(b"ignored.txt\n").unwrap().detach();
        let mut tree = repo
            .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
            .unwrap();
        tree.upsert("src/main.rs", EntryKind::Blob, blob).unwrap();
        tree.upsert(".gitignore", EntryKind::Blob, ignore).unwrap();
        let tree_id = tree.write().unwrap().detach();
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "1700000000 +0000",
        };
        let id = repo
            .commit_as(
                signature,
                signature,
                "HEAD",
                "fixture",
                tree_id,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach()
            .to_string();
        repo.index_from_tree(&tree_id)
            .unwrap()
            .write(Default::default())
            .unwrap();
        id
    }

    fn worktree_files(root: &Path, current: &Path, output: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
        for item in fs::read_dir(current).unwrap() {
            let item = item.unwrap();
            if item.file_name() == ".git" {
                continue;
            }
            let path = item.path();
            if item.file_type().unwrap().is_dir() {
                worktree_files(root, &path, output);
            } else if item.file_type().unwrap().is_file() {
                output.push((path.strip_prefix(root).unwrap().to_path_buf(), fs::read(path).unwrap()));
            }
        }
        output.sort_by(|a, b| a.0.cmp(&b.0));
    }

    fn settings() -> UserSettings {
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        UserSettings::from_config(config).unwrap()
    }

    async fn workspace_fixture() -> (TempDir, PathBuf, FlowAppHookContext, YachWorkspaceHook, String) {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("run");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        let project_commit = project(&project_root);
        let context = FlowAppHookContext {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            definition_revision: 1,
            execution_root: execution_root.clone(),
            invocation_kind: FlowInvocationKind::Manual,
        };
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: context.flow_id,
                project_id: None,
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
            },
        )
        .await
        .unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        hook.takeoff(context.clone()).await.unwrap();
        (temp, project_root, context, hook, project_commit)
    }

    #[tokio::test]
    async fn landing_notifies_project_only_after_record_is_durable() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: context.flow_id,
                project_id: Some(ProjectId("project-1".to_owned())),
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
            },
        )
        .await
        .unwrap();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
        hook.set_project_broadcasts(sender);
        assert!(
            hook.landing(FlowAppLandingContext {
                execution: context.clone(),
                status: FlowExecutionStatus::Succeeded,
                correlations: Vec::new(),
            })
            .await
            .is_err()
        );
        assert!(receiver.try_recv().is_err());
        hook.checkpoint(context.clone()).await.unwrap();
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
        })
        .await
        .unwrap();
        assert!(
            matches!(receiver.try_recv(), Ok(ProjectBroadcast::ProjectChanged { project_id }) if project_id == "project-1")
        );
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT landing_marker FROM job_records WHERE execution_id = ?1",
                (context.execution_id.to_string(),),
            )
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    }

    #[tokio::test]
    async fn takeoff_notifies_project_after_root_is_durable() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("run");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        project(&project_root);
        let context = FlowAppHookContext {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            definition_revision: 1,
            execution_root: execution_root.clone(),
            invocation_kind: FlowInvocationKind::Manual,
        };
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: context.flow_id,
                project_id: Some(ProjectId("project-1".to_owned())),
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
            },
        )
        .await
        .unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
        hook.set_project_broadcasts(sender);
        hook.takeoff(context.clone()).await.unwrap();
        assert!(
            matches!(receiver.try_recv(), Ok(ProjectBroadcast::ProjectChanged { project_id }) if project_id == "project-1")
        );
        assert!(
            RootStore::new(temp.path())
                .load_execution(context.flow_id, context.execution_id)
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn lifecycle_hooks_without_intent_do_not_create_workspace_artifacts() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), UserSettings::from_config(config).unwrap());
        let context = FlowAppHookContext {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            definition_revision: 1,
            execution_root: temp.path().join("execution"),
            invocation_kind: FlowInvocationKind::Manual,
        };
        hook.takeoff(context.clone()).await.unwrap();
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
        })
        .await
        .unwrap();
        hook.release_artifacts(context.clone()).await.unwrap();
        assert!(!context.execution_root.exists());
        assert!(!temp.path().join("work").exists());
        assert!(!temp.path().join("job_records").exists());
    }

    #[tokio::test]
    async fn release_after_landing_is_repeatable_and_removes_archive_record_and_roots() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("run");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        let project_commit = project(&project_root);
        let initial_head = gix::open(&project_root)
            .unwrap()
            .head_id()
            .unwrap()
            .to_string();
        let initial_head_name = gix::open(&project_root)
            .unwrap()
            .head_name()
            .unwrap()
            .unwrap()
            .to_string();
        let mut initial_files = Vec::new();
        worktree_files(&project_root, &project_root, &mut initial_files);
        let initial_index = fs::read(project_root.join(".git/index")).unwrap();
        let initial_config = fs::read(project_root.join(".git/config")).unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let context = FlowAppHookContext {
            execution_id,
            flow_id,
            definition_revision: 1,
            execution_root: execution_root.clone(),
            invocation_kind: FlowInvocationKind::Manual,
        };
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id,
                project_id: None,
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
            },
        )
        .await
        .unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        hook.takeoff(context.clone()).await.unwrap();
        assert!(!execution_root.join(".git").exists());
        assert!(!project_root.join(".jj").exists());
        fs::write(execution_root.join("src/main.rs"), "agent edit\n").unwrap();
        assert_eq!(hook.checkpoint(context.clone()).await.unwrap(), FlowAppCheckpoint::App);
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
        })
        .await
        .unwrap();
        let archive = temp.path().join("work").join(execution_id.to_string());
        assert!(archive.is_dir());
        assert!(!archive.join(".git").exists());
        let record_file = fs::read_dir(temp.path().join("job_records"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut reader = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(&record_file).unwrap())
            .unwrap()
            .build()
            .unwrap();
        let batch = reader.next().unwrap().unwrap();
        let work_id_index = batch.schema().index_of("work_state_id").unwrap();
        let landed_commit = batch
            .column(work_id_index)
            .as_any()
            .downcast_ref::<arrow::array::StringArray>()
            .unwrap()
            .value(0)
            .to_owned();
        let service = WorkspaceService::new(temp.path().to_path_buf(), settings());
        let result = service
            .commit_back(&project_root, &[execution_id], Some("yach/review-f4"))
            .await
            .unwrap();
        let project_repo = gix::open(&project_root).unwrap();
        let landed_ref = project_repo
            .find_reference("refs/heads/yach/review-f4")
            .unwrap();
        assert_eq!(landed_ref.id().to_string(), landed_commit);
        assert_eq!(result.final_commit_id.hex(), landed_commit);
        assert_eq!(project_repo.head_id().unwrap().to_string(), initial_head);
        assert_eq!(
            project_repo.head_name().unwrap().unwrap().to_string(),
            initial_head_name
        );
        let landed_object = project_repo.find_object(landed_ref.id()).unwrap();
        let landed = landed_object.try_into_commit().unwrap();
        let parents = landed
            .parent_ids()
            .map(|parent| parent.to_string())
            .collect::<Vec<_>>();
        assert_eq!(parents, [project_commit.clone()]);
        let mut final_files = Vec::new();
        worktree_files(&project_root, &project_root, &mut final_files);
        assert_eq!(final_files, initial_files);
        assert_eq!(fs::read(project_root.join(".git/index")).unwrap(), initial_index);
        assert_eq!(fs::read(project_root.join(".git/config")).unwrap(), initial_config);
        assert!(
            service
                .commit_back(&project_root, &[execution_id], Some("yach/review-f4"))
                .await
                .is_ok()
        );
        let mut occupied_project = gix::open(&project_root).unwrap();
        {
            let mut config = occupied_project.config_snapshot_mut();
            config.set_value(&Committer::NAME, "Fixture").unwrap();
            config
                .set_value(&Committer::EMAIL, "fixture@example.invalid")
                .unwrap();
            config.commit().unwrap();
        }
        let baseline = gix::ObjectId::from_hex(project_commit.as_bytes()).unwrap();
        occupied_project
            .reference(
                "refs/heads/yach/occupied",
                baseline,
                PreviousValue::MustNotExist,
                "fixture",
            )
            .unwrap();
        assert!(
            service
                .commit_back(&project_root, &[execution_id], Some("yach/occupied"))
                .await
                .is_err()
        );
        assert_eq!(
            gix::open(&project_root)
                .unwrap()
                .find_reference("refs/heads/yach/occupied")
                .unwrap()
                .id()
                .detach(),
            baseline
        );
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
        })
        .await
        .unwrap();
        let root = load_execution_root(temp.path(), execution_id)
            .await
            .unwrap();
        assert_eq!(root.commit_id, project_commit);
        hook.release_artifacts(context.clone()).await.unwrap();
        hook.release_artifacts(context).await.unwrap();
        assert!(!archive.exists());
        assert!(
            gix::open(&project_root)
                .unwrap()
                .find_commit(landed_ref.id().detach())
                .is_ok()
        );
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut record_rows = connection
            .query("SELECT execution_id FROM job_records", ())
            .await
            .unwrap();
        assert!(record_rows.next().await.unwrap().is_none());
        let mut root_rows = connection
            .query("SELECT execution_id FROM workspace_roots", ())
            .await
            .unwrap();
        assert!(root_rows.next().await.unwrap().is_none());
        assert!(!record_file.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checkpoint_commits_symlink_and_skips_ignored_file() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        symlink("src/main.rs", context.execution_root.join("source-link")).unwrap();
        fs::write(context.execution_root.join("ignored.txt"), "must not land\n").unwrap();

        assert_eq!(
            hook.checkpoint(context.clone()).await.unwrap(),
            aves::flow::FlowAppCheckpoint::App
        );

        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT commit_id FROM workspace_checkpoints WHERE execution_id = ?1",
                (context.execution_id.to_string(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        let commit = row.get::<String>(0).unwrap();
        let repo = gix::open(&project_root).unwrap();
        let object_id = gix::ObjectId::from_hex(commit.as_bytes()).unwrap();
        let landed = repo.find_commit(object_id).unwrap();
        let tree = landed.tree().unwrap();
        assert!(tree.lookup_entry_by_path("source-link").unwrap().is_some());
        assert!(tree.lookup_entry_by_path("ignored.txt").unwrap().is_none());
    }

    #[tokio::test]
    async fn restore_brings_back_checkpoint_into_fresh_root() {
        let (_temp, _project_root, context, hook, _) = workspace_fixture().await;
        fs::write(context.execution_root.join("src/main.rs"), "checkpointed\n").unwrap();
        hook.checkpoint(context.clone()).await.unwrap();
        fs::remove_dir_all(&context.execution_root).unwrap();
        fs::create_dir_all(&context.execution_root).unwrap();

        hook.restore(context.clone()).await.unwrap();

        assert_eq!(
            fs::read(context.execution_root.join("src/main.rs")).unwrap(),
            b"checkpointed\n"
        );
        assert!(context.execution_root.join(".jj").is_dir());
    }

    #[tokio::test]
    async fn success_landing_records_last_checkpoint_without_extra_commit() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        fs::write(context.execution_root.join("src/main.rs"), "landed state\n").unwrap();
        hook.checkpoint(context.clone()).await.unwrap();
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT commit_id FROM workspace_checkpoints WHERE execution_id = ?1",
                (context.execution_id.to_string(),),
            )
            .await
            .unwrap();
        let checkpoint_id = rows
            .next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap();

        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
        })
        .await
        .unwrap();

        let archive = temp
            .path()
            .join("work")
            .join(context.execution_id.to_string());
        let landing = super::super::jj::load_landing(&archive.join("landing.json")).unwrap();
        assert_eq!(landing.commit_id.hex(), checkpoint_id);
        let record = fs::read_dir(temp.path().join("job_records"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut batches = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(record).unwrap())
            .unwrap()
            .build()
            .unwrap();
        let batch = batches.next().unwrap().unwrap();
        let state = batch
            .column(batch.schema().index_of("work_state_id").unwrap())
            .as_any()
            .downcast_ref::<arrow::array::StringArray>()
            .unwrap();
        assert_eq!(state.value(0), checkpoint_id);
        assert!(
            gix::open(&project_root)
                .unwrap()
                .find_commit(gix::ObjectId::from_hex(checkpoint_id.as_bytes()).unwrap())
                .is_ok()
        );
    }

    #[tokio::test]
    async fn aborted_landing_tears_down_and_commit_back_rejects() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        fs::write(context.execution_root.join("src/main.rs"), "discard me\n").unwrap();

        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Aborted,
            correlations: Vec::new(),
        })
        .await
        .unwrap();

        assert!(!context.execution_root.join(".jj").exists());
        let archive = temp
            .path()
            .join("work")
            .join(context.execution_id.to_string());
        assert!(!archive.exists());
        let record = fs::read_dir(temp.path().join("job_records"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut batches = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(record).unwrap())
            .unwrap()
            .build()
            .unwrap();
        let batch = batches.next().unwrap().unwrap();
        let text = |name: &str| {
            batch
                .column(batch.schema().index_of(name).unwrap())
                .as_any()
                .downcast_ref::<arrow::array::StringArray>()
                .unwrap()
        };
        assert_eq!(text("outcome").value(0), "Aborted");
        assert!(text("work_logical_id").is_null(0));
        assert!(text("work_state_id").is_null(0));
        assert!(text("work_physical_id").is_null(0));
        assert!(matches!(
            WorkspaceService::new(temp.path().to_path_buf(), settings())
                .commit_back(&project_root, &[context.execution_id], Some("yach/aborted"))
                .await,
            Err(WorkspaceError::CommitBackNoWork)
        ));
    }
}
