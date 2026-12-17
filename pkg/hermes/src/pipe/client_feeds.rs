//! The client's end of the pipe's feeds: the host it has selected and what it follows there.
//! The host's broadcasts feed a store and a Discuss bridge, and the open conversation, build
//! run and on-screen rows each have their own feed. A lost pipe is settled here and the
//! feeds are renewed after the next proof.

use std::collections::HashMap;

use aves::auth::MachineIssuerId;
use corv::DiscussSessionId;
use hades::ticket::TicketId;
use hades::utils::events::YachBroadcast;
use tokio::runtime::Handle;
use tokio::sync::broadcast::{self, Receiver, error::RecvError};
use tokio::sync::watch;
use uuid::Uuid;

use super::client_calls::PipeClient;
use super::transport::{ApplicationFrame, PipeConnection, PipeLoss};
use super::types::{
    BuildOutput, ChatMark, ChatSubject, FeedMessage, FeedRefusal, FeedSelection, FeedUpdate, NotificationSignal,
    QueueEntry, SignalUpdate, TranscriptCursor, TranscriptUpdate,
};
use crate::discuss::DiscussBridge;
use crate::plugins::SessionPlugins;
use crate::store::{RemoteHost, Scope, Store};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionPhase {
    #[default]
    WaitingForHost,
    CheckingBus,
    WaitingForPipe,
    ConnectedProof,
    Failed,
    TransportUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedHost {
    pub id: MachineIssuerId,
    pub display_name: String,
}

/// The host the client has selected and how far its connection has come.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub connection: ConnectionPhase,
    pub selected_host: Option<SelectedHost>,
    /// Advances with every host selection, including reselecting the same host.
    pub generation: u64,
}

/// The client's host selection, shared by the client that connects to it and the interface
/// that shows it.
#[derive(Clone)]
pub struct HostSelection {
    changed: watch::Sender<Snapshot>,
}

impl Default for HostSelection {
    fn default() -> Self {
        Self {
            changed: watch::channel(Snapshot::default()).0,
        }
    }
}

impl HostSelection {
    pub fn snapshot(&self) -> Snapshot {
        self.changed.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Snapshot> {
        self.changed.subscribe()
    }

    /// Selects a host and returns the selection's generation.
    pub fn select_host(&self, host: SelectedHost) -> Option<u64> {
        let mut generation = None;
        self.changed.send_if_modified(|snapshot| {
            let Some(next) = snapshot.generation.checked_add(1) else {
                return false;
            };
            snapshot.generation = next;
            snapshot.selected_host = Some(host);
            snapshot.connection = ConnectionPhase::CheckingBus;
            generation = Some(next);
            true
        });
        generation
    }

    /// Records a proof step; it must name both the selected host and its selection generation.
    pub fn set_connection(&self, generation: u64, host: &MachineIssuerId, phase: ConnectionPhase) -> bool {
        self.changed.send_if_modified(|snapshot| {
            let selected = snapshot
                .selected_host
                .as_ref()
                .is_some_and(|selected| &selected.id == host);
            if snapshot.generation != generation || !selected {
                return false;
            }
            snapshot.connection = phase;
            true
        })
    }

    /// Wakes subscribers when something they read beside the snapshot changed.
    pub fn touch(&self) {
        self.changed.send_modify(|_| {});
    }
}

/// The pipe the last proof succeeded on, for the generation and host it was proven for.
pub(super) type ProvenPipe = Option<(u64, MachineIssuerId, PipeConnection)>;

/// The chat marks of the tickets and conversations on screen.
struct MarkFeed {
    subscription: Uuid,
    subjects: Vec<ChatSubject>,
    marks: HashMap<String, ChatMark>,
}

fn subject_key(subject: &ChatSubject) -> String {
    match subject {
        ChatSubject::Ticket(id) => id.0.clone(),
        ChatSubject::Session(id) => id.to_string(),
    }
}
/// The feeds of the conversation the client has open, and what they last reported that the bridge does not hold.
struct ChatFeeds {
    session: DiscussSessionId,
    subscriptions: [Uuid; 3],
    live: ChatLive,
}

struct PluginFeed {
    session: DiscussSessionId,
    subscription: Uuid,
}

/// The output feed of the build run the client has open.
struct BuildFeed {
    ticket: TicketId,
    run: Uuid,
    subscription: Uuid,
    output: Option<BuildOutput>,
}

/// What the host reports for the open conversation beside its events: its queue, its mark,
/// and a refusal when the host would not feed it.
#[derive(Clone, Debug, Default)]
pub struct ChatLive {
    pub recipients: Vec<crate::MessageRecipient>,
    /// Whether the host has answered the transcript subscription, even if it holds no events.
    pub transcript_ready: bool,
    pub queue: Option<Vec<QueueEntry>>,
    /// Recent host queue receipts, including those that survived a pipe reconnect.
    pub accepted_submissions: Vec<Uuid>,
    pub mark: Option<ChatMark>,
    pub refused: Option<FeedRefusal>,
}

/// The selected host as this client follows it: the shared store and Discuss bridge fed by the
/// host's broadcasts, and the feeds of the open conversation.
pub(super) struct Following {
    host: MachineIssuerId,
    generation: u64,
    subscription: Uuid,
    events: broadcast::Sender<YachBroadcast>,
    notification_subscription: Option<Uuid>,
    /// Held until the feed is live; the store then starts reading with it.
    receiver: Option<Receiver<YachBroadcast>>,
    store: Option<Store>,
    bridge: DiscussBridge,
    chat: Option<ChatFeeds>,
    plugin_feed: Option<PluginFeed>,
    plugin_states: HashMap<DiscussSessionId, SessionPlugins>,
    plugin_fresh: std::collections::HashSet<DiscussSessionId>,
    build: Option<BuildFeed>,
    marks: Option<MarkFeed>,
}

impl Following {
    fn plugin_subscription(&self) -> Option<FeedMessage> {
        let feed = self.plugin_feed.as_ref()?;
        Some(FeedMessage::Subscribe {
            generation: self.generation,
            subscription: feed.subscription,
            selection: FeedSelection::Plugins { session: feed.session },
        })
    }

