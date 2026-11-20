use super::TicketRequestPayload;
use crate::ticket::TicketId;
use crate::ticket::settle::record_cancel_request;
use crate::ticket::types::{CloseReason, TicketState};
use crate::utils::database::open_local_db;
use crate::utils::migrations::apply_all_migrations;
use aves::utils::database::connect_database;
use corv::{
    AnswerElicitationInput, AnswerPermissionInput, AssignMcpInput, CancelElicitationInput, CancelSessionInput,
    CancelTurnInput, ChangeSessionWorkingDirInput, CreateCustomMcpInput, DeleteCustomMcpInput, DiscussError,
    DiscussStreamingService, DisposeInspectorInput, GetCustomAgentOutput, GetCustomSkillOutput,
    ImportCustomAgentFromUrlInput, ImportCustomSkillFromUrlInput, ReserveInspectorInput, ReserveInspectorOutput,
    SendUserTurnInput, StartInspectorInput, SuccessOutput, UnassignMcpInput, UpdateCustomMcpInput,
};
use std::path::Path;
use tempfile::tempdir;
use uuid::Uuid;

const SEED_ACTIVE_TICKET: &str = "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket-1', 'project-1', 'ticket', '\"active\"', 1, '')";

// Pinned Workshop child coverage.
#[tokio::test]
async fn pinned_child_composes_a_fresh_run_without_mutating_the_source() {
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::flow::{FlowId, RuntimeConstraints};
    use aves::utils::test_support::MockBus;

    use crate::ticket::capabilities::CapabilityStore;
    use crate::ticket::compose::{ChildNames, compose_child, single_node};
    use crate::ticket::types::{ChildSource, StageIdentity};

    let directory = tempdir().unwrap();
    let (sender, _bus) = MockBus::new(8);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let store = CapabilityStore {
        config_dir: directory.path().to_owned(),
        bus_requests: context.clone(),
    };
    let mut definition = single_node(
        FlowId(Uuid::new_v4()),
        "YachInteractiveSession",
        serde_json::json!({}),
        RuntimeConstraints::default(),
        true,
    );
    definition.revision = 7;
    definition.automatic_enabled = true;
    let original = serde_json::to_value(&definition).unwrap();
    let source = ChildSource::Pinned {
        definition,
        provenance: None,
    };
    let flow_id = FlowId(Uuid::new_v4());
    let stage = StageIdentity {
        ticket_id: TicketId("ticket".to_owned()),
        stage_number: 1,
    };
    let result = compose_child(
        &context,
        &source,
        ChildNames {
            step: "perform",
            session: "session",
        },
        flow_id,
        &stage,
        &store,
        "project",
    )
    .await
    .unwrap();
    assert_eq!(result.flow_id, flow_id);
    assert_eq!(result.revision, 1);
    assert!(!result.automatic_enabled);
    let ChildSource::Pinned { definition, .. } = source else {
        unreachable!()
    };
    assert_eq!(serde_json::to_value(definition).unwrap(), original);
}

#[test]
fn pinned_stage_round_trips_with_and_without_provenance() {
    use aves::flow::{FlowId, RuntimeConstraints};

    use crate::gate::GatePolicySelection;
    use crate::ticket::compose::single_node;
    use crate::ticket::types::{ChildSource, SequenceDefinition, StageDefinition, WorkshopProvenance};

    let definition = single_node(
        FlowId(Uuid::new_v4()),
        "YachInteractiveSession",
        serde_json::json!({}),
        RuntimeConstraints::default(),
        true,
    );
    for provenance in [
        None,
        Some(WorkshopProvenance {
            adoption_id: Uuid::new_v4(),
            work_item_id: Uuid::new_v4(),
            revision: 3,
        }),
    ] {
        let stage = SequenceDefinition::Stage {
            stage: StageDefinition {
                name: None,
                child: ChildSource::Pinned {
                    definition: definition.clone(),
                    provenance,
                },
                gate: GatePolicySelection::UserOpen,
                permission_set_ids: Vec::new(),
            },
        };
        let encoded = serde_json::to_value(&stage).unwrap();
        let decoded: SequenceDefinition = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), encoded);
    }
}
// End pinned Workshop child coverage.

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
        work_instruction: None,
    };
    let encoded = serde_json::to_string(&request).unwrap();
    let decoded: TicketRequestPayload = serde_json::from_str(&encoded).unwrap();
    assert!(
        matches!(decoded, TicketRequestPayload::CreateJustDoIt { project_id, title, provider, creation_key: None, work_instruction: None }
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
        run: crate::gate::StageRunBasis::Conversation,
    };
    assert!(serde_json::to_string(&approval).is_err());
}

