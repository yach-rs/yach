use std::io::{Cursor, Read as _};
use std::path::{Component, Path};
use std::str::FromStr as _;

use aves::utils::database::connect_database;
use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _, OpenOptionsSyncExt as _};
use cap_std::{ambient_authority, fs::{Dir, OpenOptions}};
use chrono::Utc;
use corv::DiscussSessionId;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader, Limits};
use turso::{Connection, transaction::TransactionBehavior};
use uuid::Uuid;

use super::actor::DocumentsActor;
use super::filing::guard_ticket;
use super::types::{DocumentsError, FilingAttribution, GalleryImage};
use super::GALLERY_ACCESS;
use crate::ticket::{GetInteractiveSessionRootInput, GetTicketDetailInput, SequenceDefinition, TicketId, dispatch_get_ticket_detail};
use crate::utils::database::open_local_db;

const LIST: &str = include_str!("queries/gallery_list.sql");
const INSERT: &str = include_str!("queries/gallery_insert.sql");
const IMAGE: &str = include_str!("queries/gallery_image.sql");
const PIN: &str = include_str!("queries/reads_pin.sql");
const CAPACITY: usize = 15;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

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

pub(crate) async fn contains_gallery_images(conn: &Connection, ticket: &TicketId, ids: &[Uuid]) -> Result<bool, DocumentsError> {
    let images = list(conn, ticket).await?;
    Ok(ids.iter().all(|id| images.iter().any(|image| image.id == *id)))
}

fn read_confined(root: &Path, path: &Path) -> Option<Vec<u8>> {
    let path = if path.is_absolute() { path.strip_prefix(root).ok()? } else { path };
    let parent = Dir::open_ambient_dir(root.parent()?, ambient_authority()).ok()?;
    let mut dir = parent.open_dir_nofollow(root.file_name()?).ok()?;
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        match part {
            Component::CurDir => continue,
            Component::Normal(name) if parts.peek().is_some() => dir = dir.open_dir_nofollow(name).ok()?,
            Component::Normal(name) => {
                let mut options = OpenOptions::new();
                options.read(true).follow(FollowSymlinks::No).nonblock(true);
                let file = dir.open_with(name, &options).ok()?;
                if !file.metadata().ok()?.is_file() {
                    return None;
                }
                let mut bytes = Vec::new();
                file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
                return (bytes.len() as u64 <= MAX_BYTES).then_some(bytes);
            }
            _ => return None,
        }
    }
    None
}

fn gallery_png(bytes: Vec<u8>) -> Result<Vec<u8>, DocumentsError> {
    let invalid = |_| DocumentsError::GalleryInvalidImage;
    let mut reader = ImageReader::new(Cursor::new(bytes.as_slice()))
        .with_guessed_format().map_err(invalid)?;
    let format = reader.format().filter(|format| {
        matches!(*format, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    }).ok_or(DocumentsError::GalleryInvalidImage)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|_| DocumentsError::GalleryInvalidImage)?;
    if decoder.total_bytes() > 64 * 1024 * 1024 {
        return Err(DocumentsError::ContentTooLarge);
    }
    let decoded = DynamicImage::from_decoder(decoder).map_err(|_| DocumentsError::GalleryInvalidImage)?;
    if format == ImageFormat::Png {
        return Ok(bytes);
    }
    let mut png = Cursor::new(Vec::new());
    decoded.write_to(&mut png, ImageFormat::Png).map_err(|_| DocumentsError::GalleryInvalidImage)?;
    Ok(png.into_inner())
}

