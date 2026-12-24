use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::json;
use tokio::sync::{broadcast, mpsc};
use tokio::time::timeout;

use corv::{
    AnswerElicitationInput, AnswerPermissionInput, CancelElicitationInput, DiscussBroadcast, DiscussElicitationAnswer,
    DiscussMcpStatus, DiscussPermissionOption, DiscussSessionId, DiscussStreamEvent, ElicitationRequestId,
    PermissionRequestId,
};

use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};

use hades::{
    ticket::{
        CloseReason, SessionDriver, TicketDomain, TicketRequest, TicketRequestPayload, TicketResponse, TicketState,
    },
    utils::events::YachBroadcast,
    utils::session_enqueue::{EnqueueOutcome, EnqueueRefusal, SessionEligibility, SessionEnqueue},
};

use super::super::BridgeError;

use super::manager::DiscussBridge;
use super::queue::{PendingTurnQueue, Work};
use super::state::{SessionPhase, State};

#[test]
fn reconnect_resumes_an_interrupted_steer_but_never_replays_an_uncertain_send() {
    let mut state = State::default();
    let session = state.session(DiscussSessionId::new()).unwrap();
    session.phase = SessionPhase::Ready;
    session.turn_active = true;
    let mut queue = PendingTurnQueue::default();
    queue.enqueue("next".into(), vec![]);
    queue.steer(Some(1), session);
    assert!(matches!(queue.next_work(session, true), Some(Work::Cancel { .. })));
    let old = session.connection_generation;
    session.phase = SessionPhase::Failed;
    assert!(queue.next_work(session, false).is_none());
    queue.cancel_completed(old, Err(BridgeError::ServiceUnavailable));
    assert!(!queue.cancel_failed() && !queue.failed());
    session.connection_generation += 1;
    session.phase = SessionPhase::Ready;
    session.turn_active = false;
    assert!(matches!(queue.next_work(session, true), Some(Work::Send(_))));
    queue.mark_failed();
    session.connection_generation += 1;
    assert!(queue.next_work(session, true).is_none());
    assert!(queue.failed());
    queue.retry();
    assert!(matches!(queue.next_work(session, true), Some(Work::Send(_))));
}

/// Isolated streaming service for exercising the bridge without a provider.
struct RecordingDiscuss {
    turns: Mutex<Vec<corv::SendUserTurnInput>>,
    connection: Mutex<corv::SessionConnectionOutput>,
    reads: Mutex<Vec<DiscussSessionId>>,
    send_mode: Mutex<SendMode>,
}

#[derive(Clone, Copy)]
enum SendMode {
    Accept,
    LateAccept,
    Busy,
    AudioUnavailable,
    Timeout,
}

#[async_trait::async_trait]
impl corv::DiscussStreamingService for RecordingDiscuss {
    async fn import_custom_agent_from_url(
        &self,
        _: corv::ImportCustomAgentFromUrlInput,
    ) -> Result<corv::GetCustomAgentOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn import_custom_skill_from_url(
        &self,
        _: corv::ImportCustomSkillFromUrlInput,
    ) -> Result<corv::GetCustomSkillOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn create_custom_mcp(
        &self,
        _: corv::CreateCustomMcpInput,
    ) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn update_custom_mcp(
        &self,
        _: corv::UpdateCustomMcpInput,
    ) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn delete_custom_mcp(
        &self,
        _: corv::DeleteCustomMcpInput,
    ) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn assign_mcp(&self, _: corv::AssignMcpInput) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn unassign_mcp(&self, _: corv::UnassignMcpInput) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn send_user_turn(&self, input: corv::SendUserTurnInput) -> Result<corv::SuccessOutput, corv::DiscussError> {
        let discuss_session_id = input.discuss_session_id;
        self.turns.lock().unwrap().push(input);
        let mode = *self.send_mode.lock().unwrap();
        match mode {
            SendMode::Accept => Ok(corv::SuccessOutput {}),
            SendMode::LateAccept => {
                tokio::time::sleep(Duration::from_secs(22)).await;
                Ok(corv::SuccessOutput {})
            }
            SendMode::Busy => Err(corv::DiscussError::Validation {
                message: "user turn received while the prior turn is active".into(),
            }),
            SendMode::AudioUnavailable => Err(corv::DiscussError::AudioUnavailable { discuss_session_id }),
            SendMode::Timeout => std::future::pending().await,
        }
    }
    async fn get_session_connection(
        &self,
        input: corv::GetSessionConnectionInput,
    ) -> Result<corv::SessionConnectionOutput, corv::DiscussError> {
        self.reads.lock().unwrap().push(input.discuss_session_id);
        let record = self.connection.lock().unwrap();
        Ok(corv::SessionConnectionOutput {
            revision: record.revision,
            worker_ready: record.worker_ready,
            audio_input: record.audio_input,
        })
    }
    async fn answer_permission(
        &self,
        _: corv::AnswerPermissionInput,
    ) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn answer_elicitation(
        &self,
        _: corv::AnswerElicitationInput,
    ) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn cancel_elicitation(
        &self,
        _: corv::CancelElicitationInput,
    ) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn cancel_turn(&self, _: corv::CancelTurnInput) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn cancel_session(&self, _: corv::CancelSessionInput) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn change_session_working_dir(
        &self,
        _: corv::ChangeSessionWorkingDirInput,
    ) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn ensure_attached_session(
        &self,
        _: corv::EnsureAttachedSessionInput,
    ) -> Result<corv::AttachedSessionEnsuredOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn export_session_history(
        &self,
        _: corv::ExportSessionHistoryInput,
    ) -> Result<corv::SessionHistoryOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn reserve_inspector(
        &self,
        _: corv::ReserveInspectorInput,
    ) -> Result<corv::ReserveInspectorOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn start_inspector(&self, _: corv::StartInspectorInput) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
    async fn dispose_inspector(
        &self,
        _: corv::DisposeInspectorInput,
    ) -> Result<corv::SuccessOutput, corv::DiscussError> {
        unreachable!()
    }
}

#[tokio::test]
async fn recording_service_supplies_the_set_connection() {
    let id = DiscussSessionId::new();
    let service = Arc::new(RecordingDiscuss {
        turns: Mutex::new(Vec::new()),
        connection: Mutex::new(corv::SessionConnectionOutput {
            revision: 7,
            worker_ready: true,
            audio_input: true,
        }),
        reads: Mutex::new(Vec::new()),
        send_mode: Mutex::new(SendMode::Accept),
    });
    let bridge = DiscussBridge::new(Some(service.clone()), None);
    bridge.session_opened(id).unwrap();
    tokio::task::yield_now().await;
    assert_eq!(*service.reads.lock().unwrap(), vec![id]);
    assert_eq!(bridge.connection_record(id).unwrap().1.revision, 7);
}

// Revision/terminal/resync rules, stale seeds, redaction, solo batching and metadata-only
// outcomes also have focused coverage in state.rs and queue.rs.
fn recording_bridge(
    id: DiscussSessionId,
    mode: SendMode,
) -> (DiscussBridge, Arc<RecordingDiscuss>, tokio::task::JoinHandle<()>) {
    let service = Arc::new(RecordingDiscuss {
        turns: Mutex::new(Vec::new()),
        connection: Mutex::new(corv::SessionConnectionOutput {
            revision: 1,
            worker_ready: true,
            audio_input: true,
        }),
        reads: Mutex::new(Vec::new()),
        send_mode: Mutex::new(mode),
    });
    let (sender, mut bus) = MockBus::new(8);
    let responder = tokio::spawn(async move {
        loop {
            let request = bus
                .expect_request::<TicketDomain, TicketRequest>(Duration::from_secs(60))
                .await;
            let response = match request.payload {
                TicketRequestPayload::ReadSessionTicketState { session_id } => {
                    assert_eq!(session_id, id);
                    TicketResponse::SessionTicketStateRead { state: None }
                }
                TicketRequestPayload::GetSessionDriver { session_id } => {
                    assert_eq!(session_id, id);
                    TicketResponse::SessionDriverFound {
                        driver: SessionDriver::Yach,
                    }
                }
                _ => panic!("unexpected ticket request"),
            };
            let _ = request.reply_to.send(Ok(response));
        }
    });
    let bus = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let bridge = DiscussBridge::new(Some(service.clone()), Some(bus));
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    let generation = bridge
        .session_snapshot(id)
        .unwrap()
        .unwrap()
        .connection_generation;
    assert!(bridge.apply_connection_snapshot(
        id,
        generation,
        super::ConnectionRecord {
            revision: 1,
            worker_ready: true,
            audio_input: true,
        },
    ));
    (bridge, service, responder)
}

