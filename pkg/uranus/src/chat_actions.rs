//! The Chat screen's taps: opening and closing a conversation, sending, the queue, saved
//! responses, earlier turns and staged images.

use std::future::Future;
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use aves::flow::GraphNode;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use corv::DiscussSessionId;
use hades::gate::{GateEvaluation, GatePolicySelection};
use hades::ticket::{
    ChildSource, CloseReason, CurrentFactText, EntryStatus, InteractiveSessionState, MergeBackState,
    SequenceDefinition, TicketId, TicketState,
};
use hades::user::{Researcher, WorkshopRoom};
use hades::utils::ticket_link::YachLink;
use hermes::{Call, CallSuccess, PipeClient, Scope};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Weak};

use crate::MobileApp;
use crate::chat::{OpenChat, StagedImage};
use crate::common::{HostReason, HostStatus};
use crate::file::{self, File, FileViewerRequest};
use crate::shell::{
    Interaction, PENDING_STAGE_CHAT, PickFailed, PickedImage, SCREENS, call_status, chat, host_call, host_store,
    open_ticket, outcome, reshow, with_chat,
};
use crate::store;
use crate::workshop::Workshop;

/// The most images one draft stages.
const MAX_STAGED: usize = 8;

fn has_interactive_node(node: &GraphNode) -> bool {
    match node {
        GraphNode::Leaf { node } => node.node_kind.as_str() == "YachInteractiveSession",
        GraphNode::AlwaysSucceed { child } => has_interactive_node(child),
        GraphNode::Sequence { children }
        | GraphNode::Selector { children }
        | GraphNode::Fallback { children }
        | GraphNode::Parallel { children, .. } => children.iter().any(has_interactive_node),
    }
}

fn show_chat_file(
    app: &MobileApp,
    file: &FileViewerRequest,
    line: i32,
    is_image: bool,
    raster: Option<SharedPixelBuffer<Rgba8Pixel>>,
) {
    let mut model = SCREENS.with(|screens| File::default().model(file, &screens.borrow().me.preferences.reading));
    model.target_line = line;
    model.is_image = is_image;
    if let Some(raster) = raster {
        model.empty = false;
        model.raster = Image::from_rgba8(raster);
    }
    app.set_chat_file_model(model);
}

fn decode_chat_image(data: &str) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let bytes = STANDARD.decode(data).ok()?;
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.into_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(
        image.as_raw(),
        image.width(),
        image.height(),
    ))
}

/// Clears only the draft and attachments identified by a host receipt.
pub(crate) fn accept_submission(app: &MobileApp, open: &mut OpenChat, id: uuid::Uuid) {
    if !open
        .submission
        .as_ref()
        .is_some_and(|(_, _, held)| *held == id)
    {
        return;
    }
    let Some((text, images, _)) = open.submission.take() else {
        return;
    };
    let unchanged = open.staged.iter().map(|item| &item.id).eq(images.iter())
        && app.get_chat_draft().as_str().trim_end_matches('\n') == text;
    open.staged.retain(|item| !images.contains(&item.id));
    if unchanged {
        app.set_chat_draft(Default::default());
    }
    open.sending = false;
    open.submission_waiting = false;
}

