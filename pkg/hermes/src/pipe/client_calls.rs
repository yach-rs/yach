//! The client's end of the pipe's calls: sends each call to the selected host and settles
//! it with the host's reply.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aves::auth::{AuthSudoService, MachineIssuerId, PairingOwner};
use aves::bus::BusRpcContext;
use aves::machine::MachinePeerServices;
use corv::DiscussSessionId;
use hades::ticket::TicketId;
use tokio::sync::{broadcast, mpsc, oneshot};
use uuid::Uuid;

use crate::errors::{CallError, PipeError};

use super::client_feeds::{ConnectionPhase, Following, HostSelection, ProvenPipe};
use super::host_calls::ChatWorkspaceFiles;
use super::payloads::{
    HostFeatures, MAX_TERMINAL_COLUMNS, MAX_TERMINAL_INPUT_BYTES, MAX_TERMINAL_INPUT_ITEMS, MAX_TERMINAL_ROWS,
    TerminalAppRun, TerminalInputItem, TerminalRefusal, TerminalSessionId, TerminalSize,
};
use super::transport::{ApplicationFrame, PipeBridge, PipeConnection};
use super::types::{
    Call, CallReply, CallRequest, CallResult, CallSuccess, FeedMessage, HostBinding, NotificationSignal,
};

const MAX_IN_FLIGHT: usize = 64;
const REPLY_WAIT: Duration = Duration::from_secs(30);

async fn dispatch_bound<F, Fut>(
    current: Option<HostBinding>,
    binding: &HostBinding,
    send: F,
) -> Result<CallSuccess, CallError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<CallSuccess, CallError>>,
{
    if current.as_ref() != Some(binding) {
        return Err(CallError::StaleGeneration);
    }
    send().await
}

/// A pipe call awaiting its reply from the host it was sent to.
struct PendingCall {
    generation: u64,
    host: MachineIssuerId,
    reply: oneshot::Sender<Result<CallReply, CallError>>,
}

#[derive(Default)]
struct Discovery {
    connection: Option<PipeConnection>,
    features: Option<HostFeatures>,
    waiters: Option<Vec<oneshot::Sender<Result<HostFeatures, CallError>>>>,
}

impl Discovery {
    fn join(&mut self) -> (oneshot::Receiver<Result<HostFeatures, CallError>>, bool) {
        let (sender, receiver) = oneshot::channel();
        let start = self.waiters.is_none();
        self.waiters.get_or_insert_with(Vec::new).push(sender);
        (receiver, start)
    }

    fn finish(&mut self, reply: Result<CallReply, CallError>, current: bool) {
        let features = if current && let Ok(reply) = reply {
            let features = reply.features.unwrap_or_default();
            self.features = Some(features);
            Some(features)
        } else {
            None
        };
        for waiter in self.waiters.take().unwrap_or_default() {
            let _ = waiter.send(features.ok_or(CallError::SupportUnknown));
        }
    }
}

struct QueuedInput {
    binding: HostBinding,
    session: TerminalSessionId,
    items: Vec<TerminalInputItem>,
    reply: oneshot::Sender<Result<(), CallError>>,
}

#[derive(Default)]
struct InputQueue {
    entries: VecDeque<QueuedInput>,
    items: usize,
    running: bool,
}

impl InputQueue {
    fn push(&mut self, entry: QueuedInput) -> Result<bool, CallError> {
        if self.items + entry.items.len() > MAX_TERMINAL_INPUT_ITEMS {
            return Err(CallError::Capacity);
        }
        self.items += entry.items.len();
        self.entries.push_back(entry);
        let start = !self.running;
        self.running = true;
        Ok(start)
    }

    fn discard(&mut self, error: &CallError) {
        for entry in self.entries.drain(..) {
            let _ = entry.reply.send(Err(copy_error(error)));
        }
        self.items = 0;
        self.running = false;
    }
}

#[derive(Default)]
struct ResizeQueue {
    pending: Option<(HostBinding, TerminalSessionId, TerminalSize)>,
    waiters: Vec<oneshot::Sender<Result<(), CallError>>>,
    running: bool,
}

impl ResizeQueue {
    fn replace(&mut self, binding: HostBinding, session: TerminalSessionId, size: TerminalSize) {
        self.pending = Some((binding, session, size));
    }
}

