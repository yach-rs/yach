use std::io::Cursor;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use gif::{ColorOutput, DecodeOptions, MemoryLimit};
use image::{ImageFormat, ImageReader, Limits, codecs::png::PngDecoder};
use image_webp::WebPDecoder;

use crate::ticket::ProjectId;
use crate::utils::database::open_local_db;

use super::actor::Actor;
use super::messages::{
    EnsureSonyaScopeSessionInput, ProjectBroadcast, ProjectResponse, dispatch_ensure_sonya_scope_session,
};
use super::sonya_session::{EnsureMode, SonyaScope};
use super::types::{HandedOverProjectRoot, ProjectError};
use super::workspace::WorkspaceError;
use crate::user::{normalize_image, read_avatar_file};

const UPSERT_LOCAL_BINDING_SQL: &str = include_str!("queries/upsert_local_binding.sql");
const SET_PROJECT_LOGO_SQL: &str = include_str!("queries/set_project_logo.sql");
const SET_BUILD_LOG_DIR_SQL: &str = include_str!("queries/set_build_log_dir.sql");
const GET_KNOWN_BASE_SQL: &str = include_str!("queries/get_known_base.sql");
const LATEST_STAGE_CHECKOUT_SQL: &str = include_str!("queries/latest_stage_checkout.sql");
const SET_KNOWN_BASE_SQL: &str = include_str!("queries/set_known_base.sql");
const DELETE_LOCAL_BINDING_SQL: &str = include_str!("queries/delete_local_binding.sql");
const GET_SCOPE_SESSION_SQL: &str = include_str!("queries/get_sonya_scope_session.sql");

impl Actor {
    pub(super) async fn bind_project_root(
        &self,
        project_id: String,
        path: Option<&Path>,
    ) -> Result<ProjectResponse, ProjectError> {
        let previous = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let mut rows = connection
            .query(GET_KNOWN_BASE_SQL, (project_id.as_str(),))
            .await?;
        let base = match rows.next().await? {
            Some(row) => row.get::<Option<String>>(0)?,
            None => None,
        };
        drop(rows);
        let mut rows = connection
            .query(LATEST_STAGE_CHECKOUT_SQL, (project_id.as_str(),))
            .await?;
        let latest = match rows.next().await? {
            Some(row) => row.get::<Option<String>>(0)?,
            None => None,
        };
        drop(rows);
        let candidate = path.map(Path::to_path_buf);
        let store = super::transfer::store_path(&self.config_dir);
        let (path, head) = tokio::task::spawn_blocking(move || -> Result<_, ProjectError> {
            let Some(path) = candidate else {
                return Ok((None, None));
            };
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.is_dir()
                && !metadata.file_type().is_symlink()
                && std::fs::read_dir(&path)?.next().transpose()?.is_none()
            {
                let stage_ref = latest.ok_or(ProjectError::NothingToCheckOut)?;
                super::move_here::checkout_empty(&store, &path, &stage_ref, base.as_deref())?;
            }
            let (root, _) = HandedOverProjectRoot::validate(&path)?;
            if !super::workspace::supported_root(root.path()) {
                return Err(ProjectError::InvalidRoot);
            }
            let repo = gix::open::Options::isolated()
                .open(root.path())
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                .to_thread_local();
            if repo
                .config_snapshot()
                .plumbing()
                .sections_by_name("filter")
                .is_some()
            {
                return Err(ProjectError::InvalidRoot);
            }
            let head = repo
                .head_id()
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                .detach();
            if let Some(base) = base {
                let base =
                    gix::ObjectId::from_hex(base.as_bytes()).map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
                let walk = repo
                    .rev_walk([head])
                    .all()
                    .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
                let mut found = false;
                for entry in walk {
                    if entry
                        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                        .id
                        == base
                    {
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Err(ProjectError::RootDivergent);
                }
            }
            let path = root
                .path()
                .to_str()
                .ok_or(ProjectError::InvalidRootEncoding)?
                .to_owned();
            Ok((Some(path), Some(head.to_string())))
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)??;
        let old_root = previous
            .local_binding
            .as_ref()
            .and_then(|binding| binding.root.clone());
        if old_root.is_some() {
            self.unregister_project_vault(&project_id).await;
        }
        // A name that still matches the old folder follows the new one; a name the user chose stays.
        let folder_name = |root: &Path| {
            root.file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        };
        let renamed = path
            .as_deref()
            .map(Path::new)
            .and_then(folder_name)
            .filter(|name| !name.trim().is_empty() && *name != previous.name)
            .filter(|_| old_root.as_deref().and_then(folder_name).as_deref() == Some(previous.name.as_str()));
        let transaction = connection.transaction().await?;
        if let Some(name) = &renamed {
            transaction
                .execute(super::RENAME_PROJECT_SQL, (name.as_str(), project_id.as_str()))
                .await?;
        }
        transaction
            .execute(UPSERT_LOCAL_BINDING_SQL, (project_id.as_str(), path.as_deref()))
            .await?;
        if let Some(head) = head {
            transaction
                .execute(SET_KNOWN_BASE_SQL, (project_id.as_str(), head.as_str()))
                .await?;
        }
        transaction.commit().await?;
        if path.is_some() {
            self.register_project_vault_best_effort(&project_id).await;
        }
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectChanged {
                project_id: project_id.clone(),
            })
            .await;
        if let Some(name) = renamed {
            let _ = self
                .broadcasts
                .send(ProjectBroadcast::ProjectRenamed {
                    project_id: project_id.clone(),
                    name,
                })
                .await;
        }
        self.drive_sonya_binding_change(project_id);
        Ok(ProjectResponse::ProjectBindingChanged { project })
    }

    pub(super) async fn read_logo(&self, project_id: &str) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let png = project
            .local_binding
            .and_then(|binding| binding.logo)
            .map(|logo| logo.to_vec());
        Ok(ProjectResponse::ProjectLogoRead { png })
    }

