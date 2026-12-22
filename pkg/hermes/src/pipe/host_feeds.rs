//! The host's end of the pipe's feeds: produces the updates a client follows from the
//! host's Discuss bridge and store.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use aves::auth::MachineIssuerId;
use corv::DiscussStreamEvent;
use hades::ticket::{ReadBuildRunInput, TicketError, TicketId};
use hades::utils::events::YachBroadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc::{self, Receiver};
use uuid::Uuid;

use super::host_calls::PipeHost;
use super::terminal::ConnectionGuard;
use super::terminal_calls;
use super::types::{
    BuildOutput, ChatMark, ChatSubject, ConnectionSnapshot, DecisionId, FeedError, FeedSelection, FeedUpdate,
    IdleEvidence, NotificationSignal, QueueEntry, SignalSnapshot, SignalUpdate, TranscriptCursor, TranscriptUpdate,
};
use crate::{BuildRunFeed, QueueOutcome, QueueResult, VoiceOutcome};

impl PipeHost {
    /// Starts one feed for a peer the pipe has already authorized. The producer stops when
    /// the pipe drops the receiver. It resumes only valid cursors, reconciles signals,
    /// requires affirmative Idle evidence and starts build output with a tail.
    pub(crate) async fn subscribe(
        &self,
        selection: FeedSelection,
        peer: &MachineIssuerId,
        guard: &dyn ConnectionGuard,
    ) -> Result<Receiver<FeedUpdate>, FeedError> {
        if let FeedSelection::Terminal { app_run, session } = &selection {
            return terminal_calls::subscribe(&self.terminals, peer, guard, app_run, session);
        }
        if let FeedSelection::BuildOutput { ticket, run } = &selection {
            let output = self
                .ticket
                .read_build_run(ReadBuildRunInput { run_id: *run })
                .await
                .map_err(|error| match error {
                    TicketError::NotFound => FeedError::Invalid,
                    _ => FeedError::Unavailable,
                })?;
            if output.run.ticket_id.as_ref() != Some(ticket) {
                return Err(FeedError::Invalid);
            }
        }
        let (sender, receiver) = mpsc::channel(32);
        let host = self.clone();
        tokio::spawn(async move {
            match &selection {
                FeedSelection::BuildOutput { ticket, run } => host.build_output(ticket, *run, sender).await,
                FeedSelection::Broadcasts => host.broadcasts(sender).await,
                FeedSelection::Signals { sessions } if sessions.is_empty() => host.notifications(sender).await,
                _ => host.feed(selection, sender).await,
            }
        });
        Ok(receiver)
    }

    /// Reconciles pending identities without copying payloads or background transcripts.
    async fn notifications(&self, sender: mpsc::Sender<FeedUpdate>) {
        let mut notices = self.bridge.subscribe_notices();
        let mut changes = self.bridge.subscribe_changes();
        let mut previous = HashSet::new();
        loop {
            let Ok(current) = self.bridge.read_snapshot(|snapshot| {
                snapshot
                    .sessions
                    .into_iter()
                    .flat_map(|session| {
                        session.pending.iter().filter_map(move |event| {
                            let request = match &**event {
                                DiscussStreamEvent::PermissionRequested {
                                    permission_request_id, ..
                                } => DecisionId::Permission(permission_request_id.to_string()),
                                DiscussStreamEvent::ElicitationRequested {
                                    elicitation_request_id, ..
                                } => DecisionId::Elicitation(elicitation_request_id.to_string()),
                                _ => return None,
                            };
                            Some((session.id, request))
                        })
                    })
                    .collect::<HashSet<_>>()
            }) else {
                return;
            };
            for (session, request) in previous.difference(&current) {
                let update = NotificationSignal::Resolved {
                    session: *session,
                    request: request.clone(),
                };
                if sender.send(FeedUpdate::Notification(update)).await.is_err() {
                    return;
                }
            }
            for (session, request) in current.difference(&previous) {
                let update = NotificationSignal::Pending {
                    session: *session,
                    request: request.clone(),
                };
                if sender.send(FeedUpdate::Notification(update)).await.is_err() {
                    return;
                }
            }
            previous = current;
            tokio::select! {
                _ = sender.closed() => return,
                change = changes.changed() => if change.is_err() { return; },
                notice = notices.recv() => match notice {
                    Ok(event) => if let DiscussStreamEvent::SessionFailed { discuss_session_id, .. } = &*event
                        && sender.send(FeedUpdate::Notification(NotificationSignal::SessionFailed { session: *discuss_session_id })).await.is_err()
                    { return; },
                    Err(RecvError::Closed) => return,
                    Err(RecvError::Lagged(_)) => {},
                },
            }
        }
    }