fn copy_error(error: &CallError) -> CallError {
    match error {
        CallError::NotReady => CallError::NotReady,
        CallError::Capacity => CallError::Capacity,
        CallError::NotAuthorized => CallError::NotAuthorized,
        CallError::Host => CallError::Host,
        CallError::OutcomeUnknown => CallError::OutcomeUnknown,
        CallError::TransportUnavailable => CallError::TransportUnavailable,
        CallError::StaleGeneration => CallError::StaleGeneration,
        CallError::Unsupported => CallError::Unsupported,
        CallError::SupportUnknown => CallError::SupportUnknown,
    }
}

fn valid_size(size: TerminalSize) -> bool {
    size.columns > 0 && size.rows > 0 && size.columns <= MAX_TERMINAL_COLUMNS && size.rows <= MAX_TERMINAL_ROWS
}

fn terminal_accepted(success: CallSuccess) -> Result<(), CallError> {
    match success {
        CallSuccess::TerminalAccepted => Ok(()),
        CallSuccess::TerminalRefused {
            refusal: TerminalRefusal::Capacity,
        } => Err(CallError::Capacity),
        CallSuccess::TerminalRefused {
            refusal: TerminalRefusal::NotOwned,
        } => Err(CallError::NotAuthorized),
        CallSuccess::TerminalRefused {
            refusal: TerminalRefusal::NotSupported,
        } => Err(CallError::Unsupported),
        _ => Err(CallError::Host),
    }
}

fn valid_items(items: &[TerminalInputItem]) -> bool {
    !items.is_empty()
        && items.len() <= MAX_TERMINAL_INPUT_ITEMS
        && items
            .iter()
            .map(|item| match item {
                TerminalInputItem::Text(text) => text.len(),
                TerminalInputItem::Key(_) => 0,
            })
            .sum::<usize>()
            <= MAX_TERMINAL_INPUT_BYTES
}

fn required_feature(call: &Call) -> Option<u8> {
    match call {
        Call::OpenTerminal { .. }
        | Call::TerminalInput { .. }
        | Call::ResizeTerminal { .. }
        | Call::CloseTerminal { .. }
        | Call::ListRepositoryFolder { .. }
        | Call::ReadRepositoryFile { .. }
        | Call::ListLinkedPhaseSets { .. } => Some(0),
        Call::EnsureScopeSession { .. } | Call::OpenResearcherSession { .. } => Some(1),
        Call::ReadNamedMachines { .. } => Some(3),
        Call::ListBuildLinks { .. }
        | Call::SaveBuild { .. }
        | Call::DeleteBuild { .. }
        | Call::LinkBuild { .. }
        | Call::UnlinkBuild { .. } => Some(2),
        _ => None,
    }
}

/// The client's end of the pipe to its selected and proven host.
#[derive(Clone)]
pub struct PipeClient {
    pub(super) state: HostSelection,
    pub(super) pipe: PipeBridge,
    pub(super) machine: MachinePeerServices,
    pub(super) pairing_owner: PairingOwner,
    pub(super) auth: Arc<dyn AuthSudoService>,
    /// This machine's own bus, which the following store is built over.
    pub(super) requests: BusRpcContext,
    pending: Arc<Mutex<HashMap<Uuid, PendingCall>>>,
    pub(super) active: Arc<Mutex<ProvenPipe>>,
    pub(super) following: Arc<Mutex<Option<Following>>>,
    pub(super) notifications: broadcast::Sender<(u64, NotificationSignal)>,
    pub(super) app_run: TerminalAppRun,
    discovery: Arc<tokio::sync::Mutex<Discovery>>,
    input: Arc<Mutex<InputQueue>>,
    resize: Arc<Mutex<ResizeQueue>>,
}

impl PipeClient {
    /// Terminal API: `new_with_app_run`, `feature_support`, `open_terminal`,
    /// `send_terminal_input`, `resize_terminal`, `close_terminal`, `follow_terminal`,
    /// `unfollow_terminal` and `terminal_live`.
    /// Returns the discovered flags, or `None` while support is unknown.
    pub async fn feature_support(&self) -> Option<HostFeatures> {
        let (_, host) = self.proven()?;
        let connection = self.pipe.connection(&host)?;
        let state = self.discovery.lock().await;
        state
            .connection
            .as_ref()
            .filter(|old| old.same_connection(&connection))?;
        state.features
    }

