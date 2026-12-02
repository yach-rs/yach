//! The host's end of the pipe's feeds: produces the updates a client follows from the
//! host's Discuss bridge and store.

use std::collections::HashMap;

use corv::DiscussStreamEvent;
use hades::ticket::{ReadBuildRunInput, TicketError, TicketId};
use hades::utils::events::YachBroadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc::{self, Receiver};
use uuid::Uuid;

use super::host_calls::PipeHost;
use super::types::{
    BuildOutput, ChatMark, ChatSubject, FeedError, FeedSelection, FeedUpdate, IdleEvidence, QueueEntry, SignalSnapshot,
    SignalUpdate, TranscriptBuffer, TranscriptUpdate,
};
use crate::BuildRunFeed;

impl PipeHost {
    /// Starts one feed for a peer the pipe has already authorized. The producer stops when
    /// the pipe drops the receiver. It resumes only valid cursors, reconciles signals,
    /// requires affirmative Idle evidence and starts build output with a tail.
    pub(crate) async fn subscribe(&self, selection: FeedSelection) -> Result<Receiver<FeedUpdate>, FeedError> {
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
                _ => host.feed(selection, sender).await,
            }
        });
        Ok(receiver)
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
        let mut previous_epoch = None;
        let mut transcript = None;
        let mut decisions = HashMap::new();
        let mut revision = 0_u64;
        loop {
            revision = revision.wrapping_add(1);
            match &selection {
                FeedSelection::Transcript { session, .. } => {
                    if let Ok(Some(snapshot)) = self.bridge.session_snapshot(*session) {
                        let epoch = snapshot.connection_generation;
                        let first = snapshot.truncated_events.max(snapshot.epoch_start_offset);
                        if previous_epoch != Some(epoch) {
                            transcript = Some(TranscriptBuffer::new(epoch, first));
                            previous_epoch = Some(epoch);
                        }
                        if let Some(buffer) = transcript.as_mut() {
                            let current = match buffer.read(None) {
                                TranscriptUpdate::Snapshot { next, .. } | TranscriptUpdate::Suffix { next, .. } => {
                                    next.offset
                                }
                            };
                            if current < first {
                                *buffer = TranscriptBuffer::new(epoch, first);
                            }
                            let current = match buffer.read(None) {
                                TranscriptUpdate::Snapshot { next, .. } | TranscriptUpdate::Suffix { next, .. } => {
                                    next.offset
                                }
                            };
                            for event in snapshot
                                .events
                                .iter()
                                .skip(current.saturating_sub(snapshot.truncated_events) as usize)
                            {
                                if buffer.push((**event).clone()).is_err() {
                                    return;
                                }
                            }
                            let update = buffer.read(cursor);
                            cursor = Some(match &update {
                                TranscriptUpdate::Snapshot { next, .. } | TranscriptUpdate::Suffix { next, .. } => {
                                    *next
                                }
                            });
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
                        }
                    }
                }
                FeedSelection::Signals { sessions } => {
                    for session in sessions {
                        if let Ok(snapshot) = self.bridge.session_snapshot(*session) {
                            let pending: Vec<_> = snapshot
                                .into_iter()
                                .flat_map(|snapshot| snapshot.pending)
                                .map(|event| (*event).clone())
                                .collect();
                            let current: Vec<_> = pending
                                .iter()
                                .filter_map(|event| match event {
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
                            let queue = self.bridge.read_turn_queue(*session, |queue| {
                                queue
                                    .pending_rows()
                                    .into_iter()
                                    .map(|(id, text, claimed)| QueueEntry { id, text, claimed })
                                    .collect()
                            });
                            if sender
                                .send(FeedUpdate::Signals {
                                    session: *session,
                                    update: SignalUpdate::Snapshot(SignalSnapshot { pending, queue }),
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
                    for subject in subjects {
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
                                        evidence: IdleEvidence::HostIdleRevision(revision),
                                    }
                                }
                                _ => ChatMark::Unknown,
                            },
                        };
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
                FeedSelection::BuildOutput { .. } | FeedSelection::Broadcasts => return,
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
                            crate::QueueEvent::Finished { id, generation, offset, outcome } => Some(SignalUpdate::QueueFinished { dispatch: id, generation, offset, outcome: match outcome {
                                crate::QueueOutcome::Accepted { .. } => crate::QueueResult::Accepted,
                                crate::QueueOutcome::Failed { .. } => crate::QueueResult::Failed,
                                crate::QueueOutcome::Deferred => crate::QueueResult::Deferred,
                            } }),
                        };
                        if let Some(update) = update
                            && sender.send(FeedUpdate::Signals { session, update }).await.is_err() { return; }
                    }
                },
                notice = notices.recv(), if matches!(selection, FeedSelection::Signals { .. }) => {
                    if notice.is_err() && matches!(notice, Err(RecvError::Closed)) { return; }
                },
                changed = store_changes.recv(), if matches!(selection, FeedSelection::ChatStates { .. }) => {
                    if matches!(changed, Err(RecvError::Closed)) { return; }
                },
            }
        }
    }
}