fn voice() -> super::VoiceAttachment {
    super::VoiceAttachment {
        mime_type: "audio/wav".into(),
        data: "AQID".into(),
    }
}

async fn deliver_next(bridge: &DiscussBridge, id: DiscussSessionId) {
    let session = bridge.session_snapshot(id).unwrap().unwrap();
    let admitted = bridge
        .turn_admitted(id, Some(session.connection_generation))
        .unwrap();
    let work = bridge.with_turn_queue(id, |queue| queue.next_work(&session, admitted));
    let Some(super::queue::Work::Send(send)) = work else {
        panic!("expected a send")
    };
    send.deliver(bridge, id).await;
}

async fn finished(events: &mut broadcast::Receiver<(DiscussSessionId, super::QueueEvent)>) -> super::QueueOutcome {
    loop {
        let (_, event) = timeout(Duration::from_secs(20), events.recv())
            .await
            .unwrap()
            .unwrap();
        if let super::QueueEvent::Finished { outcome, .. } = event {
            return outcome;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn late_text_acceptance_clears_the_claim_without_resending() {
    let id = DiscussSessionId::new();
    let (bridge, service, responder) = recording_bridge(id, SendMode::LateAccept);
    let mut events = bridge.subscribe_queue();
    bridge.enqueue_turn(id, "carry on".into(), vec![]);
    deliver_next(&bridge, id).await;
    assert!(matches!(
        finished(&mut events).await,
        super::QueueOutcome::Accepted { .. }
    ));
    assert!(bridge.read_turn_queue(id, |queue| queue.is_empty() && !queue.failed()));
    assert_eq!(service.turns.lock().unwrap().len(), 1);
    responder.abort();
}

#[tokio::test]
async fn voice_is_sent_alone_between_drafts_and_retained_without_audio_data() {
    let id = DiscussSessionId::new();
    let (bridge, service, responder) = recording_bridge(id, SendMode::Accept);
    bridge.enqueue_turn(id, "before".into(), vec![]);
    assert!(bridge.enqueue_voice(id, None, voice()).await.unwrap());
    bridge.enqueue_turn(id, "after".into(), vec![]);
    let mut events = bridge.subscribe_queue();
    for _ in 0..3 {
        deliver_next(&bridge, id).await;
        let _ = finished(&mut events).await;
        bridge
            .update(|state| {
                state.broadcast(DiscussBroadcast::SessionActivity {
                    discuss_session_id: id,
                    active: false,
                })
            })
            .unwrap();
    }
    let turns = service.turns.lock().unwrap();
    assert_eq!(turns.len(), 3);
    assert_eq!(turns[0].text, "before");
    assert!(turns[0].audio.is_empty());
    assert_eq!(turns[1].text, "");
    assert_eq!(turns[1].audio.len(), 1);
    assert_eq!(turns[1].audio[0].mime_type, "audio/wav");
    assert_eq!(turns[1].audio[0].data, "AQID");
    assert_eq!(turns[2].text, "after");
    assert!(turns[2].audio.is_empty());
    drop(turns);
    assert_eq!(bridge.capture_call_count(), 0);
    let session = bridge.session_snapshot(id).unwrap().unwrap();
    let audio = session
        .events
        .iter()
        .find_map(|event| match event.as_ref() {
            DiscussStreamEvent::AgentMessage {
                payload:
                    corv::AcpAgentMessagePayload::Dispatch {
                        dispatch: corv::AcpDispatchPayload::Notification { params, .. },
                        ..
                    },
                ..
            } if params["update"]["content"]["type"] == "audio" => Some(&params["update"]["content"]),
            _ => None,
        })
        .unwrap();
    assert_eq!(audio["data"], "");
    responder.abort();
}

#[tokio::test]
async fn held_voice_is_not_dispatched_and_busy_rejection_defers() {
    let id = DiscussSessionId::new();
    let (bridge, service, responder) = recording_bridge(id, SendMode::Busy);
    assert!(bridge.enqueue_voice(id, None, voice()).await.unwrap());
    bridge.hold_agent_admission(id).unwrap();
    let session = bridge.session_snapshot(id).unwrap().unwrap();
    let admitted = bridge
        .turn_admitted(id, Some(session.connection_generation))
        .unwrap();
    assert!(
        bridge
            .with_turn_queue(id, |queue| queue.next_work(&session, admitted))
            .is_none()
    );
    assert!(service.turns.lock().unwrap().is_empty());
    bridge
        .set_agent_admission(id, Some(session.connection_generation))
        .unwrap();
    let mut events = bridge.subscribe_queue();
    deliver_next(&bridge, id).await;
    assert!(matches!(finished(&mut events).await, super::QueueOutcome::Deferred));
    assert_eq!(service.turns.lock().unwrap().len(), 1);
    assert!(bridge.read_turn_queue(id, |queue| !queue.is_empty() && !queue.failed()));
    responder.abort();
}

#[tokio::test]
async fn refused_and_timed_out_voice_are_removed_with_metadata_only_outcomes() {
    for (mode, expected) in [
        (SendMode::AudioUnavailable, super::VoiceFailure::Unsupported),
        (SendMode::Timeout, super::VoiceFailure::TimedOut),
    ] {
        let id = DiscussSessionId::new();
        let (bridge, service, responder) = recording_bridge(id, mode);
        assert!(bridge.enqueue_voice(id, None, voice()).await.unwrap());
        let mut events = bridge.subscribe_queue();
        deliver_next(&bridge, id).await;
        assert!(
            matches!(finished(&mut events).await, super::QueueOutcome::Voice(super::VoiceOutcome::Failed { reason, .. }) if reason == expected)
        );
        assert!(bridge.read_turn_queue(id, |queue| queue.is_empty() && !queue.failed()));
        assert_eq!(service.turns.lock().unwrap().len(), 1);
        responder.abort();
    }
}

#[tokio::test]
async fn server_start_seeds_each_nonterminal_session_and_matches_live_fact() {
    let id = DiscussSessionId::new();
    let terminal = DiscussSessionId::new();
    let service = Arc::new(RecordingDiscuss {
        turns: Mutex::new(Vec::new()),
        connection: Mutex::new(corv::SessionConnectionOutput {
            revision: 1,
            worker_ready: true,
            audio_input: true,
        }),
        reads: Mutex::new(Vec::new()),
        send_mode: Mutex::new(SendMode::Accept),
    });
    let bridge = DiscussBridge::new(Some(service.clone()), None);
    bridge
        .update(|state| {
            state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id });
            state.broadcast(DiscussBroadcast::SessionReady {
                discuss_session_id: terminal,
            });
            state.close(terminal, false);
            state.broadcast(DiscussBroadcast::SessionConnection {
                discuss_session_id: id,
                revision: 1,
                worker_ready: true,
                audio_input: true,
            });
        })
        .unwrap();
    let (_stream_tx, stream_rx) = mpsc::channel(4);
    let (broadcast_tx, broadcast_rx) = broadcast::channel(4);
    let worker = tokio::spawn({
        let bridge = bridge.clone();
        async move { bridge.start_discuss_bridge(stream_rx, broadcast_rx).await }
    });
    broadcast_tx
        .send(YachBroadcast::Discuss(DiscussBroadcast::ServerStarted))
        .unwrap();
    timeout(Duration::from_secs(1), async {
        while bridge.connection_record(id).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(*service.reads.lock().unwrap(), vec![id]);
    let (_, record) = bridge.connection_record(id).unwrap();
    assert_eq!(
        record,
        super::ConnectionRecord {
            revision: 1,
            worker_ready: true,
            audio_input: true
        }
    );
    worker.abort();
}

#[tokio::test]
async fn reconnect_ensuring_an_existing_sonya_worker_reads_its_connection() {
    use hades::project::{ProjectDomain, ProjectRequest, ProjectResponse, SonyaScope, SonyaScopeSession};

    let id = DiscussSessionId::new();
    let service = Arc::new(RecordingDiscuss {
        turns: Mutex::new(Vec::new()),
        connection: Mutex::new(corv::SessionConnectionOutput {
            revision: 4,
            worker_ready: true,
            audio_input: true,
        }),
        reads: Mutex::new(Vec::new()),
        send_mode: Mutex::new(SendMode::Accept),
    });
    let (sender, mut bus) = MockBus::new(8);
    let responder = tokio::spawn(async move {
        let request = bus
            .expect_request::<TicketDomain, TicketRequest>(Duration::from_secs(2))
            .await;
        request
            .reply_to
            .send(Ok(TicketResponse::SessionTicketStateRead { state: None }))
            .unwrap();
        let request = bus
            .expect_request::<ProjectDomain, ProjectRequest>(Duration::from_secs(2))
            .await;
        request
            .reply_to
            .send(Ok(ProjectResponse::SonyaScopeForSessionFound {
                scope: Some(SonyaScope::Application),
            }))
            .unwrap();
        let request = bus
            .expect_request::<ProjectDomain, ProjectRequest>(Duration::from_secs(2))
            .await;
        request
            .reply_to
            .send(Ok(ProjectResponse::SonyaScopeSessionsListed {
                sessions: vec![SonyaScopeSession {
                    scope: SonyaScope::Application,
                    provider: "provider".into(),
                    session_id: id,
                }],
            }))
            .unwrap();
        let request = bus
            .expect_request::<ProjectDomain, ProjectRequest>(Duration::from_secs(2))
            .await;
        request
            .reply_to
            .send(Ok(ProjectResponse::SonyaScopeSessionEnsured {
                session_id: id,
                provider: "provider".into(),
                deferred: false,
            }))
            .unwrap();
    });
    let bus = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let bridge = DiscussBridge::new(Some(service.clone()), Some(bus.clone()));
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    let saved = corv::DiscussSessionInfo {
        launch_limitations: vec![],
        active_turn: false,
        is_task_session: false,
        team_leader_id: None,
        discuss_session_id: id,
        session_name: "Sonya".into(),
        agent_name: "provider".into(),
        acp_session_id: Some("existing".into()),
        display_title: None,
        last_user_prompt: None,
        latest_todo_snapshot_json: None,
        latest_config_options_json: None,
        available_commands_json: None,
        first_prompt_at: None,
        last_interaction_at: None,
    };
    let (_, error) = bridge.reconnect_saved_session(&bus, id, &saved).await;
    assert!(error.is_none());
    timeout(Duration::from_secs(1), async {
        while bridge.connection_record(id).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(*service.reads.lock().unwrap(), vec![id]);
    assert_eq!(bridge.connection_record(id).unwrap().1.revision, 4);
    responder.await.unwrap();
}

fn enqueue_queries(id: DiscussSessionId, state: Option<TicketState>, driver: SessionDriver) -> BusRpcContext {
    let (sender, mut bus) = MockBus::new(2);
    tokio::spawn(async move {
        let request = bus
            .expect_request::<TicketDomain, TicketRequest>(Duration::from_secs(1))
            .await;
        assert!(
            matches!(request.payload, TicketRequestPayload::ReadSessionTicketState { session_id } if session_id == id)
        );
        let _ = request
            .reply_to
            .send(Ok(TicketResponse::SessionTicketStateRead { state: state.clone() }));
        if state.is_none_or(|state| state == TicketState::Active) {
            let request = bus
                .expect_request::<TicketDomain, TicketRequest>(Duration::from_secs(1))
                .await;
            assert!(
                matches!(request.payload, TicketRequestPayload::GetSessionDriver { session_id } if session_id == id)
            );
            let _ = request
                .reply_to
                .send(Ok(TicketResponse::SessionDriverFound { driver }));
        }
    });
    BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()))
}

#[tokio::test]
async fn recipient_enqueue_is_bound_and_busy_remains_eligible() {
    let id = DiscussSessionId::new();
    let other = DiscussSessionId::new();
    let bridge = DiscussBridge::new(
        None,
        Some(enqueue_queries(id, Some(TicketState::Active), SessionDriver::Yach)),
    );
    bridge
        .update(|state| {
            state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id });
            state.broadcast(DiscussBroadcast::SessionActivity {
                discuss_session_id: id,
                active: true,
            });
        })
        .unwrap();
    let mut events = bridge.subscribe_queue();
    assert_eq!(
        bridge.eligibility(id),
        SessionEligibility {
            ready: true,
            admitted: true,
            busy: true
        }
    );
    assert!(bridge.read_turn_queue(id, |queue| queue.is_empty()));
    assert_eq!(bridge.enqueue(id, "hello".into()).await, EnqueueOutcome::Queued);
    assert!(matches!(events.try_recv(), Ok((session, super::QueueEvent::Changed)) if session == id));
    assert_eq!(
        bridge.read_turn_queue(id, |queue| queue.pending_rows()),
        vec![(1, "hello".into(), false)]
    );
    assert!(bridge.read_turn_queue(other, |queue| queue.is_empty()));
}

#[tokio::test]
async fn recipient_enqueue_refuses_unready_inspector_and_harness() {
    for (inspector, ready, driver, expected) in [
        (false, false, SessionDriver::Yach, EnqueueRefusal::NotReady),
        (true, true, SessionDriver::Yach, EnqueueRefusal::NotAdmitted),
        (false, true, SessionDriver::Harness, EnqueueRefusal::HarnessDriven),
    ] {
        let id = DiscussSessionId::new();
        let bridge = DiscussBridge::new(None, Some(enqueue_queries(id, None, driver)));
        bridge
            .update(|state| {
                if inspector {
                    state.register_inspector(id);
                }
                if ready {
                    state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id });
                }
            })
            .unwrap();
        if inspector {
            assert!(!bridge.eligibility(id).admitted);
        }
        let mut events = bridge.subscribe_queue();
        assert_eq!(
            bridge.enqueue(id, "hello".into()).await,
            EnqueueOutcome::Refused(expected)
        );
        assert!(events.try_recv().is_err());
        assert!(bridge.read_turn_queue(id, |queue| queue.is_empty()));
    }
}

