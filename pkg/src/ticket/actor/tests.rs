use super::TicketRequestPayload;
use crate::ticket::TicketId;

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