impl Interaction {
    fn open_workshop_link(&self, app: &MobileApp, room: WorkshopRoom) {
        let Some(client) = self.client() else {
            with_chat(app, |open| {
                open.outcome = HostStatus::Unavailable(HostReason::TransportUnavailable)
            });
            return;
        };
        let Some(binding) = client.proven_binding() else {
            with_chat(app, |open| {
                open.outcome = HostStatus::Unavailable(HostReason::TransportUnavailable)
            });
            return;
        };
        let Some(instance) = chat(|open| open.instance) else {
            return;
        };
        let entry = app.get_stack_entry_id();
        let state = self.state.clone();
        let generation = state.snapshot().generation;
        let _ = app.as_weak().upgrade_in_event_loop(move |app| {
            let snapshot = state.snapshot();
            if app.get_stack_entry_id() != entry
                || snapshot.generation != generation
                || snapshot.generation != binding.generation
                || snapshot.connection != hermes::ConnectionPhase::ConnectedProof
                || !snapshot
                    .selected_host
                    .is_some_and(|host| host.id == binding.host)
                || client.proven_binding().as_ref() != Some(&binding)
                || chat(|open| open.instance) != Some(instance)
            {
                return;
            }
            let held = client.store().and_then(|store| store.user_state());
            let access = match &held {
                Some(Err(())) => HostStatus::Unavailable(HostReason::HostError),
                _ => Workshop::destination(
                    held.as_ref()
                        .and_then(|value| value.as_ref().ok())
                        .map(AsRef::as_ref),
                    true,
                ),
            };
            if access != HostStatus::Populated {
                with_chat(&app, |open| open.outcome = access);
                return;
            }
            let agent = match room.researcher() {
                Researcher::Phases => "Vera",
                Researcher::Context => "Clara",
                Researcher::Machines => "Mira",
            };
            app.invoke_open_workshop_agent(agent.into());
        });
    }

