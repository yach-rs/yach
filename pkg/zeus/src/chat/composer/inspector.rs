//! Subagent inspection: opening, binding and disposing a read-only viewer of one subagent's session.

use std::sync::Arc;

use corv::{
    DiscussConfigOption, DiscussSessionId, DiscussStreamEvent, DiscussSubagentRecord, DiscussUtilityPayload,
    InspectorBinding,
};
use gpui::{
    Context, Entity, EventEmitter, IntoElement, ParentElement as _, Pixels, Render, Subscription, Task, Window, div,
    prelude::*, px,
};
use tokio::{runtime::Handle, sync::oneshot};

use super::{Composer, ComposerEvent};
use crate::utils::bus_watch::watch_bridge;
use hermes::{BridgeError, DiscussBridge};
use {
    crate::chat::tool_rail::render_nested_tool, crate::chat::transcript::TranscriptAction,
    crate::chat::transcript::TranscriptControls, crate::chat::transcript::TranscriptExpansion,
    crate::chat::transcript::TranscriptUiAction, crate::chat::transcript::TranscriptUiHandler,
    crate::chat::transcript::TranscriptView, crate::chat::transcript::render_transcript,
    crate::chat::view_model::TranscriptProjection, crate::chat::view_model::TurnIdentity,
    crate::labels::chat as labels, crate::settings::store::AssistantReadingSettings,
};

pub(super) struct InspectorSurface {
    pub(super) viewer_session_id: DiscussSessionId,
    pub(super) capture_id: String,
    pub(super) view: Entity<InspectorView>,
    pub(super) _events: Subscription,
    pub(super) disposing: bool,
    pub(super) disposal_generation: u64,
}

pub(super) fn retry_inspector_disposal(bridge: DiscussBridge, runtime: Handle, viewer: DiscussSessionId) {
    runtime.spawn(async move {
        if bridge.dispose_inspector(viewer).await.is_err() && bridge.dispose_inspector(viewer).await.is_err() {
            tracing::error!(%viewer, "Inspector disposal retry failed after its composer was released");
        }
    });
}

impl Composer {
    pub(super) fn open_inspector(&mut self, subagent: DiscussSubagentRecord, cx: &mut Context<Self>) {
        if self.retire_after_disposal || self.inspector_opening || subagent.child_session_id.is_none() {
            return;
        }
        if self
            .inspector
            .as_ref()
            .is_some_and(|inspector| inspector.capture_id == subagent.capture_id)
        {
            return;
        }
        self.inspector_generation = self.inspector_generation.wrapping_add(1);
        self.pending_inspector = Some(subagent);
        if let Some(inspector) = &self.inspector {
            self.dispose_inspector(inspector.viewer_session_id, cx);
        } else {
            self.start_pending_inspector(cx);
        }
    }