#[tokio::test]
async fn recipient_enqueue_refuses_inactive_ticket() {
    let id = DiscussSessionId::new();
    let closed = TicketState::Closed {
        reason: CloseReason::Cancelled,
    };
    let bridge = DiscussBridge::new(None, Some(enqueue_queries(id, Some(closed), SessionDriver::Yach)));
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    let mut events = bridge.subscribe_queue();
    assert_eq!(
        bridge.enqueue(id, "hello".into()).await,
        EnqueueOutcome::Refused(EnqueueRefusal::TicketInactive)
    );
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn recipient_enqueue_checks_the_current_generation() {
    let id = DiscussSessionId::new();
    let bridge = DiscussBridge::new(None, Some(enqueue_queries(id, None, SessionDriver::Yach)));
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    bridge.set_agent_admission(id, Some(0)).unwrap();
    assert!(bridge.eligibility(id).eligible());
    bridge.update(|state| state.close(id, false)).unwrap();
    assert!(bridge.prepare_reconnect(id).unwrap());
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    assert!(!bridge.eligibility(id).admitted);
    bridge.set_agent_admission(id, Some(1)).unwrap();
    assert!(bridge.eligibility(id).eligible());
    assert_eq!(
        bridge.enqueue(id, "new connection".into()).await,
        EnqueueOutcome::Queued
    );
}

#[tokio::test]
async fn recipient_stream_watch_does_not_tick_for_content_chunks() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    let eligibility = bridge.subscribe_recipient_eligibility();
    let mut changed = bridge.subscribe_changes();
    let (stream_tx, stream_rx) = mpsc::channel(128);
    let (_broadcast_tx, broadcast_rx) = broadcast::channel(8);
    let worker = tokio::spawn({
        let bridge = bridge.clone();
        async move { bridge.start_discuss_bridge(stream_rx, broadcast_rx).await }
    });
    for _ in 0..64 {
        stream_tx
            .send(DiscussStreamEvent::AgentMessage {
                discuss_session_id: id,
                acp_session_id: "provider-session".into(),
                turn_usage: None,
                turn_author: None,
                payload: corv::AcpAgentMessagePayload::Dispatch {
                    session_id: "provider-session".into(),
                    dispatch: corv::AcpDispatchPayload::Notification {
                        method: "session/update".into(),
                        params: json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "x"}}}),
                    },
                },
            })
            .await
            .unwrap();
    }
    loop {
        if bridge
            .read_session(id, |session| session.events.len())
            .unwrap()
            == Some(64)
        {
            break;
        }
        timeout(Duration::from_secs(1), changed.changed())
            .await
            .unwrap()
            .unwrap();
    }
    assert!(!eligibility.has_changed().unwrap());
    worker.abort();
}