    /// The subscription that follows the marks of the rows on screen.
    fn mark_subscription(&self) -> Option<FeedMessage> {
        let feed = self.marks.as_ref()?;
        Some(FeedMessage::Subscribe {
            generation: self.generation,
            subscription: feed.subscription,
            selection: FeedSelection::ChatStates {
                subjects: feed.subjects.clone(),
            },
        })
    }

    /// The subscriptions that follow the open conversation, resuming its transcript where the bridge ends.
    fn chat_subscriptions(&self) -> Vec<FeedMessage> {
        let Some(chat) = &self.chat else { return Vec::new() };
        let session = chat.session;
        let cursor = self
            .bridge
            .read_session(session, |held| TranscriptCursor {
                epoch: held.connection_generation,
                offset: held.truncated_events + held.events.len() as u64,
            })
            .ok()
            .flatten();
        let selections = [
            FeedSelection::Transcript { session, cursor },
            FeedSelection::Signals {
                sessions: vec![session],
            },
            FeedSelection::ChatStates {
                subjects: vec![ChatSubject::Session(session)],
            },
        ];
        chat.subscriptions
            .into_iter()
            .zip(selections)
            .map(|(subscription, selection)| FeedMessage::Subscribe {
                generation: self.generation,
                subscription,
                selection,
            })
            .collect()
    }

    fn build_subscription(&self) -> Option<FeedMessage> {
        self.build.as_ref().map(|build| FeedMessage::Subscribe {
            generation: self.generation,
            subscription: build.subscription,
            selection: FeedSelection::BuildOutput {
                ticket: build.ticket.clone(),
                run: build.run,
            },
        })
    }

    fn unsubscribe(&self, subscription: Uuid) -> FeedMessage {
        FeedMessage::Unsubscribe {
            generation: self.generation,
            subscription,
        }
    }
}

impl PipeClient {
    /// The store of the selected host's projects and tickets, the same one desktop reads.
    /// `None` until the host's broadcast feed is live after the first proof.
    pub fn store(&self) -> Option<Store> {
        self.following.lock().ok()?.as_ref()?.store.clone()
    }

    /// The Discuss bridge that follows the selected host's conversations, the same one desktop reads.
    pub fn bridge(&self) -> Option<DiscussBridge> {
        Some(self.following.lock().ok()?.as_ref()?.bridge.clone())
    }

    /// The selected host, for calling its published operations.
    pub fn host(&self) -> Option<RemoteHost> {
        let host = self.following.lock().ok()?.as_ref()?.host.clone();
        Some(RemoteHost::new(
            self.machine.clone(),
            self.pairing_owner.clone(),
            self.auth.clone(),
            host,
        ))
    }

