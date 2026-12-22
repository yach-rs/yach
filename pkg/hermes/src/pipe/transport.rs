//! What carries the pipe at both ends: frames over Machine's admitted peer pipe, the
//! connectivity proof, and the host's authorization of each peer.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use aves::{
    auth::{AuthSudoService, MachineIssuerId, OperationGrants, messages::ReadPeerGrantsInput},
    bus::BusRpcContext,
    machine::{MachinePeerServices, PeerPipe, PeerPipeRecv, PeerPipeSend},
};
use hades::{app::ProfileRoots, project::ProjectSudoService, reviews::ReviewSudoService, ticket::TicketSudoService};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::{AbortHandle, JoinSet},
    time::timeout,
};
use uuid::Uuid;

use super::host_calls::{HOST_FEATURES, PipeHost};
use super::terminal::{ConnectionGuard, TerminalFactory};
use super::terminal_registry::TerminalRegistry;
use super::types::{self, CallReply, CallRequest, CallResult, FeedError, FeedMessage, FeedSelection};
use super::workshop::BuildLinkBridge;
use crate::errors::PipeError;
use crate::{DiscussBridge, Store};

const FRAME_LEN: usize = 17;
const APPLICATION_MARKER: u16 = 0;

/// The closed application protocol carried beside the proof protocol.
pub enum ApplicationFrame {
    Call(CallRequest),
    Reply(CallReply),
    Feed(FeedMessage),
}

enum IncomingFrame {
    Proof(Frame),
    Application(ApplicationFrame),
}

struct FeedGuard {
    cancelled: watch::Receiver<bool>,
    _keepalive: watch::Sender<bool>,
}

enum OutgoingFrame {
    Frame {
        bytes: Result<Vec<u8>, PipeError>,
        guard: Option<FeedGuard>,
    },
    End {
        subscription: Uuid,
        identity: watch::Sender<bool>,
    },
}

impl ApplicationFrame {
    fn encode(&self) -> Result<Vec<u8>, PipeError> {
        let (kind, body) = match self {
            Self::Call(request) => (1, types::encode(request).map_err(|_| PipeError::InvalidFrame)?),
            Self::Reply(reply) => (2, types::encode(reply).map_err(|_| PipeError::InvalidFrame)?),
            Self::Feed(message) => (FEED_KIND, encode_feed(message).map_err(|_| PipeError::InvalidFrame)?),
        };
        Ok(application_frame(kind, &body))
    }
}

const FEED_KIND: u8 = 3;

fn application_frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(body.len() + 7);
    frame.extend_from_slice(&APPLICATION_MARKER.to_be_bytes());
    frame.extend_from_slice(&((body.len() + 1) as u32).to_be_bytes());
    frame.push(kind);
    frame.extend_from_slice(body);
    frame
}

