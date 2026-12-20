use std::sync::{Arc, Mutex};

use corv::DiscussSessionId;
use gpui::{App, Context, Entity, WeakEntity, Window, prelude::*};
use gpui_kit::component::{
    WindowExt,
    button::ButtonVariant,
    input::{InputEvent, InputState},
};
use hades::utils::ticket_link::YachLink;
use hermes::SessionSnapshot;
use tokio::sync::oneshot;

use crate::chat::voice_service::{SpeechEnd, VoiceServices, VoiceToken};
use crate::chat::{
    page::ChatPage,
    page_surface::session_title,
    transcript::{TranscriptAction, TranscriptInputs, TranscriptUiAction, TranscriptUiHandler},
    view_model::{AcknowledgedUserTurn, TurnIdentity},
};
use crate::labels::chat as labels;

#[derive(Default)]
pub(super) struct SpeakingState {
    current: Option<(TurnIdentity, VoiceToken)>,
    sequence: u64,
}

impl SpeakingState {
    fn stop(&mut self) -> bool {
        self.current.take().is_some()
    }

    fn start(&mut self, identity: TurnIdentity, utterances: Option<Vec<String>>) -> Option<(VoiceToken, Vec<String>)> {
        let utterances = utterances.filter(|items| !items.is_empty())?;
        self.sequence = self.sequence.wrapping_add(1);
        let token = VoiceToken(self.sequence);
        self.current = Some((identity, token));
        Some((token, utterances))
    }

    fn complete(&mut self, token: VoiceToken) -> bool {
        if self
            .current
            .as_ref()
            .is_some_and(|(_, current)| *current == token)
        {
            self.stop()
        } else {
            false
        }
    }
}

impl ChatPage {
    pub(super) fn stop_read_aloud(&mut self, cx: &mut Context<Self>) {
        if self.speaking.stop() {
            if let Some(speech) = VoiceServices::global(cx).speech {
                speech.stop();
            }
            cx.notify();
        }
    }