    /// Imports the explicitly selected file as a machine-local logo, stored as PNG bytes in the database.
    pub(super) async fn set_project_logo(
        &self,
        project_id: String,
        logo_path: Option<PathBuf>,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        if project.local_binding.is_none() {
            return Err(ProjectError::LocalRootMissing);
        }
        let logo = if let Some(path) = logo_path {
            let png = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ProjectError> {
                if !path.is_absolute() {
                    return Err(ProjectError::LogoUnavailable);
                }
                let path = std::fs::canonicalize(path).map_err(|_| ProjectError::LogoUnavailable)?;
                let bytes = read_avatar_file(&path).map_err(|_| ProjectError::LogoUnavailable)?;
                if !static_logo(&bytes) {
                    return Err(ProjectError::LogoUnavailable);
                }
                normalize_image(
                    bytes,
                    &[ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Gif, ImageFormat::WebP],
                )
                .map_err(|_| ProjectError::LogoUnavailable)
            })
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
            Some(png)
        } else {
            None
        };
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(SET_PROJECT_LOGO_SQL, (project_id.as_str(), logo.as_deref()))
            .await?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectChanged { project_id })
            .await;
        Ok(ProjectResponse::ProjectBindingChanged { project })
    }

    /// Stores where this project's build logs are written; blank resets to the default.
    pub(super) async fn set_build_log_dir(
        &self,
        project_id: String,
        log_dir: Option<String>,
    ) -> Result<ProjectResponse, ProjectError> {
        let log_dir = log_dir.filter(|dir| !dir.trim().is_empty());
        if log_dir.as_deref().is_some_and(|dir| dir.contains('\0')) {
            return Err(ProjectError::InvalidBuildLogDir);
        }
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(SET_BUILD_LOG_DIR_SQL, (log_dir.as_deref(), project_id.as_str()))
            .await?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectChanged { project_id })
            .await;
        Ok(ProjectResponse::ProjectBindingChanged { project })
    }

    pub(super) async fn unbind_project(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        self.unregister_project_vault(&project_id).await;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(DELETE_LOCAL_BINDING_SQL, (project_id.as_str(),))
            .await?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectChanged {
                project_id: project_id.clone(),
            })
            .await;
        self.drive_sonya_binding_change(project_id);
        Ok(ProjectResponse::ProjectBindingChanged { project })
    }

    /// Reconcile existing conversations outside the Project mailbox.
    fn drive_sonya_binding_change(&self, project_id: String) {
        let config_dir = self.config_dir.clone();
        let context = self.context.clone();
        tokio::spawn(async move {
            let project_scope = SonyaScope::Project {
                project_id: ProjectId(project_id.clone()),
            };
            if let Err(error) = ensure_existing_scope(&config_dir, &context, project_scope).await {
                tracing::warn!(%project_id, %error, "Failed to update project Sonya working directory");
            }
        });
    }
}

