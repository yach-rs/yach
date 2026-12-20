//! Desktop-owned plugin lifecycle and session projections.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use aves::bus::BusRpcContext;
use corv::DiscussSessionId;
use hades::utils::config::PluginSettings;
use tokio::{
    runtime::Handle,
    sync::{broadcast, mpsc, oneshot, watch},
};

use super::{
    contributions::Contributions,
    ingress::match_capture,
    projection::{
        CaptureFailure, CaptureOutcome, CaptureResult, ClaimStatus, PluginCommandStatus, PluginError, PluginState,
        PluginStatus, SessionPlugins,
    },
    registry::Registry,
    sessions::{SessionInventoryEntry, Sessions},
    supervisor::{PluginEvent, PluginProcess},
    wire::{HostMessage, Origin, PluginMessage},
};
use crate::{DiscussBridge, Store, StoreChange, labels, shared};

struct Running {
    path: String,
    process: Option<PluginProcess>,
    state: PluginState,
    name: Option<String>,
    harnesses: Vec<String>,
    attached: HashMap<String, Option<String>>,
    epoch: u64,
}

struct Pending {
    plugin: String,
    session: DiscussSessionId,
    reply: oneshot::Sender<Result<(), PluginError>>,
}

#[derive(Default)]
struct State {
    registry: Registry,
    plugins: HashMap<String, Running>,
    contributions: Contributions,
    sessions: Sessions,
    inventory: Vec<SessionInventoryEntry>,
    pending: HashMap<u64, Pending>,
    next_request: u64,
    next_epoch: u64,
    stopped: bool,
}

struct Inner {
    state: Mutex<State>,
    bridge: DiscussBridge,
    store: Store,
    runtime: Handle,
    changed: watch::Sender<u64>,
    shutdown: watch::Sender<bool>,
    notifications: broadcast::Sender<(Option<DiscussSessionId>, String, String)>,
}

/// One process per enabled registration, shared by all applicable chats.
#[derive(Clone)]
pub struct PluginService(Arc<Inner>);

impl State {
    fn launch(&mut self, runtime: &Handle, id: String, path: String) -> Option<(u64, mpsc::Receiver<PluginEvent>)> {
        self.next_epoch = self.next_epoch.saturating_add(1);
        let epoch = self.next_epoch;
        let (process, status, events) = match PluginProcess::spawn(Path::new(&path), runtime) {
            Ok((process, events)) => (Some(process), PluginState::Starting, Some(events)),
            Err(error) => (None, PluginState::Failed(error.to_string()), None),
        };
        self.plugins.insert(
            id,
            Running {
                path,
                process,
                state: status,
                name: None,
                harnesses: Vec::new(),
                attached: HashMap::new(),
                epoch,
            },
        );
        events.map(|events| (epoch, events))
    }

    fn teardown(&mut self, id: &str, status: PluginState) {
        if let Some(plugin) = self.plugins.get_mut(id) {
            plugin.state = status;
            plugin.attached.clear();
        }
        self.contributions.withdraw_plugin(id);
        self.pending.retain(|_, pending| pending.plugin != id);
    }

    fn order(&self) -> Vec<String> {
        self.registry
            .registrations()
            .iter()
            .map(|p| p.id.clone())
            .collect()
    }

    fn projection(&self, session: &str) -> SessionPlugins {
        let order = self.order();
        let usable = self
            .plugins
            .iter()
            .filter(|(_, p)| matches!(p.state, PluginState::Running) && p.attached.contains_key(session))
            .map(|(id, _)| id.clone())
            .collect();
        let names = self
            .plugins
            .iter()
            .filter_map(|(id, p)| p.name.as_ref().map(|name| (id.clone(), name.clone())))
            .collect();
        self.contributions.build(
            session,
            &order,
            &names,
            &self.sessions.available(session).unwrap_or_default(),
            &usable,
        )
    }
}