    fn open_chat_link(&self, app: &MobileApp, link: String) {
        if let Ok(destination) = link.parse::<YachLink>() {
            let (ticket, conversation) = match destination {
                YachLink::Ticket(ticket) => (ticket, false),
                YachLink::TicketConversation(ticket) => (ticket, true),
                YachLink::WorkshopRoom(room) => {
                    self.open_workshop_link(app, room);
                    return;
                }
            };
            let Some(client) = self.client() else {
                with_chat(app, |open| {
                    open.outcome = HostStatus::Unavailable(HostReason::TransportUnavailable)
                });
                return;
            };
            let weak = app.as_weak();
            let entry = app.get_stack_entry_id();
            let generation = self.state.snapshot().generation;
            let state = self.state.clone();
            self.runtime.spawn(async move {
                let detail = match client.store() {
                    Some(store) => store.fresh_ticket_detail(&ticket).await.ok(),
                    None => None,
                };
                let _ = weak.upgrade_in_event_loop(move |app| {
                    if app.get_stack_entry_id() != entry || state.snapshot().generation != generation {
                        return;
                    }
                    let Some(detail) = detail else {
                        with_chat(&app, |open| {
                            open.outcome = HostStatus::Unavailable(HostReason::HostError)
                        });
                        return;
                    };
                    let project = detail.view.ticket.project_id.0.clone();
                    if conversation {
                        let current = &detail.view.ticket;
                        let ready = current.entries.iter().any(|entry| {
                            entry.stage_number == current.current_stage
                                && matches!(entry.session_state, Some(InteractiveSessionState::Ready))
                        });
                        if let Some(session) = current.current_interactive_session().filter(|_| ready) {
                            app.invoke_navigate_chat(project.into(), ticket.0.into(), session.to_string().into());
                        } else {
                            with_chat(&app, |open| {
                                open.outcome = HostStatus::Unavailable(HostReason::StaleGeneration)
                            });
                        }
                    } else {
                        app.invoke_navigate_ticket(project.into(), ticket.0.into());
                    }
                });
            });
            return;
        }
        let local = link.strip_prefix("file://").unwrap_or(&link);
        let provider_image = local.starts_with('/')
            || local
                .as_bytes()
                .get(1..3)
                .is_some_and(|pair| pair[0] == b':' && matches!(pair[1], b'/' | b'\\'));
        let (path, line) = link
            .split_once("#L")
            .map_or((link.as_str(), 0), |(path, range)| {
                (
                    path,
                    range
                        .split('-')
                        .next()
                        .and_then(|line| line.parse::<i32>().ok())
                        .unwrap_or_default(),
                )
            });
        let (path, line) = if line == 0 {
            path.rsplit_once(':')
                .and_then(|(path, line)| {
                    line.parse::<i32>()
                        .ok()
                        .filter(|line| *line > 0)
                        .map(|line| (path, line))
                })
                .unwrap_or((path, 0))
        } else {
            (path, line)
        };
        let path = if provider_image { local } else { path };
        let line = if provider_image { 0 } else { line };
        if path.is_empty() || (!provider_image && path.contains([':', '\\', '?', '#'])) {
            return;
        }
        let scope = if app.get_current_chat_tab() == 0 {
            chat(|open| {
                (
                    Some(open.session),
                    open.project.clone(),
                    open.ticket.clone(),
                    open.stage,
                )
            })
        } else {
            host_store().and_then(|store| {
                let chat_stage = (app.get_current_chat_tab() > 0)
                    .then(|| chat(|open| open.ticket_stage(&store)).flatten())
                    .flatten();
                open_ticket(|open| {
                    let detail = crate::ticket::held(&store, &open.ticket)?;
                    let stage = chat_stage
                        .filter(|(ticket, _)| ticket == &open.ticket && open.stage.is_none())
                        .map_or_else(|| open.selected(&detail), |(_, stage)| stage);
                    let entry = detail
                        .view
                        .ticket
                        .entries
                        .iter()
                        .find(|entry| entry.stage_number == stage)?;
                    Some((
                        entry.session_id,
                        detail.view.ticket.project_id.0.clone(),
                        Some(open.ticket.clone()),
                        Some(stage),
                    ))
                })
                .flatten()
            })
        };
        let Some((session, project_id, ticket_id, stage)) = scope else {
            return;
        };
        let title = path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
        let path = path.to_owned();
        let call = if provider_image {
            let Some(session) = session else { return };
            Call::ReadChatImage {
                session,
                path: path.clone(),
            }
        } else {
            Call::ReadChatFile {
                project_id,
                ticket_id,
                stage,
                session,
                path: path.clone(),
            }
        };
        let mut file = FileViewerRequest {
            document_id: link.clone(),
            title,
            subtitle: Some(path),
            git_provenance: false,
            status: HostStatus::Loading,
            content: None,
        };
        app.set_chat_file_link(link.clone().into());
        show_chat_file(app, &file, line, provider_image, None);
        let Some(client) = self.client() else {
            file.status = HostStatus::Unavailable(HostReason::HostError);
            show_chat_file(app, &file, line, provider_image, None);
            return;
        };
        let weak = app.as_weak();
        let entry = app.get_stack_entry_id();
        let tab = app.get_current_chat_tab();
        let chat_id = app.get_current_chat_id();
        self.runtime.spawn(async move {
            let result = client.request(call).await;
            let mut raster = None;
            file.status = match result {
                Ok(CallSuccess::ChatImage { data }) => {
                    raster = tokio::task::spawn_blocking(move || decode_chat_image(&data))
                        .await
                        .ok()
                        .flatten();
                    if raster.is_some() {
                        HostStatus::Populated
                    } else {
                        HostStatus::ErrorWithRetry(HostReason::HostError)
                    }
                }
                Ok(CallSuccess::ChatFile { content }) => {
                    file.content = Some(file::content(&file.title, content));
                    HostStatus::Populated
                }
                Ok(_) => HostStatus::ErrorWithRetry(HostReason::HostError),
                // File reads have no side effects: a lost reply can safely be retried.
                Err(hermes::CallError::OutcomeUnknown) => HostStatus::ErrorWithRetry(HostReason::HostError),
                Err(error) => call_status(Err(error)),
            };
            let _ = weak.upgrade_in_event_loop(move |app| {
                if app.get_chat_file_link().as_str() == link
                    && app.get_stack_entry_id() == entry
                    && app.get_current_chat_tab() == tab
                    && app.get_current_chat_id() == chat_id
                {
                    show_chat_file(&app, &file, line, provider_image, raster);
                }
            });
        });
    }