#[tokio::test]
async fn recipient_ready_queue_uses_existing_drain_and_busy_waits_for_idle() {
    use super::{QueueEvent, QueueOutcome};

    for busy in [false, true] {
        let id = DiscussSessionId::new();
        let bridge = DiscussBridge::new(None, Some(enqueue_queries(id, None, SessionDriver::Yach)));
        bridge
            .update(|state| {
                state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id });
                state.broadcast(DiscussBroadcast::SessionActivity {
                    discuss_session_id: id,
                    active: busy,
                });
            })
            .unwrap();
        let (_stream_tx, stream_rx) = mpsc::channel(8);
        let (broadcast_tx, broadcast_rx) = broadcast::channel(8);
        let mut events = bridge.subscribe_queue();
        assert_eq!(bridge.enqueue(id, "queued".into()).await, EnqueueOutcome::Queued);
        assert!(matches!(events.recv().await.unwrap(), (_, QueueEvent::Changed)));
        let worker = tokio::spawn({
            let bridge = bridge.clone();
            async move { bridge.start_discuss_bridge(stream_rx, broadcast_rx).await }
        });
        if busy {
            assert!(
                timeout(Duration::from_millis(30), events.recv())
                    .await
                    .is_err()
            );
            broadcast_tx
                .send(YachBroadcast::Discuss(DiscussBroadcast::SessionActivity {
                    discuss_session_id: id,
                    active: false,
                }))
                .unwrap();
        }
        assert!(
            matches!(timeout(Duration::from_secs(1), events.recv()).await.unwrap().unwrap(), (session, QueueEvent::Started { .. }) if session == id)
        );
        assert!(
            matches!(timeout(Duration::from_secs(1), events.recv()).await.unwrap().unwrap(), (session, QueueEvent::Finished { outcome: QueueOutcome::Failed { count: 1, .. }, .. }) if session == id)
        );
        assert!(bridge.read_turn_queue(id, |queue| queue.failed()));
        worker.abort();
    }
}

#[tokio::test]
async fn recipient_rechecks_state_after_awaited_prechecks() {
    use super::QueueEvent;
    for reconnect in [false, true] {
        let id = DiscussSessionId::new();
        let (sender, mut bus) = MockBus::new(2);
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let ticket = bus
                .expect_request::<TicketDomain, TicketRequest>(Duration::from_secs(1))
                .await;
            let _ = ticket
                .reply_to
                .send(Ok(TicketResponse::SessionTicketStateRead { state: None }));
            let driver = bus
                .expect_request::<TicketDomain, TicketRequest>(Duration::from_secs(1))
                .await;
            let _ = arrived_tx.send(());
            let _ = release_rx.await;
            let _ = driver.reply_to.send(Ok(TicketResponse::SessionDriverFound {
                driver: SessionDriver::Yach,
            }));
        });
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".into()));
        let bridge = DiscussBridge::new(None, Some(context));
        bridge
            .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
            .unwrap();
        assert!(bridge.eligibility(id).eligible());
        let mut events = bridge.subscribe_queue();
        let send = tokio::spawn({
            let bridge = bridge.clone();
            async move { bridge.enqueue(id, "original".into()).await }
        });
        arrived_rx.await.unwrap();
        bridge.update(|state| state.close(id, false)).unwrap();
        if reconnect {
            assert!(bridge.prepare_reconnect(id).unwrap());
            bridge
                .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
                .unwrap();
            bridge.set_agent_admission(id, Some(1)).unwrap();
        }
        release_tx.send(()).unwrap();
        let outcome = send.await.unwrap();
        if reconnect {
            assert_eq!(outcome, EnqueueOutcome::Queued);
            assert!(matches!(events.try_recv(), Ok((session, QueueEvent::Changed)) if session == id));
            assert_eq!(
                bridge.read_turn_queue(id, |queue| queue.pending_rows()),
                vec![(1, "original".into(), false)]
            );
        } else {
            assert_eq!(outcome, EnqueueOutcome::Refused(EnqueueRefusal::NotReady));
            assert!(events.try_recv().is_err());
        }
    }
}

#[tokio::test]
async fn recipient_rejects_stale_admission_during_locked_recheck() {
    let id = DiscussSessionId::new();
    let bridge = DiscussBridge::new(None, Some(enqueue_queries(id, None, SessionDriver::Yach)));
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    bridge.set_agent_admission(id, Some(0)).unwrap();
    bridge.update(|state| state.close(id, false)).unwrap();
    bridge.prepare_reconnect(id).unwrap();
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    assert_eq!(
        bridge.eligibility(id),
        SessionEligibility {
            ready: true,
            admitted: false,
            busy: false
        }
    );
    assert_eq!(
        bridge.enqueue(id, "stale".into()).await,
        EnqueueOutcome::Refused(EnqueueRefusal::NotAdmitted)
    );
}

#[test]
fn recipient_watch_tracks_finish_command_failure_and_eviction() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    let mut watch = bridge.subscribe_recipient_eligibility();
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    drop(watch.borrow_and_update());
    bridge
        .update(|state| {
            state.broadcast(DiscussBroadcast::SessionActivity {
                discuss_session_id: id,
                active: true,
            })
        })
        .unwrap();
    assert!(watch.has_changed().unwrap());
    drop(watch.borrow_and_update());
    bridge
        .update(|state| {
            state.broadcast(DiscussBroadcast::SessionActivity {
                discuss_session_id: id,
                active: false,
            })
        })
        .unwrap();
    assert!(watch.has_changed().unwrap());
    drop(watch.borrow_and_update());
    bridge
        .update(|state| state.command_failed(id, "failure".into()))
        .unwrap();
    assert!(watch.has_changed().unwrap());
    drop(watch.borrow_and_update());
    bridge
        .update(|state| state.command_failed(id, "failure".into()))
        .unwrap();
    assert!(!watch.has_changed().unwrap());
    for _ in 0..63 {
        bridge.prepare_reconnect(DiscussSessionId::new()).unwrap();
    }
    drop(watch.borrow_and_update());
    bridge.prepare_reconnect(DiscussSessionId::new()).unwrap();
    assert!(watch.has_changed().unwrap());
    assert!(bridge.session_snapshot(id).unwrap().is_none());
}