    pub(in crate::chat) fn read_aloud(&mut self, id: DiscussSessionId, identity: TurnIdentity, cx: &mut Context<Self>) {
        if self.current_session() != Some(id) {
            return;
        }
        if self
            .speaking
            .current
            .as_ref()
            .is_some_and(|(current, _)| *current == identity)
        {
            self.stop_read_aloud(cx);
            return;
        }
        let utterances = self
            .transcripts
            .get(&id)
            .and_then(|transcript| transcript.turn_utterances(&identity));
        self.stop_read_aloud(cx);
        if utterances.is_none() {
            return;
        }
        let Some(speech) = VoiceServices::global(cx)
            .speech
            .filter(|speech| speech.available())
        else {
            self.speech_error = Some(labels::READ_ALOUD_UNAVAILABLE);
            cx.notify();
            return;
        };
        self.speech_error = None;
        let Some((token, utterances)) = self.speaking.start(identity, utterances) else {
            return;
        };
        let (sender, receiver) = oneshot::channel();
        speech.speak(
            token,
            utterances,
            Box::new(move |token, end| {
                let _ = sender.send((token, end));
            }),
        );
        cx.spawn(async move |weak, cx| {
            if let Ok((token, end)) = receiver.await {
                let _ = weak.update(cx, |page, cx| {
                    if page.speaking.complete(token) {
                        if end == SpeechEnd::Failed {
                            page.speech_error = Some(labels::READ_ALOUD_FAILED);
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::chat) fn read_latest_aloud(&mut self, cx: &mut Context<Self>) {
        if self.speaking.current.is_some() {
            self.stop_read_aloud(cx);
        } else if let Some(id) = self.current_session()
            && let Some(identity) = self
                .transcripts
                .get(&id)
                .and_then(|transcript| transcript.latest_speakable_turn())
        {
            self.read_aloud(id, identity, cx);
        }
    }
    pub(super) fn rename_input(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let title = self
            .session_info(id)
            .map(session_title)
            .unwrap_or(labels::DEFAULT_SESSION_NAME)
            .to_owned();
        if let Some(input) = &self.rename_input {
            if self.rename_input_session != Some(id) {
                self.rename_draft = title.clone();
                input.update(cx, |state, cx| state.set_value(title.clone(), window, cx));
                self.rename_input_session = Some(id);
            }
            return input.clone();
        }
        self.rename_draft = title.clone();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(title.clone(), window, cx);
            state
        });
        self.rename_subscription = Some(cx.subscribe(&input, |this, input, event: &InputEvent, cx| match event {
            InputEvent::Change => this.rename_draft = input.read(cx).value().to_string(),
            InputEvent::PressEnter { .. } => {
                if let Some(id) = this.rename_input_session {
                    this.rename_session(id, cx);
                }
            }
            _ => {}
        }));
        self.rename_input_session = Some(id);
        self.rename_input = Some(input.clone());
        input
    }

    fn transcript_action(&mut self, action: TranscriptAction, cx: &mut Context<Self>) {
        let Some(session) = self.session_id else {
            return;
        };
        let identity = match &action {
            TranscriptAction::ToggleSubagents(identity) => identity,
            TranscriptAction::ToggleTool(identity)
            | TranscriptAction::ToggleThought(identity)
            | TranscriptAction::SelectTool(identity)
            | TranscriptAction::ToggleGroup(identity, _) => &identity.turn,
        };
        let owner = match identity {
            TurnIdentity::Live { session, .. } | TurnIdentity::Persisted { session, .. } => *session,
        };
        if owner != session {
            return;
        }
        // Selecting a tool puts its details in the sidebar, which shows one item at a time.
        if matches!(
            action,
            TranscriptAction::ToggleTool(_) | TranscriptAction::SelectTool(_)
        ) {
            self.close_sidebar_panels();
            if let Some(entry) = self.composers.get(&session) {
                entry
                    .view
                    .update(cx, |composer, cx| composer.navigation_away(cx));
            }
        }
        let selected = match &action {
            TranscriptAction::ToggleTool(identity) | TranscriptAction::SelectTool(identity) => Some(identity.clone()),
            _ => None,
        };
        let controls = self.transcript_controls.entry(session).or_default();
        match action {
            TranscriptAction::ToggleSubagents(identity) => controls.toggle_subagents(identity),
            TranscriptAction::ToggleTool(identity) => controls.toggle_tool(identity),
            TranscriptAction::ToggleThought(identity) => controls.toggle_part(identity),
            TranscriptAction::SelectTool(identity) => controls.select_tool(identity),
            TranscriptAction::ToggleGroup(identity, expanded) => controls.toggle_group(identity, expanded),
        }
        // A subagent delegation opens on its chat; the Tool side of the switch shows the call itself.
        let launched = selected.and_then(|identity| {
            let tool = self.transcripts.get(&session)?.tool_call(&identity)?;
            let records = self
                .composers
                .get(&session)?
                .view
                .read(cx)
                .subagent_records();
            records
                .into_iter()
                .find(|record| record.child_session_id.is_some() && tool.launched(record))
                .map(|record| record.capture_id)
        });
        if let Some(capture) = launched {
            self.open_subagent(session, &capture, cx);
        }
        cx.notify();
    }

    pub(super) fn sync_transcript(&mut self, id: DiscussSessionId) {
        if let Ok(Some(session)) = self.bridge.session_snapshot(id) {
            self.sync_session_transcript(&session);
        }
    }

    /// Projects one already-taken session snapshot, so a bridge change copies the state once.
    pub(super) fn sync_session_transcript(&mut self, session: &SessionSnapshot) {
        let id = session.id;
        if session.turn_active {
            self.active_transcript_sessions.insert(id);
        } else {
            self.active_transcript_sessions.remove(&id);
        }
        let projection = self.transcripts.entry(id).or_default();
        projection.consume_snapshot(
            id,
            session.connection_generation,
            session.truncated_events,
            session.epoch_start_offset,
            &session.events,
        );
        self.transcript_controls
            .entry(id)
            .or_default()
            .retain_projection(projection.items());
    }

    pub(super) fn acknowledge_transcript(&mut self, turn: AcknowledgedUserTurn, cx: &mut Context<Self>) {
        self.sync_transcript(turn.session);
        let Some(projection) = self.transcripts.get_mut(&turn.session) else {
            return;
        };
        projection.acknowledge_outgoing(turn);
        cx.notify();
    }

    pub(super) fn open_remove_confirmation(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_remove_session(id) {
            return;
        }
        let weak = cx.weak_entity();
        let (confirmed, confirmation) = oneshot::channel();
        let confirmed = Arc::new(Mutex::new(Some(confirmed)));
        cx.spawn(async move |_, app| {
            if confirmation.await.is_ok() {
                let _ = weak.update(app, |this, cx| {
                    if let Some(composer) = this.composers.get(&id) {
                        composer.view.update(cx, |view, cx| view.retire_session(cx));
                    } else {
                        this.remove_session(id, cx);
                    }
                });
            }
        })
        .detach();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let on_confirm = Arc::clone(&confirmed);
            alert
                .title(labels::REMOVE_SESSION_TITLE)
                .description(labels::REMOVE_SESSION_DESCRIPTION)
                .confirm()
                .ok_text(labels::REMOVE_SESSION)
                .cancel_text(labels::CANCEL)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, _| {
                    if let Ok(mut confirmed) = on_confirm.lock()
                        && let Some(confirmed) = confirmed.take()
                    {
                        let _ = confirmed.send(());
                    }
                    true
                })
        });
    }
    /// The transcript for `id`; rendered by its cached `TranscriptPane` so typing does not rebuild it.
    pub(super) fn transcript_is_displayed(&self, id: DiscussSessionId) -> bool {
        self.session_id == Some(id)
    }

    /// Routes transcript clicks for session `id` back to the page.
    pub(super) fn transcript_handler(page: WeakEntity<Self>, id: DiscussSessionId) -> TranscriptUiHandler {
        Arc::new(move |action, app| {
            let _ = page.update(app, |page, cx| match action {
                TranscriptUiAction::Action(action) => page.transcript_action(action, cx),
                TranscriptUiAction::Expand(expansion) => page.surface.content_expansion(id, expansion, cx),
                TranscriptUiAction::RetryHistory(id) => page.retry_restore(id, cx),
                TranscriptUiAction::LoadEarlier(id) => page.load_earlier(id, cx),
                TranscriptUiAction::RetryMessage(identity) => page.retry_message(id, &identity, cx),
                TranscriptUiAction::SaveResponse(identity, text) => page.open_response_save(identity, text, cx),
                TranscriptUiAction::OpenFile(path) => page.open_linked_file(id, path, cx),
                TranscriptUiAction::LoadTicketLink(ticket) => {
                    if page.requested_ticket_links.insert(ticket.clone())
                        && let Some(domains) = &page.workshop_domains
                    {
                        let store = domains.store.clone();
                        let task = page
                            .runtime
                            .spawn(async move { store.ticket_detail(&ticket).await });
                        cx.spawn(async move |weak, cx| {
                            let _ = task.await;
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        })
                        .detach();
                    }
                }
                TranscriptUiAction::OpenYachLink(link) => match link {
                    YachLink::WorkshopRoom(room) => {
                        if page
                            .workshop_domains
                            .as_ref()
                            .and_then(|domains| domains.store.user_state())
                            .is_some_and(|state| {
                                state.is_ok_and(|state| state.workshop_visible() && state.tabs_unlocked())
                            })
                        {
                            cx.emit(crate::chat::page::ChatPageEvent::OpenWorkshop(
                                crate::workshop::WorkshopDestination::Researcher(room),
                            ));
                        }
                    }
                    link @ (YachLink::Ticket(_) | YachLink::TicketConversation(_)) => {
                        let ticket = match &link {
                            YachLink::Ticket(ticket) | YachLink::TicketConversation(ticket) => ticket,
                            _ => unreachable!(),
                        };
                        let Some(held) = page
                            .workshop_domains
                            .as_ref()
                            .and_then(|domains| domains.store.ticket(ticket))
                        else {
                            return;
                        };
                        if matches!(link, YachLink::TicketConversation(_)) {
                            if crate::chat::fullscreen::ticket_chat_ready(&held.view.ticket)
                                && let Some(session) = held.view.ticket.current_interactive_session()
                            {
                                cx.emit(crate::chat::page::ChatPageEvent::OpenSession(session));
                            }
                        } else {
                            cx.emit(crate::chat::page::ChatPageEvent::OpenTicket(Box::new(held.view.ticket)));
                        }
                    }
                },
                TranscriptUiAction::CopyMarkdown(identity) => {
                    let markdown = page
                        .transcripts
                        .get(&id)
                        .and_then(|transcript| transcript.turn_markdown(&identity));
                    if let Some(markdown) = markdown {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown));
                    }
                }
                TranscriptUiAction::ReadAloud(identity) => page.read_aloud(id, identity, cx),
            });
        })
    }