    async fn send_feeds(&self, messages: Vec<FeedMessage>) {
        let Some(host) = self.host() else { return };
        for message in messages {
            let _ = self
                .pipe
                .send_application(host.id(), ApplicationFrame::Feed(message))
                .await;
        }
    }

    /// Follows the plugin projection for one conversation, replacing the previous feed.
    pub async fn follow_plugins(&self, session: DiscussSessionId) {
        let messages = {
            let Ok(mut following) = self.following.lock() else {
                return;
            };
            let Some(current) = following.as_mut() else { return };
            if current
                .plugin_feed
                .as_ref()
                .is_some_and(|feed| feed.session == session)
            {
                return;
            }
            let previous = current.plugin_feed.replace(PluginFeed {
                session,
                subscription: Uuid::new_v4(),
            });
            current.plugin_fresh.remove(&session);
            previous
                .into_iter()
                .map(|feed| current.unsubscribe(feed.subscription))
                .chain(current.plugin_subscription())
                .collect()
        };
        self.send_feeds(messages).await;
    }

    /// Stops following the projection without detaching the host's session.
    pub async fn unfollow_plugins(&self) {
        let messages = {
            let Ok(mut following) = self.following.lock() else {
                return;
            };
            let Some(current) = following.as_mut() else { return };
            current
                .plugin_feed
                .take()
                .into_iter()
                .map(|feed| current.unsubscribe(feed.subscription))
                .collect()
        };
        self.send_feeds(messages).await;
    }

    /// Returns the last projection received for this session, including while disconnected.
    pub fn plugins(&self, session: DiscussSessionId) -> Option<SessionPlugins> {
        self.following
            .lock()
            .ok()?
            .as_ref()?
            .plugin_states
            .get(&session)
            .cloned()
    }

    /// Whether the current connection has received this session's projection.
    pub fn plugins_fresh(&self, session: DiscussSessionId) -> bool {
        self.proven().is_some()
            && self.following.lock().ok().is_some_and(|following| {
                following
                    .as_ref()
                    .is_some_and(|current| current.plugin_fresh.contains(&session))
            })
    }

    /// Follows one conversation: its events feed the bridge, and its queue and mark are held
    /// as [`ChatLive`]. The conversation followed before it is let go.
    pub async fn follow_chat(&self, session: DiscussSessionId) {
        let messages = {
            let Ok(mut following) = self.following.lock() else {
                return;
            };
            let Some(current) = following.as_mut() else { return };
            if current
                .chat
                .as_ref()
                .is_some_and(|chat| chat.session == session)
            {
                return;
            }
            let mut messages: Vec<_> = current
                .chat
                .iter()
                .flat_map(|chat| chat.subscriptions)
                .chain(current.build.take().map(|build| build.subscription))
                .map(|subscription| current.unsubscribe(subscription))
                .collect();
            current.chat = Some(ChatFeeds {
                session,
                subscriptions: [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()],
                live: ChatLive::default(),
            });
            messages.extend(current.chat_subscriptions());
            messages
        };
        self.send_feeds(messages).await;
    }

    /// Lets go of the followed conversation and its build output.
    pub async fn unfollow_chat(&self) {
        let messages = {
            let Ok(mut following) = self.following.lock() else {
                return;
            };
            let Some(current) = following.as_mut() else { return };
            let chat = current.chat.take();
            let build = current.build.take();
            chat.iter()
                .flat_map(|chat| chat.subscriptions)
                .chain(build.map(|build| build.subscription))
                .map(|subscription| current.unsubscribe(subscription))
                .collect()
        };
        self.send_feeds(messages).await;
    }

    /// What the host last reported for the followed conversation beside its events.
    pub fn chat_live(&self, session: DiscussSessionId) -> ChatLive {
        self.following
            .lock()
            .ok()
            .and_then(|following| {
                let chat = following.as_ref()?.chat.as_ref()?;
                (chat.session == session).then(|| chat.live.clone())
            })
            .unwrap_or_default()
    }