#[test]
fn recipient_watch_tracks_real_changes_and_ignores_noops() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    let mut watch = bridge.subscribe_recipient_eligibility();
    bridge.prepare_reconnect(id).unwrap();
    assert!(watch.has_changed().unwrap());
    drop(watch.borrow_and_update());
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    assert!(watch.has_changed().unwrap());
    drop(watch.borrow_and_update());
    bridge.set_agent_admission(id, None).unwrap();
    assert!(watch.has_changed().unwrap());
    drop(watch.borrow_and_update());
    bridge.set_agent_admission(id, None).unwrap();
    assert!(!watch.has_changed().unwrap());
    bridge.set_agent_admission(id, Some(0)).unwrap();
    assert!(watch.has_changed().unwrap());
    drop(watch.borrow_and_update());
    bridge
        .update(|state| {
            state.broadcast(DiscussBroadcast::SessionActivity {
                discuss_session_id: id,
                active: true,
            })
        })
        .unwrap();
    assert!(watch.has_changed().unwrap());
    drop(watch.borrow_and_update());
    bridge.update(|state| state.close(id, false)).unwrap();
    assert!(watch.has_changed().unwrap());
}

#[tokio::test]
async fn recipient_entry_stays_with_original_session_after_replacement() {
    let original = DiscussSessionId::new();
    let next = DiscussSessionId::new();
    let bridge = DiscussBridge::new(
        None,
        Some(enqueue_queries(
            original,
            Some(TicketState::Active),
            SessionDriver::Yach,
        )),
    );
    bridge
        .update(|state| {
            state.broadcast(DiscussBroadcast::SessionReady {
                discuss_session_id: original,
            })
        })
        .unwrap();
    assert_eq!(
        bridge.enqueue(original, "stage message".into()).await,
        EnqueueOutcome::Queued
    );
    bridge
        .update(|state| {
            state.close(original, false);
            state.broadcast(DiscussBroadcast::SessionReady {
                discuss_session_id: next,
            });
        })
        .unwrap();
    assert_eq!(
        bridge.read_turn_queue(original, |queue| queue.pending_rows()),
        vec![(1, "stage message".into(), false)]
    );
    assert!(bridge.read_turn_queue(next, |queue| queue.is_empty()));
}

#[test]
fn recipient_watch_tracks_server_disconnect_and_reconnect() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    let mut watch = bridge.subscribe_recipient_eligibility();
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    drop(watch.borrow_and_update());
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::ServerStopped))
        .unwrap();
    assert!(watch.has_changed().unwrap());
    assert!(!bridge.eligibility(id).ready);
    drop(watch.borrow_and_update());
    bridge.prepare_reconnect(id).unwrap();
    assert!(!watch.has_changed().unwrap());
    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();
    assert!(watch.has_changed().unwrap());
    assert!(bridge.eligibility(id).ready);
}

fn driver_query(id: DiscussSessionId, driver: Arc<Mutex<SessionDriver>>) -> BusRpcContext {
    let (sender, mut bus) = MockBus::new(1);
    tokio::spawn(async move {
        let request = bus
            .expect_request::<TicketDomain, TicketRequest>(Duration::from_secs(1))
            .await;
        assert!(matches!(request.payload, TicketRequestPayload::GetSessionDriver { session_id } if session_id == id));
        let driver = *driver.lock().unwrap();
        let _ = request
            .reply_to
            .send(Ok(TicketResponse::SessionDriverFound { driver }));
    });
    BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()))
}

fn ticket_state_query(id: DiscussSessionId, state: Option<TicketState>) -> BusRpcContext {
    let (sender, mut bus) = MockBus::new(1);
    tokio::spawn(async move {
        let request = bus
            .expect_request::<TicketDomain, TicketRequest>(Duration::from_secs(1))
            .await;
        assert!(
            matches!(request.payload, TicketRequestPayload::ReadSessionTicketState { session_id } if session_id == id)
        );
        let _ = request
            .reply_to
            .send(Ok(TicketResponse::SessionTicketStateRead { state }));
    });
    BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()))
}

#[tokio::test]
async fn ticket_session_guard_rejects_closed_and_cancelling_sessions() {
    let id = DiscussSessionId::new();
    let bridge = DiscussBridge::new(None, None);
    for state in [
        TicketState::Closed {
            reason: CloseReason::Cancelled,
        },
        TicketState::Cancelling {
            request_id: uuid::Uuid::new_v4(),
        },
    ] {
        let bus = ticket_state_query(id, Some(state));
        assert!(matches!(
            bridge.require_active_ticket_session(&bus, id).await,
            Err(BridgeError::Project(hades::project::ProjectError::TicketNotActive))
        ));
    }
}

#[tokio::test]
async fn ticket_session_guard_allows_active_and_untracked_sessions() {
    let id = DiscussSessionId::new();
    let bridge = DiscussBridge::new(None, None);
    for state in [Some(TicketState::Active), None] {
        let bus = ticket_state_query(id, state);
        assert!(bridge.require_active_ticket_session(&bus, id).await.is_ok());
    }
}

#[tokio::test]
async fn ticket_session_guard_rejects_unavailable_ticket_lookup() {
    let id = DiscussSessionId::new();
    let (sender, bus) = MockBus::new(1);
    drop(bus);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let bridge = DiscussBridge::new(None, None);
    assert!(
        bridge
            .require_active_ticket_session(&context, id)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn harness_driven_session_skips_sends_but_remains_readable() {
    let id = DiscussSessionId::new();
    let driver = Arc::new(Mutex::new(SessionDriver::Harness));
    let bridge = DiscussBridge::new(None, Some(driver_query(id, driver)));

    assert!(matches!(
        bridge.send_user_turn(id, "not dispatched".to_owned()).await,
        Err(BridgeError::HarnessDrivenSession)
    ));

    bridge
        .update(|state| {
            state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id });
            state.stream(permission(id, PermissionRequestId::new()));
        })
        .unwrap();
    let session = bridge.snapshot().unwrap().sessions.remove(0);
    assert_eq!(session.id, id);
    assert_eq!(session.phase, SessionPhase::Ready);
    assert_eq!(session.pending.len(), 1);
}

#[tokio::test]
async fn untracked_session_send_matches_bridge_without_readiness() {
    let id = DiscussSessionId::new();
    let driver = Arc::new(Mutex::new(SessionDriver::Yach));
    let bridge = DiscussBridge::new(None, Some(driver_query(id, driver)));
    let without_readiness = DiscussBridge::new(None, None);

    let result = bridge.send_user_turn(id, "hello".to_owned()).await;
    let baseline = without_readiness
        .send_user_turn(id, "hello".to_owned())
        .await;

    assert!(matches!(result, Err(BridgeError::ServiceUnavailable)));
    assert!(matches!(baseline, Err(BridgeError::ServiceUnavailable)));
}

#[tokio::test]
async fn taken_back_session_send_matches_bridge_without_readiness() {
    let id = DiscussSessionId::new();
    let driver = Arc::new(Mutex::new(SessionDriver::Harness));
    *driver.lock().unwrap() = SessionDriver::Yach;
    let bridge = DiscussBridge::new(None, Some(driver_query(id, driver)));
    let without_readiness = DiscussBridge::new(None, None);

    let result = bridge.send_user_turn(id, "hello".to_owned()).await;
    let baseline = without_readiness
        .send_user_turn(id, "hello".to_owned())
        .await;

    assert!(matches!(result, Err(BridgeError::ServiceUnavailable)));
    assert!(matches!(baseline, Err(BridgeError::ServiceUnavailable)));
}

