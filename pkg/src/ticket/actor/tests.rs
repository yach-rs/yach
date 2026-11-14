use super::TicketRequestPayload;
use crate::ticket::TicketId;
use crate::ticket::settle::record_cancel_request;
use crate::ticket::types::{CloseReason, TicketState};
use crate::utils::database::open_local_db;
use crate::utils::migrations::apply_all_migrations;
use aves::utils::database::connect_database;
use std::path::Path;
use tempfile::tempdir;
use uuid::Uuid;

const SEED_ACTIVE_TICKET: &str = "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket-1', 'project-1', 'ticket', '\"active\"', 1, '')";

async fn stored_ticket_state(directory: &Path) -> String {
    let database = open_local_db(directory).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let mut rows = connection
        .query("SELECT state FROM tickets WHERE id = 'ticket-1'", ())
        .await
        .unwrap();
    rows.next().await.unwrap().unwrap().get(0).unwrap()
}

/// The stored cancel claim is a compare-and-set: a repeat keeps the first id, and a closed ticket never changes.
#[tokio::test]
async fn repeat_cancel_keeps_the_first_request_id_and_closed_tickets_do_not_change() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let ticket = TicketId("ticket-1".to_owned());

    let first = Uuid::new_v4();
    assert_eq!(
        record_cancel_request(directory.path(), &ticket, first)
            .await
            .unwrap(),
        1
    );
    let stored = stored_ticket_state(directory.path()).await;
    assert_eq!(
        stored,
        serde_json::to_string(&TicketState::Cancelling { request_id: first }).unwrap()
    );
    assert_eq!(
        record_cancel_request(directory.path(), &ticket, Uuid::new_v4())
            .await
            .unwrap(),
        0
    );
    assert_eq!(stored_ticket_state(directory.path()).await, stored);

    let closed = serde_json::to_string(&TicketState::Closed {
        reason: CloseReason::Completed,
    })
    .unwrap();
    connection
        .execute(
            "UPDATE tickets SET state = ?1 WHERE id = 'ticket-1'",
            (closed.as_str(),),
        )
        .await
        .unwrap();
    assert_eq!(
        record_cancel_request(directory.path(), &ticket, Uuid::new_v4())
            .await
            .unwrap(),
        0
    );
    assert_eq!(stored_ticket_state(directory.path()).await, closed);
}

#[test]
fn just_do_it_creation_round_trips_on_the_public_bus() {
    let request = TicketRequestPayload::CreateJustDoIt {
        project_id: "project".to_owned(),
        title: "First ticket".to_owned(),
        provider: "provider".to_owned(),
        creation_key: None,
    };
    let encoded = serde_json::to_string(&request).unwrap();
    let decoded: TicketRequestPayload = serde_json::from_str(&encoded).unwrap();
    assert!(
        matches!(decoded, TicketRequestPayload::CreateJustDoIt { project_id, title, provider, creation_key: None }
        if project_id == "project" && title == "First ticket" && provider == "provider")
    );
}

#[test]
fn just_do_it_creation_accepts_an_omitted_creation_key() {
    let decoded: TicketRequestPayload =
        serde_json::from_str(r#"{"CreateJustDoIt":{"project_id":"project","title":"Ticket","provider":"provider"}}"#)
            .unwrap();
    assert!(matches!(
        decoded,
        TicketRequestPayload::CreateJustDoIt { creation_key: None, .. }
    ));
}

#[test]
fn launch_remains_public_and_approval_remains_privileged() {
    let launch = TicketRequestPayload::LaunchCurrentStage {
        ticket_id: TicketId("ticket".to_owned()),
    };
    assert!(serde_json::to_string(&launch).is_ok());
    let approval = TicketRequestPayload::ApproveStage {
        ticket_id: TicketId("ticket".to_owned()),
        stage_number: 1,
        execution_id: aves::flow::FlowExecutionId(uuid::Uuid::nil()),
    };
    assert!(serde_json::to_string(&approval).is_err());
}
