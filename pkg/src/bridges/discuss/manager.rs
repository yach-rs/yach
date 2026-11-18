use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aves::bus::BusRpcContext;
use gpui::{Context, Task};
use tokio::sync::{broadcast, broadcast::error::RecvError, mpsc, watch};
use tokio::time::timeout;

use corv::{
    AnswerElicitationInput, AnswerPermissionInput, CancelElicitationInput, CancelSessionInput, CancelTurnInput,
    DiscussBroadcast, DiscussElicitationAnswer, DiscussError, DiscussImageAttachment, DiscussSessionId,
    DiscussStreamEvent, DiscussStreamingService, DisposeInspectorInput, InspectorBinding, ReserveInspectorInput,
    SendUserTurnInput, StartInspectorInput,
};

use crate::application_ui::labels::discuss as labels;
use crate::ticket::{
    GetInteractiveSessionRootInput, GetSessionDriverInput, RecordInteractiveFailureInput, SessionDriver, TicketError,
    TicketStorageError, TicketSudoService, dispatch_get_session_driver,
};
use crate::utils::events::YachBroadcast;

use super::super::BridgeError;
use super::state::{Snapshot, State};

#[derive(Clone)]
pub struct DiscussBridge {
    state: Arc<Mutex<State>>,
    service: Option<Arc<dyn DiscussStreamingService>>,
    bus_requests: Option<BusRpcContext>,
    ticket_service: Option<Arc<dyn TicketSudoService>>,
    pub(super) changed: watch::Sender<u64>,
}

impl DiscussBridge {
    pub fn new(service: Option<Arc<dyn DiscussStreamingService>>, bus_requests: Option<BusRpcContext>) -> Self {
        let (changed, _) = watch::channel(0);
        Self {
            state: Arc::new(Mutex::new(State::default())),
            changed,
            service,
            bus_requests,
            ticket_service: None,
        }
    }

    pub(crate) fn with_ticket_service(mut self, service: Arc<dyn TicketSudoService>) -> Self {
        self.ticket_service = Some(service);
        self
    }

    pub(crate) async fn ticket_session_root(
        &self,
        id: DiscussSessionId,
    ) -> Result<Option<std::path::PathBuf>, BridgeError> {
        match &self.ticket_service {
            Some(service) => Ok(service
                .get_interactive_session_root(GetInteractiveSessionRootInput { session_id: id })
                .await?
                .execution_root),
            None => Err(BridgeError::ServiceUnavailable),
        }
    }