    /// Follows one build run's output in place of the run followed before it.
    pub async fn follow_build(&self, ticket: TicketId, run: Uuid) {
        let messages = {
            let Ok(mut following) = self.following.lock() else {
                return;
            };
            let Some(current) = following.as_mut() else { return };
            if current.build.as_ref().is_some_and(|build| build.run == run) {
                return;
            }
            let subscription = Uuid::new_v4();
            let previous = current.build.replace(BuildFeed {
                ticket: ticket.clone(),
                run,
                subscription,
                output: None,
            });
            let subscribe = FeedMessage::Subscribe {
                generation: current.generation,
                subscription,
                selection: FeedSelection::BuildOutput { ticket, run },
            };
            previous
                .map(|build| current.unsubscribe(build.subscription))
                .into_iter()
                .chain([subscribe])
                .collect()
        };
        self.send_feeds(messages).await;
    }

    /// Follows the chat marks of the tickets and conversations on screen, in place of those
    /// followed before. Marks already held for a subject still on screen are kept.
    pub async fn follow_marks(&self, subjects: Vec<ChatSubject>) {
        let messages = {
            let Ok(mut following) = self.following.lock() else {
                return;
            };
            let Some(current) = following.as_mut() else { return };
            let keys: Vec<_> = subjects.iter().map(subject_key).collect();
            let unchanged = match &current.marks {
                Some(feed) => feed
                    .subjects
                    .iter()
                    .map(subject_key)
                    .eq(keys.iter().cloned()),
                None => subjects.is_empty(),
            };
            if unchanged {
                return;
            }
            let previous = current.marks.take();
            let mut messages: Vec<_> = previous
                .iter()
                .map(|feed| current.unsubscribe(feed.subscription))
                .collect();
            if !subjects.is_empty() {
                let mut marks = previous.map(|feed| feed.marks).unwrap_or_default();
                marks.retain(|key, _| keys.contains(key));
                current.marks = Some(MarkFeed {
                    subscription: Uuid::new_v4(),
                    subjects,
                    marks,
                });
                messages.extend(current.mark_subscription());
            }
            messages
        };
        self.send_feeds(messages).await;
    }

    /// The marks the host last reported for the rows on screen, by ticket or session ID.
    pub fn marks(&self) -> HashMap<String, ChatMark> {
        self.following
            .lock()
            .ok()
            .and_then(|following| Some(following.as_ref()?.marks.as_ref()?.marks.clone()))
            .unwrap_or_default()
    }

    /// The followed build run's output, once the host has sent any.
    pub fn build_output(&self, run: Uuid) -> Option<BuildOutput> {
        let following = self.following.lock().ok()?;
        let build = following.as_ref()?.build.as_ref()?;
        (build.run == run).then(|| build.output.clone())?
    }

    /// Subscribes to the proven host's broadcasts and renews the open conversation's feeds.
    /// A new host gets a new store and bridge; the same host keeps them, and the store reads
    /// everything again once the broadcast feed is live.
    async fn follow(&self, generation: u64, host: &MachineIssuerId) -> bool {
        let subscription = Uuid::new_v4();
        let mut messages = vec![FeedMessage::Subscribe {
            generation,
            subscription,
            selection: FeedSelection::Broadcasts,
        }];
        {
            let Ok(mut following) = self.following.lock() else {
                return false;
            };
            match following.as_mut().filter(|current| &current.host == host) {
                Some(current) => {
                    current.generation = generation;
                    current.plugin_fresh.clear();
                    current.subscription = subscription;
                    current.notification_subscription = None;
                    messages.extend(current.chat_subscriptions());
                    messages.extend(current.plugin_subscription());
                    messages.extend(current.build_subscription());
                    messages.extend(current.mark_subscription());
                }
                None => {
                    let (events, receiver) = broadcast::channel(256);
                    *following = Some(Following {
                        host: host.clone(),
                        generation,
                        subscription,
                        events,
                        notification_subscription: None,
                        receiver: Some(receiver),
                        store: None,
                        bridge: DiscussBridge::new(None, None),
                        chat: None,
                        plugin_feed: None,
                        plugin_states: HashMap::new(),
                        plugin_fresh: Default::default(),
                        build: None,
                        marks: None,
                    });
                }
            }
        }
        for message in messages {
            if self
                .pipe
                .send_application(host, ApplicationFrame::Feed(message))
                .await
                .is_err()
            {
                return false;
            }
        }
        true
    }

    /// Listen to metadata-only notifications for the selected, proven connection.
    pub fn subscribe_notifications(&self) -> Receiver<(u64, NotificationSignal)> {
        self.notifications.subscribe()
    }