fn permission(id: DiscussSessionId, request: PermissionRequestId) -> DiscussStreamEvent {
    serde_json::from_value(json!({
        "kind": "permissionRequested", "discuss_session_id": id, "acp_session_id": "provider-session",
        "permission_request_id": request,
        "payload": { "sessionId": "provider-session", "toolCall": { "toolCallId": "read-document" },
            "options": [{ "optionId": "allow", "name": "Allow once", "kind": "allow_once" }] }
    }))
    .unwrap()
}

fn elicitation(id: DiscussSessionId, request: ElicitationRequestId) -> DiscussStreamEvent {
    serde_json::from_value(json!({
        "kind": "elicitationRequested", "discuss_session_id": id, "acp_session_id": "provider-session",
        "elicitation_request_id": request,
        "payload": { "classification": { "kind": "urlDeferred" }, "message": "Confirm your choice", "rawFallback": true,
            "rawRequest": { "mode": "url", "sessionId": "provider-session", "message": "Confirm your choice",
                "elicitationId": "request", "url": "https://example.invalid/confirm" } }
    }))
    .unwrap()
}

fn message(id: DiscussSessionId) -> DiscussStreamEvent {
    serde_json::from_value(json!({
        "kind": "agentMessage", "discuss_session_id": id, "acp_session_id": "provider-session",
        "payload": { "kind": "stopReason", "sessionId": "provider-session", "stopReason": "end_turn" }
    }))
    .unwrap()
}

#[test]
fn routes_requests_by_application_session_not_provider_session() {
    let mut state = State::default();
    let first = DiscussSessionId::new();
    let second = DiscussSessionId::new();
    state.stream(permission(first, PermissionRequestId::new()));
    state.stream(permission(second, PermissionRequestId::new()));
    let snapshot = state.snapshot();
    assert_eq!(snapshot.sessions.len(), 2);
    assert_eq!(snapshot.sessions[0].id, first);
    assert_eq!(snapshot.sessions[1].id, second);
    assert_eq!(snapshot.sessions[0].pending.len(), 1);
    assert_eq!(snapshot.sessions[1].pending.len(), 1);
}

#[test]
fn reconnect_capacity_refusal_is_typed_and_preserves_pending_decisions() {
    let bridge = DiscussBridge::new(None, None);
    let ids: Vec<_> = (0..64).map(|_| DiscussSessionId::new()).collect();
    for id in &ids {
        bridge
            .update(|state| {
                state.stream(permission(*id, PermissionRequestId::new()));
            })
            .unwrap();
    }
    let refused_id = DiscussSessionId::new();
    let before = bridge.snapshot().unwrap();

    assert!(matches!(
        bridge.prepare_reconnect(refused_id),
        Err(BridgeError::SessionCapacity)
    ));
    let after = bridge.snapshot().unwrap();
    assert_eq!(after.sessions.len(), before.sessions.len());
    assert!(
        after
            .sessions
            .iter()
            .all(|session| session.pending.len() == 1)
    );
    assert!(
        !after
            .sessions
            .iter()
            .any(|session| session.id == refused_id)
    );
}

#[test]
fn reconnect_reuses_active_and_loading_sessions_without_resetting_them() {
    let bridge = DiscussBridge::new(None, None);
    let active_id = DiscussSessionId::new();
    let loading_id = DiscussSessionId::new();
    bridge
        .update(|state| {
            state.stream(permission(active_id, PermissionRequestId::new()));
        })
        .unwrap();
    assert_eq!(bridge.snapshot().unwrap().sessions[0].phase, SessionPhase::Ready);
    assert!(bridge.prepare_reconnect(loading_id).unwrap());
    let before = bridge.snapshot().unwrap();
    let before_active = before
        .sessions
        .iter()
        .find(|session| session.id == active_id)
        .unwrap();
    let before_loading = before
        .sessions
        .iter()
        .find(|session| session.id == loading_id)
        .unwrap();
    assert_eq!(before_loading.phase, SessionPhase::Starting);

    assert!(!bridge.prepare_reconnect(active_id).unwrap());
    assert!(!bridge.prepare_reconnect(loading_id).unwrap());
    let after = bridge.snapshot().unwrap();
    let active = after
        .sessions
        .iter()
        .find(|session| session.id == active_id)
        .unwrap();
    assert_eq!(active.phase, before_active.phase);
    assert_eq!(active.events.len(), before_active.events.len());
    assert_eq!(active.pending.len(), before_active.pending.len());
    assert_eq!(active.connection_generation, before_active.connection_generation);
    let loading = after
        .sessions
        .iter()
        .find(|session| session.id == loading_id)
        .unwrap();
    assert_eq!(loading.phase, before_loading.phase);
    assert_eq!(loading.events.len(), before_loading.events.len());
    assert_eq!(loading.pending.len(), before_loading.pending.len());
    assert_eq!(loading.connection_generation, before_loading.connection_generation);
}

#[test]
fn snapshot_readiness_distinguishes_ready_from_starting() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();

    assert!(bridge.prepare_reconnect(id).unwrap());
    assert!(!bridge.snapshot().unwrap().sessions[0].is_ready());

    bridge
        .update(|state| state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id }))
        .unwrap();

    assert!(bridge.snapshot().unwrap().sessions[0].is_ready());
}

#[test]
fn pending_decisions_survive_bounded_history_eviction() {
    let mut state = State::default();
    let id = DiscussSessionId::new();
    let request = PermissionRequestId::new();
    state.stream(permission(id, request));
    for _ in 0..300 {
        state.stream(message(id));
    }
    let session = state.snapshot().sessions.remove(0);
    assert_eq!(session.events.len(), 10);
    assert_eq!(session.truncated_events, 291);
    assert_eq!(session.pending.len(), 1);
    assert!(
        matches!(session.pending[0].as_ref(), DiscussStreamEvent::PermissionRequested { permission_request_id, .. } if *permission_request_id == request)
    );
}

#[test]
fn acknowledged_decisions_remove_only_their_own_pending_request() {
    let mut state = State::default();
    let id = DiscussSessionId::new();
    let permission_id = PermissionRequestId::new();
    let elicitation_id = ElicitationRequestId::new();
    state.stream(permission(id, permission_id));
    state.stream(elicitation(id, elicitation_id));
    state.permission_answered(DiscussSessionId::new(), permission_id);
    state.elicitation_answered(id, ElicitationRequestId::new());
    assert_eq!(state.snapshot().sessions[0].pending.len(), 2);
    state.permission_answered(id, permission_id);
    assert_eq!(state.snapshot().sessions[0].pending.len(), 1);
    assert!(matches!(
        state.snapshot().sessions[0].pending[0].as_ref(),
        DiscussStreamEvent::ElicitationRequested { .. }
    ));
    state.elicitation_answered(id, elicitation_id);
    assert!(state.snapshot().sessions[0].pending.is_empty());
}

#[test]
fn cancellation_prevents_late_streams_and_readiness_from_resurrecting_session() {
    let mut state = State::default();
    let id = DiscussSessionId::new();
    state.stream(permission(id, PermissionRequestId::new()));
    state.close(id, false);
    state.stream(message(id));
    state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id });
    let session = state.snapshot().sessions.remove(0);
    assert_eq!(session.phase, SessionPhase::Cancelled);
    assert!(session.pending.is_empty());
    assert_eq!(session.events.len(), 1);
}

#[test]
fn dismissing_live_session_cannot_hide_unanswered_decisions() {
    let mut state = State::default();
    let id = DiscussSessionId::new();
    state.stream(permission(id, PermissionRequestId::new()));
    state.dismiss(id);
    assert_eq!(state.snapshot().sessions[0].phase, SessionPhase::Ready);
    assert_eq!(state.snapshot().sessions[0].pending.len(), 1);
    state.close(id, false);
    state.dismiss(id);
    assert_eq!(state.snapshot().sessions[0].phase, SessionPhase::Disposed);
}