    /// Refuses writes to a closed reconciliation session without blocking ordinary chats.
    async fn refuse_closed_reconciliation(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        if let Some(service) = &self.ticket_service
            && let Err(error @ TicketError::Session(_)) = service
                .get_interactive_session_root(GetInteractiveSessionRootInput { session_id: id })
                .await
            && matches!(&error, TicketError::Session(cause) if matches!(cause.as_ref(), TicketStorageError::SessionNotFound))
        {
            return Err(error.into());
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) async fn start_discuss_bridge(
        &self,
        stream: mpsc::Receiver<DiscussStreamEvent>,
        broadcasts: broadcast::Receiver<YachBroadcast>,
    ) {
        let (_shutdown_tx, shutdown) = watch::channel(false);
        self.start_discuss_bridge_until(stream, broadcasts, shutdown)
            .await;
    }

    pub(crate) async fn start_discuss_bridge_until(
        &self,
        mut stream: mpsc::Receiver<DiscussStreamEvent>,
        mut broadcasts: broadcast::Receiver<YachBroadcast>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let mut stream_open = true;
        let mut broadcasts_open = true;
        while stream_open || broadcasts_open {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() { break; }
                },
                event = stream.recv(), if stream_open => match event {
                    Some(event) => {
                        let failure = match &event {
                            DiscussStreamEvent::SessionFailed { discuss_session_id, error, .. } => Some(RecordInteractiveFailureInput { session_id: *discuss_session_id, error: error.clone() }),
                            _ => None,
                        };
                        let overflow = match self.state.lock() {
                            Ok(mut state) => state.stream(event),
                            Err(_) => { tracing::error!("Discuss view state is unavailable"); break; }
                        };
                        self.changed.send_modify(|generation| *generation = generation.wrapping_add(1));
                        if let Some(failure) = failure { self.relay_session_failure(failure).await; }
                        if let Some(id) = overflow && self.cancel_session(id).await.is_err() {
                            tracing::error!("Could not cancel Discuss session after pending-request overflow");
                        }
                    }
                    None => {
                        stream_open = false;
                        if self.update(|state| state.interrupted(labels::STREAM_CLOSED.into())).is_err() { break; }
                    }
                },
                event = broadcasts.recv(), if broadcasts_open => match event {
                    Ok(YachBroadcast::Discuss(event)) => {
                        if self.update(|state| state.broadcast(event)).is_err() { break; }
                    }
                    Ok(_) => {},
                    Err(RecvError::Lagged(skipped)) => {
                        if self.update(|state| state.interrupted(labels::missed_broadcasts(skipped))).is_err() { break; }
                    }
                    Err(RecvError::Closed) => {
                        broadcasts_open = false;
                    }
                }
            }
        }
        stream.close();
        while let Some(event) = stream.recv().await {
            let failure = match &event {
                DiscussStreamEvent::SessionFailed {
                    discuss_session_id,
                    error,
                    ..
                } => Some(RecordInteractiveFailureInput {
                    session_id: *discuss_session_id,
                    error: error.clone(),
                }),
                _ => None,
            };
            if self
                .update(|state| {
                    state.stream(event);
                })
                .is_err()
            {
                break;
            }
            if let Some(failure) = failure {
                self.relay_session_failure(failure).await;
            }
        }
        let _ = self.update(|state| state.broadcast(DiscussBroadcast::ServerStopped));
    }

    async fn relay_session_failure(&self, input: RecordInteractiveFailureInput) {
        let result = match &self.ticket_service {
            Some(service) => service.record_interactive_failure(input).await.map(|_| ()),
            None => {
                return;
            }
        };
        if result.is_err() {
            tracing::warn!("Interactive session failure could not be delivered to Ticket");
            let _ = self.update(|state| state.interrupted(labels::FAILURE_RELAY_UNAVAILABLE.into()));
        }
    }

    pub fn snapshot(&self) -> Result<Snapshot, BridgeError> {
        Ok(self.state.lock()?.snapshot())
    }

    /// Prepares a saved session's local connection state before worker attach.
    /// Returns whether the caller should reconnect; active sessions and disposed
    /// inspector identities are deliberately left untouched.
    pub(crate) fn prepare_reconnect(&self, id: DiscussSessionId) -> Result<bool, BridgeError> {
        let mut reconnect = Ok(false);
        self.update(|state| reconnect = state.prepare_reconnect(id))?;
        reconnect
    }

    /// Retains a typed command failure so a starting session can be retried.
    pub(crate) fn record_command_failure(&self, id: DiscussSessionId, error: &BridgeError) -> Result<(), BridgeError> {
        self.update(|state| state.command_failed(id, error.to_string()))
    }

    /// Calls Corv's typed controls directly, including send, cancellation, and inspector operations.
    pub async fn call<T, F, Fut>(&self, id: DiscussSessionId, operation: F) -> Result<T, BridgeError>
    where
        F: FnOnce(Arc<dyn DiscussStreamingService>) -> Fut,
        Fut: Future<Output = Result<T, DiscussError>>,
    {
        let result: Result<T, BridgeError> = async {
            let service = self
                .service
                .clone()
                .ok_or(BridgeError::ServiceUnavailable)?;
            Ok(timeout(Duration::from_secs(15), operation(service)).await??)
        }
        .await;
        if let Err(error) = &result {
            self.update(|state| state.command_failed(id, error.to_string()))?;
        }
        result
    }

    /// Whether a harness is driving this session after Continue in; an unreadable driver counts as not handed over.
    pub(crate) async fn is_harness_driven(&self, id: DiscussSessionId) -> bool {
        let Some(bus_requests) = &self.bus_requests else {
            return false;
        };
        dispatch_get_session_driver(bus_requests, GetSessionDriverInput { session_id: id })
            .await
            .is_ok_and(|output| output.driver == SessionDriver::Harness)
    }

    /// Sends one user turn through the existing Discuss streaming service.
    pub async fn send_user_turn(&self, id: DiscussSessionId, text: String) -> Result<(), BridgeError> {
        self.send_user_turn_with_images(id, text, Vec::new()).await
    }

    /// Sends one user turn with attached images through the existing Discuss streaming service.
    pub async fn send_user_turn_with_images(
        &self,
        id: DiscussSessionId,
        text: String,
        images: Vec<DiscussImageAttachment>,
    ) -> Result<(), BridgeError> {
        self.refuse_closed_reconciliation(id).await?;
        if let Some(bus_requests) = &self.bus_requests
            && dispatch_get_session_driver(bus_requests, GetSessionDriverInput { session_id: id })
                .await?
                .driver
                == SessionDriver::Harness
        {
            return Err(BridgeError::HarnessDrivenSession);
        }
        self.call(id, |service| async move {
            service
                .send_user_turn(SendUserTurnInput {
                    discuss_session_id: id,
                    text,
                    images,
                })
                .await
                .map(|_| ())
        })
        .await
    }

    /// Updates the state and notifies subscribers.
    pub(super) fn update(&self, operation: impl FnOnce(&mut State)) -> Result<(), BridgeError> {
        {
            let mut state = self.state.lock()?;
            operation(&mut state);
        }
        self.changed
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        Ok(())
    }

    pub fn watch_view<View: 'static>(&self, cx: &mut Context<View>) -> Task<()> {
        self.watch_view_with(cx, |_, _| {})
    }

    /// Runs a foreground projection callback for each retained bridge-state change.
    pub fn watch_view_with<View: 'static>(
        &self,
        cx: &mut Context<View>,
        mut on_changed: impl FnMut(&mut View, &mut Context<View>) + Send + 'static,
    ) -> Task<()> {
        let mut changed = self.changed.subscribe();
        cx.spawn(async move |view, cx| {
            while changed.changed().await.is_ok() {
                if view
                    .update(cx, |view, cx| {
                        on_changed(view, cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    pub async fn answer_permission(&self, input: AnswerPermissionInput) -> Result<(), BridgeError> {
        let id = input.discuss_session_id;
        self.refuse_closed_reconciliation(id).await?;
        let request = input.permission_request_id;
        self.call(id, |service| async move { service.answer_permission(input).await })
            .await?;
        self.update(|state| state.permission_answered(id, request))
    }

    pub async fn answer_elicitation(&self, input: AnswerElicitationInput) -> Result<(), BridgeError> {
        let id = input.discuss_session_id;
        self.refuse_closed_reconciliation(id).await?;
        let request = input.elicitation_request_id;
        self.call(id, |service| async move { service.answer_elicitation(input).await })
            .await?;
        self.update(|state| state.elicitation_answered(id, request))
    }

    /// Maps typed cancellation to Corv's exported typed Cancel answer.
    pub async fn cancel_elicitation(&self, input: CancelElicitationInput) -> Result<(), BridgeError> {
        let id = input.discuss_session_id;
        self.refuse_closed_reconciliation(id).await?;
        let request = input.elicitation_request_id;
        self.call(id, |service| async move {
            service
                .answer_elicitation(AnswerElicitationInput {
                    discuss_session_id: id,
                    elicitation_request_id: request,
                    answer: DiscussElicitationAnswer::Cancel,
                })
                .await
        })
        .await?;
        self.update(|state| state.elicitation_answered(id, request))
    }

    pub async fn cancel_turn(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        self.call(id, |service| async move {
            service
                .cancel_turn(CancelTurnInput { discuss_session_id: id })
                .await
        })
        .await?;
        Ok(())
    }

    pub async fn cancel_session(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        if self
            .snapshot()?
            .sessions
            .iter()
            .any(|session| session.id == id && session.is_inspector)
        {
            return self.dispose_inspector(id).await;
        }
        self.call(id, |service| async move {
            service
                .cancel_session(CancelSessionInput { discuss_session_id: id })
                .await
        })
        .await?;
        self.update(|state| state.close(id, false))
    }

    pub(crate) fn dismiss(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        self.update(|state| state.dismiss(id))
    }

    /// Reserves, admits, and starts a provider child viewer, returning its binding on success.
    pub(crate) async fn open_inspector(
        &self,
        parent: DiscussSessionId,
        child: String,
    ) -> Result<InspectorBinding, BridgeError> {
        let binding = self
            .call(parent, |service| async move {
                service
                    .reserve_inspector(ReserveInspectorInput {
                        parent_session_id: parent,
                        child_session_id: child,
                    })
                    .await
                    .map(|reserved| reserved.binding)
            })
            .await?;
        let viewer = binding.viewer_session_id;
        self.start_reserved_inspector(
            parent,
            viewer,
            binding,
            |viewer| {
                self.call(viewer, move |service| async move {
                    service
                        .start_inspector(StartInspectorInput {
                            viewer_session_id: viewer,
                        })
                        .await
                        .map(|_| ())
                })
            },
            |viewer| self.dispose_inspector(viewer),
        )
        .await
    }

    /// Completes the reserved-viewer lifecycle with capacity and start-failure cleanup.
    pub(super) async fn start_reserved_inspector<Binding, Start, StartFuture, Dispose, DisposeFuture>(
        &self,
        parent: DiscussSessionId,
        viewer: DiscussSessionId,
        binding: Binding,
        start: Start,
        dispose: Dispose,
    ) -> Result<Binding, BridgeError>
    where
        Start: FnOnce(DiscussSessionId) -> StartFuture,
        StartFuture: Future<Output = Result<(), BridgeError>>,
        Dispose: FnOnce(DiscussSessionId) -> DisposeFuture,
        DisposeFuture: Future<Output = Result<(), BridgeError>>,
    {
        let mut admitted = false;
        if let Err(error) = self.update(|state| admitted = state.register_inspector(viewer)) {
            let _ = dispose(viewer).await;
            return Err(error);
        }
        if !admitted {
            let _ = dispose(viewer).await;
            return Err(BridgeError::SessionCapacity);
        }
        if let Err(error) = start(viewer).await {
            let _ = dispose(viewer).await;
            self.update(|state| state.command_failed(parent, error.to_string()))?;
            return Err(error);
        }
        Ok(binding)
    }

    /// Disposes an inspector viewer and closes its retained bridge state only after acknowledgement.
    pub(crate) async fn dispose_inspector(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        self.call(id, |service| async move {
            service
                .dispose_inspector(DisposeInspectorInput { viewer_session_id: id })
                .await
        })
        .await?;
        self.update(|state| state.close(id, true))
    }
}