    pub(super) fn start_pending_inspector(&mut self, cx: &mut Context<Self>) {
        let Some(subagent) = self.pending_inspector.take() else {
            return;
        };
        let Some(child_session_id) = subagent.child_session_id.clone() else {
            return;
        };
        let parent_session_id = self.session_id;
        let generation = self.inspector_generation;
        self.inspector_opening = true;
        self.inspector_error = false;
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let cleanup_bridge = bridge.clone();
        let cleanup_runtime = runtime.clone();
        let failed_request_subagent = subagent.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = tx.send((
                subagent,
                bridge
                    .open_inspector(parent_session_id, child_session_id)
                    .await,
            ));
        });
        cx.spawn(async move |weak, app| {
            let (subagent, result) = rx
                .await
                .unwrap_or((failed_request_subagent, Err(BridgeError::ServiceUnavailable)));
            let mut completion = Some((subagent, result));
            let update = weak.update(app, |this, cx| {
                let Some((subagent, result)) = completion.take() else {
                    return;
                };
                let stale = !inspector_request_is_current(
                    parent_session_id,
                    generation,
                    this.session_id,
                    this.inspector_generation,
                );
                this.inspector_opening = false;
                match result {
                    Ok(binding) if stale => this.dispose_late_binding(binding, subagent, cx),
                    Ok(binding) => this.install_inspector(binding, subagent, cx),
                    Err(_) if stale => this.finish_pending_action(cx),
                    Err(_) => {
                        this.inspector_error = true;
                        this.finish_pending_action(cx);
                        cx.notify();
                    }
                }
            });
            if update.is_err()
                && let Some((_, Ok(binding))) = completion.take()
            {
                retry_inspector_disposal(cleanup_bridge, cleanup_runtime, binding.viewer_session_id);
            }
        })
        .detach();
    }

    pub(super) fn install_inspector(
        &mut self,
        binding: InspectorBinding,
        subagent: DiscussSubagentRecord,
        cx: &mut Context<Self>,
    ) {
        let viewer_session_id = binding.viewer_session_id;
        let capture_id = subagent.capture_id.clone();
        let parent_session_id = self.session_id;
        let bridge = self.bridge.clone();
        let settings = self.settings.clone();
        let view = cx.new(|cx| InspectorView::new(binding, parent_session_id, subagent, bridge, settings, cx));
        let events = cx.subscribe(&view, |_, _, event: &InspectorViewEvent, cx| match event {
            InspectorViewEvent::Expand(expansion) => cx.emit(ComposerEvent::Expand(expansion.clone())),
            InspectorViewEvent::SaveResponse(identity, text) => {
                cx.emit(ComposerEvent::SaveResponse(identity.clone(), text.clone()))
            }
            InspectorViewEvent::LoadTicketLink(id) => cx.emit(ComposerEvent::LoadTicketLink(id.clone())),
            InspectorViewEvent::OpenYachLink(link) => cx.emit(ComposerEvent::OpenYachLink(link.clone())),
        });
        self.load_subagent_model(viewer_session_id, capture_id.clone(), cx);
        self.inspector = Some(InspectorSurface {
            viewer_session_id,
            capture_id,
            view,
            _events: events,
            disposing: false,
            disposal_generation: 0,
        });
        self.inspector_error = false;
        self.finish_pending_action(cx);
        cx.notify();
    }

    /// Reads the subagent session's own model and effort once its viewer is attached.
    fn load_subagent_model(&mut self, viewer: DiscussSessionId, capture_id: String, cx: &mut Context<Self>) {
        if self.subagent_models.contains_key(&capture_id) {
            return;
        }
        let bridge = self.bridge.clone();
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = tx.send(bridge.inspector_config_options(viewer).await);
        });
        cx.spawn(async move |weak, app| {
            let Ok(Ok((options, agent_id))) = rx.await else { return };
            let Some(model) = subagent_model(&options, agent_id.as_deref()) else {
                return;
            };
            let _ = weak.update(app, |this, cx| {
                this.subagent_models.insert(capture_id, model);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn dispose_late_binding(
        &mut self,
        binding: InspectorBinding,
        subagent: DiscussSubagentRecord,
        cx: &mut Context<Self>,
    ) {
        let viewer_session_id = binding.viewer_session_id;
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let cleanup_bridge = bridge.clone();
        let cleanup_runtime = runtime.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = tx.send(bridge.dispose_inspector(viewer_session_id).await);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await.unwrap_or(Err(BridgeError::ServiceUnavailable));
            let mut completion = Some((binding, subagent, result));
            let update = weak.update(app, |this, cx| {
                let Some((binding, subagent, result)) = completion.take() else { return; };
                match result {
                    Ok(()) => {
                        this.inspector_opening = false;
                        this.finish_pending_action(cx);
                    }
                    Err(_) => {
                        this.inspector_opening = false;
                        this.inspector_error = true;
                        this.install_inspector(binding, subagent, cx);
                        if let Some(inspector) = &this.inspector {
                            inspector.view.update(cx, |view, cx| view.disposal_failed(cx));
                        }
                    }
                }
            });
            if update.is_err()
                && let Some((binding, _, Err(_))) = completion.take()
            {
                tracing::warn!(viewer_session_id = %binding.viewer_session_id, "Inspector disposal failed after its composer was released");
                retry_inspector_disposal(cleanup_bridge, cleanup_runtime, binding.viewer_session_id);
            }
        }).detach();
    }

    pub(super) fn dispose_inspector(&mut self, viewer_session_id: DiscussSessionId, cx: &mut Context<Self>) {
        let Some(inspector) = &mut self.inspector else {
            return;
        };
        if inspector.viewer_session_id != viewer_session_id || inspector.disposing {
            return;
        }
        inspector.disposing = true;
        inspector.disposal_generation = inspector.disposal_generation.wrapping_add(1);
        let generation = inspector.disposal_generation;
        inspector
            .view
            .update(cx, |view, cx| view.disposal_started(cx));
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let retry_bridge = bridge.clone();
        let retry_runtime = runtime.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = tx.send(bridge.dispose_inspector(viewer_session_id).await);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await.unwrap_or(Err(BridgeError::ServiceUnavailable));
            let mut completion = Some(result);
            let update = weak.update(app, |this, cx| {
                let Some(result) = completion.take() else {
                    return;
                };
                let matching = this.inspector.as_ref().is_some_and(|inspector| {
                    inspector.viewer_session_id == viewer_session_id && inspector.disposal_generation == generation
                });
                if !matching {
                    return;
                }
                match result {
                    Ok(()) => {
                        this.inspector = None;
                        this.inspector_error = false;
                        if this.pending_inspector.is_some() {
                            this.start_pending_inspector(cx);
                        } else {
                            this.finish_pending_action(cx);
                        }
                    }
                    Err(_) => {
                        this.inspector_error = true;
                        if let Some(inspector) = &mut this.inspector {
                            inspector.disposing = false;
                            inspector
                                .view
                                .update(cx, |view, cx| view.disposal_failed(cx));
                        }
                    }
                }
                cx.notify();
            });
            if update.is_err()
                && let Some(Err(_)) = completion.take()
            {
                retry_inspector_disposal(retry_bridge, retry_runtime, viewer_session_id);
            }
        })
        .detach();
    }

    pub(super) fn finish_pending_action(&mut self, cx: &mut Context<Self>) {
        if self.inspector_opening || self.inspector.is_some() {
            return;
        }
        if self.retire_after_disposal {
            self.retire_after_disposal = false;
            cx.emit(ComposerEvent::RetireSession(self.session_id));
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum InspectorViewEvent {
    /// Routes table/image expansion through the existing fullscreen owner.
    Expand(TranscriptExpansion),
    SaveResponse(TurnIdentity, String),
    LoadTicketLink(hades::ticket::TicketId),
    OpenYachLink(hades::utils::ticket_link::YachLink),
}

/// Read-only child transcript bound to Corv's reserved viewer session.
pub(in crate::chat) struct InspectorView {
    binding: InspectorBinding,
    parent_session_id: DiscussSessionId,
    subagent: DiscussSubagentRecord,
    bridge: DiscussBridge,
    settings: AssistantReadingSettings,
    projection: TranscriptProjection,
    controls: TranscriptControls,
    column_width: Option<Pixels>,
    pending_decisions: usize,
    snapshot_unavailable: bool,
    close_failed: bool,
    _bridge_watch: Task<()>,
    _ticket_watch: Option<Subscription>,
    _user_watch: Option<Subscription>,
}

impl EventEmitter<InspectorViewEvent> for InspectorView {}

impl InspectorView {
    /// Owns one observer task; dropping this view stops observation without cancelling its parent.
    pub(super) fn new(
        binding: InspectorBinding,
        parent_session_id: DiscussSessionId,
        subagent: DiscussSubagentRecord,
        bridge: DiscussBridge,
        settings: AssistantReadingSettings,
        cx: &mut Context<Self>,
    ) -> Self {
        let bridge_watch = watch_bridge(&bridge, cx);
        let ticket_watch =
            crate::components::project_store::ProjectStore::watch_tickets(cx, |_: &mut Self, cx| cx.notify());
        let user_watch = crate::components::project_store::ProjectStore::watch_user(
            hermes::UserUnit::State,
            cx,
            |_: &mut Self, cx| cx.notify(),
        );
        Self {
            binding,
            parent_session_id,
            subagent,
            bridge,
            settings,
            projection: Default::default(),
            controls: TranscriptControls::read_only(),
            column_width: None,
            pending_decisions: 0,
            snapshot_unavailable: false,
            close_failed: false,
            _bridge_watch: bridge_watch,
            _ticket_watch: ticket_watch,
            _user_watch: user_watch,
        }
    }

    /// Applies changed settings from the parent observer, never from `Render`.
    pub(super) fn update_settings(&mut self, settings: AssistantReadingSettings, cx: &mut Context<Self>) {
        self.settings = settings;
        cx.notify();
    }

    /// Applies provider-reported child state delivered by the parent utility observer.
    pub(super) fn update_subagent(&mut self, subagent: DiscussSubagentRecord, cx: &mut Context<Self>) {
        self.subagent = subagent;
        cx.notify();
    }

    /// Shows that closing failed; the panel's close control retries it.
    pub(super) fn disposal_failed(&mut self, cx: &mut Context<Self>) {
        self.close_failed = true;
        cx.notify();
    }

    /// Clears an earlier close failure while disposal is retried.
    pub(super) fn disposal_started(&mut self, cx: &mut Context<Self>) {
        self.close_failed = false;
        cx.notify();
    }

    pub(super) fn sync_bridge_snapshot(&mut self) -> bool {
        let Ok(snapshot) = self.bridge.snapshot() else {
            self.snapshot_unavailable = true;
            return false;
        };
        self.snapshot_unavailable = false;
        if let Some(parent) = snapshot
            .sessions
            .iter()
            .find(|session| session.id == self.parent_session_id)
            && let Some(surface_state) = parent
                .utilities
                .iter()
                .find_map(|event| match event.as_ref() {
                    DiscussStreamEvent::UtilityUpdate { utility, .. } => match &utility.payload {
                        DiscussUtilityPayload::Subagent { subagent }
                            if subagent.capture_id == self.subagent.capture_id =>
                        {
                            Some(subagent.surface_state)
                        }
                        _ => None,
                    },
                    _ => None,
                })
        {
            self.subagent.surface_state = surface_state;
        }
        let Some(viewer) = snapshot
            .sessions
            .iter()
            .find(|session| session.id == self.binding.viewer_session_id && session.is_inspector)
        else {
            self.pending_decisions = 0;
            self.projection = Default::default();
            self.controls = TranscriptControls::read_only();
            return false;
        };
        self.pending_decisions = viewer.pending.len();
        self.projection.consume_snapshot(
            viewer.id,
            viewer.connection_generation,
            viewer.truncated_events,
            viewer.epoch_start_offset,
            &viewer.events,
        );
        self.controls.retain_projection(self.projection.items());
        viewer.turn_active
    }

    pub(super) fn on_transcript_action(&self, cx: &Context<Self>) -> TranscriptUiHandler {
        let view = cx.weak_entity();
        Arc::new(move |action, app| {
            let _ = view.update(app, |this, cx| match action {
                TranscriptUiAction::Action(action) => {
                    match action {
                        TranscriptAction::ToggleSubagents(identity) => this.controls.toggle_subagents(identity),
                        TranscriptAction::ToggleTool(identity) => this.controls.toggle_tool(identity),
                        TranscriptAction::ToggleThought(identity) => this.controls.toggle_part(identity),
                        TranscriptAction::SelectTool(identity) => this.controls.select_tool(identity),
                        TranscriptAction::ToggleGroup(identity, expanded) => {
                            this.controls.toggle_group(identity, expanded)
                        }
                    }
                    cx.notify();
                }
                TranscriptUiAction::Expand(expansion) => {
                    cx.emit(InspectorViewEvent::Expand(expansion));
                }
                TranscriptUiAction::SaveResponse(identity, text) => {
                    cx.emit(InspectorViewEvent::SaveResponse(identity, text))
                }
                TranscriptUiAction::CopyMarkdown(identity) => {
                    if let Some(markdown) = this.projection.turn_markdown(&identity) {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown));
                    }
                }
                TranscriptUiAction::LoadTicketLink(id) => cx.emit(InspectorViewEvent::LoadTicketLink(id)),
                TranscriptUiAction::OpenYachLink(link) => cx.emit(InspectorViewEvent::OpenYachLink(link)),
                TranscriptUiAction::RetryHistory(_)
                | TranscriptUiAction::LoadEarlier(_)
                | TranscriptUiAction::RetryMessage(_)
                | TranscriptUiAction::ReadAloud(_)
                | TranscriptUiAction::OpenFile(_) => {}
            });
        })
    }
}

