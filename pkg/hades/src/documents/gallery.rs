use std::ffi::OsStr;
use std::io::{Cursor, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::str::FromStr as _;

use aves::utils::database::connect_database;
use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _, OpenOptionsSyncExt as _};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use chrono::Utc;
use corv::DiscussSessionId;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader, Limits};
use turso::{Connection, transaction::TransactionBehavior};
use uuid::Uuid;

use super::GALLERY_ACCESS;
use super::actor::DocumentsActor;
use super::filing::guard_ticket;
use super::types::{DocumentsError, FilingAttribution, GalleryImage, StageWorkbook};
use crate::ticket::{
    GetInteractiveSessionRootInput, GetTicketDetailInput, SequenceDefinition, TicketId, dispatch_get_ticket_detail,
};
use crate::utils::database::open_local_db;

const LIST: &str = include_str!("queries/gallery_list.sql");
const INSERT: &str = include_str!("queries/gallery_insert.sql");
const IMAGE: &str = include_str!("queries/gallery_image.sql");
const WRITE_PIN: &str = include_str!("queries/gallery_write_pin.sql");
pub(crate) const CAPACITY: usize = 40;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

fn permits_gallery(workbook: &StageWorkbook, write: bool) -> bool {
    workbook.write.iter().any(|key| key == GALLERY_ACCESS)
        || (!write && workbook.read.iter().any(|key| key == GALLERY_ACCESS))
}

pub(super) async fn list(conn: &Connection, ticket: &TicketId) -> Result<Vec<GalleryImage>, DocumentsError> {
    let mut rows = conn.query(LIST, (ticket.0.as_str(),)).await?;
    let mut images = Vec::new();
    while let Some(row) = rows.next().await? {
        images.push(GalleryImage {
            id: Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| DocumentsError::GalleryInvalidImage)?,
            label: row.get(1)?,
            caption: row.get(2)?,
            filer_agent: row.get(3)?,
            filer_provider: row.get(4)?,
            stage_number: row.get(5)?,
            created_at: row.get(6)?,
        });
    }
    Ok(images)
}

fn relative_to_workspace<'a>(root: &Path, path: &'a Path) -> Option<&'a Path> {
    let relative = if path.is_absolute() {
        path.strip_prefix(root).ok()?
    } else {
        path
    };
    relative
        .components()
        .all(|part| matches!(part, Component::CurDir | Component::Normal(_)))
        .then_some(relative)
}

fn open_workspace_dir(root: &Path, relative: &Path) -> Option<Dir> {
    let parent = Dir::open_ambient_dir(root.parent()?, ambient_authority()).ok()?;
    let mut dir = parent.open_dir_nofollow(root.file_name()?).ok()?;
    for part in relative.components() {
        match part {
            Component::CurDir => continue,
            Component::Normal(name) => dir = dir.open_dir_nofollow(name).ok()?,
            _ => return None,
        }
    }
    Some(dir)
}

fn read_confined(root: &Path, path: &Path) -> Option<Vec<u8>> {
    let path = relative_to_workspace(root, path)?;
    let dir = open_workspace_dir(root, path.parent()?)?;
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No).nonblock(true);
    let file = dir.open_with(path.file_name()?, &options).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
}

fn write_png(dir: &Dir, name: &OsStr, png: &[u8]) -> Result<(), DocumentsError> {
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    let mut file = dir
        .open_with(name, &options)
        .map_err(|_| DocumentsError::GalleryExportFailed)?;
    file.write_all(png)
        .map_err(|_| DocumentsError::GalleryExportFailed)
}

fn checked_name(name: &str) -> Result<&str, DocumentsError> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return Err(DocumentsError::GalleryExportFailed);
    }
    Ok(name)
}

fn gallery_png(bytes: Vec<u8>) -> Result<Vec<u8>, DocumentsError> {
    let invalid = |_| DocumentsError::GalleryInvalidImage;
    let mut reader = ImageReader::new(Cursor::new(bytes.as_slice()))
        .with_guessed_format()
        .map_err(invalid)?;
    let format = reader
        .format()
        .filter(|format| matches!(*format, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP))
        .ok_or(DocumentsError::GalleryInvalidImage)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|_| DocumentsError::GalleryInvalidImage)?;
    if decoder.total_bytes() > 64 * 1024 * 1024 {
        return Err(DocumentsError::ContentTooLarge);
    }
    let decoded = DynamicImage::from_decoder(decoder).map_err(|_| DocumentsError::GalleryInvalidImage)?;
    if format == ImageFormat::Png {
        return Ok(bytes);
    }
    let mut png = Cursor::new(Vec::new());
    decoded
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|_| DocumentsError::GalleryInvalidImage)?;
    Ok(png.into_inner())
}