    /// What `render_history` renders `id` from, so the cached body can skip page changes that leave it alone.
    pub(super) fn transcript_inputs(&self, id: DiscussSessionId, cx: &App) -> TranscriptInputs {
        let session = self.session_info(id);
        TranscriptInputs {
            history: self.histories.get(&id).cloned(),
            projection: self.transcripts.get(&id).cloned(),
            controls: self.transcript_controls.get(&id).cloned(),
            reading: self.surface.assistant_reading.clone(),
            assistant_name: session.map_or_else(|| labels::DEFAULT_AGENT_NAME.to_owned(), labels::agent_display_name),
            turn_active: self.active_transcript_sessions.contains(&id),
            speech_available: VoiceServices::global(cx)
                .speech
                .as_ref()
                .is_some_and(|speech| speech.available()),
            speaking: self.speaking.current.as_ref().and_then(|(identity, _)| {
                let owner = match identity {
                    TurnIdentity::Live { session, .. } | TurnIdentity::Persisted { session, .. } => *session,
                };
                (owner == id).then(|| identity.clone())
            }),
            image_dir: session
                .and_then(|session| self.image_dirs.get(&session.agent_name))
                .cloned(),
            subagents: self
                .composers
                .get(&id)
                .map(|entry| entry.view.read(cx).subagent_records())
                .unwrap_or_default(),
        }
    }