    /// Opens a conversation, or returns to the one already open, and follows it on the host.
    pub(crate) fn open_chat(&self, app: &MobileApp, project: &str, ticket: &str, chat: &str) {
        if chat.is_empty() {
            self.close_chat();
            app.set_chat_draft(Default::default());
            reshow(app);
            return;
        }
        let Ok(session) = chat.parse::<DiscussSessionId>() else {
            return;
        };
        let ticket = (!ticket.is_empty()).then(|| TicketId(ticket.to_owned()));
        let stage = PENDING_STAGE_CHAT
            .with(|pending| pending.borrow_mut().take())
            .filter(|(pending_ticket, pending_session, _)| {
                Some(pending_ticket) == ticket.as_ref() && *pending_session == session
            })
            .map(|(.., stage)| stage);
        let changed = SCREENS.with(|screens| {
            let open = &mut screens.borrow_mut().chat.open;
            if open.as_ref().is_none_or(|open| open.session != session) {
                *open = Some(OpenChat::new(session, project.to_owned(), ticket, stage));
                return true;
            }
            false
        });
        if changed {
            app.set_chat_draft(Default::default());
        }
        self.run(|client| async move { client.follow_chat(session).await });
        self.refresh_chat(app.get_current_chat_tab().max(0));
        reshow(app);
    }

    /// Closes the open conversation and lets go of its feeds.
    pub(crate) fn close_chat(&self) {
        let open = SCREENS.with(|screens| screens.borrow_mut().chat.open.take());
        if open.is_some() {
            self.run(|client| async move { client.unfollow_chat().await });
        }
    }

    fn approve_chat(&self, app: &MobileApp) {
        let target = host_store().and_then(|store| chat(|open| open.approval(&store)).flatten());
        let client = self.client();
        let Some(Some(session)) = with_chat(app, |open| {
            if open.approving || open.approved.is_some() || matches!(open.outcome, HostStatus::OutcomeUnknown) {
                return None;
            }
            open.outcome = HostStatus::Loading;
            open.approving = true;
            Some(open.session)
        }) else {
            return;
        };
        let weak = app.as_weak();
        let entry = app.get_stack_entry_id();
        self.runtime.spawn(async move {
            let result = match (client, target) {
                (Some(client), Some(target)) => Self::send_approval(&client, session, target).await,
                (None, _) => Err(HostStatus::ErrorWithRetry(HostReason::TransportUnavailable)),
                (_, None) => Err(HostStatus::ErrorWithRetry(HostReason::StaleGeneration)),
            };
            let _ = weak.upgrade_in_event_loop(move |app| {
                if app.get_stack_entry_id() != entry {
                    return;
                }
                let accepted = with_chat(&app, |open| {
                    if open.session != session || !open.approving {
                        return false;
                    }
                    open.approving = false;
                    match result {
                        Ok(approval) => {
                            open.outcome = HostStatus::Populated;
                            open.approved = Some(approval);
                            true
                        }
                        Err(status) => {
                            open.outcome = status;
                            false
                        }
                    }
                });
                if accepted == Some(true) {
                    app.set_chat_approval_waiting(true);
                    let weak = app.as_weak();
                    slint::Timer::single_shot(Duration::from_millis(200), move || {
                        if let Some(app) = weak.upgrade()
                            && chat(|open| open.session == session && open.approved.is_some()) == Some(true)
                        {
                            app.set_chat_approval_lowered(true);
                            Self::advance_chat_approval(&app);
                        }
                    });
                }
            });
        });
    }

    async fn send_approval(
        client: &PipeClient,
        session: DiscussSessionId,
        target: hermes::Approval,
    ) -> Result<hermes::Approval, HostStatus> {
        let store = client
            .store()
            .ok_or(HostStatus::ErrorWithRetry(HostReason::TransportUnavailable))?;
        let detail = store
            .fresh_ticket_detail(&target.ticket_id)
            .await
            .map_err(|_| HostStatus::ErrorWithRetry(HostReason::HostError))?;
        if detail.view.ticket.current_interactive_session() != Some(session)
            || hermes::approval(&detail).as_ref() != Some(&target)
        {
            return Err(HostStatus::ErrorWithRetry(HostReason::StaleGeneration));
        }
        let result = client
            .request(Call::ApproveStage {
                ticket_id: target.ticket_id.clone(),
                stage_number: target.stage_number,
                run: target.run,
                destination_override: None,
                prepared_message_edit: None,
            })
            .await;
        if let Err(error) = result {
            return Err(call_status(Err(error)));
        }
        let _ = store.fresh_ticket_detail(&target.ticket_id).await;
        Ok(target)
    }