    /// Forwards the broadcasts of the domains a following store reads, until the subscriber leaves.
    async fn broadcasts(&self, sender: mpsc::Sender<FeedUpdate>) {
        let mut events = self.store.subscribe_broadcasts();
        if sender.send(FeedUpdate::BroadcastsReset).await.is_err() {
            return;
        }
        loop {
            let update = tokio::select! {
                _ = sender.closed() => return,
                event = events.recv() => match event {
                    Ok(
                        event @ (YachBroadcast::Project(_)
                        | YachBroadcast::Ticket(_)
                        | YachBroadcast::Task(_)
                        | YachBroadcast::Documents(_)
                        | YachBroadcast::Reviews(_)
                        | YachBroadcast::Gate(_)
                        | YachBroadcast::Discuss(_)
                        | YachBroadcast::Publishing(_)
                        | YachBroadcast::Workshop(_)
                        | YachBroadcast::Flow(_)),
                    ) => FeedUpdate::Broadcast(Box::new(event)),
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => FeedUpdate::BroadcastsReset,
                    Err(RecvError::Closed) => return,
                },
            };
            if sender.send(update).await.is_err() {
                return;
            }
        }
    }

    /// Streams one run's output until the run finishes or the subscriber leaves.
    async fn build_output(&self, ticket: &TicketId, run: Uuid, sender: mpsc::Sender<FeedUpdate>) {
        let output = |logs: &crate::BuildLogs| BuildOutput {
            stdout: String::from_utf8_lossy(&logs.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&logs.stderr).into_owned(),
            unavailable: logs.unavailable,
            watch_failed: logs.watch_failed,
        };
        loop {
            let service = self.ticket.clone();
            let feed = self
                .store
                .build_run(ticket, run, || async {
                    let output = service
                        .read_build_run(ReadBuildRunInput { run_id: run })
                        .await?;
                    if output.run.ticket_id.as_ref() != Some(ticket) {
                        return Err(TicketError::NotFound);
                    }
                    Ok(output)
                })
                .await;
            let (logs, mut live) = match feed {
                Ok(BuildRunFeed::Finished { run: row, logs }) if row.ticket_id.as_ref() == Some(ticket) => (logs, None),
                Ok(BuildRunFeed::Running { run: row, logs }) if row.ticket_id.as_ref() == Some(ticket) => {
                    let initial = logs.borrow().clone();
                    (initial, Some(logs))
                }
                _ => {
                    let tail = BuildOutput {
                        stdout: String::new(),
                        stderr: String::new(),
                        unavailable: true,
                        watch_failed: false,
                    };
                    let _ = sender.send(FeedUpdate::BuildOutput { run, tail }).await;
                    return;
                }
            };
            let tail = output(&logs);
            if sender
                .send(FeedUpdate::BuildOutput { run, tail })
                .await
                .is_err()
            {
                return;
            }
            let Some(live) = live.as_mut() else { return };
            loop {
                tokio::select! {
                    _ = sender.closed() => return,
                    changed = live.changed() => {
                        if changed.is_err() { break; }
                        let tail = output(&live.borrow_and_update().clone());
                        if sender.send(FeedUpdate::BuildOutput { run, tail }).await.is_err() { return; }
                    }
                }
            }
        }
    }