impl DocumentsActor {
    async fn gallery_workspace(&self, origin: &FilingAttribution) -> Result<PathBuf, DocumentsError> {
        let id = DiscussSessionId::from_str(&origin.session_id).map_err(|_| DocumentsError::GalleryUnavailable)?;
        self.ticket_service
            .as_ref()
            .and_then(|reader| reader.get())
            .ok_or(DocumentsError::GalleryUnavailable)?
            .get_interactive_session_root(GetInteractiveSessionRootInput { session_id: id })
            .await?
            .execution_root
            .ok_or(DocumentsError::GalleryUnavailable)
    }

    async fn gallery_access(&self, origin: &FilingAttribution, write: bool) -> Result<(), DocumentsError> {
        let context = self
            .context
            .as_ref()
            .ok_or(DocumentsError::ChannelReceive)?;
        let detail = dispatch_get_ticket_detail(
            context,
            GetTicketDetailInput {
                ticket_id: origin.ticket_id.clone(),
            },
        )
        .await?
        .detail;
        let ticket = &detail.view.ticket;
        if write {
            guard_ticket(detail.archived, ticket.state)?;
            if ticket.current_stage != origin.stage_number {
                return Err(DocumentsError::GalleryUnavailable);
            }
        }
        let allowed = ticket.entries.iter().any(|entry| {
            entry.stage_number == origin.stage_number
                && matches!(&entry.definition, SequenceDefinition::Stage { stage }
                    if stage.workbook.as_deref().is_some_and(|book| permits_gallery(book, write)))
        });
        if !allowed {
            return Err(DocumentsError::GalleryUnavailable);
        }
        Ok(())
    }

    pub(super) async fn add_gallery_image(
        &self,
        origin: FilingAttribution,
        path: String,
        label: String,
        caption: String,
    ) -> Result<GalleryImage, DocumentsError> {
        self.gallery_access(&origin, true).await?;
        let label = label.trim();
        if label.is_empty() || label.len() > 240 || caption.len() > 4096 {
            return Err(DocumentsError::GalleryInvalidImage);
        }
        let root = self.gallery_workspace(&origin).await?;
        let png = tokio::task::spawn_blocking(move || {
            let bytes = read_confined(&root, Path::new(&path)).ok_or(DocumentsError::GalleryInvalidImage)?;
            let png = gallery_png(bytes)?;
            if png.len() as u64 > MAX_BYTES {
                return Err(DocumentsError::ContentTooLarge);
            }
            Ok(png)
        })
        .await
        .map_err(|_| DocumentsError::ChannelReceive)??;
        self.store_gallery_image(origin, label, caption, png).await
    }