    pub(super) async fn require_project(&self) -> Result<(), CallError> {
        self.require_feature(0).await
    }

    pub(super) async fn project_connection(&self) -> Result<PipeConnection, CallError> {
        self.require_project().await?;
        let discovery = self.discovery.lock().await;
        let (_, host) = self.proven().ok_or(CallError::StaleGeneration)?;
        let connection = self
            .pipe
            .connection(&host)
            .ok_or(CallError::TransportUnavailable)?;
        if !discovery
            .connection
            .as_ref()
            .is_some_and(|known| known.same_connection(&connection))
        {
            return Err(CallError::SupportUnknown);
        }
        Ok(connection)
    }

    /// Discover the current connection's features, retrying unanswered probes.
    pub async fn discover_features(&self) -> Result<HostFeatures, CallError> {
        let (generation, host) = self.proven().ok_or(CallError::NotReady)?;
        let connection = self
            .pipe
            .connection(&host)
            .ok_or(CallError::TransportUnavailable)?;
        let mut state = self.discovery.lock().await;
        if self.proven() != Some((generation, host.clone()))
            || !self
                .pipe
                .connection(&host)
                .is_some_and(|current| current.same_connection(&connection))
        {
            return Err(CallError::SupportUnknown);
        }
        if !state
            .connection
            .as_ref()
            .is_some_and(|old| old.same_connection(&connection))
        {
            *state = Discovery {
                connection: Some(connection.clone()),
                ..Discovery::default()
            };
        }
        if let Some(features) = state.features {
            return Ok(features);
        }
        let (receiver, start) = state.join();
        if start {
            let client = self.clone();
            tokio::spawn(async move {
                let reply = client
                    .request_envelope_on(
                        generation,
                        host.clone(),
                        connection.clone(),
                        Call::ReadBuildRun { run_id: Uuid::nil() },
                    )
                    .await;
                let mut state = client.discovery.lock().await;
                if !state
                    .connection
                    .as_ref()
                    .is_some_and(|old| old.same_connection(&connection))
                {
                    return;
                }
                let current = client.proven() == Some((generation, host.clone()))
                    && client
                        .pipe
                        .connection(&host)
                        .is_some_and(|pipe| pipe.same_connection(&connection));
                state.finish(reply, current);
            });
        }
        drop(state);
        receiver.await.unwrap_or(Err(CallError::SupportUnknown))
    }

    async fn require_feature(&self, feature: u8) -> Result<(), CallError> {
        let features = self.discover_features().await?;
        let supported = match feature {
            0 => features.project,
            1 => features.scope_sessions,
            2 => features.builds,
            _ => features.machine_names,
        };
        if supported { Ok(()) } else { Err(CallError::Unsupported) }
    }

    async fn check_call(&self, call: &Call) -> Result<(), CallError> {
        match call {
            Call::OpenTerminal { size, .. } | Call::ResizeTerminal { size, .. } if !valid_size(*size) => {
                return Err(CallError::Capacity);
            }
            Call::TerminalInput { items, .. } if !valid_items(items) => return Err(CallError::Capacity),
            _ => {}
        }
        if let Some(feature) = required_feature(call) {
            self.require_feature(feature).await?;
        }
        Ok(())
    }

    /// Opens the project's terminal, returning the host's typed refusal if it declines.
    pub async fn open_terminal(
        &self,
        project_id: String,
        size: TerminalSize,
    ) -> Result<Result<(TerminalSessionId, TerminalSize), TerminalRefusal>, CallError> {
        match self
            .request(Call::OpenTerminal {
                app_run: self.app_run.clone(),
                project_id,
                size,
            })
            .await?
        {
            CallSuccess::TerminalOpened { session, size, .. } => Ok(Ok((session, size))),
            CallSuccess::TerminalRefused { refusal } => Ok(Err(refusal)),
            _ => Err(CallError::Host),
        }
    }