    /// Start the notification feed after the host store has acknowledged its broadcast feed.
    pub async fn follow_notifications(&self) {
        self.set_notification_feed(false).await;
    }

    /// Replaces a feed whose local receiver lagged so it receives current pending identities again.
    pub async fn resync_notifications(&self) {
        self.set_notification_feed(true).await;
    }

    async fn set_notification_feed(&self, replace: bool) {
        let Some((generation, host)) = self.proven() else {
            return;
        };
        let messages = {
            let Ok(mut following) = self.following.lock() else {
                return;
            };
            let Some(current) = following.as_mut().filter(|current| {
                current.host == host
                    && current.generation == generation
                    && current.store.is_some()
                    && (replace || current.notification_subscription.is_none())
            }) else {
                return;
            };
            let subscription = Uuid::new_v4();
            let mut messages = Vec::with_capacity(2);
            if let Some(subscription) = current.notification_subscription.replace(subscription) {
                messages.push(FeedMessage::Unsubscribe {
                    generation,
                    subscription,
                });
            }
            messages.push(FeedMessage::Subscribe {
                generation,
                subscription,
                selection: FeedSelection::Signals { sessions: Vec::new() },
            });
            messages
        };
        self.send_feeds(messages).await;
    }

    /// Takes one update of a feed this client follows: broadcasts go to the store and the
    /// bridge, a conversation's events and requests to the bridge, and its queue, mark and
    /// build output and the marks of the rows on screen are held. Other feeds are ignored.
    pub(super) fn receive_followed(
        &self,
        host: &MachineIssuerId,
        generation: u64,
        subscription: Uuid,
        update: &FeedUpdate,
    ) {
        let Ok(mut following) = self.following.lock() else {
            return;
        };
        let Some(current) = following
            .as_mut()
            .filter(|current| &current.host == host && current.generation == generation)
        else {
            return;
        };
        if current.notification_subscription == Some(subscription) {
            if let FeedUpdate::Notification(signal) = update {
                let _ = self.notifications.send((generation, signal.clone()));
            }
            return;
        }
        let chat = current
            .chat
            .as_mut()
            .filter(|chat| chat.subscriptions.contains(&subscription));
        match (update, chat) {
            (FeedUpdate::Transcript { session, update }, Some(chat)) if *session == chat.session => {
                let (replace, start, events) = match update {
                    TranscriptUpdate::Snapshot { start, events, .. } => (true, start, events),
                    TranscriptUpdate::Suffix { start, events, .. } => (false, start, events),
                };
                let held = current
                    .bridge
                    .read_session(*session, |held| {
                        (
                            held.connection_generation,
                            held.truncated_events + held.events.len() as u64,
                        )
                    })
                    .ok()
                    .flatten();
                let start = (start.epoch, start.offset);
                let empty = replace && events.is_empty() && !chat.live.transcript_ready;
                chat.live.transcript_ready = true;
                // A suffix that does not continue what the bridge holds starts the session over.
                let _ = current
                    .bridge
                    .follow_events(*session, replace || held != Some(start), start, events.clone());
                if empty && let Some(store) = &current.store {
                    store.invalidate(Scope::Transcript, &session.to_string());
                }
            }
            (
                FeedUpdate::Signals {
                    session,
                    update: SignalUpdate::Snapshot(snapshot),
                },
                Some(chat),
            ) if *session == chat.session => {
                chat.live.queue = Some(snapshot.queue.clone());
                chat.live
                    .accepted_submissions
                    .clone_from(&snapshot.accepted_submissions);
                chat.live.recipients.clone_from(&snapshot.recipients);
                let _ = current
                    .bridge
                    .follow_pending(*session, snapshot.pending.clone());
            }
            (
                FeedUpdate::ChatState {
                    subject: ChatSubject::Session(session),
                    mark,
                    ..
                },
                Some(chat),
            ) if *session == chat.session => chat.live.mark = Some(*mark),
            (_, Some(_)) => {}
            (FeedUpdate::Plugins { session, state }, None) => {
                if !current
                    .plugin_feed
                    .as_ref()
                    .is_some_and(|feed| feed.subscription == subscription && feed.session == *session)
                {
                    return;
                }
                current.plugin_states.insert(*session, state.clone());
                current.plugin_fresh.insert(*session);
            }
            (FeedUpdate::BuildOutput { run, tail }, None) => match current.build.as_mut() {
                Some(build) if build.subscription == subscription && build.run == *run => {
                    build.output = Some(tail.clone());
                }
                _ => return,
            },
            (FeedUpdate::ChatState { subject, mark, .. }, None) => {
                match current
                    .marks
                    .as_mut()
                    .filter(|feed| feed.subscription == subscription)
                {
                    Some(feed) => feed.marks.insert(subject_key(subject), *mark),
                    None => return,
                };
            }
            (_, None) if current.subscription != subscription => return,
            (FeedUpdate::Broadcast(event), None) => {
                if let YachBroadcast::Discuss(event) = &**event {
                    let _ = current.bridge.follow_broadcast(event.clone());
                }
                let _ = current.events.send((**event).clone());
            }
            (FeedUpdate::BroadcastsReset, None) => match (&current.store, current.receiver.take()) {
                (Some(store), _) => store.resync(),
                (None, Some(receiver)) => {
                    let remote = RemoteHost::new(
                        self.machine.clone(),
                        self.pairing_owner.clone(),
                        self.auth.clone(),
                        host.clone(),
                    );
                    current.store = Some(Store::follow(
                        self.requests.clone(),
                        Handle::current(),
                        remote,
                        receiver,
                    ));
                }
                (None, None) => {}
            },
            (_, None) => {}
        }
        drop(following);
        self.state.touch();
    }