/// Preflight animation and GIF frame dimensions before decoding untrusted pixels.
fn static_logo(bytes: &[u8]) -> bool {
    let Ok(reader) = ImageReader::new(Cursor::new(bytes)).with_guessed_format() else {
        return false;
    };
    const MAX_PIXELS: u64 = 64 * 1024 * 1024;
    match reader.format() {
        Some(ImageFormat::Jpeg) => true,
        Some(ImageFormat::Png) => {
            let mut limits = Limits::no_limits();
            limits.max_alloc = Some(MAX_PIXELS);
            PngDecoder::with_limits(Cursor::new(bytes), limits)
                .and_then(|decoder| decoder.is_apng())
                .is_ok_and(|animated| !animated)
        }
        Some(ImageFormat::Gif) => {
            let mut options = DecodeOptions::new();
            options.set_color_output(ColorOutput::RGBA);
            options.set_memory_limit(MemoryLimit::Bytes(NonZeroU64::new(MAX_PIXELS).unwrap()));
            options.check_frame_consistency(true);
            options.skip_frame_decoding(true);
            let Ok(mut decoder) = options.read_info(Cursor::new(bytes)) else {
                return false;
            };
            let canvas = u64::from(decoder.width()) * u64::from(decoder.height()) * 4;
            let Ok(Some(frame)) = decoder.next_frame_info() else {
                return false;
            };
            let frame_size = u64::from(frame.width) * u64::from(frame.height) * 4;
            canvas > 0
                && canvas <= MAX_PIXELS
                && frame_size > 0
                && frame_size <= MAX_PIXELS
                && matches!(decoder.next_frame_info(), Ok(None))
        }
        Some(ImageFormat::WebP) => WebPDecoder::new(Cursor::new(bytes)).is_ok_and(|decoder| !decoder.is_animated()),
        _ => false,
    }
}

/// Reuse the pinned provider without reserving a previously absent association.
async fn ensure_existing_scope(
    config_dir: &Path,
    context: &BusRpcContext,
    scope: SonyaScope,
) -> Result<(), ProjectError> {
    let (kind, project_id, ticket_id): (&str, Option<&str>, Option<&str>) = match &scope {
        SonyaScope::Project { project_id } => ("project", Some(project_id.0.as_str()), None),
        SonyaScope::Application => return Ok(()),
    };
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(GET_SCOPE_SESSION_SQL, (kind, project_id, ticket_id))
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok(());
    };
    let provider: String = row.get(1)?;
    drop(row);
    drop(rows);
    drop(connection);
    dispatch_ensure_sonya_scope_session(
        context,
        EnsureSonyaScopeSessionInput {
            scope,
            mode: EnsureMode::Launch,
            provider,
            tooling: Default::default(),
        },
    )
    .await?;
    Ok(())
}
