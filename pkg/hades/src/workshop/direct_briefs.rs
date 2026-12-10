use std::path::{Path, PathBuf};

use crate::utils::session_enqueue::{EnqueueOutcome, SessionEnqueueHandle};
use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use corv::{DiscussSessionId, LoadSessionInput, dispatch_load_session};
use std::collections::HashSet;
use uuid::Uuid;

use super::types::{WorkshopColleague, WorkshopError};
use crate::labels::project as labels;
use crate::project::SessionMessageSource;
use crate::user::Researcher;
use crate::utils::database::open_local_db;

const INSERT: &str = include_str!("queries/direct_briefs.sql");
const PENDING: &str = include_str!("queries/direct_briefs_pending.sql");
const DELIVERED: &str = include_str!("queries/direct_briefs_delivered.sql");
const TARGETS: &str = include_str!("queries/direct_briefs_targets.sql");
const SESSION: &str = include_str!("queries/direct_brief_session.sql");
pub(super) const MAX_TEXT_BYTES: usize = 32 * 1024;
const MAX_PENDING: i64 = 100;

/// The stable colleague key remains valid when its reserved session changes.
pub(super) fn key(colleague: WorkshopColleague) -> &'static str {
    match colleague {
        WorkshopColleague::AppSonya => "application",
        WorkshopColleague::Researcher(Researcher::Phases) => "researcher-phases",
        WorkshopColleague::Researcher(Researcher::Context) => "researcher-context",
        WorkshopColleague::Researcher(Researcher::Machines) => "researcher-machines",
    }
}

pub(super) fn marker(id: Uuid) -> String {
    ["[Workshop brief ", &id.to_string(), "]"].concat()
}

pub(super) async fn store(
    root: &Path,
    sender: WorkshopColleague,
    target: WorkshopColleague,
    text: String,
) -> Result<Uuid, WorkshopError> {
    if sender == target {
        return Err(WorkshopError::DirectBriefSelf);
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err(WorkshopError::DirectBriefTooLong);
    }
    let id = Uuid::new_v4();
    let name = match sender {
        WorkshopColleague::AppSonya => "Sonya",
        WorkshopColleague::Researcher(researcher) => researcher.stable_name(),
    };
    let body = [marker(id), text].join("\n");
    let attributed = labels::session_message_text(name, &SessionMessageSource::WorkshopColleague, &body);
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let changed = connection
        .execute(
            INSERT,
            (
                id.to_string(),
                key(target),
                attributed,
                (MAX_TEXT_BYTES + 256) as i64,
                MAX_PENDING,
            ),
        )
        .await?;
    if changed == 0 {
        return Err(WorkshopError::DirectBriefCapacity);
    }
    Ok(id)
}

pub(super) async fn pending(root: &Path, target: &str) -> Result<Vec<(Uuid, String)>, WorkshopError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(PENDING, (target,)).await?;
    let mut briefs = Vec::new();
    while let Some(row) = rows.next().await? {
        let id = Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| WorkshopError::InvalidInput)?;
        briefs.push((id, row.get(1)?));
    }
    Ok(briefs)
}

pub(super) async fn mark_delivered(root: &Path, id: Uuid) -> Result<(), WorkshopError> {
    let database = open_local_db(root).await?;
    connect_database(&database)
        .await?
        .execute(DELIVERED, (id.to_string(),))
        .await?;
    Ok(())
}

pub(super) async fn targets(root: &Path) -> Result<Vec<String>, WorkshopError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(TARGETS, ()).await?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await? {
        result.push(row.get(0)?);
    }
    Ok(result)
}

pub(super) async fn session(root: &Path, target: &str) -> Result<Option<DiscussSessionId>, WorkshopError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(SESSION, (target,)).await?;
    rows.next()
        .await?
        .map(|row| {
            row.get::<String>(0)?
                .parse()
                .map_err(|_| WorkshopError::InvalidInput)
        })
        .transpose()
}

#[async_trait::async_trait]
pub(super) trait BriefReader: Send + Sync {
    async fn readable(&self, session: DiscussSessionId, id: Uuid) -> bool;
}

struct SessionReader<'a>(&'a BusRpcContext);

#[async_trait::async_trait]
impl BriefReader for SessionReader<'_> {
    async fn readable(&self, session: DiscussSessionId, id: Uuid) -> bool {
        let Ok(page) = dispatch_load_session(
            self.0,
            LoadSessionInput {
                discuss_session_id: session,
                page: None,
            },
        )
        .await
        else {
            return false;
        };
        let marker = marker(id);
        page.turns
            .iter()
            .filter(|turn| turn.role == "user")
            .any(|turn| {
                serde_json::from_str::<serde_json::Value>(&turn.content_json)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("text")
                            .and_then(|text| text.as_str())
                            .map(str::to_owned)
                    })
                    .is_some_and(|text| text.lines().any(|line| line == marker))
            })
    }
}

pub(super) async fn deliver(
    root: &Path,
    context: &BusRpcContext,
    enqueue: &SessionEnqueueHandle,
    in_flight: &mut HashSet<Uuid>,
    only: Option<DiscussSessionId>,
) -> Result<(), WorkshopError> {
    deliver_with(root, &SessionReader(context), enqueue, in_flight, only).await
}

pub(super) async fn deliver_with(
    root: &Path,
    reader: &dyn BriefReader,
    enqueue: &SessionEnqueueHandle,
    in_flight: &mut HashSet<Uuid>,
    only: Option<DiscussSessionId>,
) -> Result<(), WorkshopError> {
    for target in targets(root).await? {
        let Some(id) = session(root, &target).await? else {
            continue;
        };
        if only.is_some_and(|only| only != id) {
            continue;
        }
        let mut unsent = Vec::new();
        for (brief, text) in pending(root, &target).await? {
            if reader.readable(id, brief).await {
                mark_delivered(root, brief).await?;
                in_flight.remove(&brief);
            } else if !in_flight.contains(&brief) {
                unsent.push((brief, text));
            }
        }
        for (brief, text) in unsent {
            let Some(queue) = enqueue.get() else { break };
            if queue.enqueue(id, text).await != EnqueueOutcome::Queued {
                break;
            }
            in_flight.insert(brief);
        }
    }
    Ok(())
}

/// Reconciles coalesced wakes away from the Workshop mailbox.
pub(super) async fn run_delivery(
    root: PathBuf,
    context: BusRpcContext,
    enqueue: SessionEnqueueHandle,
    mut wakes: tokio::sync::mpsc::Receiver<()>,
) {
    let mut in_flight = HashSet::new();
    while wakes.recv().await.is_some() {
        if let Err(error) = deliver(&root, &context, &enqueue, &mut in_flight, None).await {
            tracing::warn!(%error, "Workshop brief delivery deferred");
        }
    }
}