    /// Enqueues an ordered batch; capacity is refused before anything is dropped.
    pub async fn send_terminal_input(
        &self,
        session: TerminalSessionId,
        items: Vec<TerminalInputItem>,
    ) -> Result<(), CallError> {
        if !valid_items(&items) {
            return Err(CallError::Capacity);
        }
        let binding = self.proven_binding().ok_or(CallError::NotReady)?;
        let (reply, receive) = oneshot::channel();
        let start = {
            let mut queue = self.input.lock().map_err(|_| CallError::NotReady)?;
            queue.push(QueuedInput {
                binding,
                session,
                items,
                reply,
            })?
        };
        if start {
            let client = self.clone();
            tokio::spawn(async move {
                client.drain_terminal_input().await;
            });
        }
        receive.await.unwrap_or(Err(CallError::OutcomeUnknown))
    }

    async fn drain_terminal_input(&self) {
        loop {
            let entry = {
                let Ok(mut queue) = self.input.lock() else { return };
                match queue.entries.pop_front() {
                    Some(entry) => entry,
                    None => {
                        queue.running = false;
                        return;
                    }
                }
            };
            let count = entry.items.len();
            let result = self
                .request_bound(
                    &entry.binding,
                    Call::TerminalInput {
                        app_run: self.app_run.clone(),
                        session: entry.session,
                        items: entry.items,
                    },
                )
                .await
                .and_then(terminal_accepted);
            let failure = result.as_ref().err().map(copy_error);
            let _ = entry.reply.send(result);
            if let Ok(mut queue) = self.input.lock() {
                queue.items = queue.items.saturating_sub(count);
                if let Some(failure) = failure {
                    queue.discard(&failure);
                    return;
                }
            } else {
                return;
            }
        }
    }

    /// Resize a terminal within the shared grid bounds.
    pub async fn resize_terminal(&self, session: TerminalSessionId, size: TerminalSize) -> Result<(), CallError> {
        if !valid_size(size) {
            return Err(CallError::Capacity);
        }
        let binding = self.proven_binding().ok_or(CallError::NotReady)?;
        let (sender, receiver) = oneshot::channel();
        let start = {
            let mut queue = self.resize.lock().map_err(|_| CallError::NotReady)?;
            if queue.waiters.len() >= MAX_TERMINAL_INPUT_ITEMS {
                return Err(CallError::Capacity);
            }
            queue.replace(binding, session, size);
            queue.waiters.push(sender);
            let start = !queue.running;
            queue.running = true;
            start
        };
        if start {
            let client = self.clone();
            tokio::spawn(async move {
                client.drain_resizes().await;
            });
        }
        receiver.await.unwrap_or(Err(CallError::OutcomeUnknown))
    }

    async fn drain_resizes(&self) {
        loop {
            let (binding, session, size, waiters) = {
                let Ok(mut queue) = self.resize.lock() else { return };
                let Some((binding, session, size)) = queue.pending.take() else {
                    queue.running = false;
                    return;
                };
                (binding, session, size, std::mem::take(&mut queue.waiters))
            };
            let result = self
                .request_bound(
                    &binding,
                    Call::ResizeTerminal {
                        app_run: self.app_run.clone(),
                        session,
                        size,
                    },
                )
                .await
                .and_then(terminal_accepted);
            for waiter in waiters {
                let outcome = match &result {
                    Ok(()) => Ok(()),
                    Err(error) => Err(copy_error(error)),
                };
                let _ = waiter.send(outcome);
            }
        }
    }

    /// Close this application run's terminals on the host.
    pub async fn close_terminal(&self) -> Result<(), CallError> {
        self.request(Call::CloseTerminal {
            app_run: self.app_run.clone(),
        })
        .await
        .and_then(terminal_accepted)
    }
    /// List the selected conversation's host-local workspace files.
    pub async fn list_chat_files(
        &self,
        session: DiscussSessionId,
        project_id: Option<String>,
        ticket_id: Option<TicketId>,
        stage: Option<u32>,
    ) -> Result<ChatWorkspaceFiles, CallError> {
        match self
            .request(Call::ListChatFiles {
                session,
                project_id,
                ticket_id,
                stage,
            })
            .await?
        {
            CallSuccess::ChatFiles { files } => Ok(files),
            _ => Err(CallError::Host),
        }
    }

