use std::path::Path;

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use corv::{DiscussSessionId, RemoveSessionInput, dispatch_remove_session};
use turso::transaction::TransactionBehavior;
use turso::{Connection, Rows};

use crate::utils::database::open_local_db;

use super::types::{CloseReason, TicketError, TicketId, TicketState};

const STATE: &str = include_str!("queries/archive_state.sql");
const INSERT: &str = include_str!("queries/archive_insert.sql");
const FINALIZE: &str = include_str!("queries/archive_finalize.sql");
const GET_TICKET: &str = include_str!("queries/get_ticket.sql");
const CAPTURE_SESSIONS: &str = include_str!("queries/archive_capture_sessions.sql");
const PENDING_SESSIONS: &str = include_str!("queries/archive_pending_sessions.sql");
const SESSION_CANCELLED: &str = include_str!("queries/archive_session_cancelled.sql");
const SESSIONS_STOPPED: &str = include_str!("queries/archive_sessions_stopped.sql");
const NEEDS_CLEANUP: &str = include_str!("queries/archive_needs_cleanup.sql");
const LIST_SESSIONS: &str = include_str!("queries/list_archived_sessions.sql");
const LIST_TICKET_SESSIONS: &str = include_str!("queries/list_ticket_sessions.sql");
const LANDING_LOST: &str = include_str!("queries/archive_landing_lost.sql");

/// A completed, published or cancelled ticket, or one stuck on a phase whose work can never land.
async fn require_archivable(connection: &Connection, id: &TicketId) -> Result<(), TicketError> {
    let mut rows = connection.query(GET_TICKET, (id.0.as_str(),)).await?;
    let row = rows.next().await?.ok_or(TicketError::NotFound)?;
    let state: TicketState = serde_json::from_str(&row.get::<String>(3)?)?;
    drop(rows);
    let completed = matches!(
        state,
        TicketState::Closed {
            reason: CloseReason::Completed | CloseReason::Published | CloseReason::Cancelled
        }
    );
    if completed
        || connection
            .query(LANDING_LOST, (id.0.as_str(),))
            .await?
            .next()
            .await?
            .is_some()
    {
        Ok(())
    } else {
        Err(TicketError::ArchiveRequiresCompletion)
    }
}

pub(super) async fn check_completion(config_dir: &Path, id: &TicketId) -> Result<(), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    require_archivable(&connection, id).await
}

/// True for either pending or finalized archival; neither is a normal ticket.
pub(super) async fn hidden(config_dir: &Path, id: &TicketId) -> Result<bool, TicketError> {
    Ok(status(config_dir, id).await?.is_some())
}

/// Returns the durable marker's finalization state, if one exists.
pub(super) async fn status(config_dir: &Path, id: &TicketId) -> Result<Option<bool>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(STATE, (id.0.as_str(),)).await?;
    Ok(rows
        .next()
        .await?
        .map(|row| row.get::<i64>(0))
        .transpose()?
        .map(|value| value != 0))
}

/// Every chat that belongs to an archived ticket, including archives made before all kinds were recorded.
pub(super) async fn sessions(config_dir: &Path) -> Result<Vec<DiscussSessionId>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let rows = connection.query(LIST_SESSIONS, ()).await?;
    session_ids(rows).await
}

/// Every chat that belongs to one ticket, archived or not.
pub(super) async fn ticket_sessions(config_dir: &Path, id: &TicketId) -> Result<Vec<DiscussSessionId>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let rows = connection
        .query(LIST_TICKET_SESSIONS, (id.0.as_str(),))
        .await?;
    session_ids(rows).await
}

async fn session_ids(mut rows: Rows) -> Result<Vec<DiscussSessionId>, TicketError> {
    let mut sessions = Vec::new();
    while let Some(row) = rows.next().await? {
        // Rows that are not Discuss session ids cannot be shown in the conversations list either.
        if let Ok(id) = serde_json::from_value(serde_json::Value::String(row.get::<String>(0)?)) {
            sessions.push(id);
        }
    }
    Ok(sessions)
}