impl Render for InspectorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let turn_active = self.sync_bridge_snapshot();
        // The panel above already names the delegation; only problems precede the child transcript.
        let mut view = div().flex().flex_col().gap_2();
        if self.snapshot_unavailable {
            return view.child(labels::SESSION_ACTION_FAILED);
        }
        if self.pending_decisions > 0 {
            view = view.child(labels::pending_decisions(self.pending_decisions));
        }
        if self.close_failed {
            view = view.child(labels::SESSION_ACTION_FAILED);
        }
        // A tool's details take the panel's whole width in place of the child transcript; their X returns to it.
        if let Some(identity) = self
            .controls
            .visible_selected_tool(self.projection.items(), &self.settings, &[])
            && let Some(tool) = self.projection.tool_call(identity)
        {
            let close = cx.listener(|this, _, _, cx| {
                this.controls.close_tool();
                cx.notify();
            });
            return view.child(render_nested_tool(tool, identity, Box::new(close), cx));
        }
        let handler = self.on_transcript_action(cx);
        let items = self.projection.items();
        let name = self.subagent.agent_name.clone();
        let transcript = TranscriptView {
            controls: &self.controls,
            on_action: &handler,
            settings: &self.settings,
            assistant_name: &name,
            turn_active,
            image_dir: None,
            column_width: self.column_width,
            subagents: &[],
            activity: None,
            speech_available: false,
            speaking: None,
        };
        let weak = cx.weak_entity();
        let measure = gpui::canvas(
            move |bounds, _, cx| {
                let width = bounds.size.width;
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |view, cx| {
                        let width = (width > px(0.0)).then_some(width);
                        if view.column_width != width {
                            view.column_width = width;
                            cx.notify();
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .w_full()
        .h_0();
        view.child(measure)
            .child(render_transcript(items, &transcript, cx))
    }
}

/// "model · effort" from a session's options, as the chat's model button shows it; `None` when neither is offered.
fn subagent_model(options: &[DiscussConfigOption], agent_id: Option<&str>) -> Option<String> {
    let find = |key: &str| {
        options
            .iter()
            .find(|option| Some(option.id.as_str()) != agent_id && (option.category == key || option.id == key))
    };
    let label = |option: &DiscussConfigOption| {
        option
            .options
            .iter()
            .find(|choice| choice.value == option.value)
            .map_or_else(|| option.value.clone(), |choice| choice.label.clone())
    };
    let model = find("model").map(label);
    let effort = find("thought_level")
        .or_else(|| find("model_config"))
        .or_else(|| find("effort"))
        .map(label);
    (model.is_some() || effort.is_some()).then(|| labels::model_button(model.as_deref(), effort.as_deref()))
}

pub(super) fn inspector_request_is_current(
    requested_session: DiscussSessionId,
    requested_generation: u64,
    current_session: DiscussSessionId,
    current_generation: u64,
) -> bool {
    requested_session == current_session && requested_generation == current_generation
}