    /// Construct a client using the existing machine pipe.
    pub fn new(
        state: HostSelection,
        pipe: PipeBridge,
        machine: MachinePeerServices,
        pairing_owner: PairingOwner,
        auth: Arc<dyn AuthSudoService>,
        requests: BusRpcContext,
    ) -> Self {
        Self::new_with_app_run(
            state,
            pipe,
            machine,
            pairing_owner,
            auth,
            requests,
            TerminalAppRun::new(),
        )
    }

    /// Construct with a run identity shared across backend restarts.
    pub fn new_with_app_run(
        state: HostSelection,
        pipe: PipeBridge,
        machine: MachinePeerServices,
        pairing_owner: PairingOwner,
        auth: Arc<dyn AuthSudoService>,
        requests: BusRpcContext,
        app_run: TerminalAppRun,
    ) -> Self {
        Self {
            state,
            pipe,
            machine,
            pairing_owner,
            auth,
            requests,
            pending: Arc::default(),
            active: Arc::default(),
            following: Arc::default(),
            notifications: broadcast::channel(256).0,
            app_run,
            discovery: Arc::default(),
            input: Arc::default(),
            resize: Arc::default(),
        }
    }

    /// Install the single client-side pipe consumer: replies settle their calls and feed
    /// messages go to what the client follows.
    pub fn install_consumer(&self) -> Result<(), PipeError> {
        let (sender, mut receiver) = mpsc::channel(64);
        self.pipe.install_consumer(sender)?;
        let client = self.clone();
        tokio::spawn(async move {
            while let Some((host, frame)) = receiver.recv().await {
                match frame {
                    ApplicationFrame::Reply(reply) => client.receive_reply(&host, reply),
                    ApplicationFrame::Feed(FeedMessage::Refused {
                        subscription, refusal, ..
                    }) => client.refuse_followed(subscription, refusal),
                    ApplicationFrame::Feed(FeedMessage::Update {
                        generation,
                        subscription,
                        update,
                    }) => client.receive_followed(&host, generation, subscription, &update),
                    _ => {}
                }
            }
            client.connection_lost();
        });
        Ok(())
    }

    /// The selected host and its selection generation, while its proof stands.
    pub(super) fn proven(&self) -> Option<(u64, MachineIssuerId)> {
        let (generation, host, connection) = self.active.lock().ok()?.clone()?;
        let snapshot = self.state.snapshot();
        let selected = snapshot
            .selected_host
            .is_some_and(|selected| selected.id == host);
        (selected
            && snapshot.generation == generation
            && snapshot.connection == ConnectionPhase::ConnectedProof
            && self
                .pipe
                .connection(&host)
                .is_some_and(|current| current.same_connection(&connection)))
        .then_some((generation, host))
    }

    /// Sends one pipe call to the proven host and waits for its reply. The caller names the
    /// session, ticket or run it acts on; an uncertain send is never retried.
    pub async fn request(&self, call: Call) -> Result<CallSuccess, CallError> {
        let (generation, host) = self.proven().ok_or(CallError::NotReady)?;
        let connection = self
            .pipe
            .connection(&host)
            .ok_or(CallError::TransportUnavailable)?;
        self.check_call(&call).await?;
        if self.proven() != Some((generation, host.clone()))
            || !self
                .pipe
                .connection(&host)
                .is_some_and(|current| current.same_connection(&connection))
        {
            return Err(CallError::StaleGeneration);
        }
        self.request_on_connection(generation, host, connection, call)
            .await
    }

    /// Captures the currently proven host for a later bound operation.
    pub fn proven_binding(&self) -> Option<HostBinding> {
        let (generation, host) = self.proven()?;
        Some(HostBinding { generation, host })
    }

    /// Sends only if the captured host and generation are still proven.
    pub async fn request_bound(&self, binding: &HostBinding, call: Call) -> Result<CallSuccess, CallError> {
        let connection = self
            .pipe
            .connection(&binding.host)
            .ok_or(CallError::TransportUnavailable)?;
        self.check_call(&call).await?;
        if !self
            .pipe
            .connection(&binding.host)
            .is_some_and(|current| current.same_connection(&connection))
        {
            return Err(CallError::StaleGeneration);
        }
        dispatch_bound(self.proven_binding(), binding, || {
            self.request_on_connection(binding.generation, binding.host.clone(), connection, call)
        })
        .await
    }

