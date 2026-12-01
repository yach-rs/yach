//! Peer-scoped connectivity proof over Machine's admitted pipe.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use aves::{
    auth::MachineIssuerId,
    machine::{MachinePeerServices, PeerPipe, PeerPipeRecv, PeerPipeSend},
};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    time::timeout,
};
use uuid::Uuid;

use crate::errors::PipeError;

const FRAME_LEN: usize = 17;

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

async fn read_frame(recv: &mut PeerPipeRecv) -> Result<Frame, PipeError> {
    let mut length = [0; 2];
    recv.read_exact(&mut length)
        .await
        .map_err(|_| PipeError::NotReady)?;
    if usize::from(u16::from_be_bytes(length)) != FRAME_LEN {
        return Err(PipeError::InvalidFrame);
    }
    let mut bytes = [0; FRAME_LEN];
    recv.read_exact(&mut bytes)
        .await
        .map_err(|_| PipeError::NotReady)?;
    Frame::decode(bytes)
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
}

struct Entry {
    commands: mpsc::Sender<Command>,
    cancel: watch::Sender<bool>,
}

struct State {
    peers: Mutex<HashMap<MachineIssuerId, Entry>>,
    changed: watch::Sender<()>,
    proofs: broadcast::Sender<PeerProof>,
}

/// Process-lifetime consumer of Machine's peer pipes.
#[derive(Clone)]
pub struct PipeBridge {
    state: Arc<State>,
}

impl PipeBridge {
    /// Installs the sole Machine pipe consumer. Construct within a Tokio runtime.
    pub fn new(machine: &MachinePeerServices) -> Self {
        let state = Arc::new(State {
            peers: Mutex::new(HashMap::new()),
            changed: watch::channel(()).0,
            proofs: broadcast::channel(64).0,
        });
        let consumer = state.clone();
        machine.register_pipe_consumer(move |pipe| install(consumer.clone(), pipe));
        Self { state }
    }

    /// Subscribes to host-side proof completion events.
    pub fn subscribe_proofs(&self) -> broadcast::Receiver<PeerProof> {
        self.state.proofs.subscribe()
    }

    /// Waits for the selected peer without polling, for at most `bound`.
    pub async fn wait_ready(&self, peer: &MachineIssuerId, bound: Duration) -> Result<(), PipeError> {
        let mut changed = self.state.changed.subscribe();
        timeout(bound, async {
            loop {
                if self
                    .state
                    .peers
                    .lock()
                    .map_err(|_| PipeError::NotReady)?
                    .contains_key(peer)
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
        }
    } else {
        return;
    }
    state.changed.send_replace(());
    tokio::spawn(run_pipe(state, pipe, commands, receiver, cancelled));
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
    loop {
        tokio::select! {
            _ = cancelled.changed() => break,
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
                None => break,
            },
            frame = incoming.recv() => match frame {
                Some(Ok(Frame::Ping(nonce))) => {
                    if write_frame(&mut send, Frame::Pong(nonce)).await.is_err() { break; }
                    outstanding = Some(nonce);
                }
                Some(Ok(Frame::Pong(nonce))) => {
                    if pending.as_ref().is_some_and(|(expected, _)| *expected == nonce)
                        && let Some((_, reply)) = pending.take()
                        && reply.send(Ok(())).is_ok()
                    {
                        confirmed = Some(nonce);
                    }
                }
                Some(Ok(Frame::Receipt(nonce))) => {
                    if outstanding == Some(nonce) {
                        outstanding = None;
                        let _ = state.proofs.send(PeerProof { peer: peer.clone(), attempt: nonce });
                    } else {
                        tracing::debug!(?peer, "Ignored stale or unsolicited peer proof receipt");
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
    }
}

#[cfg(test)]
mod tests {
    use super::{FRAME_LEN, Frame};
    use uuid::Uuid;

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
}
