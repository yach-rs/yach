use std::collections::HashSet;
use std::sync::Arc;

use corv::{DebateRoomId, DebateRoomSummary, DiscussError, DiscussMcpStatus, DiscussSessionId};
use gpui::{
    AppContext as _, Context, IntoElement, MouseButton, ParentElement as _, Render, Styled as _, Window, div,
    prelude::*, px, svg,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, button::ButtonVariants as _, tooltip::Tooltip};

use super::{ChatPage, ChatPageEvent, SessionListLoad, session_title};
use hades::utils::config::{ChatProviderSettings, load_chat_provider_settings, save_chat_tabs};
use hades::utils::error::YachError;
use hermes::{BridgeError, shared};
use {
    crate::components::Button, crate::components::Destination, crate::components::YACH_MARK,
    crate::components::nav_button, crate::labels::chat as labels, crate::labels::tickets_ui as ticket_labels,
};

/// The group each tab registers so its close control shows on hover.
const TAB_GROUP: &str = "chat-tab";

/// Tabs share the available width, truncating their titles before the strip scrolls.
const TAB_WIDTH: f32 = 200.0;
const TAB_MIN_WIDTH: f32 = 88.0;

#[derive(Default)]
pub(super) struct TabState {
    settings: ChatProviderSettings,
    loaded: bool,
    startup_restore_sent: bool,
    writing: bool,
    dirty: bool,
    error: Option<Arc<YachError>>,
    task_failed: bool,
    pending_open: Option<DiscussSessionId>,
    pending_debates: Vec<DebateRoomId>,
    pending_supervised: Vec<DebateRoomId>,
    observations: std::collections::HashMap<DebateRoomId, Box<dyn std::any::Any>>,
    pub(super) selected_debate: Option<DebateRoomId>,
    pub(super) debate_inputs: std::collections::HashMap<DebateRoomId, gpui::Entity<super::InputState>>,
    pub(super) debate_sending: bool,
    pub(super) debate_error: bool,
    pub(super) debate_menu_open: bool,
    pub(super) debate_sidebars: std::collections::HashMap<DebateRoomId, super::debate_sidebar::DebateSidebarState>,
    pub(super) debate_evidence: std::collections::HashMap<DebateRoomId, bool>,
    pub(super) debate_evidence_generation: u64,
}

struct TabDrag {
    id: DiscussSessionId,
    title: String,
}

fn hide_debate_tab(
    settings: &mut ChatProviderSettings,
    pending: &mut Vec<DebateRoomId>,
    selected: &mut Option<DebateRoomId>,
    id: DebateRoomId,
) -> bool {
    settings.close_debate_tab(id);
    pending.retain(|pending| *pending != id);
    if *selected == Some(id) {
        *selected = None;
        true
    } else {
        false
    }
}

fn unarchived_debates(rooms: &[DebateRoomSummary]) -> Vec<DebateRoomSummary> {
    rooms
        .iter()
        .filter(|room| !room.archived)
        .cloned()
        .collect()
}

impl Render for TabDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(self.title.clone())
    }
}