    /// Produces transcript, signal or chat-state updates until the subscriber leaves.
    async fn feed(&self, selection: FeedSelection, sender: mpsc::Sender<FeedUpdate>) {
        let mut changes = self.bridge.subscribe_changes();
        let mut queues = self.bridge.subscribe_queue();
        let mut notices = self.bridge.subscribe_notices();
        let mut store_changes = self.store.subscribe();
        let mut cursor = match &selection {
            FeedSelection::Transcript { cursor, .. } => *cursor,
            _ => None,
        };
        let mut decisions = HashMap::new();
        let mut signals = HashMap::new();
        let mut marks = HashMap::new();
        let mut revision = 0_u64;
        loop {
            revision = revision.wrapping_add(1);
            match &selection {
                FeedSelection::Transcript { session, .. } => {
                    let Ok(snapshot) = self.bridge.session_snapshot(*session) else {
                        return;
                    };
                    if let Some(snapshot) = snapshot {
                        while let Some((update, next)) = TranscriptUpdate::batch(&snapshot, cursor) {
                            if sender
                                .send(FeedUpdate::Transcript {
                                    session: *session,
                                    update,
                                })
                                .await
                                .is_err()
                            {
                                return;
                            }
                            cursor = Some(next);
                        }
                    } else if cursor.is_none() {
                        let empty = TranscriptCursor { epoch: 0, offset: 0 };
                        let update = TranscriptUpdate::Snapshot {
                            start: empty,
                            next: empty,
                            events: Vec::new(),
                        };
                        if sender
                            .send(FeedUpdate::Transcript {
                                session: *session,
                                update,
                            })
                            .await
                            .is_err()
                        {
                            return;
                        }
                        cursor = Some(empty);
                    }
                }
                FeedSelection::Signals { sessions } => {
                    for session in sessions {
                        if let Ok(snapshot) = self.bridge.session_snapshot(*session) {
                            let pending: Vec<_> = snapshot
                                .into_iter()
                                .flat_map(|snapshot| snapshot.pending)
                                .collect();
                            let current: Vec<_> = pending
                                .iter()
                                .filter_map(|event| match event.as_ref() {
                                    DiscussStreamEvent::PermissionRequested {
                                        permission_request_id, ..
                                    } => Some(crate::DecisionId::Permission(permission_request_id.to_string())),
                                    DiscussStreamEvent::ElicitationRequested {
                                        elicitation_request_id, ..
                                    } => Some(crate::DecisionId::Elicitation(elicitation_request_id.to_string())),
                                    _ => None,
                                })
                                .collect();
                            if let Some(previous) = decisions.insert(*session, current.clone()) {
                                for resolved in previous.into_iter().filter(|id| !current.contains(id)) {
                                    if sender
                                        .send(FeedUpdate::Signals {
                                            session: *session,
                                            update: SignalUpdate::Resolved(resolved),
                                        })
                                        .await
                                        .is_err()
                                    {
                                        return;
                                    }
                                }
                            }
                            let (queue, accepted_submissions) = self.bridge.read_turn_queue(*session, |queue| {
                                let rows: Vec<_> = queue
                                    .pending_rows()
                                    .into_iter()
                                    .map(|(id, text, claimed)| QueueEntry {
                                        id,
                                        text,
                                        claimed,
                                        voice: queue.is_voice(id),
                                    })
                                    .collect();
                                (rows, queue.accepted_submissions())
                            });
                            let recipients = self.store.messageable_recipients(*session);
                            let connection = self
                                .bridge
                                .connection_record(*session)
                                .map(|(generation, record)| ConnectionSnapshot { generation, record });
                            if signals.get(session).is_some_and(
                                |(events, rows, held, accepted, prior_connection): &(
                                    Vec<_>,
                                    Vec<_>,
                                    Vec<_>,
                                    Vec<_>,
                                    Option<ConnectionSnapshot>,
                                )| {
                                    rows == &queue
                                        && prior_connection == &connection
                                        && held == &recipients
                                        && accepted == &accepted_submissions
                                        && events.len() == pending.len()
                                        && events
                                            .iter()
                                            .zip(&pending)
                                            .all(|(left, right)| Arc::ptr_eq(left, right))
                                },
                            ) {
                                continue;
                            }
                            signals.insert(
                                *session,
                                (
                                    pending.clone(),
                                    queue.clone(),
                                    recipients.clone(),
                                    accepted_submissions.clone(),
                                    connection.clone(),
                                ),
                            );
                            let pending = pending.into_iter().map(|event| (*event).clone()).collect();
                            if sender
                                .send(FeedUpdate::Signals {
                                    session: *session,
                                    update: SignalUpdate::Snapshot(SignalSnapshot {
                                        connection,
                                        accepted_submissions,
                                        pending,
                                        queue,
                                        recipients,
                                    }),
                                })
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                }
                FeedSelection::ChatStates { subjects } => {
                    for (index, subject) in subjects.iter().enumerate() {
                        let session = match subject {
                            ChatSubject::Session(session) => Some(*session),
                            ChatSubject::Ticket(ticket) => match self.store.ticket_detail(ticket).await {
                                Ok(detail) => detail.view.ticket.current_interactive_session(),
                                Err(_) => continue,
                            },
                        };
                        let mark = match session {
                            None => ChatMark::NoChat,
                            Some(session) => match self.bridge.session_snapshot(session) {
                                Ok(Some(snapshot)) if !snapshot.pending.is_empty() => ChatMark::NeedsDecision,
                                Ok(Some(_))
                                    if self
                                        .store
                                        .running_builds()
                                        .and_then(Result::ok)
                                        .is_some_and(|builds| builds.sessions.contains(&session)) =>
                                {
                                    ChatMark::BuildRunning
                                }
                                Ok(Some(snapshot)) if snapshot.turn_active => ChatMark::Working,
                                Ok(Some(snapshot)) if snapshot.live_subagents() > 0 => ChatMark::SubagentsWorking {
                                    count: snapshot.live_subagents() as u32,
                                },
                                Ok(Some(snapshot)) if snapshot.ready_broadcast && snapshot.is_ready() => {
                                    ChatMark::Idle {
                                        evidence: IdleEvidence::HostIdleRevision(snapshot.idle_revision),
                                    }
                                }
                                _ => ChatMark::Unknown,
                            },
                        };
                        // Token chunks also wake the bridge. Don't resend every visible row for each chunk.
                        if marks.insert(index, (session, mark)) == Some((session, mark)) {
                            continue;
                        }
                        if sender
                            .send(FeedUpdate::ChatState {
                                subject: subject.clone(),
                                revision,
                                mark,
                            })
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                FeedSelection::BuildOutput { .. } | FeedSelection::Broadcasts | FeedSelection::Terminal { .. } => {
                    return;
                }
            }
            tokio::select! {
                _ = sender.closed() => return,
                changed = changes.changed() => if changed.is_err() { return; },
                event = queues.recv(), if matches!(selection, FeedSelection::Signals { .. }) => {
                    if let Ok((session, event)) = event
                        && let FeedSelection::Signals { sessions } = &selection
                        && sessions.contains(&session)
                    {
                        let update = match event {
                            crate::QueueEvent::Changed => None,
                            crate::QueueEvent::Started { id, generation, offset, .. } => Some(SignalUpdate::QueueStarted { dispatch: id, generation, offset }),
                            crate::QueueEvent::Finished { id, generation, offset, outcome } => Some(SignalUpdate::QueueFinished { dispatch: id, generation, offset, voice_submission: match &outcome {
                                QueueOutcome::Voice(VoiceOutcome::Accepted { submission, .. } | VoiceOutcome::Failed { submission, .. }) => *submission,
                                _ => None,
                            }, outcome: match outcome {
                                QueueOutcome::Accepted { .. } => QueueResult::Accepted,
                                QueueOutcome::Failed { .. } => QueueResult::Failed,
                                QueueOutcome::Deferred => QueueResult::Deferred,
                                QueueOutcome::Voice(VoiceOutcome::Accepted { .. }) => QueueResult::Accepted,
                                QueueOutcome::Voice(VoiceOutcome::Failed { .. }) => QueueResult::Failed,
                            } }),
                        };
                        if let Some(update) = update
                            && sender.send(FeedUpdate::Signals { session, update }).await.is_err() { return; }
                    }
                },
                notice = notices.recv(), if matches!(selection, FeedSelection::Signals { .. }) => {
                    if notice.is_err() && matches!(notice, Err(RecvError::Closed)) { return; }
                },
                changed = store_changes.recv(), if matches!(selection, FeedSelection::ChatStates { .. } | FeedSelection::Signals { .. }) => {
                    if matches!(changed, Err(RecvError::Closed)) { return; }
                },
            }
        }
    }
}
