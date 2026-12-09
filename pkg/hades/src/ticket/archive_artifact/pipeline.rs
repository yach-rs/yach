//! Archive lifecycle pipeline.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use corv::DiscussStreamingService;
use uuid::Uuid;

use crate::documents::DocumentsSudoService;
use crate::project::ProjectSudoService;
use crate::ticket::{TicketError, TicketId, archive, shape};
use crate::utils::database::open_local_db;

use super::artifact::{self, PrivateArtifact, TicketRow};
use super::index::{self, ArchiveIndex, PurgeProgress};
use super::{collect_chats, collect_sources, collect_stores, purge, registration};

const REGISTRATION_EXISTS: &str = include_str!("../queries/archive_registration_exists.sql");

/// Advance the durable pipeline once. Pending staging or unavailable services are retried.
pub(in crate::ticket) async fn run(
    root: &Path,
    context: &BusRpcContext,
    project: Option<Arc<dyn ProjectSudoService>>,
    discuss: Option<Arc<dyn DiscussStreamingService>>,
    documents: Option<Arc<dyn DocumentsSudoService>>,
    id: &TicketId,
) -> Result<bool, TicketError> {
    archive::check_completion(root, id).await?;
    let ticket = shape::read_ticket(root, id, &HashSet::new()).await?;
    let project_id = &ticket.project_id.0;
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;
    let existing = index::get(&connection, &id.0)
        .await
        .map_err(TicketError::archive_source)?;
    let stored = if let Some(stored) = existing {
        stored
    } else {
        if collect_sources::collect(root, &id.0, &mut [])
            .await
            .map_err(TicketError::archive_source)?
            .is_none()
        {
            return Ok(false);
        }
        let mut artifact = PrivateArtifact {
            ticket: TicketRow {
                id: id.0.clone(),
                project_id: project_id.clone(),
                title: ticket.title.clone(),
                final_state: serde_json::to_string(&ticket.state)?,
                current_stage: ticket.current_stage,
            },
            fields: vec![],
            shapes: vec![],
            reopen_history: vec![],
            provenance: vec![],
            receipts: vec![],
            tasks: vec![],
            stage_plans: vec![],
            reviews: vec![],
            builds: vec![],
            documents: vec![],
            gallery: vec![],
            chats: vec![],
            patches: vec![],
            accepted_tree: None,
        };
        let unavailable = collect_stores::collect(root, context, documents.as_deref(), &ticket, &mut artifact).await;
        collect_chats::collect_chats(root, context, discuss.as_deref(), id, &mut artifact).await?;
        let Some(sources) = collect_sources::collect(root, &id.0, &mut artifact.builds)
            .await
            .map_err(TicketError::archive_source)?
        else {
            return Ok(false);
        };
        artifact.patches = sources.patches;
        artifact.accepted_tree = sources.accepted_tree;
        let write_root = root.to_path_buf();
        let location = tokio::task::spawn_blocking(move || artifact::adopt_or_write(&write_root, &artifact))
            .await
            .map_err(TicketError::archive_source)?
            .map_err(TicketError::archive_source)?;
        let locator = location
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(TicketError::ArchiveArtifactUnavailable)?
            .to_owned();
        let change_id = Uuid::new_v4();
        let stored = ArchiveIndex {
            locator,
            digest: location.digest,
            change_id: change_id.to_string(),
            progress: PurgeProgress {
                source_unreadable: !unavailable.is_empty(),
                ..Default::default()
            },
        };
        let tx = connection.transaction().await?;
        index::insert(&tx, &id.0, &stored)
            .await
            .map_err(TicketError::archive_source)?;
        if stored.progress.source_unreadable {
            index::advance(&tx, &id.0, &stored.progress)
                .await
                .map_err(TicketError::archive_source)?;
        }
        tx.commit().await?;
        stored
    };
    purge::verify_attempt(root, id, project_id, &stored).await?;
    purge::with_verified_attempt(id, project_id, stored.clone(), async move {
        let mut rows = connection
            .query(REGISTRATION_EXISTS, (id.0.as_str(),))
            .await?;
        let registered = rows.next().await?.is_some();
        drop(rows);
        if !registered && let Some(service) = project.as_deref() {
            let change_id = Uuid::parse_str(&stored.change_id).map_err(TicketError::archive_source)?;
            if let Err(error) =
                registration::register_private(service, id.clone(), stored.digest.clone(), change_id, 1).await
            {
                tracing::warn!(%error, "Archive registration admission left pending");
            }
        }
        if !purge::purge_sessions(root, Some(context), id, project_id).await? {
            return Ok(false);
        }
        purge::purge_ticket_data(root, id, project_id).await?;
        for step in [
            purge::StoreStep::Documents,
            purge::StoreStep::Tasks,
            purge::StoreStep::Reviews,
        ] {
            purge::purge_store(root, id, project_id, step).await?;
        }
        purge::purge_builds(root, context, id, project_id).await?;
        let Some(project) = project else { return Ok(false) };
        purge::purge_staging(root, project.as_ref(), id, project_id).await?;
        purge::clear_destructive_failure(root, id, project_id).await?;
        archive::finalize(root, id).await
    })
    .await
}