#[test]
fn pending_overflow_requests_cancellation_instead_of_silently_losing_decision() {
    let mut state = State::default();
    let id = DiscussSessionId::new();
    for _ in 0..64 {
        assert_eq!(state.stream(permission(id, PermissionRequestId::new())), None);
    }
    assert_eq!(state.stream(permission(id, PermissionRequestId::new())), Some(id));
    assert_eq!(state.snapshot().sessions[0].pending.len(), 64);
    assert!(state.snapshot().sessions[0].warning.is_some());
}

#[test]
fn status_and_pending_requests_are_available_before_any_view_attaches() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    bridge
        .update(|state| {
            state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id });
            state.stream(permission(id, PermissionRequestId::new()));
        })
        .unwrap();
    let subscriber = bridge.changed.subscribe();
    drop(subscriber);
    assert_eq!(bridge.snapshot().unwrap().sessions[0].pending.len(), 1);
    assert_eq!(bridge.snapshot().unwrap().sessions[0].phase, SessionPhase::Ready);
}

#[tokio::test]
async fn command_failure_keeps_pending_permission_and_exposes_typed_error() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    let request = PermissionRequestId::new();
    bridge
        .update(|state| {
            state.stream(permission(id, request));
        })
        .unwrap();
    let result = bridge
        .answer_permission(AnswerPermissionInput {
            discuss_session_id: id,
            permission_request_id: request,
            option: DiscussPermissionOption::Select {
                option_id: "allow".to_owned(),
            },
        })
        .await;
    assert!(matches!(result, Err(BridgeError::ServiceUnavailable)));
    let snapshot = bridge.snapshot().unwrap();
    assert_eq!(snapshot.sessions[0].pending.len(), 1);
    assert!(snapshot.sessions[0].command_error.is_some());
}

#[tokio::test]
async fn inspector_start_success_returns_reserved_binding_and_marks_viewer() {
    let bridge = DiscussBridge::new(None, None);
    let parent = DiscussSessionId::new();
    let viewer = DiscussSessionId::new();
    bridge
        .update(|state| {
            state.stream(message(parent));
        })
        .unwrap();
    let start_flag = Arc::new(AtomicBool::new(false));
    let called = Arc::clone(&start_flag);

    let result = bridge
        .start_reserved_inspector(
            parent,
            viewer,
            "reserved-binding",
            move |_| {
                called.store(true, Ordering::SeqCst);
                std::future::ready(Ok(()))
            },
            |_| std::future::ready(Ok(())),
        )
        .await;

    assert!(matches!(result, Ok(binding) if binding == "reserved-binding"));
    assert!(start_flag.load(Ordering::SeqCst));
    let snapshot = bridge.snapshot().unwrap();
    assert!(
        snapshot
            .sessions
            .iter()
            .find(|session| session.id == viewer)
            .unwrap()
            .is_inspector
    );
}

#[tokio::test]
async fn inspector_start_failure_disposes_the_reserved_viewer_and_preserves_typed_error() {
    let bridge = DiscussBridge::new(None, None);
    let parent = DiscussSessionId::new();
    let viewer = DiscussSessionId::new();
    bridge
        .update(|state| {
            state.stream(message(parent));
        })
        .unwrap();
    let steps = Rc::new(RefCell::new(Vec::new()));
    let start_steps = Rc::clone(&steps);
    let dispose_steps = Rc::clone(&steps);
    let cleanup = bridge.clone();

    let result = bridge
        .start_reserved_inspector(
            parent,
            viewer,
            "reserved-binding",
            move |_| {
                start_steps.borrow_mut().push("start");
                std::future::ready(Err(BridgeError::ServiceUnavailable))
            },
            move |id| {
                dispose_steps.borrow_mut().push("dispose");
                std::future::ready(cleanup.update(|state| state.close(id, true)))
            },
        )
        .await;

    assert!(matches!(result, Err(BridgeError::ServiceUnavailable)));
    assert_eq!(steps.borrow().as_slice(), &["start", "dispose"]);
    let snapshot = bridge.snapshot().unwrap();
    assert_eq!(
        snapshot
            .sessions
            .iter()
            .find(|session| session.id == viewer)
            .unwrap()
            .phase,
        SessionPhase::Disposed
    );
    assert!(
        snapshot
            .sessions
            .iter()
            .find(|session| session.id == parent)
            .unwrap()
            .command_error
            .is_some()
    );
}

#[tokio::test]
async fn inspector_capacity_rejection_disposes_binding_without_starting_viewer() {
    let bridge = DiscussBridge::new(None, None);
    bridge
        .update(|state| {
            for _ in 0..64 {
                state.stream(permission(DiscussSessionId::new(), PermissionRequestId::new()));
            }
        })
        .unwrap();
    let viewer = DiscussSessionId::new();
    let disposed = Arc::new(AtomicBool::new(false));
    let started = Arc::new(AtomicBool::new(false));
    let start_flag = Arc::clone(&started);
    let dispose_flag = Arc::clone(&disposed);

    let result = bridge
        .start_reserved_inspector(
            DiscussSessionId::new(),
            viewer,
            "reserved-binding",
            move |_| {
                start_flag.store(true, Ordering::SeqCst);
                std::future::ready(Ok(()))
            },
            move |_| {
                dispose_flag.store(true, Ordering::SeqCst);
                std::future::ready(Ok(()))
            },
        )
        .await;

    assert!(matches!(result, Err(BridgeError::SessionCapacity)));
    assert!(disposed.load(Ordering::SeqCst));
    assert!(!started.load(Ordering::SeqCst));
    assert!(
        !bridge
            .snapshot()
            .unwrap()
            .sessions
            .iter()
            .any(|session| session.id == viewer)
    );
}

#[tokio::test]
async fn inspector_reservation_failure_is_typed_and_does_not_create_a_viewer() {
    let bridge = DiscussBridge::new(None, None);
    let result = bridge
        .open_inspector(DiscussSessionId::new(), "provider-child".to_owned())
        .await;

    assert!(matches!(result, Err(BridgeError::ServiceUnavailable)));
    assert!(bridge.snapshot().unwrap().sessions.is_empty());
}

#[tokio::test]
async fn inspector_disposal_failure_does_not_cancel_parent() {
    let bridge = DiscussBridge::new(None, None);
    let parent = DiscussSessionId::new();
    let viewer = DiscussSessionId::new();
    bridge
        .update(|state| {
            state.stream(message(parent));
            state.register_inspector(viewer);
            state.stream(message(viewer));
        })
        .unwrap();

    let result = bridge.dispose_inspector(viewer).await;

    assert!(matches!(result, Err(BridgeError::ServiceUnavailable)));
    let snapshot = bridge.snapshot().unwrap();
    assert_eq!(
        snapshot
            .sessions
            .iter()
            .find(|session| session.id == parent)
            .unwrap()
            .phase,
        SessionPhase::Ready
    );
    assert_eq!(
        snapshot
            .sessions
            .iter()
            .find(|session| session.id == viewer)
            .unwrap()
            .phase,
        SessionPhase::Ready
    );
}

#[test]
fn dismiss_only_closes_terminal_target_and_preserves_active_sessions() {
    let bridge = DiscussBridge::new(None, None);
    let terminal = DiscussSessionId::new();
    let active = DiscussSessionId::new();
    bridge
        .update(|state| {
            state.stream(permission(terminal, PermissionRequestId::new()));
            state.close(terminal, false);
            state.stream(permission(active, PermissionRequestId::new()));
        })
        .unwrap();

    bridge.dismiss(terminal).unwrap();

    let snapshot = bridge.snapshot().unwrap();
    let terminal = snapshot
        .sessions
        .iter()
        .find(|session| session.id == terminal)
        .unwrap();
    assert_eq!(terminal.phase, SessionPhase::Disposed);
    let active = snapshot
        .sessions
        .iter()
        .find(|session| session.id == active)
        .unwrap();
    assert_eq!(active.phase, SessionPhase::Ready);
    assert_eq!(active.pending.len(), 1);
}