impl PluginService {
    /// Starts reconciliation against Config, the held inventory and bridge liveness.
    pub fn start(
        bridge: DiscussBridge,
        store: Store,
        requests: BusRpcContext,
        mut settings: watch::Receiver<PluginSettings>,
        runtime: Handle,
    ) -> Self {
        let (changed, _) = watch::channel(0);
        let (shutdown, mut stopping) = watch::channel(false);
        let (notifications, _) = broadcast::channel(64);
        let service = Self(Arc::new(Inner {
            state: Mutex::new(State::default()),
            bridge,
            store,
            runtime: runtime.clone(),
            changed,
            shutdown,
            notifications,
        }));
        let task = service.clone();
        runtime.spawn(async move {
            let loaded = Registry::load(&requests).await;
            let initial = if settings.has_changed().unwrap_or(false) {
                Registry::from_settings(settings.borrow_and_update().clone())
            } else {
                loaded.unwrap_or_else(|_| Registry::from_settings(settings.borrow().clone()))
            };
            task.reconcile(initial.registrations().to_vec()).await;
            let mut bridge_changes = task.0.bridge.subscribe_changes();
            let mut store_changes = task.0.store.subscribe();
            task.refresh_inventory().await;
            loop {
                tokio::select! {
                    result = stopping.changed() => if result.is_err() || *stopping.borrow() { break; },
                    result = settings.changed() => if result.is_ok() { let value = settings.borrow_and_update().plugins.clone(); task.reconcile(value).await; } else { break; },
                    result = bridge_changes.changed() => if result.is_ok() { task.refresh_inventory().await; } else { break; },
                    result = store_changes.recv() => match result { Ok(StoreChange::Sessions) | Err(broadcast::error::RecvError::Lagged(_)) => task.refresh_inventory().await, Err(broadcast::error::RecvError::Closed) => break, _ => {} },
                }
            }
        });
        service
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn bump(&self) {
        self.0
            .changed
            .send_modify(|revision| *revision = revision.saturating_add(1));
    }

    fn pump(&self, id: String, epoch: u64, mut events: mpsc::Receiver<PluginEvent>) {
        let service = self.clone();
        self.0.runtime.spawn(async move {
            while let Some(event) = events.recv().await {
                service.event(&id, epoch, event).await;
            }
        });
    }

    async fn reconcile(&self, registrations: Vec<hades::utils::config::PluginRegistration>) {
        let mut retired = Vec::new();
        let mut spawned = Vec::new();
        {
            let mut state = self.lock();
            if state.stopped {
                return;
            }
            let keep: HashMap<_, _> = registrations
                .iter()
                .filter(|r| r.enabled)
                .map(|r| (r.id.clone(), r.path.clone()))
                .collect();
            let remove: Vec<_> = state
                .plugins
                .iter()
                .filter(|(id, p)| keep.get(*id) != Some(&p.path))
                .map(|(id, _)| id.clone())
                .collect();
            for id in remove {
                if let Some(mut p) = state.plugins.remove(&id)
                    && let Some(process) = p.process.take()
                {
                    for session in p.attached.keys() {
                        let _ = process.send(HostMessage::DetachSession {
                            session: session.clone(),
                        });
                    }
                    retired.push(process);
                }
                state.contributions.withdraw_plugin(&id);
                state.pending.retain(|_, pending| pending.plugin != id);
            }
            state.registry.replace(PluginSettings {
                plugins: registrations.clone(),
            });
            for registration in registrations.iter().filter(|r| r.enabled) {
                if state.plugins.contains_key(&registration.id) {
                    continue;
                }
                if let Some((epoch, events)) =
                    state.launch(&self.0.runtime, registration.id.clone(), registration.path.clone())
                {
                    spawned.push((registration.id.clone(), epoch, events));
                }
            }
        }
        self.bump();
        for process in retired {
            process.stop().await;
        }
        for (id, epoch, events) in spawned {
            self.pump(id, epoch, events);
        }
        self.attach();
    }

    async fn refresh_inventory(&self) {
        let Ok(list) = shared::sessions().ask(&self.0.store).await else {
            return;
        };
        let Ok(snapshot) = self.0.bridge.snapshot() else {
            return;
        };
        let ended: HashSet<_> = snapshot
            .sessions
            .iter()
            .filter(|s| {
                s.is_inspector
                    || matches!(
                        s.phase,
                        crate::discuss::SessionPhase::Cancelled
                            | crate::discuss::SessionPhase::Disposed
                            | crate::discuss::SessionPhase::Stopped
                    )
            })
            .map(|s| s.id)
            .collect();
        let inventory = list
            .sessions
            .iter()
            .filter(|s| !ended.contains(&s.discuss_session_id))
            .map(|s| SessionInventoryEntry {
                session: s.discuss_session_id.to_string(),
                harness: s.agent_name.clone(),
                acp_session_id: s.acp_session_id.clone(),
                available_commands_json: s.available_commands_json.clone(),
            })
            .collect();
        self.lock().inventory = inventory;
        self.attach();
    }

    fn attach(&self) {
        let mut state = self.lock();
        let ids = state.order();
        for id in ids {
            let Some(plugin) = state.plugins.get(&id) else {
                continue;
            };
            if !matches!(plugin.state, PluginState::Running) {
                continue;
            }
            let desired: HashSet<_> = state
                .sessions
                .applicable(&state.inventory, &plugin.harnesses)
                .into_iter()
                .collect();
            let changed: Vec<_> = state
                .inventory
                .iter()
                .filter(|entry| {
                    desired.contains(&entry.session)
                        && plugin.attached.get(&entry.session) != Some(&entry.acp_session_id)
                })
                .cloned()
                .collect();
            let removed: Vec<_> = plugin
                .attached
                .keys()
                .filter(|session| !desired.contains(*session))
                .cloned()
                .collect();
            for session in removed {
                if let Some(plugin) = state.plugins.get_mut(&id) {
                    plugin.attached.remove(&session);
                    if let Some(process) = &plugin.process {
                        let _ = process.send(HostMessage::DetachSession {
                            session: session.clone(),
                        });
                    }
                }
                state.contributions.withdraw_session(&id, &session);
                state
                    .pending
                    .retain(|_, p| p.plugin != id || p.session.to_string() != session);
            }
            for SessionInventoryEntry {
                session,
                harness,
                acp_session_id,
                available_commands_json,
            } in changed
            {
                if state.sessions.available(&session).is_none() {
                    state
                        .sessions
                        .seed(&session, available_commands_json.as_deref());
                }
                if let Some(plugin) = state.plugins.get_mut(&id)
                    && let Some(process) = &plugin.process
                    && process
                        .send(HostMessage::AttachSession {
                            session: session.clone(),
                            harness,
                            acp_session_id: acp_session_id.clone(),
                        })
                        .is_ok()
                {
                    plugin.attached.insert(session, acp_session_id);
                }
            }
        }
        drop(state);
        self.bump();
    }

    async fn event(&self, id: &str, epoch: u64, event: PluginEvent) {
        let mut forward = None;
        let mut ready = false;
        {
            let mut state = self.lock();
            if !state.plugins.get(id).is_some_and(|p| p.epoch == epoch) {
                return;
            }
            match event {
                PluginEvent::Message(PluginMessage::Ready { name, harnesses, .. }) => {
                    let p = state.plugins.get_mut(id).unwrap();
                    p.name = Some(name);
                    p.harnesses = harnesses;
                    p.state = PluginState::Running;
                    ready = true;
                }
                PluginEvent::Message(PluginMessage::Space { session, nodes }) => {
                    if state
                        .plugins
                        .get(id)
                        .is_some_and(|p| p.attached.contains_key(&session))
                    {
                        state.contributions.apply_space(id, &session, Some(nodes));
                    }
                }
                PluginEvent::Message(PluginMessage::Commands { session, commands }) => {
                    if state
                        .plugins
                        .get(id)
                        .is_some_and(|p| p.attached.contains_key(&session))
                    {
                        state.contributions.apply_commands(id, &session, commands);
                    }
                }
                PluginEvent::Message(PluginMessage::Claims { session, claims }) => {
                    if state
                        .plugins
                        .get(id)
                        .is_some_and(|p| p.attached.contains_key(&session))
                    {
                        state.contributions.apply_claims(id, &session, claims);
                    }
                }
                PluginEvent::Message(PluginMessage::Notify { session, title, body }) => {
                    if let Ok(session) = session.map(|s| s.parse()).transpose() {
                        let _ = self.0.notifications.send((session, title, body));
                    }
                }
                PluginEvent::Message(PluginMessage::Result {
                    request,
                    ok,
                    message,
                    forward: requested,
                }) => {
                    if state.pending.get(&request).is_some_and(|p| p.plugin == id) {
                        let pending = state.pending.remove(&request).unwrap();
                        let projection = state.projection(&pending.session.to_string());
                        let current = state.plugins.get(id).is_some_and(|p| {
                            matches!(p.state, PluginState::Running)
                                && p.attached.contains_key(&pending.session.to_string())
                        });
                        if !ok || !current {
                            let _ = pending.reply.send(Err(PluginError::Failed(
                                message.unwrap_or_else(|| labels::INVOCATION_FAILED.into()),
                            )));
                        } else if let Some(requested) = requested {
                            if projection
                                .winners
                                .iter()
                                .any(|w| w.plugin_id == id && w.harness_command == requested.harness_command)
                            {
                                forward = Some((pending, requested.harness_command));
                            } else {
                                let _ = pending
                                    .reply
                                    .send(Err(PluginError::Failed(labels::FORWARD_UNCLAIMED.into())));
                            }
                        } else {
                            let _ = pending.reply.send(Ok(()));
                        }
                    }
                }
                PluginEvent::Failed(reason) => {
                    state.teardown(id, PluginState::Failed(reason));
                }
                PluginEvent::Incompatible { host, plugin } => {
                    state.teardown(id, PluginState::Incompatible { host, plugin });
                }
                PluginEvent::Exited(code) => {
                    tracing::warn!(plugin_id = id, ?code, "plugin process exited");
                    let status = state.plugins.get(id).map(|p| p.state.clone()).unwrap();
                    let status = if matches!(status, PluginState::Failed(_) | PluginState::Incompatible { .. }) {
                        status
                    } else {
                        PluginState::Failed(labels::PLUGIN_EXITED.into())
                    };
                    state.teardown(id, status);
                }
            }
        }
        self.bump();
        if ready {
            self.attach();
        }
        if let Some((pending, command)) = forward {
            let mut text = String::from("/");
            text.push_str(&command);
            let result = self
                .0
                .bridge
                .send_user_turn(pending.session, text)
                .await
                .map_err(|e| PluginError::Failed(e.to_string()));
            let _ = pending.reply.send(result);
        }
    }

    /// Stops every plugin and fails outstanding calls.
    pub async fn stop(&self) {
        let processes = {
            let mut state = self.lock();
            state.stopped = true;
            state.pending.clear();
            state.contributions = Contributions::default();
            state
                .plugins
                .drain()
                .filter_map(|(_, mut p)| {
                    if let Some(process) = &p.process {
                        for session in p.attached.keys() {
                            let _ = process.send(HostMessage::DetachSession {
                                session: session.clone(),
                            });
                        }
                    }
                    p.process.take()
                })
                .collect::<Vec<_>>()
        };
        let _ = self.0.shutdown.send(true);
        self.bump();
        for process in processes {
            process.stop().await;
        }
    }

    /// Current session-scoped contribution projection.
    pub fn session(&self, session: DiscussSessionId) -> SessionPlugins {
        self.lock().projection(&session.to_string())
    }
    /// Receives projection changes.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.0.changed.subscribe()
    }
    /// Receives plugin notifications for the desktop notification bridge.
    pub fn subscribe_notifications(&self) -> broadcast::Receiver<(Option<DiscussSessionId>, String, String)> {
        self.0.notifications.subscribe()
    }
    /// Latches the latest authoritative harness advertisement.
    pub fn advertise(&self, session: DiscussSessionId, names: Vec<String>) {
        self.lock().sessions.advertise(&session.to_string(), names);
        self.bump();
    }
    /// Invalidates advertisements on connection changes.
    pub fn connection_changed(&self, session: Option<DiscussSessionId>) {
        self.lock()
            .sessions
            .invalidate_connection(session.map(|s| s.to_string()).as_deref());
        self.bump();
    }