impl ChatPage {
    pub(super) fn load_tabs(&mut self, cx: &mut Context<Self>) {
        let bus = self.bus.clone();
        let task = self
            .runtime
            .spawn(async move { load_chat_provider_settings(&bus).await });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |this, cx| {
                if this.embedded_session.is_some() {
                    return;
                }
                match result {
                    Ok(Ok(settings)) => {
                        this.tabs.settings = settings;
                        this.tabs.loaded = true;
                        this.tabs.error = None;
                        this.tabs.task_failed = false;
                        if let Some(domains) = &this.workshop_domains {
                            for id in &this.tabs.settings.debate_tabs {
                                this.tabs
                                    .observations
                                    .entry(*id)
                                    .or_insert_with(|| Box::new(domains.store.observe_debate_room(*id)));
                            }
                        }
                        let pending_debates = std::mem::take(&mut this.tabs.pending_debates);
                        let pending_supervised = std::mem::take(&mut this.tabs.pending_supervised);
                        let has_pending_debates = !pending_debates.is_empty() || !pending_supervised.is_empty();
                        for id in pending_debates {
                            this.tabs.settings.open_debate_tab(id);
                        }
                        if let Some(id) = this.tabs.selected_debate {
                            this.tabs.settings.open_debate_tab(id);
                        }
                        for id in pending_supervised {
                            this.tabs.settings.record_supervised_debate(id);
                        }
                        if has_pending_debates {
                            this.persist_tabs(cx);
                        }
                        if let Some(id) = this.tabs.pending_open.take()
                            && !this.workshop_owns_session(id)
                        {
                            this.tabs.settings.open_tab(id);
                            this.persist_tabs(cx);
                        }
                        this.hide_workshop_tabs(cx);
                        this.restore_selected_tab(cx);
                    }
                    Ok(Err(error)) => this.tabs.error = Some(Arc::new(error.into())),
                    Err(_) => this.tabs.task_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn restore_selected_tab(&mut self, cx: &mut Context<Self>) {
        self.restore_open_sessions();
        if !self.tabs.loaded
            || self.embedded_session.is_some()
            || self.requested_session.is_some()
            || self.tabs.selected_debate.is_some()
        {
            return;
        }
        if let Some(id) = self.tabs.settings.selected_debate {
            self.open_debate_tab_for(id, cx);
        } else if self.session_id.is_none()
            && let Some(id) = self.tabs.settings.selected_tab
            && let Some(session) = self.session_info(id).cloned()
        {
            self.select_session(session, cx);
        }
    }

    /// Settings and the session list arrive independently. Warm workers once, not on list refreshes.
    fn restore_open_sessions(&mut self) {
        if self.tabs.startup_restore_sent
            || !self.tabs.loaded
            || self.embedded_session.is_some()
            || !matches!(self.sessions, SessionListLoad::Ready(_))
        {
            return;
        }
        self.tabs.startup_restore_sent = true;
        let selected = self
            .requested_session
            .or(self.session_id)
            .or(self.tabs.settings.selected_tab);
        if let Some(id) = selected {
            self.bridge.prioritize_session_load(id);
        }
        let open = self.tabs.settings.open_tabs.iter().copied();
        for id in selected
            .into_iter()
            .chain(open.filter(|id| Some(*id) != selected))
        {
            if self.phase_read_only(id) || self.workshop_owns_session(id) {
                continue;
            }
            let Some(session) = self.session_info(id).cloned() else {
                continue;
            };
            let bridge = self.bridge.clone();
            let bus = self.bus.clone();
            self.runtime.spawn(async move {
                if !bridge.is_harness_driven(id).await
                    && let (_, Some(error)) = bridge.reconnect_saved_session(&bus, id, &session).await
                {
                    tracing::warn!(?id, %error, "open chat restore failed");
                }
            });
        }
    }

    pub(super) fn hide_workshop_tabs(&mut self, cx: &mut Context<Self>) {
        if self.embedded_session.is_some() {
            return;
        }
        let Some(ids) = &self.builtin_sessions else {
            return;
        };
        let active_hidden = self.session_id.is_some_and(|id| ids.contains(&id));
        for id in ids {
            self.tabs.settings.close_tab(id);
        }
        if active_hidden {
            self.sync_tab_selection(cx);
        }
    }

    fn persist_tabs(&mut self, cx: &mut Context<Self>) {
        if !self.tabs.loaded {
            return;
        }
        self.tabs.dirty = true;
        if self.tabs.writing {
            return;
        }
        self.tabs.writing = true;
        self.tabs.dirty = false;
        let settings = self.tabs.settings.clone();
        let bus = self.bus.clone();
        let store = self
            .workshop_domains
            .as_ref()
            .map(|domains| domains.store.clone());
        // Without a store, the shown list decides which tabs still exist; with none shown, tabs are kept.
        let shown: HashSet<DiscussSessionId> = match &self.sessions {
            SessionListLoad::Ready(sessions) => sessions
                .iter()
                .map(|session| session.discuss_session_id)
                .collect(),
            _ => settings.open_tabs.iter().copied().collect(),
        };
        let task = self.runtime.spawn(async move {
            let existing = match store {
                Some(store) => shared::sessions().ask(&store).await.map(|output| {
                    output
                        .sessions
                        .iter()
                        .map(|session| session.discuss_session_id)
                        .collect()
                }),
                None => Ok(shown),
            };
            let saved = match existing {
                Ok(existing) => save_chat_tabs(&bus, &settings, &existing).await,
                // This machine's store reads its own bus, so a read always fails with its error.
                Err(error) => Err(YachError::from(error.unwrap_or(DiscussError::ChannelRecv))),
            };
            match saved {
                Ok(()) => Ok(()),
                Err(error) => Err((error, load_chat_provider_settings(&bus).await)),
            }
        });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |this, cx| {
                this.tabs.writing = false;
                match result {
                    Ok(Ok(())) => {
                        this.tabs.error = None;
                        this.tabs.task_failed = false;
                        if this.tabs.dirty {
                            this.persist_tabs(cx);
                        }
                    }
                    Ok(Err((error, durable))) => {
                        this.tabs.error = Some(Arc::new(error));
                        this.tabs.dirty = false;
                        if let Ok(settings) = durable {
                            this.tabs.settings = settings;
                            this.sync_tab_selection(cx);
                        } else {
                            this.tabs.loaded = false;
                        }
                    }
                    Err(_) => {
                        this.tabs.task_failed = true;
                        this.tabs.loaded = false;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_tab(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        let changed = self.tabs.selected_debate.take().is_some();
        if self.embedded_session.is_some() {
            return;
        }
        if !self.tabs.loaded {
            self.tabs.pending_open = Some(id);
            return;
        }
        if !changed && self.tabs.settings.selected_tab == Some(id) && self.tabs.settings.open_tabs.contains(&id) {
            return;
        }
        self.tabs.settings.open_tab(id);
        self.persist_tabs(cx);
    }

    /// Opens a room tab and requests a fresh authoritative snapshot.
    pub(crate) fn open_debate_room(&mut self, room_id: DebateRoomId, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.debate_inputs.entry(room_id).or_insert_with(|| {
            cx.new(|cx| super::InputState::new(window, cx).placeholder(crate::labels::debate::COMMENT))
        });
        self.open_debate_tab_for(room_id, cx);
    }

    /// Selects an open room independently of the Discuss session tab set.
    pub(crate) fn open_debate_tab_for(&mut self, room_id: DebateRoomId, cx: &mut Context<Self>) {
        if let Some(id) = self.session_id
            && let Some(composer) = self.composers.get(&id)
        {
            composer
                .view
                .update(cx, |composer, cx| composer.cancel_voice(cx));
        }
        self.stop_read_aloud(cx);
        self.tabs.selected_debate = Some(room_id);
        if self.tabs.loaded {
            self.tabs.settings.open_debate_tab(room_id);
            self.persist_tabs(cx);
        } else if !self.tabs.pending_debates.contains(&room_id) {
            self.tabs.pending_debates.push(room_id);
        }
        if let Some(domains) = &self.workshop_domains {
            self.tabs
                .observations
                .entry(room_id)
                .or_insert_with(|| Box::new(domains.store.observe_debate_room(room_id)));
            domains.store.invalidate_debate_room(room_id);
        }
        self.refresh_debate_evidence(room_id, cx);
        cx.notify();
    }

    pub(super) fn debate_is_supervised(&self, id: DebateRoomId) -> bool {
        self.tabs.loaded
            && !self.tabs.writing
            && !self.tabs.dirty
            && self.tabs.settings.supervised_debates.contains(&id)
    }

    /// Records authoritative supervised provenance before opening the room.
    pub(crate) fn open_supervised_debate_room(
        &mut self,
        room_id: DebateRoomId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.loaded {
            self.tabs.settings.record_supervised_debate(room_id);
        } else if !self.tabs.pending_supervised.contains(&room_id) {
            self.tabs.pending_supervised.push(room_id);
        }
        self.open_debate_room(room_id, window, cx);
    }

    /// All unarchived rooms, including rooms owned by flows.
    pub(crate) fn debate_rooms_for_listing(&self) -> Vec<DebateRoomSummary> {
        self.workshop_domains
            .as_ref()
            .and_then(|domains| domains.store.debate_rooms())
            .map(|rooms| unarchived_debates(&rooms))
            .unwrap_or_default()
    }

    pub(super) fn remove_tab(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if self.tabs.pending_open == Some(id) {
            self.tabs.pending_open = None;
        }
        if self.embedded_session.is_some() || !self.tabs.loaded {
            return;
        }
        self.tabs.settings.close_tab(&id);
        if self.tabs.selected_debate.is_none() {
            self.sync_tab_selection(cx);
        }
        self.persist_tabs(cx);
    }

    fn sync_tab_selection(&mut self, cx: &mut Context<Self>) {
        let cleanup_error = self
            .action_error
            .as_ref()
            .filter(|error| matches!(error.as_ref(), BridgeError::SessionSettingsCleanup { .. }))
            .cloned();
        if let Some(id) = self.tabs.settings.selected_tab {
            if let Some(session) = self.session_info(id).cloned() {
                self.select_session(session, cx);
            }
        } else {
            if let Some(id) = self.session_id {
                if let Some(composer) = self.composers.get(&id) {
                    composer
                        .view
                        .update(cx, |composer, cx| composer.cancel_voice(cx));
                }
                self.stop_read_aloud(cx);
                self.retain_session_state(id);
            }
            self.session_id = None;
            self.reconcile_allowance(cx);
            self.selecting_provider = false;
        }
        if cleanup_error.is_some() {
            self.action_error = cleanup_error;
        }
    }

    pub(super) fn close_tab(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if let Some(composer) = self.composers.get(&id) {
            composer
                .view
                .update(cx, |composer, cx| composer.cancel_voice(cx));
        }
        if self.session_id == Some(id) {
            self.stop_read_aloud(cx);
        }
        self.tabs.settings.close_tab(&id);
        if self.tabs.selected_debate.is_none() {
            self.sync_tab_selection(cx);
        }
        self.persist_tabs(cx);
        cx.notify();
    }

    /// Ctrl+W: closes the shown conversation's tab; the conversation itself stays open with its provider.
    pub(crate) fn close_current_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.selected_debate {
            self.close_debate_tab(id, cx);
            return;
        }
        if let Some(id) = self.tabs.settings.selected_tab.or(self.session_id) {
            self.close_tab(id, cx);
        }
    }

    fn close_debate_tab(&mut self, id: DebateRoomId, cx: &mut Context<Self>) {
        let was_selected = hide_debate_tab(
            &mut self.tabs.settings,
            &mut self.tabs.pending_debates,
            &mut self.tabs.selected_debate,
            id,
        );
        self.tabs.debate_sidebars.remove(&id);
        self.tabs.observations.remove(&id);
        self.tabs.debate_inputs.remove(&id);
        if was_selected {
            self.sync_tab_selection(cx);
        }
        self.persist_tabs(cx);
        cx.notify();
    }

    /// Puts `new` in `old`'s place and shows it, as if `old` were closed and `new` opened from the ticket.
    pub(super) fn replace_tab(&mut self, old: DiscussSessionId, new: DiscussSessionId, cx: &mut Context<Self>) {
        if self.tabs.loaded {
            self.tabs.settings.open_tab(new);
            self.tabs.settings.close_tab(&old);
            self.persist_tabs(cx);
        }
        if let Some(session) = self.session_info(new).cloned() {
            self.select_session(session, cx);
        } else {
            self.requested_session = Some(new);
            self.load_sessions(cx);
        }
    }

    fn cycle_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        let rooms = self.tabs.settings.debate_tabs.clone();
        let tabs = self
            .tabs
            .settings
            .open_tabs
            .iter()
            .copied()
            .filter(|id| !self.workshop_owns_session(*id))
            .collect::<Vec<_>>();
        if tabs.is_empty() && rooms.is_empty() {
            return;
        }
        let total = tabs.len() + rooms.len();
        let selected = self
            .tabs
            .selected_debate
            .and_then(|id| rooms.iter().position(|room| *room == id))
            .map(|index| tabs.len() + index)
            .or_else(|| {
                self.tabs
                    .settings
                    .selected_tab
                    .and_then(|id| tabs.iter().position(|tab| *tab == id))
            })
            .unwrap_or(0);
        let next = if forward {
            (selected + 1) % total
        } else {
            (selected + total - 1) % total
        };
        if next >= tabs.len() {
            self.open_debate_tab_for(rooms[next - tabs.len()], cx);
            return;
        }
        if let Some(session) = self.session_info(tabs[next]).cloned() {
            self.select_session(session, cx);
        }
    }

    pub(crate) fn next_tab(&mut self, cx: &mut Context<Self>) {
        self.cycle_tab(true, cx);
    }
    pub(crate) fn previous_tab(&mut self, cx: &mut Context<Self>) {
        self.cycle_tab(false, cx);
    }

    pub(super) fn render_tabs(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let border = cx.theme().border;
        let builds = self
            .workshop_domains
            .as_ref()
            .and_then(|domains| domains.store.running_builds())
            .and_then(Result::ok);
        let mut tabs = div()
            .id("chat-tabs-scroll")
            .h_full()
            .flex()
            .min_w_0()
            .overflow_x_scroll();
        for (index, id) in self.tabs.settings.open_tabs.clone().into_iter().enumerate() {
            if self.workshop_owns_session(id) {
                continue;
            }
            let session = self.session_info(id);
            let title = self
                .session_info(id)
                .map(session_title)
                .unwrap_or(labels::DEFAULT_SESSION_NAME)
                .to_owned();
            let selected = self.tabs.selected_debate.is_none() && self.tabs.settings.selected_tab == Some(id);
            let live = self.session_facts.get(&id);
            let working = live.map_or_else(
                || session.is_some_and(|session| session.active_turn),
                |item| item.turn_active,
            );
            let status = if live.is_some_and(|item| item.has_pending) {
                Some((cx.theme().yellow, labels::STATUS_DECISION))
            } else if working {
                Some((cx.theme().cyan, labels::STATUS_WORKING))
            } else if builds
                .as_ref()
                .is_some_and(|builds| builds.sessions.contains(&id))
            {
                Some((cx.theme().blue, labels::STATUS_BUILDING))
            } else if live.is_some_and(|item| item.live_subagents > 0) {
                Some((cx.theme().magenta, labels::STATUS_SUBAGENTS))
            } else {
                None
            };
            let drag = TabDrag {
                id,
                title: title.clone(),
            };
            let (mark_color, mark_tip) = match live.and_then(|item| item.mcp_status) {
                Some(DiscussMcpStatus::Acp) => (cx.theme().primary, labels::YACH_TOOLS_CONNECTED),
                Some(DiscussMcpStatus::Fallback) => (cx.theme().primary, labels::YACH_TOOLS_RELAY),
                Some(DiscussMcpStatus::Off) => (cx.theme().muted_foreground, labels::YACH_TOOLS_OFF),
                Some(DiscussMcpStatus::Broken) => (cx.theme().danger, labels::YACH_TOOLS_MISSING),
                None => (cx.theme().muted_foreground, labels::YACH_TOOLS_NOT_LIVE),
            };
            // The Yach mark leads the title: on, turned off by request, or erroring.
            let mark = div()
                .id(("chat-tab-yach-tools", index))
                .flex_none()
                .tooltip(move |window, cx| Tooltip::new(mark_tip).build(window, cx))
                .child(svg().data(YACH_MARK).size(px(14.0)).text_color(mark_color));
            // Close appears only while the pointer is over the tab; it keeps its space so the tab never resizes.
            let close = div()
                .flex_none()
                .invisible()
                .group_hover(TAB_GROUP, |style| style.visible())
                .child(
                    Button::new(("chat-tab-close", index))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip(labels::CLOSE_TAB)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_tab(id, cx);
                        })),
                );
            let tab = div()
                .id(("chat-tab", index))
                .group(TAB_GROUP)
                .h_full()
                .w(px(TAB_WIDTH))
                .min_w(px(TAB_MIN_WIDTH))
                .flex()
                .items_center()
                .gap_2()
                .pl_3()
                .pr_1()
                .border_r_1()
                .border_color(border)
                .cursor_pointer()
                .when(selected, |tab| tab.bg(cx.theme().secondary))
                .on_drag(drag, |drag, _, _, cx| {
                    cx.new(|_| TabDrag {
                        id: drag.id,
                        title: drag.title.clone(),
                    })
                })
                .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| {
                    this.tabs.settings.reorder_tab(&drag.id, &id);
                    this.persist_tabs(cx);
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !selected && let Some(session) = this.session_info(id).cloned() {
                        this.select_session(session, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        // Right-click renames the conversation in place, selecting its tab first.
                        if !selected && let Some(session) = this.session_info(id).cloned() {
                            this.select_session(session, cx);
                        }
                        this.rename_open = true;
                        this.rename_input_session = None;
                        cx.notify();
                    }),
                )
                .children(status.map(|(color, label)| {
                    div()
                        .id(("chat-tab-status", index))
                        .size(px(8.0))
                        .rounded_full()
                        .bg(color)
                        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                }))
                .child(mark)
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(close);
            tabs = tabs.child(tab);
        }
        for (index, id) in self
            .tabs
            .settings
            .debate_tabs
            .clone()
            .into_iter()
            .enumerate()
        {
            let title = self
                .workshop_domains
                .as_ref()
                .and_then(|domains| domains.store.debate_room(id))
                .map(|room| room.question.clone())
                .unwrap_or_else(|| crate::labels::debate::ROOM.to_owned());
            let selected = self.tabs.selected_debate == Some(id);
            let close = Button::new(("debate-tab-close", index))
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip(labels::CLOSE_TAB)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_debate_tab(id, cx);
                }));
            tabs = tabs.child(
                div()
                    .id(("debate-tab", index))
                    .h_full()
                    .w(px(TAB_WIDTH))
                    .min_w(px(TAB_MIN_WIDTH))
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .border_r_1()
                    .border_color(border)
                    .cursor_pointer()
                    .when(selected, |tab| tab.bg(cx.theme().secondary))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_debate_room(id, window, cx)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .size(px(9.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(cx.theme().primary),
                            )
                            .child(
                                div()
                                    .ml(px(-3.0))
                                    .size(px(9.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(cx.theme().primary),
                            )
                            .child(
                                div()
                                    .ml(px(-3.0))
                                    .size(px(9.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(cx.theme().primary),
                            ),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(close),
            );
        }
        // Keep the add button outside the scroll area.
        let add = div()
            .h_full()
            .w(px(31.0)) // Match the page header's content height, excluding its bottom rule.
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .border_r_1()
            .border_color(border)
            .child(
                Button::new("chat-new-tab")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .accessibility_label(labels::NEW_CHAT)
                    .tooltip(labels::NEW_CHAT)
                    .on_click(cx.listener(|page, _, window, cx| page.open_new_chat_dialog(window, cx))),
            );
        let strip = div()
            .h_full()
            .flex()
            .flex_1()
            .min_w_0()
            .child(tabs)
            .child(add);
        // Dashboard, then All conversations, with no rule between them; the tabs start after a rule.
        let mut row = div()
            .w_full()
            .h_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .child(
                nav_button("chat-dashboard", Destination::Dashboard, ticket_labels::DASHBOARD)
                    .ghost()
                    .small()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatPageEvent::OpenDashboard))),
            )
            .child(div().flex_shrink_0().child(self.render_sessions(cx)))
            .child(strip.ml_1().border_l_1().border_color(border));
        if let Some(error) = &self.tabs.error {
            row = row.child(labels::TABS_FAILED).child(error.to_string());
        } else if self.tabs.task_failed {
            row = row.child(labels::TABS_FAILED);
        }
        if !self.tabs.loaded && (self.tabs.error.is_some() || self.tabs.task_failed) {
            row = row.child(
                Button::new("chat-tabs-retry")
                    .label(labels::RETRY_SESSIONS)
                    .on_click(cx.listener(|this, _, _, cx| this.load_tabs(cx))),
            );
        }
        if matches!(self.sessions, SessionListLoad::Loading) {
            row = row.child(labels::SESSIONS_LOADING);
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use corv::{DebateRoomId, DebateRoomStatus, DebateRoomSummary};
    use hades::utils::config::ChatProviderSettings;

    use super::{hide_debate_tab, unarchived_debates};

    #[test]
    fn closing_a_room_only_hides_navigation_and_room_can_be_reopened_from_listing() {
        let id = DebateRoomId::new();
        let room = DebateRoomSummary {
            id,
            question: "shared question".into(),
            status: DebateRoomStatus::Active,
            archived: false,
            created_at: 1,
        };
        let mut settings = ChatProviderSettings::default();
        settings.open_debate_tab(id);
        let mut selected = Some(id);
        let mut pending = vec![id];
        assert!(hide_debate_tab(&mut settings, &mut pending, &mut selected, id));
        assert!(settings.debate_tabs.is_empty());
        assert!(pending.is_empty());
        assert_eq!(selected, None);
        let listed = unarchived_debates(&[room]);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);
        settings.open_debate_tab(listed[0].id);
        assert_eq!(settings.debate_tabs, vec![id]);
    }
}