#[tokio::test]
async fn cancel_failure_keeps_pending_elicitation() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    let request = ElicitationRequestId::new();
    bridge
        .update(|state| {
            state.stream(elicitation(id, request));
        })
        .unwrap();

    let result = bridge
        .cancel_elicitation(CancelElicitationInput {
            discuss_session_id: id,
            elicitation_request_id: request,
        })
        .await;

    assert!(matches!(result, Err(BridgeError::ServiceUnavailable)));
    let snapshot = bridge.snapshot().unwrap();
    assert_eq!(snapshot.sessions[0].pending.len(), 1);
    assert!(matches!(snapshot.sessions[0].pending[0].as_ref(),
        DiscussStreamEvent::ElicitationRequested { elicitation_request_id, .. } if *elicitation_request_id == request));
    assert!(snapshot.sessions[0].command_error.is_some());
}

#[tokio::test]
async fn answer_failure_keeps_pending_elicitation() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    let request = ElicitationRequestId::new();
    bridge
        .update(|state| {
            state.stream(elicitation(id, request));
        })
        .unwrap();

    let result = bridge
        .answer_elicitation(AnswerElicitationInput {
            discuss_session_id: id,
            elicitation_request_id: request,
            answer: DiscussElicitationAnswer::Decline,
        })
        .await;

    assert!(matches!(result, Err(BridgeError::ServiceUnavailable)));
    let snapshot = bridge.snapshot().unwrap();
    assert_eq!(snapshot.sessions[0].pending.len(), 1);
    assert!(matches!(snapshot.sessions[0].pending[0].as_ref(),
        DiscussStreamEvent::ElicitationRequested { elicitation_request_id, .. } if *elicitation_request_id == request));
    assert!(snapshot.sessions[0].command_error.is_some());
}

#[tokio::test]
async fn router_consumes_reliable_stream_and_lifecycle_broadcasts() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    let (stream_tx, stream_rx) = mpsc::channel(4);
    let (broadcast_tx, broadcast_rx) = broadcast::channel(4);
    let mut changed = bridge.changed.subscribe();
    let router = bridge.clone();
    let task = tokio::spawn(async move { router.start_discuss_bridge(stream_rx, broadcast_rx).await });
    stream_tx
        .send(permission(id, PermissionRequestId::new()))
        .await
        .unwrap();
    timeout(Duration::from_secs(3), changed.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bridge.snapshot().unwrap().sessions[0].pending.len(), 1);
    broadcast_tx
        .send(YachBroadcast::Discuss(DiscussBroadcast::ServerStopped))
        .unwrap();
    loop {
        if bridge.snapshot().unwrap().sessions[0].phase == SessionPhase::Stopped {
            break;
        }
        timeout(Duration::from_secs(3), changed.changed())
            .await
            .unwrap()
            .unwrap();
    }
    assert!(bridge.snapshot().unwrap().sessions[0].pending.is_empty());
    drop(stream_tx);
    drop(broadcast_tx);
    timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn mcp_status_is_retained_for_late_views() {
    let mut state = State::default();
    let id = DiscussSessionId::new();
    let event: DiscussBroadcast = serde_json::from_value(json!({
        "McpStatus": { "discuss_session_id": id, "acp_session_id": "provider-session", "status": "fallback" }
    }))
    .unwrap();
    state.broadcast(event);
    assert_eq!(
        state.snapshot().sessions[0].mcp_status,
        Some(DiscussMcpStatus::Fallback)
    );
}
#[test]
fn bridge_clones_share_pending_turns_by_session() {
    let bridge = DiscussBridge::new(None, None);
    let sender = bridge.clone();
    let session = DiscussSessionId::new();
    let other = DiscussSessionId::new();

    sender.with_turn_queue(session, |queue| queue.enqueue("wait for me".to_owned(), Vec::new()));

    assert_eq!(
        bridge.with_turn_queue(session, |queue| queue.begin()),
        Some(("wait for me".to_owned(), 1))
    );
    bridge.with_turn_queue(session, |queue| queue.finish());
    assert!(sender.with_turn_queue(session, |queue| queue.is_empty()));
    assert!(sender.with_turn_queue(other, |queue| queue.is_empty()));
}

#[test]
fn restored_failed_draft_does_not_create_a_second_queue_entry() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    bridge.enqueue_turn(id, "failed batch".to_owned(), Vec::new());
    bridge.with_turn_queue(id, |queue| {
        assert!(queue.begin().is_some());
        queue.mark_failed();
    });
    assert!(!bridge.enqueue_draft(id, "failed batch".to_owned(), Vec::new(), Some(1)));
    assert_eq!(
        bridge.read_turn_queue(id, |queue| queue.pending_rows()),
        vec![(1, "failed batch".to_owned(), true)]
    );
}

#[test]
fn repeated_submission_is_queued_once() {
    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    let submission = Some(uuid::Uuid::from_u128(7));
    assert!(bridge.enqueue_submission(id, submission, "once".to_owned(), Vec::new(), None));
    assert!(bridge.enqueue_submission(id, submission, "once".to_owned(), Vec::new(), None));
    assert!(bridge.enqueue_submission(id, None, "once".to_owned(), Vec::new(), None));
    assert_eq!(
        bridge.read_turn_queue(id, |queue| queue.pending_rows()),
        vec![(1, "once".to_owned(), false), (2, "once".to_owned(), false)]
    );
}

#[test]
fn accepted_submission_remains_known_after_its_queue_row_is_gone() {
    let bridge = DiscussBridge::new(None, None);
    let session = DiscussSessionId::new();
    let id = uuid::Uuid::from_u128(8);

    assert!(bridge.enqueue_submission(session, Some(id), "once".to_owned(), Vec::new(), None));
    assert!(bridge.delete_queued_turn(session, 1));
    assert!(bridge.enqueue_submission(session, Some(id), "once".to_owned(), Vec::new(), None));

    assert_eq!(
        bridge.read_turn_queue(session, |queue| queue.accepted_submissions()),
        vec![id]
    );
    assert!(
        bridge
            .read_turn_queue(session, |queue| queue.pending_rows())
            .is_empty()
    );
}

#[tokio::test]
async fn bridge_drains_a_busy_session_queue_after_idle_without_a_composer() {
    use super::{QueueEvent, QueueOutcome};

    let bridge = DiscussBridge::new(None, None);
    let id = DiscussSessionId::new();
    bridge
        .update(|state| {
            state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id });
            state.broadcast(DiscussBroadcast::SessionActivity {
                discuss_session_id: id,
                active: true,
            });
        })
        .unwrap();
    let (_stream, stream) = mpsc::channel(8);
    let (broadcasts, receive) = broadcast::channel(8);
    let mut events = bridge.subscribe_queue();
    let work = tokio::spawn({
        let bridge = bridge.clone();
        async move { bridge.start_discuss_bridge(stream, receive).await }
    });

    bridge.enqueue_turn(id, "queued without a tab".to_owned(), Vec::new());
    assert!(matches!(events.recv().await.unwrap(), (_, QueueEvent::Changed)));
    assert!(
        timeout(Duration::from_millis(30), events.recv())
            .await
            .is_err()
    );
    broadcasts
        .send(YachBroadcast::Discuss(DiscussBroadcast::SessionActivity {
            discuss_session_id: id,
            active: false,
        }))
        .unwrap();
    assert!(
        matches!(timeout(Duration::from_secs(1), events.recv()).await.unwrap().unwrap(), (session, QueueEvent::Started { .. }) if session == id)
    );
    // No streaming service was installed: the send was attempted and the batch remains retryable.
    assert!(
        matches!(timeout(Duration::from_secs(1), events.recv()).await.unwrap().unwrap(), (session, QueueEvent::Finished { outcome: QueueOutcome::Failed { count: 1, .. }, .. }) if session == id)
    );
    assert!(bridge.read_turn_queue(id, |queue| queue.failed()));
    work.abort();
}