    /// Records the host's refusal to feed the open conversation.
    pub(super) fn refuse_followed(&self, subscription: Uuid, refusal: FeedRefusal) {
        let refused = self.following.lock().is_ok_and(|mut following| {
            following
                .as_mut()
                .and_then(|current| current.chat.as_mut())
                .filter(|chat| chat.subscriptions.contains(&subscription))
                .map(|chat| chat.live.refused = Some(refusal))
                .is_some()
        });
        if refused {
            self.state.touch();
        }
    }

    /// Listen for pipe losses. Subscribe before starting a proof so none is missed.
    pub fn subscribe_losses(&self) -> Receiver<PipeLoss> {
        self.pipe.subscribe_losses()
    }

    /// Returns `true` each time the proven connection is lost, and `false` once the pipe is gone for good.
    pub async fn next_loss(&self, losses: &mut Receiver<PipeLoss>) -> bool {
        loop {
            match losses.recv().await {
                Ok(loss) if self.lost(&loss) => return true,
                Ok(_) => {}
                Err(RecvError::Lagged(_)) if self.reconcile() => return true,
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return self.reconcile(),
            }
        }
    }

    /// Settles the loss of the proven pipe: pending calls end with an unknown outcome.
    /// Losses of any other pipe are ignored.
    fn lost(&self, loss: &PipeLoss) -> bool {
        let Ok(mut active) = self.active.lock() else {
            return false;
        };
        let Some((generation, host, _)) =
            active.take_if(|(_, host, active)| host == &loss.peer && active.same_connection(&loss.connection))
        else {
            return false;
        };
        drop(active);
        self.connection_lost();
        self.state
            .set_connection(generation, &host, ConnectionPhase::TransportUnavailable);
        true
    }

    /// Catches a loss the listener missed: the proven pipe is no longer the installed one.
    fn reconcile(&self) -> bool {
        let loss = {
            let Ok(active) = self.active.lock() else {
                return false;
            };
            let Some((_, host, connection)) = &*active else {
                return false;
            };
            if self
                .pipe
                .connection(host)
                .is_some_and(|current| current.same_connection(connection))
            {
                return false;
            }
            PipeLoss {
                peer: host.clone(),
                connection: connection.clone(),
            }
        };
        self.lost(&loss)
    }

    /// Accepts a successful proof for the still-selected host and follows it: its broadcasts,
    /// and again whatever was followed when the previous pipe dropped.
    pub async fn confirm_proof(&self, generation: u64, host: &MachineIssuerId) -> bool {
        self.reconcile();
        let Some(connection) = self.pipe.connection(host) else {
            return false;
        };
        if !self.follow(generation, host).await {
            return false;
        }
        {
            let Ok(mut active) = self.active.lock() else {
                return false;
            };
            if !self
                .pipe
                .connection(host)
                .is_some_and(|current| current.same_connection(&connection))
            {
                return false;
            }
            if !self
                .state
                .set_connection(generation, host, ConnectionPhase::ConnectedProof)
            {
                return false;
            }
            self.keep_calls_of(generation, host);
            *active = Some((generation, host.clone(), connection));
        }
        true
    }
}