#[test]
fn publication_context_request_is_privileged() {
    let request = TicketRequestPayload::ReadPublicationContext {
        flow_id: aves::flow::FlowId(Uuid::nil()),
        execution_id: aves::flow::FlowExecutionId(Uuid::nil()),
    };
    assert!(serde_json::to_string(&request).is_err());
}

struct UnusedDiscuss;

#[async_trait::async_trait]
impl DiscussStreamingService for UnusedDiscuss {
    async fn import_custom_agent_from_url(
        &self,
        _: ImportCustomAgentFromUrlInput,
    ) -> Result<GetCustomAgentOutput, DiscussError> {
        unreachable!()
    }
    async fn import_custom_skill_from_url(
        &self,
        _: ImportCustomSkillFromUrlInput,
    ) -> Result<GetCustomSkillOutput, DiscussError> {
        unreachable!()
    }
    async fn create_custom_mcp(&self, _: CreateCustomMcpInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn update_custom_mcp(&self, _: UpdateCustomMcpInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn delete_custom_mcp(&self, _: DeleteCustomMcpInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn assign_mcp(&self, _: AssignMcpInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn unassign_mcp(&self, _: UnassignMcpInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn send_user_turn(&self, _: SendUserTurnInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn answer_permission(&self, _: AnswerPermissionInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn answer_elicitation(&self, _: AnswerElicitationInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn cancel_elicitation(&self, _: CancelElicitationInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn cancel_turn(&self, _: CancelTurnInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn cancel_session(&self, _: CancelSessionInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn change_session_working_dir(&self, _: ChangeSessionWorkingDirInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn reserve_inspector(&self, _: ReserveInspectorInput) -> Result<ReserveInspectorOutput, DiscussError> {
        unreachable!()
    }
    async fn start_inspector(&self, _: StartInspectorInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn dispose_inspector(&self, _: DisposeInspectorInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
}

#[tokio::test]
async fn publication_context_reads_and_validates_the_durable_launch() {
    use crate::gate::GatePolicySelection;
    use crate::ticket::handle::ServiceReaders;
    use crate::ticket::types::{
        ChildSource, EntryStatus, FinishedStage, SequenceDefinition, StageDefinition, TicketError,
    };
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::flow::{FlowExecutionId, FlowId};
    use aves::runtime::ServiceReader;
    use aves::utils::test_support::MockBus;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    connection
        .execute("UPDATE tickets SET current_stage = 2 WHERE id = 'ticket-1'", ())
        .await
        .unwrap();
    let flow = FlowId(Uuid::from_u128(1));
    let execution = FlowExecutionId(Uuid::from_u128(2));
    let stage = SequenceDefinition::Stage {
        stage: StageDefinition {
            name: None,
            child: ChildSource::Referenced {
                flow_id: FlowId(Uuid::from_u128(3)),
            },
            gate: GatePolicySelection::UserOpen,
            permission_set_ids: Vec::new(),
        },
    };
    let publication = SequenceDefinition::Publication {
        child: ChildSource::Referenced { flow_id: flow },
        name: None,
    };
    let stage_json = serde_json::to_string(&stage).unwrap();
    let publication_json = serde_json::to_string(&publication).unwrap();
    let finished = serde_json::to_string(&EntryStatus::Finished {
        outcome: FinishedStage::Completed,
    })
    .unwrap();
    let upcoming = serde_json::to_string(&EntryStatus::Upcoming).unwrap();
    connection
        .execute(
            "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 1, ?1, ?2)",
            (stage_json.as_str(), finished.as_str()),
        )
        .await
        .unwrap();
    connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id) VALUES ('ticket-1', 2, ?1, ?2, ?3)", (publication_json.as_str(), upcoming.as_str(), flow.to_string())).await.unwrap();
    connection.execute("INSERT INTO ticket_stage_launches (ticket_id, stage_number, flow_id, execution_id) VALUES ('ticket-1', 2, ?1, ?2)", (flow.to_string(), execution.to_string())).await.unwrap();

    let (sender, _bus) = MockBus::new(1);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
    let (_requests, receiver) = mpsc::channel(1);
    let (broadcasts, _events) = mpsc::channel(1);
    let readers = ServiceReaders {
        gate: ServiceReader::from_published_test_service(crate::gate::unavailable_test_service()),
        discuss: ServiceReader::from_published_test_service(Arc::new(UnusedDiscuss)),
        project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
    };
    let (sequence_sender, sequence_events) = mpsc::channel(1);
    let actor = super::Actor::new(
        directory.path().to_path_buf(),
        context,
        receiver,
        broadcasts,
        readers,
        crate::ticket::unavailable_test_service(),
        (sequence_sender, sequence_events),
    );

    let context = actor
        .read_publication_context(flow, execution)
        .await
        .unwrap();
    assert_eq!(context.ticket_id, TicketId("ticket-1".into()));
    assert_eq!(context.project_id.0, "project-1");
    assert!(matches!(
        actor
            .read_publication_context(FlowId(Uuid::from_u128(9)), execution)
            .await,
        Err(TicketError::NotPublication)
    ));
    let other = FlowExecutionId(Uuid::from_u128(4));
    assert!(matches!(
        actor.read_publication_context(flow, other).await,
        Err(TicketError::PublicationExecutionMismatch)
    ));
    connection
        .execute(
            "UPDATE ticket_stage_launches SET execution_id = NULL WHERE flow_id = ?1",
            (flow.to_string(),),
        )
        .await
        .unwrap();
    assert!(
        actor
            .read_publication_context(flow, execution)
            .await
            .is_ok()
    );
    connection
        .execute(
            "UPDATE ticket_stages SET definition = ?1 WHERE ticket_id = 'ticket-1' AND stage_number = 2",
            (stage_json.as_str(),),
        )
        .await
        .unwrap();
    assert!(matches!(
        actor.read_publication_context(flow, execution).await,
        Err(TicketError::NotPublication)
    ));
    connection
        .execute(
            "UPDATE ticket_stages SET definition = ?1 WHERE ticket_id = 'ticket-1' AND stage_number = 2",
            (publication_json.as_str(),),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 3, ?1, ?2)",
            (stage_json.as_str(), upcoming.as_str()),
        )
        .await
        .unwrap();
    assert!(matches!(
        actor.read_publication_context(flow, execution).await,
        Err(TicketError::NotPublication)
    ));
    connection
        .execute(
            "DELETE FROM ticket_stages WHERE ticket_id = 'ticket-1' AND stage_number = 3",
            (),
        )
        .await
        .unwrap();
    let running = serde_json::to_string(&EntryStatus::Running).unwrap();
    connection
        .execute(
            "UPDATE ticket_stages SET status = ?1 WHERE ticket_id = 'ticket-1' AND stage_number = 1",
            (running.as_str(),),
        )
        .await
        .unwrap();
    assert!(matches!(
        actor.read_publication_context(flow, execution).await,
        Err(TicketError::PublicationPreviousUnsettled)
    ));
    connection
        .execute(
            "UPDATE ticket_stages SET status = ?1 WHERE ticket_id = 'ticket-1' AND stage_number = 1",
            (finished.as_str(),),
        )
        .await
        .unwrap();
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
    assert!(matches!(
        actor.read_publication_context(flow, execution).await,
        Err(TicketError::NotPublication)
    ));
}

/// Unnamed steps take their creation defaults, chosen names are trimmed, and old records read the same defaults.
#[test]
fn step_names_fill_trim_and_default_for_old_records() {
    use crate::gate::GatePolicySelection;
    use crate::ticket::types::{ChildSource, SequenceDefinition, StageDefinition};
    use aves::flow::FlowId;

    let child = || ChildSource::Referenced {
        flow_id: FlowId(Uuid::nil()),
    };
    let stage = |name: Option<&str>| SequenceDefinition::Stage {
        stage: StageDefinition {
            name: name.map(str::to_owned),
            child: child(),
            gate: GatePolicySelection::UserOpen,
            permission_set_ids: Vec::new(),
        },
    };
    let stored = |definition: SequenceDefinition| match definition {
        SequenceDefinition::Stage { stage } => stage.name,
        SequenceDefinition::Publication { name, .. } => name,
    };

    assert_eq!(stored(stage(None).with_step_name(2)), Some("stage-2".to_owned()));
    assert_eq!(
        stored(stage(Some("  plan  ")).with_step_name(1)),
        Some("plan".to_owned())
    );
    assert_eq!(stored(stage(Some("   ")).with_step_name(3)), Some("stage-3".to_owned()));
    let publication = SequenceDefinition::Publication {
        child: child(),
        name: None,
    };
    assert_eq!(stored(publication.with_step_name(4)), Some("publish".to_owned()));

    let old: SequenceDefinition =
        serde_json::from_str(r#"{"stage":{"stage":{"child":{"referenced":{"flow_id":"00000000-0000-0000-0000-000000000000"}},"gate":"userOpen","permissionSetIds":[]}}}"#)
            .unwrap();
    assert_eq!(old.step_name(5), "stage-5");
}

/// Stage sessions are named `project | ticket | step`, using the stage's own step name.
#[test]
fn stage_sessions_are_named_project_ticket_step() {
    use crate::gate::GatePolicySelection;
    use crate::ticket::types::{
        ChildSource, EntryStatus, ProjectId, SequenceDefinition, StageDefinition, Ticket, TicketEntry,
    };
    use aves::flow::FlowId;

    let entry = |stage_number, definition| TicketEntry {
        stage_number,
        definition,
        status: EntryStatus::Upcoming,
        child_flow_id: None,
        execution_id: None,
        session_id: None,
        session_state: None,
        launch_failure: None,
        sequence_state: None,
        reopen_reason: None,
    };
    let child = || ChildSource::Referenced {
        flow_id: FlowId(Uuid::nil()),
    };
    let ticket = Ticket {
        id: TicketId("ticket-1".to_owned()),
        project_id: ProjectId("project-1".to_owned()),
        title: "Tidy the README".to_owned(),
        work_instruction: None,
        state: TicketState::Active,
        current_stage: 1,
        entries: vec![
            entry(
                1,
                SequenceDefinition::Stage {
                    stage: StageDefinition {
                        name: Some("plan".to_owned()),
                        child: child(),
                        gate: GatePolicySelection::UserOpen,
                        permission_set_ids: Vec::new(),
                    },
                },
            ),
            entry(
                2,
                SequenceDefinition::Publication {
                    child: child(),
                    name: None,
                },
            ),
        ],
    };

    assert_eq!(ticket.stage_session_name("yach", 1), "yach | Tidy the README | plan");
    assert_eq!(ticket.stage_session_name("yach", 2), "yach | Tidy the README | publish");
}

// Workshop publication pin coverage.
#[tokio::test]
async fn publication_pin_is_validated_and_returned_from_the_durable_context() {
    use crate::gate::GatePolicySelection;
    use crate::ticket::compose::single_node;
    use crate::ticket::handle::ServiceReaders;
    use crate::ticket::types::{
        ChildSource, EntryStatus, FinishedStage, PublicationPin, SequenceDefinition, StageDefinition, TicketError,
    };
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::flow::{FlowExecutionId, FlowId, RuntimeConstraints};
    use aves::runtime::ServiceReader;
    use aves::utils::test_support::MockBus;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let (sender, _bus) = MockBus::new(1);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
    let (_requests, receiver) = mpsc::channel(1);
    let (broadcasts, _events) = mpsc::channel(4);
    let readers = ServiceReaders {
        gate: ServiceReader::from_published_test_service(crate::gate::unavailable_test_service()),
        discuss: ServiceReader::from_published_test_service(Arc::new(UnusedDiscuss)),
        project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
    };
    let (sequence_sender, sequence_events) = mpsc::channel(1);
    let actor = super::Actor::new(
        directory.path().to_path_buf(),
        context,
        receiver,
        broadcasts,
        readers,
        crate::ticket::unavailable_test_service(),
        (sequence_sender, sequence_events),
    );
    let pin = PublicationPin {
        adoption_id: Uuid::new_v4(),
        work_item_id: Uuid::new_v4(),
        revision: 3,
        destination: "destination".into(),
        node_kind: "YachShare".into(),
        node_configuration: serde_json::json!({}),
    };
    let entries = vec![
        SequenceDefinition::Stage {
            stage: StageDefinition {
                name: None,
                child: ChildSource::Referenced {
                    flow_id: FlowId(Uuid::new_v4()),
                },
                gate: GatePolicySelection::UserOpen,
                permission_set_ids: Vec::new(),
            },
        },
        SequenceDefinition::Publication {
            child: ChildSource::Pinned {
                definition: single_node(
                    FlowId(Uuid::new_v4()),
                    "YachShare",
                    serde_json::json!({}),
                    RuntimeConstraints::default(),
                    false,
                ),
                provenance: None,
            },
            name: None,
        },
    ];
    let mut wrong = pin.clone();
    wrong.node_configuration = serde_json::json!({"changed": true});
    assert!(matches!(
        actor
            .create_ticket(
                "project".into(),
                "title".into(),
                entries.clone(),
                Some(wrong),
                None,
                None
            )
            .await,
        Err(TicketError::PublicationPinMismatch)
    ));
    let ticket = actor
        .create_ticket("project".into(), "title".into(), entries, Some(pin.clone()), None, None)
        .await
        .unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let flow = FlowId(Uuid::new_v4());
    let execution = FlowExecutionId(Uuid::new_v4());
    connection
        .execute(
            "UPDATE tickets SET current_stage = 2 WHERE id = ?1",
            (ticket.id.0.as_str(),),
        )
        .await
        .unwrap();
    let finished = serde_json::to_string(&EntryStatus::Finished {
        outcome: FinishedStage::Completed,
    })
    .unwrap();
    connection
        .execute(
            "UPDATE ticket_stages SET status = ?1 WHERE ticket_id = ?2 AND stage_number = 1",
            (finished, ticket.id.0.as_str()),
        )
        .await
        .unwrap();
    connection
        .execute(
            "UPDATE ticket_stages SET child_flow_id = ?1 WHERE ticket_id = ?2 AND stage_number = 2",
            (flow.to_string(), ticket.id.0.as_str()),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO ticket_stage_launches (ticket_id, stage_number, flow_id, execution_id) VALUES (?1, 2, ?2, ?3)",
            (ticket.id.0.as_str(), flow.to_string(), execution.to_string()),
        )
        .await
        .unwrap();
    let context = actor
        .read_publication_context(flow, execution)
        .await
        .unwrap();
    assert_eq!(context.publication_pin, Some(pin));
}