    /// Relaunches a failed enabled registration without changing Config.
    pub async fn retry(&self, plugin_id: &str) -> Result<(), PluginError> {
        let (old, events) = {
            let mut state = self.lock();
            let registration = state
                .registry
                .registrations()
                .iter()
                .find(|r| r.id == plugin_id && r.enabled)
                .cloned()
                .ok_or(PluginError::Unavailable)?;
            if state.stopped
                || !state
                    .plugins
                    .get(plugin_id)
                    .is_some_and(|p| matches!(p.state, PluginState::Failed(_) | PluginState::Incompatible { .. }))
            {
                return Err(PluginError::Unavailable);
            }
            let old = state
                .plugins
                .get_mut(plugin_id)
                .and_then(|p| p.process.take());
            let events = state.launch(&self.0.runtime, plugin_id.to_owned(), registration.path);
            (old, events)
        };
        self.bump();
        if let Some((epoch, events)) = events {
            self.pump(plugin_id.to_owned(), epoch, events);
        }
        if let Some(process) = old {
            process.stop().await;
        }
        Ok(())
    }

    /// Registrations in user-defined precedence order.
    pub fn statuses(&self) -> Vec<PluginStatus> {
        let state = self.lock();
        let order = state.order();
        let usable: HashSet<_> = state
            .plugins
            .iter()
            .filter(|(_, p)| matches!(p.state, PluginState::Running))
            .map(|(id, _)| id.clone())
            .collect();
        let available_by_session: HashMap<_, _> = state
            .plugins
            .values()
            .flat_map(|p| p.attached.keys())
            .filter_map(|session| {
                state
                    .sessions
                    .available(session)
                    .map(|names| (session.clone(), names))
            })
            .collect();
        state
            .registry
            .registrations()
            .iter()
            .map(|r| {
                let plugin = state.plugins.get(&r.id);
                let mut commands = Vec::new();
                let mut has_space = false;
                if let Some(plugin) = plugin {
                    for session in plugin.attached.keys() {
                        let projection = state.projection(session);
                        has_space |= projection
                            .spaces
                            .iter()
                            .any(|space| space.plugin_id == r.id);
                        let claims = state.contributions.claimants_for(session);
                        for entry in projection
                            .commands
                            .into_iter()
                            .filter(|entry| entry.plugin_id == r.id)
                        {
                            let command = entry.command;
                            if commands
                                .iter()
                                .any(|entry: &PluginCommandStatus| entry.command.id == command.id)
                            {
                                continue;
                            }
                            let claim = claims
                                .get(&r.id)
                                .and_then(|claims| claims.iter().find(|(id, _)| *id == command.id))
                                .map(|(_, harness_command)| ClaimStatus {
                                    harness_command: harness_command.clone(),
                                    winning_sessions: state.contributions.winning_sessions(
                                        &r.id,
                                        &command.id,
                                        &available_by_session,
                                        &order,
                                        &usable,
                                    ),
                                });
                            commands.push(PluginCommandStatus { command, claim });
                        }
                    }
                }
                PluginStatus {
                    id: r.id.clone(),
                    path: r.path.clone(),
                    name: plugin.and_then(|p| p.name.clone()),
                    enabled: r.enabled,
                    state: plugin.map_or(PluginState::Off, |p| p.state.clone()),
                    harnesses: plugin.map_or_else(Vec::new, |p| p.harnesses.clone()),
                    commands,
                    has_space,
                    attached: state.contributions.attached_count(&r.id),
                }
            })
            .collect()
    }