impl DocumentsActor {
    async fn gallery_access(&self, origin: &FilingAttribution, write: bool) -> Result<(), DocumentsError> {
        let context = self.context.as_ref().ok_or(DocumentsError::ChannelReceive)?;
        let detail = dispatch_get_ticket_detail(context, GetTicketDetailInput { ticket_id: origin.ticket_id.clone() }).await?.detail;
        let ticket = &detail.view.ticket;
        if write {
            guard_ticket(detail.archived, ticket.state.clone())?;
            if ticket.current_stage != origin.stage_number {
                return Err(DocumentsError::GalleryUnavailable);
            }
        }
        let allowed = ticket.entries.iter().any(|entry| {
            entry.stage_number == origin.stage_number
                && matches!(&entry.definition, SequenceDefinition::Stage { stage } if stage.workbook.as_ref().is_some_and(|book| {
                    book.write.iter().any(|key| key == GALLERY_ACCESS)
                        || (!write && book.read.iter().any(|key| key == GALLERY_ACCESS))
                }))
        });
        if !allowed {
            return Err(DocumentsError::GalleryUnavailable);
        }
        Ok(())
    }

    pub(super) async fn add_gallery_image(&self, origin: FilingAttribution, path: String, label: String, caption: String) -> Result<GalleryImage, DocumentsError> {
        self.gallery_access(&origin, true).await?;
        let label = label.trim();
        if label.is_empty() || label.len() > 240 || caption.len() > 4096 {
            return Err(DocumentsError::GalleryInvalidImage);
        }
        let id = DiscussSessionId::from_str(&origin.session_id).map_err(|_| DocumentsError::GalleryUnavailable)?;
        let root = self.ticket_service.as_ref().and_then(|reader| reader.get())
            .ok_or(DocumentsError::GalleryUnavailable)?
            .get_interactive_session_root(GetInteractiveSessionRootInput { session_id: id }).await?
            .execution_root.ok_or(DocumentsError::GalleryUnavailable)?;
        let png = tokio::task::spawn_blocking(move || {
            let bytes = read_confined(&root, Path::new(&path)).ok_or(DocumentsError::GalleryInvalidImage)?;
            let png = gallery_png(bytes)?;
            if png.len() as u64 > MAX_BYTES { return Err(DocumentsError::ContentTooLarge); }
            Ok(png)
        }).await.map_err(|_| DocumentsError::ChannelReceive)??;
        self.gallery_access(&origin, true).await?;
        let db = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&db).await?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).await?;
        let ticket = origin.ticket_id.0.as_str();
        let mut rows = tx.query(PIN, (ticket,)).await?;
        let enabled = match rows.next().await? {
            Some(row) => row.get::<String>(0)? == "pinned" && row.get::<i64>(2)? == 1,
            None => false,
        };
        drop(rows);
        if !enabled { return Err(DocumentsError::GalleryUnavailable); }
        let images = list(&tx, &origin.ticket_id).await?;
        if images.len() >= CAPACITY { return Err(DocumentsError::GalleryFull); }
        if images.iter().any(|image| image.label == label) { return Err(DocumentsError::GalleryDuplicateLabel); }
        let image = GalleryImage {
            id: Uuid::new_v4(), label: label.to_owned(), caption, filer_agent: origin.agent,
            filer_provider: origin.provider, stage_number: i64::from(origin.stage_number), created_at: Utc::now().timestamp_millis(),
        };
        tx.execute(INSERT, turso::params![image.id.to_string(), ticket, image.label.as_str(), image.caption.as_str(), image.filer_agent.as_str(), image.filer_provider.as_str(), origin.session_id.as_str(), image.stage_number, image.created_at, png]).await?;
        tx.commit().await?;
        Ok(image)
    }

    pub(super) async fn read_gallery_image(&self, origin: FilingAttribution, id: Uuid) -> Result<Vec<u8>, DocumentsError> {
        self.gallery_access(&origin, false).await?;
        self.gallery_png(&origin.ticket_id, id).await
    }

    pub(super) async fn gallery_png(&self, ticket: &TicketId, id: Uuid) -> Result<Vec<u8>, DocumentsError> {
        let db = open_local_db(&self.config_dir).await?;
        let conn = connect_database(&db).await?;
        let mut rows = conn.query(IMAGE, (ticket.0.as_str(), id.to_string())).await?;
        Ok(rows.next().await?.ok_or(DocumentsError::GalleryUnavailable)?.get(0)?)
    }
}