    async fn request_on_connection(
        &self,
        generation: u64,
        host: MachineIssuerId,
        connection: PipeConnection,
        call: Call,
    ) -> Result<CallSuccess, CallError> {
        let reply = self
            .request_envelope_on(generation, host, connection, call)
            .await?;
        match reply.result {
            CallResult::Success(value) => Ok(*value),
            CallResult::NotAuthorized => Err(CallError::NotAuthorized),
            CallResult::HostError => Err(CallError::Host),
        }
    }

    async fn request_envelope_on(
        &self,
        generation: u64,
        host: MachineIssuerId,
        connection: PipeConnection,
        call: Call,
    ) -> Result<CallReply, CallError> {
        let correlation_id = Uuid::new_v4();
        let (reply, receiver) = oneshot::channel();
        {
            let mut pending = self.pending.lock().map_err(|_| CallError::NotReady)?;
            if pending.len() >= MAX_IN_FLIGHT {
                return Err(CallError::Capacity);
            }
            pending.insert(
                correlation_id,
                PendingCall {
                    generation,
                    host: host.clone(),
                    reply,
                },
            );
        }
        let forget = || {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&correlation_id);
            }
        };
        let request = CallRequest {
            correlation_id,
            generation,
            call,
        };
        if connection
            .send_application(ApplicationFrame::Call(request))
            .await
            .is_err()
        {
            forget();
            return Err(CallError::TransportUnavailable);
        }
        match tokio::time::timeout(REPLY_WAIT, receiver).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => Err(CallError::StaleGeneration),
            Err(_) => {
                forget();
                Err(CallError::OutcomeUnknown)
            }
        }
    }

    /// Settles a call with its reply, once, and only while its host is still the proven one.
    fn receive_reply(&self, host: &MachineIssuerId, reply: CallReply) {
        let entry = {
            let Ok(mut pending) = self.pending.lock() else { return };
            let known = pending
                .get(&reply.correlation_id)
                .is_some_and(|entry| &entry.host == host && entry.generation == reply.generation);
            if !known {
                return;
            }
            pending.remove(&reply.correlation_id)
        };
        let Some(entry) = entry else { return };
        if self.proven() != Some((entry.generation, entry.host)) {
            return;
        }
        let _ = entry.reply.send(Ok(reply));
    }

    /// Releases every waiting call after the connection is lost; a sent call may have completed.
    pub(super) fn connection_lost(&self) {
        if let Ok(mut pending) = self.pending.lock() {
            for (_, entry) in pending.drain() {
                let _ = entry.reply.send(Err(CallError::OutcomeUnknown));
            }
        }
        if let Ok(mut active) = self.active.lock() {
            *active = None;
        }
    }

    /// Drops the calls waiting on any host but the one just proven.
    pub(super) fn keep_calls_of(&self, generation: u64, host: &MachineIssuerId) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.retain(|_, entry| entry.generation == generation && &entry.host == host);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::payloads::TerminalNamedKey;
    use super::*;
    use std::cell::Cell;

    fn host(key: &str) -> MachineIssuerId {
        key.parse().expect("valid machine key")
    }

    #[test]
    fn input_batches_preserve_order_and_refuse_bounds() {
        let items = vec![
            TerminalInputItem::Text("a".into()),
            TerminalInputItem::Key(TerminalNamedKey::Return),
            TerminalInputItem::Text("b".into()),
        ];
        assert!(valid_items(&items));
        assert_eq!(items[1], TerminalInputItem::Key(TerminalNamedKey::Return));
        assert!(!valid_items(&vec![
            TerminalInputItem::Key(TerminalNamedKey::Tab);
            MAX_TERMINAL_INPUT_ITEMS + 1
        ]));
        assert!(!valid_items(&[TerminalInputItem::Text(
            "x".repeat(MAX_TERMINAL_INPUT_BYTES + 1)
        )]));
    }

    fn entry(items: Vec<TerminalInputItem>) -> (QueuedInput, oneshot::Receiver<Result<(), CallError>>) {
        let (reply, receive) = oneshot::channel();
        (
            QueuedInput {
                binding: HostBinding {
                    generation: 1,
                    host: host("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"),
                },
                session: TerminalSessionId("session".into()),
                items,
                reply,
            },
            receive,
        )
    }

    #[test]
    fn input_queue_drains_in_order_and_refuses_capacity() {
        let mut queue = InputQueue::default();
        let (a, _) = entry(vec![TerminalInputItem::Text("a".into())]);
        let (b, _) = entry(vec![TerminalInputItem::Key(TerminalNamedKey::Return)]);
        assert!(queue.push(a).unwrap());
        assert!(!queue.push(b).unwrap());
        assert_eq!(
            queue.entries.pop_front().unwrap().items,
            vec![TerminalInputItem::Text("a".into())]
        );
        assert_eq!(
            queue.entries.pop_front().unwrap().items,
            vec![TerminalInputItem::Key(TerminalNamedKey::Return)]
        );
        let (full, _) = entry(vec![
            TerminalInputItem::Key(TerminalNamedKey::Tab);
            MAX_TERMINAL_INPUT_ITEMS
        ]);
        queue.items = 0;
        queue.push(full).unwrap();
        let (extra, _) = entry(vec![TerminalInputItem::Text("x".into())]);
        assert!(matches!(queue.push(extra), Err(CallError::Capacity)));
    }

    #[tokio::test]
    async fn failure_discards_unsent_input() {
        let mut queue = InputQueue::default();
        let (item, receiver) = entry(vec![TerminalInputItem::Text("not sent".into())]);
        queue.push(item).unwrap();
        queue.discard(&CallError::OutcomeUnknown);
        assert!(queue.entries.is_empty());
        assert!(matches!(receiver.await.unwrap(), Err(CallError::OutcomeUnknown)));
        assert_eq!(queue.items, 0);
    }

    #[test]
    fn resize_pending_keeps_latest_grid() {
        let binding = HostBinding {
            generation: 1,
            host: host("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"),
        };
        let session = TerminalSessionId("session".into());
        let mut queue = ResizeQueue {
            pending: Some((binding.clone(), session.clone(), TerminalSize { columns: 40, rows: 20 })),
            ..ResizeQueue::default()
        };
        queue.replace(binding, session, TerminalSize { columns: 80, rows: 24 });
        assert_eq!(queue.pending.unwrap().2, TerminalSize { columns: 80, rows: 24 });
    }

    #[test]
    fn missing_feature_flags_are_unsupported() {
        let flags: HostFeatures = serde_json::from_str(r#"{"builds":true}"#).unwrap();
        assert_eq!(
            flags,
            HostFeatures {
                project: false,
                scope_sessions: false,
                builds: true,
                machine_names: false,
            }
        );
        let mut state = Discovery::default();
        let reply = |features| CallReply {
            correlation_id: Uuid::nil(),
            generation: 1,
            result: CallResult::HostError,
            features,
        };
        state.finish(Ok(reply(None)), true);
        assert_eq!(state.features, Some(HostFeatures::default()));
        state.finish(Ok(reply(Some(flags))), true);
        assert_eq!(
            state.features,
            Some(HostFeatures {
                project: false,
                scope_sessions: false,
                builds: true,
                machine_names: false,
            })
        );
    }

    #[test]
    fn legacy_answer_is_cached_and_stale_answer_is_retried() {
        let mut state = Discovery::default();
        let reply = || CallReply {
            correlation_id: Uuid::nil(),
            generation: 1,
            result: CallResult::HostError,
            features: None,
        };
        state.finish(Ok(reply()), false);
        assert!(state.features.is_none());
        state.finish(Ok(reply()), true);
        assert_eq!(state.features, Some(HostFeatures::default()));
    }

    #[tokio::test]
    async fn bound_call_does_not_send_after_generation_or_proven_host_changes() {
        let first = host("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let second = host("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
        let binding = HostBinding {
            generation: 1,
            host: first.clone(),
        };
        for current in [
            HostBinding {
                generation: 2,
                host: first,
            },
            HostBinding {
                generation: 1,
                host: second,
            },
        ] {
            let sent = Cell::new(false);
            let result = dispatch_bound(Some(current), &binding, || async {
                sent.set(true);
                Ok(CallSuccess::TurnSent)
            })
            .await;
            assert!(matches!(result, Err(CallError::StaleGeneration)));
            assert!(!sent.get());
        }
    }
}