    async fn send(
        &self,
        session: DiscussSessionId,
        plugin: &str,
        generation: Option<u64>,
        make: impl FnOnce(u64) -> HostMessage,
    ) -> Result<(), PluginError> {
        self.send_with_deadline(session, plugin, generation, make, Duration::from_secs(30))
            .await
    }

    async fn send_with_deadline(
        &self,
        session: DiscussSessionId,
        plugin: &str,
        generation: Option<u64>,
        make: impl FnOnce(u64) -> HostMessage,
        deadline: Duration,
    ) -> Result<(), PluginError> {
        let (request, receiver) = {
            let mut state = self.lock();
            if generation.is_some_and(|g| state.projection(&session.to_string()).revision != g) {
                return Err(PluginError::Stale);
            }
            if !state.plugins.get(plugin).is_some_and(|p| {
                matches!(p.state, PluginState::Running) && p.attached.contains_key(&session.to_string())
            }) {
                return Err(PluginError::Unavailable);
            }
            state.next_request = state.next_request.saturating_add(1);
            let request = state.next_request;
            let (reply, receiver) = oneshot::channel();
            state
                .plugins
                .get(plugin)
                .and_then(|p| p.process.as_ref())
                .ok_or(PluginError::Unavailable)?
                .send(make(request))?;
            state.pending.insert(
                request,
                Pending {
                    plugin: plugin.into(),
                    session,
                    reply,
                },
            );
            (request, receiver)
        };
        match tokio::time::timeout(deadline, receiver).await {
            Ok(result) => result.unwrap_or(Err(PluginError::Unavailable)),
            Err(_) => {
                self.lock().pending.remove(&request);
                Err(PluginError::Failed(labels::INVOCATION_TIMEOUT.into()))
            }
        }
    }