    /// Resends the user text that preceded a failed reply through the composer's ordinary send path.
    fn retry_message(&mut self, id: DiscussSessionId, identity: &TurnIdentity, cx: &mut Context<Self>) {
        let Some(text) = self
            .transcripts
            .get(&id)
            .and_then(|transcript| transcript.user_text_before(identity))
        else {
            return;
        };
        if let Some(composer) = self.composers.get(&id) {
            composer
                .view
                .update(cx, |composer, cx| composer.send_text(&text, cx));
        }
    }
}

#[cfg(test)]
mod voice_tests {
    use super::SpeakingState;
    use crate::chat::view_model::{TranscriptProjection, TurnIdentity};
    use corv::DiscussSessionId;

    fn identity(position: i64) -> TurnIdentity {
        TurnIdentity::Persisted {
            session: DiscussSessionId::new(),
            position,
        }
    }

    #[test]
    fn speech_starts_only_on_action_and_navigation_stops_it() {
        let mut state = SpeakingState::default();
        assert!(state.current.is_none());
        assert!(!state.stop());
        let (token, _) = state
            .start(identity(1), Some(vec!["hello".into()]))
            .unwrap();
        assert!(state.stop());
        assert!(!state.complete(token));
        assert!(state.current.is_none());
    }

    #[test]
    fn replacement_stops_old_playback_and_ignores_its_completion() {
        let mut state = SpeakingState::default();
        let (first, _) = state
            .start(identity(1), Some(vec!["first".into()]))
            .unwrap();
        assert!(state.stop());
        let (second, _) = state
            .start(identity(2), Some(vec!["second".into()]))
            .unwrap();
        assert!(!state.complete(first));
        assert!(state.complete(second));
        assert!(state.current.is_none());
    }

    #[test]
    fn stale_or_empty_reply_never_starts_playback() {
        let mut state = SpeakingState::default();
        let stale = identity(1);
        let projection = TranscriptProjection::default();
        assert!(
            state
                .start(stale.clone(), projection.turn_utterances(&stale))
                .is_none()
        );
        assert!(state.start(stale, Some(Vec::new())).is_none());
        assert!(state.current.is_none());
    }
}