    pub(super) async fn store_gallery_image(
        &self,
        origin: FilingAttribution,
        label: &str,
        caption: String,
        png: Vec<u8>,
    ) -> Result<GalleryImage, DocumentsError> {
        let db = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&db).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let ticket = origin.ticket_id.0.as_str();
        let mut rows = tx
            .query(WRITE_PIN, (ticket, i64::from(origin.stage_number)))
            .await?;
        let enabled = match rows.next().await? {
            Some(row) => row.get::<i64>(0)? == 1,
            None => false,
        };
        drop(rows);
        if !enabled {
            return Err(DocumentsError::GalleryUnavailable);
        }
        let images = list(&tx, &origin.ticket_id).await?;
        if images.len() >= CAPACITY {
            return Err(DocumentsError::GalleryFull);
        }
        if images.iter().any(|image| image.label == label) {
            return Err(DocumentsError::GalleryDuplicateLabel);
        }
        let image = GalleryImage {
            id: Uuid::new_v4(),
            label: label.to_owned(),
            caption,
            filer_agent: origin.agent,
            filer_provider: origin.provider,
            stage_number: i64::from(origin.stage_number),
            created_at: Utc::now().timestamp_millis(),
        };
        tx.execute(
            INSERT,
            turso::params![
                image.id.to_string(),
                ticket,
                image.label.as_str(),
                image.caption.as_str(),
                image.filer_agent.as_str(),
                image.filer_provider.as_str(),
                origin.session_id.as_str(),
                image.stage_number,
                image.created_at,
                png
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(image)
    }

    pub(super) async fn read_gallery_image(
        &self,
        origin: FilingAttribution,
        id: Uuid,
    ) -> Result<Vec<u8>, DocumentsError> {
        self.gallery_access(&origin, false).await?;
        self.gallery_png(&origin.ticket_id, id).await
    }

    pub(super) async fn export_gallery(
        &self,
        origin: FilingAttribution,
        image_id: Option<Uuid>,
        path: String,
    ) -> Result<Vec<String>, DocumentsError> {
        self.gallery_access(&origin, false).await?;
        let root = self.gallery_workspace(&origin).await?;
        let target = Path::new(&path);
        let relative = relative_to_workspace(&root, target).ok_or(DocumentsError::GalleryExportFailed)?;
        let (directory, images) = if let Some(id) = image_id {
            let name = relative
                .file_name()
                .and_then(OsStr::to_str)
                .ok_or(DocumentsError::GalleryExportFailed)?;
            (
                target.parent().ok_or(DocumentsError::GalleryExportFailed)?,
                vec![(id, checked_name(name)?.to_owned())],
            )
        } else {
            let db = open_local_db(&self.config_dir).await?;
            let conn = connect_database(&db).await?;
            let images = list(&conn, &origin.ticket_id)
                .await?
                .into_iter()
                .map(|image| Ok((image.id, [checked_name(&image.label)?, ".png"].concat())))
                .collect::<Result<Vec<_>, DocumentsError>>()?;
            (target, images)
        };
        let relative_dir = relative_to_workspace(&root, directory)
            .ok_or(DocumentsError::GalleryExportFailed)?
            .to_path_buf();
        let mut dir = tokio::task::spawn_blocking(move || open_workspace_dir(&root, &relative_dir))
            .await
            .map_err(|_| DocumentsError::ChannelReceive)?
            .ok_or(DocumentsError::GalleryExportFailed)?;
        let mut paths = Vec::with_capacity(images.len());
        for (id, name) in images {
            let png = self.gallery_png(&origin.ticket_id, id).await?;
            paths.push(directory.join(&name).to_string_lossy().into_owned());
            let (next_dir, result) = tokio::task::spawn_blocking(move || {
                let result = write_png(&dir, OsStr::new(&name), &png);
                (dir, result)
            })
            .await
            .map_err(|_| DocumentsError::ChannelReceive)?;
            result?;
            dir = next_dir;
        }
        Ok(paths)
    }

    pub(super) async fn gallery_png(&self, ticket: &TicketId, id: Uuid) -> Result<Vec<u8>, DocumentsError> {
        let db = open_local_db(&self.config_dir).await?;
        let conn = connect_database(&db).await?;
        let mut rows = conn
            .query(IMAGE, (ticket.0.as_str(), id.to_string()))
            .await?;
        Ok(rows
            .next()
            .await?
            .ok_or(DocumentsError::GalleryUnavailable)?
            .get(0)?)
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    use std::path::Path;

    use super::{
        GALLERY_ACCESS, checked_name, open_workspace_dir, permits_gallery, read_confined, relative_to_workspace,
        write_png,
    };
    use crate::documents::{StageWorkbook, WorkbookSchemaId};

    #[test]
    fn gallery_reads_do_not_grant_writes() {
        let mut workbook = StageWorkbook {
            schema_id: WorkbookSchemaId(uuid::Uuid::nil()),
            write: vec![],
            read: vec![],
        };
        assert!(!permits_gallery(&workbook, false));
        workbook.read.push(GALLERY_ACCESS.to_owned());
        assert!(permits_gallery(&workbook, false));
        assert!(!permits_gallery(&workbook, true));
        workbook.read.clear();
        workbook.write.push(GALLERY_ACCESS.to_owned());
        assert!(permits_gallery(&workbook, false));
        assert!(permits_gallery(&workbook, true));
    }

    #[test]
    fn confinement_accepts_workspace_files_and_rejects_other_paths() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("phase");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("comp.png"), b"inside").unwrap();
        fs::write(directory.path().join("comp.png"), b"outside").unwrap();
        assert_eq!(
            read_confined(&root, Path::new("comp.png")).as_deref(),
            Some(b"inside".as_slice())
        );
        assert!(read_confined(&root, Path::new("../comp.png")).is_none());
        assert!(read_confined(&root, &directory.path().join("comp.png")).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(directory.path().join("comp.png"), root.join("link.png")).unwrap();
            assert!(read_confined(&root, Path::new("link.png")).is_none());
        }
    }

    #[test]
    fn export_creates_a_new_file_without_overwriting_or_following_links() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("phase");
        fs::create_dir(&root).unwrap();
        let dir = open_workspace_dir(&root, Path::new(".")).unwrap();
        write_png(&dir, OsStr::new("Comp.png"), b"original").unwrap();
        assert!(write_png(&dir, OsStr::new("Comp.png"), b"replacement").is_err());
        assert_eq!(fs::read(root.join("Comp.png")).unwrap(), b"original");
        assert!(relative_to_workspace(&root, Path::new("../outside.png")).is_none());
        assert!(checked_name("../Comp").is_err());
        assert!(checked_name("folder\\Comp").is_err());
        #[cfg(unix)]
        {
            let outside = directory.path().join("outside.png");
            std::os::unix::fs::symlink(&outside, root.join("Link.png")).unwrap();
            std::os::unix::fs::symlink(directory.path(), root.join("linked-dir")).unwrap();
            assert!(write_png(&dir, OsStr::new("Link.png"), b"outside").is_err());
            assert!(open_workspace_dir(&root, Path::new("linked-dir")).is_none());
            assert!(!outside.exists());
        }
    }
}