    /// Invokes a plugin command once and returns its optional choice layer.
    pub async fn invoke_command(
        &self,
        session: DiscussSessionId,
        plugin_id: &str,
        command_id: &str,
    ) -> Result<Option<CaptureOutcome>, PluginError> {
        let projection = self.session(session);
        let command = projection
            .commands
            .iter()
            .find(|c| c.plugin_id == plugin_id && c.command.id == command_id)
            .ok_or(PluginError::Unavailable)?;
        let layer = command.command.choice.clone();
        self.send(session, plugin_id, None, |request| HostMessage::InvokeCommand {
            session: session.to_string(),
            command: command_id.into(),
            origin: Origin::Palette,
            request,
        })
        .await?;
        Ok(layer.map(|layer| CaptureOutcome {
            plugin_id: plugin_id.into(),
            command_id: command_id.into(),
            layer: Some(layer),
            generation: projection.revision,
        }))
    }
    /// Completes a choice against the generation that displayed it.
    pub async fn choose(
        &self,
        session: DiscussSessionId,
        plugin_id: &str,
        command_id: &str,
        path: Vec<String>,
        generation: u64,
    ) -> Result<(), PluginError> {
        self.send(session, plugin_id, Some(generation), |request| {
            HostMessage::InvokeAction {
                session: session.to_string(),
                action: command_id.into(),
                path,
                request,
            }
        })
        .await
    }
    /// Invokes a space action once.
    pub async fn invoke_action(
        &self,
        session: DiscussSessionId,
        plugin_id: &str,
        action_id: &str,
    ) -> Result<(), PluginError> {
        self.send(session, plugin_id, None, |request| HostMessage::InvokeAction {
            session: session.to_string(),
            action: action_id.into(),
            path: Vec::new(),
            request,
        })
        .await
    }
    /// Captures only an exact matching raw submission.
    pub async fn capture(&self, session: DiscussSessionId, raw_text: &str, has_attachments: bool) -> CaptureResult {
        let projection = self.session(session);
        let Some(command) = match_capture(&projection.commands, &projection.winners, raw_text, has_attachments) else {
            return CaptureResult::NoMatch;
        };
        let plugin_id = command.plugin_id.clone();
        let command_id = command.command.id.clone();
        match self.invoke_command(session, &plugin_id, &command_id).await {
            Ok(outcome) => CaptureResult::Captured(outcome.unwrap_or(CaptureOutcome {
                plugin_id,
                command_id,
                layer: None,
                generation: projection.revision,
            })),
            Err(error) => CaptureResult::Failed(CaptureFailure {
                plugin_id,
                command_id,
                message: error.to_string(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::wire::{CommandDescriptor, WireForward};
    use super::*;
    use aves::{auth::Jwt, utils::test_support::MockBus};
    use hades::utils::config::PluginRegistration;

    fn service() -> PluginService {
        let (sender, bus) = MockBus::new(16);
        drop(bus);
        let requests = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
        let runtime = Handle::current();
        let (_, events) = broadcast::channel(8);
        let store = Store::start(requests, runtime.clone(), events, None);
        let (changed, _) = watch::channel(0);
        let (shutdown, _) = watch::channel(false);
        let (notifications, _) = broadcast::channel(8);
        PluginService(Arc::new(Inner {
            state: Mutex::new(State::default()),
            bridge: DiscussBridge::new(None, None),
            store,
            runtime,
            changed,
            shutdown,
            notifications,
        }))
    }

    fn registration(path: &str, enabled: bool) -> PluginRegistration {
        PluginRegistration {
            id: "p".into(),
            path: path.into(),
            enabled,
        }
    }

    fn running(session: &str) -> Running {
        Running {
            path: "fixture".into(),
            process: None,
            state: PluginState::Running,
            name: None,
            harnesses: Vec::new(),
            attached: HashMap::from([(session.into(), None)]),
            epoch: 7,
        }
    }

    fn command() -> CommandDescriptor {
        CommandDescriptor {
            id: "c".into(),
            label: "C".into(),
            slash: "/c".into(),
            choice: None,
            icon_color: None,
        }
    }

    #[tokio::test]
    async fn stale_epoch_and_unattached_contributions_are_ignored() {
        let service = service();
        {
            let mut state = service.lock();
            state.registry.replace(PluginSettings {
                plugins: vec![registration("fixture", true)],
            });
            state.plugins.insert("p".into(), running("attached"));
        }
        for (epoch, session) in [(6, "attached"), (7, "other")] {
            service
                .event(
                    "p",
                    epoch,
                    PluginEvent::Message(PluginMessage::Commands {
                        session: session.into(),
                        commands: vec![command()],
                    }),
                )
                .await;
        }
        assert!(service.lock().projection("attached").commands.is_empty());
        assert_eq!(service.lock().contributions.attached_count("p"), 0);
        service
            .event(
                "p",
                7,
                PluginEvent::Message(PluginMessage::Commands {
                    session: "attached".into(),
                    commands: vec![command()],
                }),
            )
            .await;
        assert_eq!(service.lock().projection("attached").commands.len(), 1);
    }

    #[tokio::test]
    async fn failed_and_unclaimed_forward_results_never_forward() {
        let service = service();
        let session = DiscussSessionId::new();
        service
            .lock()
            .plugins
            .insert("p".into(), running(&session.to_string()));
        for (request, ok) in [(1, false), (2, true)] {
            let (reply, receiver) = oneshot::channel();
            service.lock().pending.insert(
                request,
                Pending {
                    plugin: "p".into(),
                    session,
                    reply,
                },
            );
            service
                .event(
                    "p",
                    7,
                    PluginEvent::Message(PluginMessage::Result {
                        request,
                        ok,
                        message: None,
                        forward: Some(WireForward {
                            harness_command: "other".into(),
                        }),
                    }),
                )
                .await;
            let Err(PluginError::Failed(message)) = receiver.await.unwrap() else {
                panic!("expected failure")
            };
            assert_eq!(
                message,
                if ok {
                    labels::FORWARD_UNCLAIMED
                } else {
                    labels::INVOCATION_FAILED
                }
            );
        }
    }

    #[tokio::test]
    async fn successful_inflight_result_survives_contribution_refresh() {
        let service = service();
        let session = DiscussSessionId::new();
        let session_key = session.to_string();
        let (reply, receiver) = oneshot::channel();
        {
            let mut state = service.lock();
            state.registry.replace(PluginSettings {
                plugins: vec![registration("fixture", true)],
            });
            state.plugins.insert("p".into(), running(&session_key));
            state.pending.insert(
                1,
                Pending {
                    plugin: "p".into(),
                    session,
                    reply,
                },
            );
        }
        let revision = service.lock().projection(&session_key).revision;
        service
            .event(
                "p",
                7,
                PluginEvent::Message(PluginMessage::Commands {
                    session: session_key.clone(),
                    commands: vec![command()],
                }),
            )
            .await;
        assert!(service.lock().projection(&session_key).revision > revision);
        service
            .event(
                "p",
                7,
                PluginEvent::Message(PluginMessage::Result {
                    request: 1,
                    ok: true,
                    message: None,
                    forward: None,
                }),
            )
            .await;
        assert!(matches!(receiver.await.unwrap(), Ok(())));
    }

    #[cfg(unix)]
    fn script(body: &str) -> std::path::PathBuf {
        use std::{fs, os::unix::fs::PermissionsExt};
        let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::write(&path, ["#!/bin/sh\n", body].concat()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[cfg(unix)]
    async fn wait_running(service: &PluginService) {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if service
                    .lock()
                    .plugins
                    .get("p")
                    .is_some_and(|p| matches!(p.state, PluginState::Running))
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[cfg(unix)]
    const READY: &str =
        "printf '%s\\n' '{\"type\":\"ready\",\"protocol\":1,\"id\":\"p\",\"name\":\"P\",\"harnesses\":[]}'\n";

    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_removes_disabled_and_changed_paths_and_retry_relaunches() {
        let path = script(&[READY, "exec sleep 30\n"].concat());
        let path2 = script(&[READY, "exec sleep 30\n"].concat());
        let p1 = path.to_str().unwrap();
        let p2 = path2.to_str().unwrap();
        let service = service();
        service.reconcile(vec![registration(p1, true)]).await;
        wait_running(&service).await;
        let epoch = service.lock().plugins["p"].epoch;
        service
            .event("p", epoch, PluginEvent::Failed("fixture".into()))
            .await;
        service.retry("p").await.unwrap();
        wait_running(&service).await;
        let retried = service.lock().plugins["p"].epoch;
        assert!(retried > epoch);
        service.reconcile(vec![registration(p2, true)]).await;
        wait_running(&service).await;
        assert_eq!(service.lock().plugins["p"].path, p2);
        assert!(service.lock().plugins["p"].epoch > retried);
        service.reconcile(vec![registration(p2, false)]).await;
        assert!(!service.lock().plugins.contains_key("p"));
        assert!(service.retry("p").await.is_err());
        service.stop().await;
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(path2).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn invocation_deadline_removes_pending_request() {
        let path = script(&[READY, "exec sleep 30\n"].concat());
        let service = service();
        service
            .reconcile(vec![registration(path.to_str().unwrap(), true)])
            .await;
        wait_running(&service).await;
        let session = DiscussSessionId::new();
        service
            .lock()
            .plugins
            .get_mut("p")
            .unwrap()
            .attached
            .insert(session.to_string(), None);
        let result = service
            .send_with_deadline(
                session,
                "p",
                None,
                |request| HostMessage::InvokeAction {
                    session: session.to_string(),
                    action: "a".into(),
                    path: Vec::new(),
                    request,
                },
                Duration::from_millis(30),
            )
            .await;
        assert!(matches!(result, Err(PluginError::Failed(_))));
        assert!(service.lock().pending.is_empty());
        let next = service
            .send_with_deadline(
                session,
                "p",
                None,
                |request| HostMessage::InvokeAction {
                    session: session.to_string(),
                    action: "b".into(),
                    path: Vec::new(),
                    request,
                },
                Duration::from_millis(30),
            )
            .await;
        assert!(matches!(next, Err(PluginError::Failed(_))));
        assert!(service.lock().pending.is_empty());
        service.stop().await;
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn capture_maps_no_match_success_and_failure() {
        for ok in [true, false] {
            let result = if ok { "true" } else { "false" };
            let body = [
                "IFS= read -r init\n",
                READY,
                "IFS= read -r invocation\nprintf '%s\\n' '{\"type\":\"result\",\"request\":1,\"ok\":",
                result,
                ",\"message\":null,\"forward\":null}'\nexec sleep 30\n",
            ]
            .concat();
            let path = script(&body);
            let service = service();
            service
                .reconcile(vec![registration(path.to_str().unwrap(), true)])
                .await;
            wait_running(&service).await;
            let session = DiscussSessionId::new();
            {
                let mut state = service.lock();
                state
                    .plugins
                    .get_mut("p")
                    .unwrap()
                    .attached
                    .insert(session.to_string(), None);
                state
                    .contributions
                    .apply_commands("p", &session.to_string(), vec![command()]);
            }
            assert!(matches!(
                service.capture(session, "/not-c", false).await,
                CaptureResult::NoMatch
            ));
            let outcome = service.capture(session, "/c", false).await;
            assert!(if ok {
                matches!(outcome, CaptureResult::Captured(_))
            } else {
                matches!(outcome, CaptureResult::Failed(_))
            });
            service.stop().await;
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn teardown_withdraws_contributions_and_fails_pending_for_all_terminal_states() {
        for status in [
            PluginState::Failed("failed".into()),
            PluginState::Incompatible { host: 1, plugin: 2 },
            PluginState::Failed("exited".into()),
        ] {
            let mut state = State::default();
            state.plugins.insert(
                "p".into(),
                Running {
                    path: "fixture".into(),
                    process: None,
                    state: PluginState::Running,
                    name: None,
                    harnesses: Vec::new(),
                    attached: HashMap::from([("s".into(), None)]),
                    epoch: 1,
                },
            );
            state.contributions.apply_commands(
                "p",
                "s",
                vec![CommandDescriptor {
                    id: "c".into(),
                    label: "C".into(),
                    slash: "/c".into(),
                    choice: None,
                    icon_color: None,
                }],
            );
            let (reply, mut receiver) = oneshot::channel();
            state.pending.insert(
                1,
                Pending {
                    plugin: "p".into(),
                    session: DiscussSessionId::new(),
                    reply,
                },
            );
            state.teardown("p", status.clone());
            assert_eq!(state.plugins["p"].state, status);
            assert!(state.plugins["p"].attached.is_empty());
            assert_eq!(state.contributions.attached_count("p"), 0);
            assert!(matches!(receiver.try_recv(), Err(oneshot::error::TryRecvError::Closed)));
            assert!(state.pending.is_empty());
        }
    }

    #[tokio::test]
    async fn terminal_events_withdraw_and_fail_waiters() {
        for event in [
            PluginEvent::Failed("failure".into()),
            PluginEvent::Incompatible { host: 1, plugin: 2 },
            PluginEvent::Exited(Some(1)),
        ] {
            let service = service();
            let session = DiscussSessionId::new();
            let (reply, receiver) = oneshot::channel();
            {
                let mut state = service.lock();
                state
                    .plugins
                    .insert("p".into(), running(&session.to_string()));
                state
                    .contributions
                    .apply_commands("p", &session.to_string(), vec![command()]);
                state.pending.insert(
                    1,
                    Pending {
                        plugin: "p".into(),
                        session,
                        reply,
                    },
                );
            }
            service.event("p", 7, event).await;
            assert_eq!(service.lock().contributions.attached_count("p"), 0);
            assert!(receiver.await.is_err());
            assert!(service.lock().plugins["p"].attached.is_empty());
        }
    }
}