    pub(crate) fn advance_chat_approval(app: &MobileApp) {
        if !app.get_chat_approval_lowered() || app.get_current_view() != crate::MobileView::Chat {
            return;
        }
        let Some(Some((project, approval))) = chat(|open| Some((open.project.clone(), open.approved.clone()?))) else {
            return;
        };
        let Some(held) = host_store().and_then(|store| store.ticket(&approval.ticket_id)) else {
            return;
        };
        let ticket = &held.view.ticket;
        let labels = app.global::<crate::MobileLabels>();
        if let Some(facts) = held
            .detail
            .as_ref()
            .and_then(|detail| detail.stages.as_ref())
            .and_then(|stages| {
                stages
                    .iter()
                    .find(|facts| facts.stage_number == approval.stage_number && facts.merge_back_fenced)
            })
        {
            if facts.merge_back_state == Some(MergeBackState::FailedPreserved) {
                app.set_chat_approval_result(
                    facts
                        .merge_back_refusal_reason
                        .clone()
                        .map(Into::into)
                        .unwrap_or_else(|| labels.get_notification_ticket_phase_failed()),
                );
            } else if facts.merge_back_state == Some(MergeBackState::Running)
                && let Some(session) = facts.merge_back_session_id
            {
                Self::open_approved_chat(app, project, approval.ticket_id, approval.stage_number, session);
            }
            return;
        }
        if let TicketState::Closed { reason } = ticket.state {
            app.set_approval_ticket_closed(true);
            app.set_celebrate_ticket(matches!(reason, CloseReason::Completed | CloseReason::Published));
            app.set_chat_approval_result(labels.get_notification_ticket_closed());
            return;
        }
        if matches!(
            held.view.current_fact.text,
            CurrentFactText::LandingLost | CurrentFactText::LaunchFailed | CurrentFactText::SessionDisconnected
        ) {
            app.set_chat_approval_result(labels.get_notification_ticket_phase_failed());
            return;
        }
        if ticket.current_stage == approval.stage_number
            && ticket
                .entries
                .iter()
                .position(|entry| entry.stage_number == approval.stage_number)
                .and_then(|index| held.view.gates.get(index))
                .and_then(Option::as_ref)
                .is_some_and(|gate| {
                    matches!(gate.rule, GatePolicySelection::Quorum { .. })
                        && matches!(
                            gate.state,
                            Some(GateEvaluation::WaitingForApproval | GateEvaluation::Blocked)
                        )
                })
        {
            app.set_chat_approval_result(labels.get_chat_approval_recorded());
            return;
        }
        let Some(next) = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number > approval.stage_number)
        else {
            return;
        };
        if next.status == EntryStatus::LaunchFailed {
            app.set_chat_approval_result(labels.get_notification_ticket_phase_failed());
        } else if let Some(session) = next.session_id {
            if matches!(next.session_state, Some(InteractiveSessionState::Ready)) {
                Self::open_approved_chat(app, project, approval.ticket_id, next.stage_number, session);
            }
        } else if ticket.current_stage == next.stage_number && next.status != EntryStatus::Upcoming {
            let child = match &next.definition {
                SequenceDefinition::Stage { stage } => &stage.child,
                SequenceDefinition::Publication { child, .. } => child.as_ref(),
            };
            let interactive = match child {
                ChildSource::Interactive { .. } => true,
                ChildSource::Pinned { definition, .. } => has_interactive_node(&definition.graph.root),
                ChildSource::Referenced { .. } | ChildSource::Agent { .. } => false,
            };
            if !interactive {
                app.set_chat_approval_result(labels.get_state_working());
            }
        }
    }

    fn open_approved_chat(app: &MobileApp, project: String, ticket: TicketId, stage: u32, session: DiscussSessionId) {
        with_chat(app, |open| open.approved = None);
        PENDING_STAGE_CHAT.with(|pending| *pending.borrow_mut() = Some((ticket.clone(), session, stage)));
        app.invoke_replace_chat(project.into(), ticket.0.into(), session.to_string().into());
        app.set_chat_approval_waiting(false);
        app.set_chat_approval_lowered(false);
    }

    /// Runs one action on the open conversation and shows how it went: on the conversation,
    /// or on its tabs when `page`. What the action changed is asked for again afterwards.
    fn act<Fut>(&self, app: &Weak<MobileApp>, page: bool, action: impl FnOnce(PipeClient, DiscussSessionId) -> Fut)
    where
        Fut: Future<Output = HostStatus> + Send + 'static,
    {
        let (Some(app), Some(client)) = (app.upgrade(), self.client()) else {
            return;
        };
        let Some(session) = with_chat(&app, |open| {
            *outcome(open, page) = HostStatus::Loading;
            open.session
        }) else {
            return;
        };
        let (weak, this, action) = (app.as_weak(), self.clone(), action(client.clone(), session));
        self.runtime.spawn(async move {
            let status = action.await;
            if let Some(store) = client.store() {
                store.invalidate(Scope::Sessions, &session.to_string());
            }
            let _ = weak.upgrade_in_event_loop(move |app| {
                let ticket = with_chat(&app, |open| {
                    if open.session == session {
                        *outcome(open, page) = status;
                    }
                    open.ticket.clone().filter(|_| page)
                });
                if let (Some(Some(ticket)), Some(store)) = (ticket, host_store()) {
                    store.invalidate(Scope::Ticket, &ticket.0);
                }
                this.refresh_chat(app.get_current_chat_tab());
            });
        });
    }

    /// Sends one pipe call for the open conversation.
    pub(crate) fn call(&self, app: &Weak<MobileApp>, page: bool, call: impl FnOnce(DiscussSessionId) -> Option<Call>) {
        self.act(app, page, |client, session| {
            let call = call(session);
            async move {
                match call {
                    Some(call) => call_status(client.request(call).await.map(|_| ())),
                    None => HostStatus::Unavailable(HostReason::HostError),
                }
            }
        });
    }

    /// Calls one published Discuss operation for the open conversation.
    pub(crate) fn discuss<I: serde::Serialize + Send + 'static>(
        &self,
        app: &Weak<MobileApp>,
        operation: &'static str,
        input: impl FnOnce(DiscussSessionId) -> I,
    ) {
        self.act(app, false, |client, session| {
            let input = input(session);
            async move {
                let operations = corv::discuss_operation_descriptors_with_root_error();
                host_call(&client, operations, operation, input).await
            }
        });
    }

    pub(crate) fn bind_chat(&self, app: &MobileApp) {
        let weak = app.as_weak();
        app.on_chat_toggle_subagents(move |id| {
            if let Some(app) = weak.upgrade() {
                with_chat(&app, |open| {
                    if !open.shown_subagents.remove(id.as_str()) {
                        open.shown_subagents.insert(id.to_string());
                    }
                });
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_open_link(move |link| {
            if let Some(app) = weak.upgrade() {
                this.open_chat_link(&app, link.to_string());
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_send(move |text| this.send(&weak, text.to_string()));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_approve(move || {
            if let Some(app) = weak.upgrade() {
                tracing::debug!("Mobile Chat approval activated");
                this.approve_chat(&app);
            }
        });
        let weak = app.as_weak();
        app.on_chat_approval_dismiss(move || {
            if let Some(app) = weak.upgrade() {
                with_chat(&app, |open| open.approved = None);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_cancel_turn(move || this.call(&weak, false, |session| Some(Call::CancelTurn { session })));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_queue_edit(move |id, text| {
            let (Ok(id), text) = (id.parse(), text.to_string()) else {
                return;
            };
            this.call(&weak, false, |session| Some(Call::EditQueuedTurn { session, id, text }));
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_queue_delete(move |id| {
            let Ok(id) = id.parse() else { return };
            this.call(&weak, false, |session| Some(Call::DeleteQueuedTurn { session, id }));
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_queue_send_now(move |id| {
            let Ok(id) = id.parse() else { return };
            this.call(&weak, false, |session| {
                Some(Call::SteerQueue {
                    session,
                    entry: Some(id),
                })
            });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_queue_retry(move || this.call(&weak, false, |session| Some(Call::RetryQueue { session })));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_reset(move || this.call(&weak, false, |session| Some(Call::ResetSession { session })));
        let weak = app.as_weak();
        app.on_chat_retry_action(move || {
            // A failed action is not replayed: its outcome is cleared and the user acts again.
            if let Some(app) = weak.upgrade() {
                with_chat(&app, |open| {
                    open.outcome = HostStatus::Idle;
                    open.action_error = None;
                });
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_rename(move |title| {
            let display_title = title.to_string();
            this.discuss(&weak, "renameSession", |discuss_session_id| corv::RenameSessionInput {
                discuss_session_id,
                display_title,
            });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_permission_answer(move |id, option| {
            let Ok(permission_request_id) = id.parse().map(corv::PermissionRequestId) else {
                return;
            };
            let option_id = option.to_string();
            this.call(&weak, false, |discuss_session_id| {
                let input = corv::AnswerPermissionInput {
                    discuss_session_id,
                    permission_request_id,
                    option: corv::DiscussPermissionOption::Select { option_id },
                };
                Some(Call::AnswerPermission(input.into()))
            });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_save_response(move |id, name| this.save_response(&weak, id.as_str(), name.to_string()));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_load_earlier(move |_| this.load_earlier(&weak));
    }

    /// Saves one user prompt under the name the user gave it.
    fn save_response(&self, app: &Weak<MobileApp>, id: &str, name: String) {
        let held = host_store();
        let saved = chat(|open| {
            let turn = open
                .turns(held.as_ref())
                .into_iter()
                .find(|turn| turn.id.key() == id)?;
            let source = held.as_ref().and_then(|store| {
                let sessions = store::sessions().held(store)?;
                let session = sessions
                    .sessions
                    .iter()
                    .find(|session| session.discuss_session_id == open.session)?;
                let title = session
                    .display_title
                    .as_ref()
                    .filter(|title| !title.is_empty())
                    .unwrap_or(&session.session_name);
                Some(hades::user::ResponseSourceSession {
                    id: open.session,
                    title: title.clone(),
                })
            });
            Some((turn.prompt_text()?, source))
        })
        .flatten();
        let Some((message, source_session)) = saved.filter(|_| !name.trim().is_empty()) else {
            return;
        };
        self.act(app, false, |client, _| async move {
            let input = hades::user::CreateSavedResponseInput {
                response: hades::user::CreateResponse {
                    name,
                    message,
                    description: None,
                    source_session,
                },
            };
            let operations = hades::user::user_operation_descriptors_with_root_error();
            host_call(&client, operations, "createSavedResponse", input).await
        });
    }

    /// Reads the saved page before the oldest turn shown and puts it in front.
    fn load_earlier(&self, app: &Weak<MobileApp>) {
        let held = host_store();
        let tapped = chat(|open| Some((open.session, open.earlier_cursor, open.before(held.as_ref()?)?))).flatten();
        let (Some((session, expected, cursor)), Some(store)) = (tapped, held) else {
            return;
        };
        let weak = app.clone();
        self.runtime.spawn(async move {
            let Ok(page) = store::session_page(session, Some(cursor)).ask(&store).await else {
                return;
            };
            let _ = weak.upgrade_in_event_loop(move |app| {
                with_chat(&app, |open| {
                    if open.session != session || open.earlier_cursor != expected {
                        return;
                    }
                    let shown: Vec<_> = open.earlier.iter().map(|turn| turn.position).collect();
                    let earlier = page
                        .turns
                        .iter()
                        .filter(|turn| !shown.contains(&turn.position))
                        .cloned();
                    open.earlier.splice(0..0, earlier);
                    open.earlier_cursor = Some(page.earlier);
                });
            });
        });
    }

    /// Sends the draft with its staged images, or queues it while the agent is working.
    /// Images stay staged unless the host accepted them.
    fn send(&self, app: &Weak<MobileApp>, draft: String) {
        let text = draft.trim_end_matches('\n').to_owned();
        let Some((ids, images)) = chat(|open| {
            (!open.sending).then(|| {
                open.staged
                    .iter()
                    .map(|item| (item.id.clone(), item.image.clone()))
                    .unzip::<_, _, Vec<_>, Vec<_>>()
            })
        })
        .flatten() else {
            return;
        };
        if text.trim().is_empty() && images.is_empty() {
            return;
        }
        let (Some(app), Some(client)) = (app.upgrade(), self.client()) else {
            return;
        };
        let Some((session, submission)) = with_chat(&app, |open| {
            let id = match &open.submission {
                Some((held_text, held_ids, id)) if *held_text == text && *held_ids == ids => *id,
                _ => uuid::Uuid::new_v4(),
            };
            open.submission = Some((text.clone(), ids, id));
            open.sending = true;
            open.submission_waiting = false;
            open.outcome = HostStatus::Idle;
            open.action_error = None;
            (open.session, id)
        }) else {
            return;
        };
        let weak = app.as_weak();
        self.runtime.spawn(async move {
            let call = Call::Enqueue {
                session,
                text,
                attachments: images
                    .into_iter()
                    .map(hermes::WireAttachment::Image)
                    .collect(),
                restored_count: None,
                submission: Some(submission),
            };
            let result = client.request(call).await;
            let _ = weak.upgrade_in_event_loop(move |app| {
                with_chat(&app, |open| {
                    if open.session != session
                        || !open
                            .submission
                            .as_ref()
                            .is_some_and(|(_, _, id)| *id == submission)
                    {
                        return;
                    }
                    open.sending = false;
                    match result {
                        Ok(CallSuccess::Enqueued {
                            enqueued: true,
                            submission: receipt,
                        }) if receipt.is_none() || receipt == Some(submission) => {
                            accept_submission(&app, open, submission);
                        }
                        Err(hermes::CallError::OutcomeUnknown) => open.submission_waiting = true,
                        Ok(_) => open.outcome = HostStatus::Unavailable(HostReason::HostError),
                        Err(error) => open.outcome = call_status(Err(error)),
                    }
                });
            });
        });
    }

    pub(crate) fn bind_attachments(
        &self,
        app: &MobileApp,
        pick_image: Arc<dyn Fn() -> Result<Option<PickedImage>, PickFailed> + Send + Sync>,
    ) {
        let weak = app.as_weak();
        app.on_chat_remove_attachment(move |id| {
            if let Some(app) = weak.upgrade() {
                with_chat(&app, |open| open.staged.retain(|item| item.id != id.as_str()));
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_attach(move || {
            let Some(session) = chat(|open| open.session) else {
                return;
            };
            let (weak, pick_image) = (weak.clone(), Arc::clone(&pick_image));
            this.runtime.spawn(async move {
                let picked = tokio::task::spawn_blocking(move || pick_image()).await;
                let _ = weak.upgrade_in_event_loop(move |app| {
                    with_chat(&app, |open| {
                        if open.session != session {
                            return;
                        }
                        match picked {
                            Ok(Ok(Some(picked))) if open.staged.len() < MAX_STAGED => {
                                open.staged.push(StagedImage {
                                    id: uuid::Uuid::new_v4().to_string(),
                                    name: picked.name,
                                    image: picked.image,
                                    thumbnail: picked.thumbnail.map(slint::Image::from_rgba8),
                                });
                            }
                            Ok(Ok(None)) => {}
                            _ => open.outcome = HostStatus::Unavailable(HostReason::HostError),
                        }
                    });
                });
            });
        });
    }
}