/// Freeze the ticket and create its marker in the same transaction.
pub(super) async fn request(config_dir: &Path, id: &TicketId) -> Result<bool, TicketError> {
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let mut existing = tx.query(STATE, (id.0.as_str(),)).await?;
    let marker = existing
        .next()
        .await?
        .map(|row| row.get::<i64>(0))
        .transpose()?;
    drop(existing);
    if marker == Some(1) {
        return Ok(false);
    }
    require_archivable(&tx, id).await?;
    if marker.is_some() {
        return Ok(true);
    }
    tx.execute(INSERT, (id.0.as_str(),)).await?;
    tx.execute(CAPTURE_SESSIONS, (id.0.as_str(),)).await?;
    let mut rows = tx.query(NEEDS_CLEANUP, (id.0.as_str(),)).await?;
    let pending = rows
        .next()
        .await?
        .ok_or(TicketError::NotFound)?
        .get::<i64>(0)?
        != 0;
    drop(rows);
    if !pending {
        tx.execute(SESSIONS_STOPPED, (id.0.as_str(),)).await?;
        tx.execute(FINALIZE, (id.0.as_str(),)).await?;
    }
    tx.commit().await?;
    Ok(pending)
}

/// Remove ticket-owned chats before finalizing the archive.
pub(super) async fn cleanup(
    config_dir: &Path,
    context: Option<&BusRpcContext>,
    id: &TicketId,
) -> Result<bool, TicketError> {
    check_completion(config_dir, id).await?;
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    connection
        .execute(CAPTURE_SESSIONS, (id.0.as_str(),))
        .await?;
    let mut rows = connection.query(PENDING_SESSIONS, (id.0.as_str(),)).await?;
    let mut sessions = Vec::new();
    while let Some(row) = rows.next().await? {
        sessions.push((row.get::<String>(0)?, row.get::<i64>(1)? != 0));
    }
    drop(rows);
    for (session, owned) in sessions {
        if owned {
            let Some(context) = context else { return Ok(false) };
            let session_id: DiscussSessionId = serde_json::from_value(serde_json::Value::String(session.clone()))?;
            if let Err(error) = dispatch_remove_session(
                context,
                RemoveSessionInput {
                    discuss_session_id: session_id,
                },
            )
            .await
            {
                tracing::warn!(%error, %session_id, "Archived ticket session removal left pending");
                return Ok(false);
            }
        }
        connection
            .execute(SESSION_CANCELLED, (id.0.as_str(), session.as_str()))
            .await?;
    }
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    tx.execute(CAPTURE_SESSIONS, (id.0.as_str(),)).await?;
    if tx.execute(SESSIONS_STOPPED, (id.0.as_str(),)).await? != 1 {
        return Ok(false);
    }
    require_archivable(&tx, id).await?;
    tx.execute(FINALIZE, (id.0.as_str(),)).await?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use aves::utils::database::connect_database;
    use tempfile::tempdir;

    use super::{cleanup, hidden, request, status};
    use crate::gate::GatePolicySelection;
    use crate::tasks::StageTaskSetup;
    use crate::ticket::types::{
        ChildSource, CloseReason, EntryStatus, SequenceDefinition, StageDefinition, TicketId, TicketState,
    };
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    async fn seed(path: &std::path::Path, state: TicketState) {
        let database = open_local_db(path).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute(
            "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket-1', 'project-1', 'ticket', ?1, 1, '')",
            (serde_json::to_string(&state).unwrap(),),
        ).await.unwrap();
        let definition = SequenceDefinition::Stage {
            stage: Box::new(StageDefinition {
                merge_back: None,
                commit_preparation: None,
                name: None,
                child: ChildSource::Referenced {
                    flow_id: aves::flow::FlowId(uuid::Uuid::new_v4()),
                },
                gate: GatePolicySelection::UserOpen,
                permission_set_ids: Vec::new(),
                task: StageTaskSetup::Unconfigured,
                workbook: None,
                global_workbooks: Vec::new(),
                review_schema_id: None,
                workspace: Default::default(),
            }),
        };
        connection.execute(
            "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 1, ?1, ?2)",
            (serde_json::to_string(&definition).unwrap(), serde_json::to_string(&EntryStatus::Upcoming).unwrap()),
        ).await.unwrap();
    }

    #[tokio::test]
    async fn closed_archive_is_hidden_final_and_retains_ticket() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        seed(
            dir.path(),
            TicketState::Closed {
                reason: CloseReason::Completed,
            },
        )
        .await;
        let id = TicketId("ticket-1".to_owned());
        assert!(!request(dir.path(), &id).await.unwrap());
        assert!(hidden(dir.path(), &id).await.unwrap());
        assert_eq!(status(dir.path(), &id).await.unwrap(), Some(true));
        assert!(!request(dir.path(), &id).await.unwrap());
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut normal = connection
            .query(include_str!("queries/list_tickets.sql"), (None::<String>,))
            .await
            .unwrap();
        assert!(normal.next().await.unwrap().is_none());
        let mut retained = connection
            .query("SELECT id FROM tickets WHERE id = 'ticket-1'", ())
            .await
            .unwrap();
        assert!(retained.next().await.unwrap().is_some());
        drop(retained);
        assert!(
            connection
                .execute("UPDATE tickets SET title = 'changed' WHERE id = 'ticket-1'", ())
                .await
                .is_err()
        );
        assert!(
            connection
                .execute(
                    "UPDATE ticket_archives SET finalized = 0 WHERE ticket_id = 'ticket-1'",
                    ()
                )
                .await
                .is_err()
        );
        let mut recovery = connection
            .query(include_str!("queries/list_reconciliation_tickets.sql"), ())
            .await
            .unwrap();
        assert!(recovery.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn archive_rejects_noncompleted_states_without_changes() {
        for state in [
            TicketState::Active,
            TicketState::Cancelling {
                request_id: uuid::Uuid::new_v4(),
            },
            TicketState::Closed {
                reason: CloseReason::Declined,
            },
            TicketState::Closed {
                reason: CloseReason::PublicationFailed,
            },
        ] {
            let dir = tempdir().unwrap();
            apply_all_migrations(dir.path()).await.unwrap();
            seed(dir.path(), state).await;
            let id = TicketId("ticket-1".to_owned());
            let database = open_local_db(dir.path()).await.unwrap();
            let connection = connect_database(&database).await.unwrap();
            connection.execute(
                "INSERT INTO ticket_interactive_sessions (ticket_id, stage_number, session_id, execution_id, execution_root) VALUES ('ticket-1', 1, 'session', 'execution', '/test')", (),
            ).await.unwrap();
            assert!(matches!(
                request(dir.path(), &id).await,
                Err(crate::ticket::TicketError::ArchiveRequiresCompletion)
            ));
            assert_eq!(status(dir.path(), &id).await.unwrap(), None);
            let mut rows = connection
                .query("SELECT state FROM tickets WHERE id = 'ticket-1'", ())
                .await
                .unwrap();
            assert_eq!(
                rows.next()
                    .await
                    .unwrap()
                    .unwrap()
                    .get::<String>(0)
                    .unwrap(),
                serde_json::to_string(&state).unwrap()
            );
            let mut sessions = connection
                .query(
                    "SELECT session_id FROM ticket_interactive_sessions WHERE ticket_id = 'ticket-1'",
                    (),
                )
                .await
                .unwrap();
            assert_eq!(
                sessions
                    .next()
                    .await
                    .unwrap()
                    .unwrap()
                    .get::<String>(0)
                    .unwrap(),
                "session"
            );
        }
    }

    #[tokio::test]
    async fn cancelled_ticket_can_be_archived() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        seed(
            dir.path(),
            TicketState::Closed {
                reason: CloseReason::Cancelled,
            },
        )
        .await;
        let id = TicketId("ticket-1".to_owned());
        assert!(!request(dir.path(), &id).await.unwrap());
        assert_eq!(status(dir.path(), &id).await.unwrap(), Some(true));
    }

    #[tokio::test]
    async fn published_ticket_can_be_archived() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        seed(
            dir.path(),
            TicketState::Closed {
                reason: CloseReason::Published,
            },
        )
        .await;
        let id = TicketId("ticket-1".to_owned());
        assert!(!request(dir.path(), &id).await.unwrap());
        assert_eq!(status(dir.path(), &id).await.unwrap(), Some(true));
    }

    #[tokio::test]
    async fn reconciliation_inventory_excludes_closed_and_finalized_but_keeps_pending_cleanup() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let closed = TicketState::Closed {
            reason: CloseReason::Completed,
        };
        let cancelling = TicketState::Cancelling {
            request_id: uuid::Uuid::new_v4(),
        };
        for (id, state) in [
            ("active", TicketState::Active),
            ("cancelling", cancelling),
            ("closed", closed),
            ("closed-pending", closed),
            ("finalized", TicketState::Active),
        ] {
            connection.execute(
                "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES (?1, 'project', 'ticket', ?2, 1, '')",
                (id, serde_json::to_string(&state).unwrap()),
            ).await.unwrap();
        }
        connection
            .execute("INSERT INTO ticket_archives (ticket_id) VALUES ('closed-pending')", ())
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO ticket_archives (ticket_id, finalized, sessions_stopped) VALUES ('finalized', 1, 1)",
                (),
            )
            .await
            .unwrap();
        let mut rows = connection
            .query(include_str!("queries/list_reconciliation_tickets.sql"), ())
            .await
            .unwrap();
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await.unwrap() {
            ids.push(row.get::<String>(0).unwrap());
        }
        assert_eq!(ids, vec!["active", "cancelling", "closed-pending"]);
    }

    #[tokio::test]
    async fn session_ticket_state_reads_closed_archived_owner() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let state = TicketState::Closed {
            reason: CloseReason::Completed,
        };
        seed(dir.path(), state).await;
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let session = corv::DiscussSessionId::new().to_string();
        connection.execute(
            "INSERT INTO sonya_scope_sessions (scope_kind, ticket_id, provider, session_id, created_at, updated_at) VALUES ('ticket', 'ticket-1', 'test', ?1, 0, 0)",
            (session.as_str(),),
        ).await.unwrap();
        let interactive = corv::DiscussSessionId::new().to_string();
        connection.execute(
            "INSERT INTO ticket_interactive_sessions (ticket_id, stage_number, session_id, execution_id, execution_root) VALUES ('ticket-1', 1, ?1, 'execution', '/test')",
            (interactive.as_str(),),
        ).await.unwrap();
        let id = TicketId("ticket-1".to_owned());
        assert!(request(dir.path(), &id).await.unwrap());
        assert!(!cleanup(dir.path(), None, &id).await.unwrap());
        assert_eq!(status(dir.path(), &id).await.unwrap(), Some(false));
        connection
            .execute(
                "UPDATE ticket_archive_sessions SET cancelled = 1 WHERE ticket_id = 'ticket-1'",
                (),
            )
            .await
            .unwrap();
        assert!(cleanup(dir.path(), None, &id).await.unwrap());
        assert_eq!(status(dir.path(), &id).await.unwrap(), Some(true));
        let mut rows = connection
            .query(include_str!("queries/session_ticket_state.sql"), (session.as_str(),))
            .await
            .unwrap();
        let stored: TicketState = serde_json::from_str(
            &rows
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(stored, state);
        let mut rows = connection
            .query(
                include_str!("queries/session_ticket_state.sql"),
                (interactive.as_str(),),
            )
            .await
            .unwrap();
        let stored: TicketState = serde_json::from_str(
            &rows
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(stored, state);
        let mut missing = connection
            .query(include_str!("queries/session_ticket_state.sql"), ("unknown",))
            .await
            .unwrap();
        assert!(missing.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn archived_and_closed_tickets_reject_direct_gate_writes() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        seed(dir.path(), TicketState::Active).await;
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let inserts = [
            "INSERT INTO gate_decisions (id, ticket_id, stage_number, kind, signer, recorded_at) VALUES ('decision', ?1, 1, 'override', 'user', 1)",
            "INSERT INTO gate_votes (vote_id, ticket_id, stage_number, execution_id, identity_kind, decision, recorded_at) VALUES ('vote', ?1, 1, 'run', 'user', 'yes', 1)",
            "INSERT INTO gate_openings (ticket_id, stage_number, basis, opened_at, evidence_json) VALUES (?1, 1, 'override', 1, '{}')",
            "INSERT INTO gate_instances (ticket_id, stage_number, project_id, selection_json, flow_id, execution_id, work_completed, created_at, updated_at) VALUES (?1, 1, 'project', '{}', 'flow', 'run', 0, 1, 1)",
        ];
        for statement in inserts {
            connection.execute(statement, ("ticket-1",)).await.unwrap();
        }
        let closed = serde_json::to_string(&TicketState::Closed {
            reason: CloseReason::Completed,
        })
        .unwrap();
        connection
            .execute("UPDATE tickets SET state = ?1 WHERE id = 'ticket-1'", (closed,))
            .await
            .unwrap();
        let updates = [
            "UPDATE gate_decisions SET recorded_at = 2 WHERE ticket_id = ?1",
            "UPDATE gate_votes SET recorded_at = 2 WHERE ticket_id = ?1",
            "UPDATE gate_openings SET opened_at = 2 WHERE ticket_id = ?1",
            "UPDATE gate_instances SET updated_at = 2 WHERE ticket_id = ?1",
        ];
        for statement in updates {
            assert!(connection.execute(statement, ("ticket-1",)).await.is_err());
        }
        let blocked_inserts = [
            "INSERT INTO gate_decisions (id, ticket_id, stage_number, kind, signer, recorded_at) VALUES ('blocked-decision', ?1, 2, 'override', 'user', 1)",
            "INSERT INTO gate_votes (vote_id, ticket_id, stage_number, execution_id, identity_kind, decision, recorded_at) VALUES ('blocked-vote', ?1, 2, 'run', 'user', 'yes', 1)",
            "INSERT INTO gate_openings (ticket_id, stage_number, basis, opened_at, evidence_json) VALUES (?1, 2, 'override', 1, '{}')",
            "INSERT INTO gate_instances (ticket_id, stage_number, project_id, selection_json, flow_id, execution_id, work_completed, created_at, updated_at) VALUES (?1, 2, 'project', '{}', 'flow', 'run', 0, 1, 1)",
        ];
        for statement in blocked_inserts {
            assert!(connection.execute(statement, ("ticket-1",)).await.is_err());
        }
        assert!(
            !request(dir.path(), &TicketId("ticket-1".to_owned()))
                .await
                .unwrap()
        );
        for statement in blocked_inserts {
            assert!(connection.execute(statement, ("ticket-1",)).await.is_err());
        }
        assert!(connection.execute(
            "INSERT INTO gate_decisions (id, ticket_id, stage_number, kind, signer, recorded_at) VALUES ('standalone', 'no-ticket', 1, 'override', 'user', 1)", (),
        ).await.is_ok());
    }

    #[tokio::test]
    async fn pending_archive_marker_fences_gate_even_if_ticket_is_active() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        seed(dir.path(), TicketState::Active).await;
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket-1')", ())
            .await
            .unwrap();
        assert!(connection.execute(
            "INSERT INTO gate_decisions (id, ticket_id, stage_number, kind, signer, recorded_at) VALUES ('blocked', 'ticket-1', 1, 'override', 'user', 1)", (),
        ).await.is_err());
    }

    #[tokio::test]
    async fn vote_attribution_alone_does_not_require_session_removal() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        seed(dir.path(), TicketState::Active).await;
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let session = corv::DiscussSessionId::new().to_string();
        connection.execute(
            "INSERT INTO gate_votes (vote_id, ticket_id, stage_number, execution_id, identity_kind, decision, recorded_at, discuss_session_id) VALUES ('vote', 'ticket-1', 1, 'run', 'user', 'yes', 1, ?1)",
            (session.as_str(),),
        ).await.unwrap();
        let state = TicketState::Closed {
            reason: CloseReason::Completed,
        };
        connection
            .execute(
                "UPDATE tickets SET state = ?1 WHERE id = 'ticket-1'",
                (serde_json::to_string(&state).unwrap(),),
            )
            .await
            .unwrap();
        let id = TicketId("ticket-1".to_owned());
        assert!(request(dir.path(), &id).await.unwrap());
        assert!(cleanup(dir.path(), None, &id).await.unwrap());
        assert_eq!(status(dir.path(), &id).await.unwrap(), Some(true));
    }

    #[tokio::test]
    async fn unavailable_session_removal_cannot_finalize_archive() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        seed(
            dir.path(),
            TicketState::Closed {
                reason: CloseReason::Completed,
            },
        )
        .await;
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let session = corv::DiscussSessionId::new().to_string();
        connection.execute(
            "INSERT INTO sonya_scope_sessions (scope_kind, ticket_id, provider, session_id, created_at, updated_at) VALUES ('ticket', 'ticket-1', 'test', ?1, 0, 0)",
            (session.as_str(),),
        ).await.unwrap();
        let id = TicketId("ticket-1".to_owned());
        assert!(request(dir.path(), &id).await.unwrap());
        assert!(!cleanup(dir.path(), None, &id).await.unwrap());
        assert_eq!(status(dir.path(), &id).await.unwrap(), Some(false));
    }
}