/// Preserve the newest output from both streams within the encoded wire limit.
fn encode_feed(message: &FeedMessage) -> Result<Vec<u8>, types::FeedError> {
    let mut message = message.clone();
    loop {
        match types::encode_feed(&message) {
            Err(types::FeedError::TooLarge) => {
                let FeedMessage::Update {
                    update: types::FeedUpdate::BuildOutput { tail, .. },
                    ..
                } = &mut message
                else {
                    return Err(types::FeedError::TooLarge);
                };
                if tail.stdout.is_empty() && tail.stderr.is_empty() {
                    return Err(types::FeedError::TooLarge);
                }
                for stream in [&mut tail.stdout, &mut tail.stderr] {
                    let mut start = stream.len().div_ceil(2);
                    while !stream.is_char_boundary(start) {
                        start += 1;
                    }
                    stream.drain(..start);
                }
            }
            result => return result,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Frame {
    Ping(Uuid),
    Pong(Uuid),
    Receipt(Uuid),
}

impl Frame {
    fn encode(self) -> [u8; FRAME_LEN + 2] {
        let (kind, nonce) = match self {
            Self::Ping(nonce) => (1, nonce),
            Self::Pong(nonce) => (2, nonce),
            Self::Receipt(nonce) => (3, nonce),
        };
        let mut bytes = [0; FRAME_LEN + 2];
        bytes[..2].copy_from_slice(&(FRAME_LEN as u16).to_be_bytes());
        bytes[2] = kind;
        bytes[3..].copy_from_slice(nonce.as_bytes());
        bytes
    }

    fn decode(bytes: [u8; FRAME_LEN]) -> Result<Self, PipeError> {
        let mut nonce = [0; 16];
        nonce.copy_from_slice(&bytes[1..]);
        let nonce = Uuid::from_bytes(nonce);
        match bytes[0] {
            1 => Ok(Self::Ping(nonce)),
            2 => Ok(Self::Pong(nonce)),
            3 => Ok(Self::Receipt(nonce)),
            _ => Err(PipeError::InvalidFrame),
        }
    }
}

async fn read_frame(recv: &mut PeerPipeRecv) -> Result<IncomingFrame, PipeError> {
    let mut length = [0; 2];
    recv.read_exact(&mut length).await.map_err(|error| {
        tracing::debug!(%error, "Peer pipe frame header read failed");
        PipeError::NotReady
    })?;
    let length = u16::from_be_bytes(length);
    if length == APPLICATION_MARKER {
        let mut length = [0; 4];
        recv.read_exact(&mut length)
            .await
            .map_err(|_| PipeError::NotReady)?;
        let length = u32::from_be_bytes(length) as usize;
        if length == 0 || length > types::MAX_FEED_BYTES.max(types::MAX_CALL_BODY) + 1 {
            return Err(PipeError::InvalidFrame);
        }
        let mut kind = [0];
        recv.read_exact(&mut kind)
            .await
            .map_err(|_| PipeError::NotReady)?;
        let limit = match kind[0] {
            1 | 2 => types::MAX_CALL_BODY,
            3 => types::MAX_FEED_BYTES,
            _ => return Err(PipeError::InvalidFrame),
        };
        if length - 1 > limit {
            return Err(PipeError::InvalidFrame);
        }
        let mut bytes = vec![0; length - 1];
        recv.read_exact(&mut bytes)
            .await
            .map_err(|_| PipeError::NotReady)?;
        let frame = match kind[0] {
            1 => ApplicationFrame::Call(types::decode_request(&bytes).map_err(|_| PipeError::InvalidFrame)?),
            2 => ApplicationFrame::Reply(types::decode_reply(&bytes).map_err(|_| PipeError::InvalidFrame)?),
            3 => ApplicationFrame::Feed(types::decode_feed(&bytes).map_err(|_| PipeError::InvalidFrame)?),
            _ => return Err(PipeError::InvalidFrame),
        };
        return Ok(IncomingFrame::Application(frame));
    }
    if usize::from(length) != FRAME_LEN {
        return Err(PipeError::InvalidFrame);
    }
    let mut bytes = [0; FRAME_LEN];
    recv.read_exact(&mut bytes)
        .await
        .map_err(|_| PipeError::NotReady)?;
    Frame::decode(bytes).map(IncomingFrame::Proof)
}

async fn write_frame(send: &mut PeerPipeSend, frame: Frame) -> Result<(), PipeError> {
    send.write_all(&frame.encode())
        .await
        .map_err(|_| PipeError::NotReady)
}

/// A valid receipt from the named peer for a completed attempt.
#[derive(Clone, Debug)]
pub struct PeerProof {
    pub peer: MachineIssuerId,
    pub attempt: Uuid,
}

/// Opaque identity of one installed pipe, distinct from its peer identity.
#[derive(Clone)]
pub struct PipeConnection(mpsc::Sender<Command>);

impl PipeConnection {
    /// Whether two handles identify the same installed pipe.
    pub fn same_connection(&self, other: &Self) -> bool {
        self.0.same_channel(&other.0)
    }

    /// Sends on this exact pipe, never on a replacement installed for the same peer.
    pub(super) async fn send_application(&self, frame: ApplicationFrame) -> Result<(), PipeError> {
        let bytes = frame.encode()?;
        let (reply, result) = oneshot::channel();
        self.0
            .send(Command::Application(bytes, reply))
            .await
            .map_err(|_| PipeError::NotReady)?;
        result.await.map_err(|_| PipeError::NotReady)?
    }
}

/// Loss of a specific installed pipe, including replacement by a newer pipe.
#[derive(Clone)]
pub struct PipeLoss {
    pub peer: MachineIssuerId,
    pub connection: PipeConnection,
}

/// A matched pong, retained until the application confirms both checks.
pub struct PipeAttempt {
    nonce: Uuid,
    commands: mpsc::Sender<Command>,
}

impl PipeAttempt {
    /// Sends the receipt after the application has confirmed both checks.
    pub async fn confirm(self) -> Result<(), PipeError> {
        let (reply, result) = oneshot::channel();
        self.commands
            .send(Command::Confirm(self.nonce, reply))
            .await
            .map_err(|_| PipeError::NotReady)?;
        result.await.map_err(|_| PipeError::NotReady)?
    }
}

enum Command {
    Ping(Uuid, oneshot::Sender<Result<(), PipeError>>),
    Confirm(Uuid, oneshot::Sender<Result<(), PipeError>>),
    Application(Vec<u8>, oneshot::Sender<Result<(), PipeError>>),
}

struct Entry {
    commands: mpsc::Sender<Command>,
    cancel: watch::Sender<bool>,
}

/// The installed host side: Aves Auth decides who may use it.
#[derive(Clone)]
struct Host {
    auth: Arc<dyn AuthSudoService>,
    admission: watch::Receiver<u64>,
    pipe: Arc<PipeHost>,
}

impl Host {
    /// Reads whether Aves grants the peer every operation, and follows later grant changes.
    /// Sharing peers hold a closed operation list and never qualify; a failed or slow read refuses.
    async fn grant(&self, peer: &MachineIssuerId) -> (watch::Receiver<u64>, bool) {
        let mut admission = self.admission.clone();
        drop(admission.borrow_and_update());
        let read = self
            .auth
            .read_peer_grants(ReadPeerGrantsInput { peer: peer.clone() });
        let allowed = timeout(Duration::from_secs(3), read)
            .await
            .is_ok_and(|grants| grants.is_ok_and(|grants| grants.effective.operations == OperationGrants::All));
        (admission, allowed)
    }
}

struct State {
    peers: Mutex<HashMap<MachineIssuerId, Entry>>,
    changed: watch::Sender<()>,
    proofs: broadcast::Sender<PeerProof>,
    losses: broadcast::Sender<PipeLoss>,
    host: Mutex<Option<Host>>,
    consumer: Mutex<Option<mpsc::Sender<(MachineIssuerId, ApplicationFrame)>>>,
}

struct InstalledGuard {
    state: Arc<State>,
    peer: MachineIssuerId,
    identity: mpsc::Sender<Command>,
    admission: watch::Receiver<u64>,
    allowed: bool,
}

impl ConnectionGuard for InstalledGuard {
    fn is_current(&self) -> bool {
        if !self.allowed || self.admission.has_changed().unwrap_or(true) {
            return false;
        }
        self.state
            .peers
            .lock()
            .ok()
            .and_then(|peers| {
                peers
                    .get(&self.peer)
                    .map(|entry| entry.commands.same_channel(&self.identity))
            })
            .unwrap_or(false)
    }
}

/// Process-lifetime consumer of Machine's peer pipes.
#[derive(Clone)]
pub struct PipeBridge {
    state: Arc<State>,
}

/// The running services the host side of the pipe calls into.
pub struct PipeHostServices {
    pub gate: Arc<dyn hades::gate::GateSudoService>,
    pub auth: Arc<dyn AuthSudoService>,
    pub project: Arc<dyn ProjectSudoService>,
    pub ticket: Arc<dyn TicketSudoService>,
    pub reviews: Arc<dyn ReviewSudoService>,
    pub requests: BusRpcContext,
    pub admission: watch::Receiver<u64>,
    pub bridge: DiscussBridge,
    pub store: Store,
    pub roots: ProfileRoots,
    pub terminal_factory: Arc<dyn TerminalFactory>,
    pub build_links: BuildLinkBridge,
}

impl PipeBridge {
    /// Installs the sole Machine pipe consumer. Construct within a Tokio runtime.
    pub fn new(machine: &MachinePeerServices) -> Self {
        let state = Arc::new(State {
            peers: Mutex::new(HashMap::new()),
            changed: watch::channel(()).0,
            proofs: broadcast::channel(64).0,
            losses: broadcast::channel(64).0,
            host: Mutex::new(None),
            consumer: Mutex::new(None),
        });
        let consumer = state.clone();
        machine.register_pipe_consumer(move |pipe| install(consumer.clone(), pipe));
        Self { state }
    }

    /// Subscribes to host-side proof completion events.
    pub fn subscribe_proofs(&self) -> broadcast::Receiver<PeerProof> {
        self.state.proofs.subscribe()
    }

    /// Observe loss and replacement of installed pipe identities.
    pub fn subscribe_losses(&self) -> broadcast::Receiver<PipeLoss> {
        self.state.losses.subscribe()
    }

    /// Capture the identity currently installed for a peer.
    pub fn connection(&self, peer: &MachineIssuerId) -> Option<PipeConnection> {
        self.state
            .peers
            .lock()
            .ok()?
            .get(peer)
            .map(|entry| PipeConnection(entry.commands.clone()))
    }

    /// Installs the host side over the already-running services and bridge.
    pub fn install_user_host(&self, services: PipeHostServices) -> Result<(), PipeError> {
        let PipeHostServices {
            gate,
            auth,
            project,
            ticket,
            reviews,
            requests,
            admission,
            bridge,
            store,
            roots,
            terminal_factory,
            build_links,
        } = services;
        let terminals = TerminalRegistry::new(terminal_factory, auth.clone(), admission.clone());
        let pipe = Arc::new(PipeHost {
            gate,
            project,
            ticket,
            reviews,
            requests,
            bridge,
            store,
            roots,
            terminals,
            build_links,
        });
        *self.state.host.lock().map_err(|_| PipeError::NotReady)? = Some(Host { auth, admission, pipe });
        Ok(())
    }

    /// Replaces the client-side application consumer.
    pub fn install_consumer(
        &self,
        consumer: mpsc::Sender<(MachineIssuerId, ApplicationFrame)>,
    ) -> Result<(), PipeError> {
        *self
            .state
            .consumer
            .lock()
            .map_err(|_| PipeError::NotReady)? = Some(consumer);
        Ok(())
    }

    /// Sends one bounded application frame to a connected peer.
    pub async fn send_application(&self, peer: &MachineIssuerId, frame: ApplicationFrame) -> Result<(), PipeError> {
        let bytes = frame.encode()?;
        let commands = self
            .state
            .peers
            .lock()
            .map_err(|_| PipeError::NotReady)?
            .get(peer)
            .map(|entry| entry.commands.clone())
            .ok_or(PipeError::NotReady)?;
        let (reply, result) = oneshot::channel();
        commands
            .send(Command::Application(bytes, reply))
            .await
            .map_err(|_| PipeError::NotReady)?;
        result.await.map_err(|_| PipeError::NotReady)?
    }

    /// Waits for an installed pipe other than the failed connection, without polling.
    pub async fn wait_ready(
        &self,
        peer: &MachineIssuerId,
        previous: Option<&PipeConnection>,
        bound: Duration,
    ) -> Result<(), PipeError> {
        let mut changed = self.state.changed.subscribe();
        timeout(bound, async {
            loop {
                if self
                    .connection(peer)
                    .is_some_and(|current| previous.is_none_or(|old| !old.same_connection(&current)))
                {
                    return Ok(());
                }
                changed.changed().await.map_err(|_| PipeError::NotReady)?;
            }
        })
        .await
        .map_err(|_| PipeError::Timeout)?
    }

    /// Sends a fresh ping and waits for its matching pong, bounded by `bound`.
    pub async fn ping(&self, peer: &MachineIssuerId, bound: Duration) -> Result<PipeAttempt, PipeError> {
        let commands = self
            .state
            .peers
            .lock()
            .map_err(|_| PipeError::NotReady)?
            .get(peer)
            .map(|entry| entry.commands.clone())
            .ok_or(PipeError::NotReady)?;
        let nonce = Uuid::new_v4();
        let (reply, result) = oneshot::channel();
        timeout(bound, async {
            commands
                .send(Command::Ping(nonce, reply))
                .await
                .map_err(|_| PipeError::NotReady)?;
            result.await.map_err(|_| PipeError::NotReady)??;
            Ok(PipeAttempt { nonce, commands })
        })
        .await
        .map_err(|_| PipeError::Timeout)?
    }
}

fn install(state: Arc<State>, pipe: PeerPipe) {
    let (commands, receiver) = mpsc::channel(16);
    let (cancel, cancelled) = watch::channel(false);
    let peer = pipe.peer.clone();
    if let Ok(mut peers) = state.peers.lock() {
        if let Some(old) = peers.insert(
            peer.clone(),
            Entry {
                commands: commands.clone(),
                cancel,
            },
        ) {
            old.cancel.send_replace(true);
            let _ = state.losses.send(PipeLoss {
                peer: peer.clone(),
                connection: PipeConnection(old.commands),
            });
        }
    } else {
        return;
    }
    state.changed.send_replace(());
    tokio::spawn(run_pipe(state, pipe, commands, receiver, cancelled));
}

/// Forwards one subscription's updates to the pipe writer until it ends or is refused.
/// `source` is `None` for a peer Aves does not grant the host side to.
async fn forward_feed(
    source: Option<Arc<PipeHost>>,
    selection: FeedSelection,
    peer: MachineIssuerId,
    guard: InstalledGuard,
    (generation, subscription): (u64, Uuid),
    outgoing: mpsc::Sender<OutgoingFrame>,
    feed_guard: FeedGuard,
) {
    let FeedGuard {
        cancelled,
        _keepalive: identity,
    } = feed_guard;
    let framed = |bytes| OutgoingFrame::Frame {
        bytes,
        guard: Some(FeedGuard {
            cancelled: cancelled.clone(),
            _keepalive: identity.clone(),
        }),
    };
    let refused = |error: FeedError| {
        let refusal = error.into();
        framed(
            ApplicationFrame::Feed(FeedMessage::Refused {
                generation,
                subscription,
                refusal,
            })
            .encode(),
        )
    };
    let subscribed = match source {
        Some(host) => host.subscribe(selection, &peer, &guard).await,
        None => Err(FeedError::NotAuthorized),
    };
    match subscribed {
        Err(error) => {
            let _ = outgoing.send(refused(error)).await;
        }
        Ok(mut updates) => {
            while let Some(update) = updates.recv().await {
                let message = FeedMessage::Update {
                    generation,
                    subscription,
                    update,
                };
                let frame = match encode_feed(&message) {
                    Ok(body) => framed(Ok(application_frame(FEED_KIND, &body))),
                    Err(error) => {
                        let _ = outgoing.send(refused(error)).await;
                        break;
                    }
                };
                if outgoing.send(frame).await.is_err() {
                    break;
                }
            }
        }
    }
    let _ = outgoing
        .send(OutgoingFrame::End { subscription, identity })
        .await;
}

async fn run_pipe(
    state: Arc<State>,
    pipe: PeerPipe,
    identity: mpsc::Sender<Command>,
    mut commands: mpsc::Receiver<Command>,
    mut cancelled: watch::Receiver<bool>,
) {
    let PeerPipe {
        peer,
        mut send,
        mut recv,
    } = pipe;
    let (frames, mut incoming) = mpsc::channel(16);
    let reader = tokio::spawn(async move {
        loop {
            let frame = read_frame(&mut recv).await;
            let failed = frame.is_err();
            if frames.send(frame).await.is_err() || failed {
                break;
            }
        }
    });
    let mut outstanding = None;
    let mut pending: Option<(Uuid, oneshot::Sender<Result<(), PipeError>>)> = None;
    let mut confirmed = None;
    let (outgoing, mut application_outgoing) = mpsc::channel::<OutgoingFrame>(16);
    let mut tasks = JoinSet::new();
    let mut subscriptions: HashMap<Uuid, (u64, AbortHandle, watch::Sender<bool>)> = HashMap::new();
    let mut grant: Option<(watch::Receiver<u64>, bool)> = None;
    let mut remote_builds = false;
    loop {
        tokio::select! {
            biased;
            _ = cancelled.changed() => break,
            changed = async {
                match grant.as_mut() {
                    Some((admission, _)) => admission.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            } => {
                let host = state.host.lock().ok().and_then(|host| host.clone());
                let Some(host) = host.filter(|_| changed) else { break; };
                let next = host.grant(&peer).await;
                if !next.1 {
                    for (_, (_, handle, cancel)) in subscriptions.drain() {
                        cancel.send_replace(true);
                        handle.abort();
                    }
                }
                grant = Some(next);
            },
            result = tasks.join_next(), if !tasks.is_empty() => {
                match result {
                    Some(Err(error)) if !error.is_cancelled() => break,
                    _ => {}
                }
            },
            frame = application_outgoing.recv() => match frame {
                Some(OutgoingFrame::End { subscription, identity }) => {
                    if subscriptions.get(&subscription).is_some_and(|(_, _, current)| current.same_channel(&identity)) {
                        subscriptions.remove(&subscription);
                    }
                },
                Some(OutgoingFrame::Frame { bytes: Ok(bytes), guard }) => {
                    if guard.is_some_and(|guard| *guard.cancelled.borrow()) {
                        continue;
                    }
                    if let Err(error) = send.write_all(&bytes).await {
                        tracing::debug!(?peer, %error, "Peer pipe outbound frame write failed");
                        break;
                    }
                },
                Some(OutgoingFrame::Frame { bytes: Err(error), .. }) => {
                    tracing::debug!(?peer, %error, "Peer pipe could not encode an outbound frame");
                    break;
                },
                _ => break,
            },
            command = commands.recv() => match command {
                Some(Command::Ping(nonce, reply)) => {
                    if write_frame(&mut send, Frame::Ping(nonce)).await.is_err() { break; }
                    confirmed = None;
                    pending = Some((nonce, reply));
                }
                Some(Command::Confirm(nonce, reply)) => {
                    if confirmed != Some(nonce) { let _ = reply.send(Err(PipeError::NotReady)); continue; }
                    if write_frame(&mut send, Frame::Receipt(nonce)).await.is_err() { break; }
                    confirmed = None;
                    let _ = reply.send(Ok(()));
                }
                Some(Command::Application(bytes, reply)) => {
                    let result = send.write_all(&bytes).await.map_err(|_| PipeError::NotReady);
                    let failed = result.is_err();
                    let _ = reply.send(result);
                    if failed { break; }
                }
                None => break,
            },
            frame = incoming.recv() => match frame {
                Some(Ok(IncomingFrame::Proof(Frame::Ping(nonce)))) => {
                    if write_frame(&mut send, Frame::Pong(nonce)).await.is_err() { break; }
                    outstanding = Some(nonce);
                }
                Some(Ok(IncomingFrame::Proof(Frame::Pong(nonce)))) => {
                    if pending.as_ref().is_some_and(|(expected, _)| *expected == nonce)
                        && let Some((_, reply)) = pending.take()
                        && reply.send(Ok(())).is_ok()
                    {
                        confirmed = Some(nonce);
                    }
                }
                Some(Ok(IncomingFrame::Proof(Frame::Receipt(nonce)))) => {
                    if outstanding == Some(nonce) {
                        outstanding = None;
                        let _ = state.proofs.send(PeerProof { peer: peer.clone(), attempt: nonce });
                    } else {
                        tracing::debug!(?peer, "Ignored stale or unsolicited peer proof receipt");
                    }
                }
                Some(Ok(IncomingFrame::Application(ApplicationFrame::Call(request)))) => {
                    let host = state.host.lock().ok().and_then(|host| host.clone());
                    let Some(host) = host else { break; };
                    if tasks.len() >= 64 { break; }
                    if grant.is_none() { grant = Some(host.grant(&peer).await); }
                    let allowed = grant.as_ref().is_some_and(|(_, allowed)| *allowed);
                    if allowed && matches!(&request.call, types::Call::ListBuildRuns { remote_builds: true, .. }) {
                        remote_builds = true;
                    }
                    let capable = remote_builds;
                    let outgoing = outgoing.clone();
                    let call_peer = peer.clone();
                    let (admission, grant_allowed) = grant.as_ref().expect("grant was initialized");
                    let guard = InstalledGuard { state: state.clone(), peer: peer.clone(), identity: identity.clone(), admission: admission.clone(), allowed: *grant_allowed };
                    tasks.spawn(async move {
                        let reply = if allowed {
                            host.pipe.handle(request, capable, &call_peer, Arc::new(guard)).await
                        } else {
                            CallReply {
                                correlation_id: request.correlation_id,
                                generation: request.generation,
                                result: CallResult::NotAuthorized,
                                features: Some(HOST_FEATURES),
                            }
                        };
                        let _ = outgoing.send(OutgoingFrame::Frame { bytes: ApplicationFrame::Reply(reply).encode(), guard: None }).await;
                    });
                }
                Some(Ok(IncomingFrame::Application(ApplicationFrame::Feed(FeedMessage::Subscribe { generation, subscription, selection })))) => {
                    let host = state.host.lock().ok().and_then(|host| host.clone());
                    let Some(host) = host else { break; };
                    if grant.is_none() { grant = Some(host.grant(&peer).await); }
                    let allowed = grant.as_ref().is_some_and(|(_, allowed)| *allowed);
                    if tasks.len() >= 64 || (subscriptions.len() >= 64 && !subscriptions.contains_key(&subscription)) { break; }
                    if let Some((_, old, cancel)) = subscriptions.remove(&subscription) {
                        cancel.send_replace(true);
                        old.abort();
                    }
                    let (cancel, cancelled) = watch::channel(false);
                    let source = allowed.then(|| host.pipe.clone());
                    let ids = (generation, subscription);
                    let (admission, allowed) = grant.as_ref().expect("grant was initialized");
                    let guard = InstalledGuard { state: state.clone(), peer: peer.clone(), identity: identity.clone(), admission: admission.clone(), allowed: *allowed };
                    let feed_guard = FeedGuard { cancelled, _keepalive: cancel.clone() };
                    let handle = tasks.spawn(forward_feed(source, selection, peer.clone(), guard, ids, outgoing.clone(), feed_guard));
                    subscriptions.insert(subscription, (generation, handle, cancel));
                }
                Some(Ok(IncomingFrame::Application(ApplicationFrame::Feed(FeedMessage::Unsubscribe { generation, subscription })))) => {
                    if subscriptions.get(&subscription).is_some_and(|(current, _, _)| *current == generation)
                        && let Some((_, handle, cancel)) = subscriptions.remove(&subscription) {
                            cancel.send_replace(true);
                            handle.abort();
                        }
                }
                Some(Ok(IncomingFrame::Application(frame @ (ApplicationFrame::Reply(_) | ApplicationFrame::Feed(FeedMessage::Update { .. } | FeedMessage::Refused { .. }))))) => {
                    let consumer = match state.consumer.lock() {
                        Ok(consumer) => consumer.clone(),
                        Err(_) => None,
                    };
                    let Some(consumer) = consumer else {
                        tracing::debug!(?peer, "Closing peer pipe without an installed consumer");
                        break;
                    };
                    // Backpressure the pipe instead of disconnecting when a burst fills the inbox.
                    tokio::select! {
                        biased;
                        _ = cancelled.changed() => break,
                        delivered = consumer.send((peer.clone(), frame)) => {
                            if delivered.is_err() {
                                tracing::debug!(?peer, "Peer pipe consumer closed");
                                break;
                            }
                        }
                    }
                }
                Some(Err(error)) => { tracing::debug!(?peer, %error, "Peer pipe ended"); break; }
                None => break,
            }
        }
    }
    reader.abort();
    if let Ok(mut peers) = state.peers.lock()
        && peers
            .get(&peer)
            .is_some_and(|entry| entry.commands.same_channel(&identity))
    {
        peers.remove(&peer);
        state.changed.send_replace(());
        let _ = state.losses.send(PipeLoss {
            peer,
            connection: PipeConnection(identity),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{ConnectionGuard, Entry, FRAME_LEN, Frame, InstalledGuard, State, encode_feed};
    use crate::pipe::types::{self, BuildOutput, FeedMessage, FeedUpdate};
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };
    use tokio::sync::{broadcast, mpsc, watch};
    use uuid::Uuid;

    #[test]
    fn guard_tracks_replacement_and_removal() {
        let peer = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
            .parse()
            .unwrap();
        let (commands, _receiver) = mpsc::channel(1);
        let state = Arc::new(State {
            peers: Mutex::new(HashMap::new()),
            changed: watch::channel(()).0,
            proofs: broadcast::channel(1).0,
            losses: broadcast::channel(1).0,
            host: Mutex::new(None),
            consumer: Mutex::new(None),
        });
        let (_admission_tx, admission) = watch::channel(0);
        let guard = InstalledGuard {
            state: state.clone(),
            peer,
            identity: commands.clone(),
            admission,
            allowed: true,
        };
        assert!(!guard.is_current());
        state.peers.lock().unwrap().insert(
            guard.peer.clone(),
            Entry {
                commands,
                cancel: watch::channel(false).0,
            },
        );
        assert!(guard.is_current());
        _admission_tx.send_replace(1);
        assert!(!guard.is_current());
        let refreshed = InstalledGuard {
            state: state.clone(),
            peer: guard.peer.clone(),
            identity: guard.identity.clone(),
            admission: _admission_tx.subscribe(),
            allowed: true,
        };
        assert!(refreshed.is_current());
        let denied = InstalledGuard {
            state: state.clone(),
            peer: guard.peer.clone(),
            identity: guard.identity.clone(),
            admission: _admission_tx.subscribe(),
            allowed: false,
        };
        assert!(!denied.is_current());
        state.peers.lock().unwrap().insert(
            guard.peer.clone(),
            Entry {
                commands: mpsc::channel(1).0,
                cancel: watch::channel(false).0,
            },
        );
        assert!(!refreshed.is_current());
        assert!(!guard.is_current());
        state.peers.lock().unwrap().remove(&guard.peer);
        assert!(!guard.is_current());
    }

    #[test]
    fn frames_round_trip_and_reject_unknown_kind() {
        let nonce = Uuid::from_bytes([7; 16]);
        for frame in [Frame::Ping(nonce), Frame::Pong(nonce), Frame::Receipt(nonce)] {
            let encoded = frame.encode();
            assert_eq!(u16::from_be_bytes([encoded[0], encoded[1]]) as usize, FRAME_LEN);
            let mut body = [0; FRAME_LEN];
            body.copy_from_slice(&encoded[2..]);
            assert_eq!(Frame::decode(body).unwrap(), frame);
        }
        assert!(Frame::decode([0; FRAME_LEN]).is_err());
    }

    #[test]
    fn build_output_is_bounded_after_json_escaping() {
        let run = Uuid::new_v4();
        let message = FeedMessage::Update {
            generation: u64::MAX,
            subscription: Uuid::new_v4(),
            update: FeedUpdate::BuildOutput {
                run,
                tail: BuildOutput {
                    stdout: "\u{0}".repeat(256 * 1024),
                    stderr: String::from_utf8_lossy(&vec![0xff; 256 * 1024]).into_owned(),
                    unavailable: false,
                    watch_failed: true,
                },
            },
        };
        let encoded = encode_feed(&message).unwrap();
        assert!(encoded.len() <= types::MAX_FEED_BYTES);
        let FeedMessage::Update {
            update: FeedUpdate::BuildOutput { run: decoded, tail },
            ..
        } = types::decode_feed(&encoded).unwrap()
        else {
            panic!("expected output")
        };
        assert_eq!(decoded, run);
        assert!(!tail.stdout.is_empty());
        assert!(!tail.stderr.is_empty());
        assert!(tail.watch_failed);
    }
}
