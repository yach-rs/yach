use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

use corv::DiscussSessionId;
use gpui::{
    AnyElement, App, AppContext as _, AsyncWindowContext, Context, Entity, IntoElement as _, ParentElement as _,
    Render, Styled as _, Subscription, Task, VisualContext as _, WeakEntity, Window, div,
};
use gpui_kit::component::Disableable as _;
use tokio::sync::{broadcast::error::RecvError, watch};

use crate::chat::{ChatPage, ChatPageEvent};
use crate::settings::store::AssistantReadingSettings;
use hades::project::canvas::{CanvasController, CanvasSession};
use hades::ticket::{SessionDriver, TakeBackSessionInput, TicketDetail, TicketError, TicketId, TicketState};
use hermes::{DiscussBridge, StoreChange};
use {crate::application::shell::services::DomainServices, crate::components::Button, crate::labels::canvas as labels};

use super::CanvasHost;

/// Navigation is supplied by the embedding ticket surface.
pub(crate) type OpenSession = Rc<dyn Fn(DiscussSessionId, &mut Window, &mut App)>;
pub(crate) type ChatEvent = Rc<dyn Fn(ChatPageEvent, &mut App)>;

/// Navigation callbacks supplied by the embedding ticket surface.
pub(crate) struct SessionRouting {
    pub(crate) open: OpenSession,
    pub(crate) chat_event: ChatEvent,
}

/// Host capability retaining the owner independently of canvas renders.
pub(crate) struct LiveSessionBuilder {
    owner: Entity<SessionOwner>,
    rendered: RefCell<HashSet<String>>,
    tree_generation: Rc<Cell<u64>>,
}

impl LiveSessionBuilder {
    pub(crate) fn clear_rendered(&self, cx: &mut App) {
        self.tree_generation
            .set(self.tree_generation.get().wrapping_add(1));
        self.rendered.borrow_mut().clear();
        self.owner.update(cx, |owner, cx| {
            if !owner.rendered.is_empty() {
                owner.rendered.clear();
                owner.reconcile_visibility(cx);
            }
        });
    }

    pub(crate) fn set_shown(&self, shown: bool, cx: &mut App) {
        self.owner.update(cx, |owner, cx| {
            if owner.shown == shown {
                return;
            }
            owner.shown = shown;
            owner.reconcile_visibility(cx);
        });
    }

    pub(crate) fn new(
        ticket_id: TicketId,
        domains: DomainServices,
        bridge: DiscussBridge,
        reading: watch::Receiver<AssistantReadingSettings>,
        routing: SessionRouting,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let owner = cx.new(|cx| SessionOwner::new(ticket_id, domains, bridge, reading, routing, window, cx));
        Self {
            owner,
            rendered: RefCell::new(HashSet::new()),
            tree_generation: Rc::new(Cell::new(0)),
        }
    }

    /// Retain this subscription in the embedding canvas owner.
    pub(crate) fn observe<View: 'static>(&self, cx: &mut Context<View>) -> Subscription {
        cx.observe(&self.owner, |_, _, cx| cx.notify())
    }
}

impl CanvasHost for LiveSessionBuilder {
    fn begin_tree(&self) {
        self.tree_generation
            .set(self.tree_generation.get().wrapping_add(1));
        self.rendered.borrow_mut().clear();
    }

    fn end_tree(&self, cx: &mut App) {
        let rendered = self.rendered.borrow().clone();
        let owner = self.owner.downgrade();
        let generation = self.tree_generation.clone();
        let current = generation.get();
        cx.defer(move |cx| {
            if generation.get() == current {
                let _ = owner.update(cx, |owner, cx| {
                    if owner.rendered != rendered {
                        owner.rendered = rendered;
                        owner.reconcile_visibility(cx);
                    }
                });
            }
        });
    }

    fn live_session(&self, session: &CanvasSession, _window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let owner = self.owner.read(cx);
        if owner.failed {
            let closed = owner.closed;
            if closed {
                return Some(
                    div()
                        .child(labels::SESSION_UPDATES_CLOSED)
                        .into_any_element(),
                );
            }
            let owner = self.owner.clone();
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(labels::SESSION_REFRESH_FAILED)
                    .child(
                        Button::new("session-refresh-retry")
                            .label(labels::SESSION_RETRY)
                            .disabled(closed)
                            .on_click(move |_, _, cx| {
                                owner.update(cx, |owner, cx| owner.refresh(cx));
                            }),
                    )
                    .into_any_element(),
            );
        }
        if owner.lagged {
            return Some(
                div()
                    .child(labels::SESSION_UPDATES_INCOMPLETE)
                    .into_any_element(),
            );
        }
        let (driver, view) = owner.sessions.get(&session.session_id)?;
        let controller = match driver {
            SessionDriver::Yach => CanvasController::Yach,
            SessionDriver::Harness => CanvasController::Harness,
        };
        (session.controller == controller).then(|| {
            self.rendered
                .borrow_mut()
                .insert(session.session_id.clone());
            view.clone().into_any_element()
        })
    }
}

struct SessionOwner {
    ticket_id: TicketId,
    domains: DomainServices,
    bridge: DiscussBridge,
    reading: watch::Receiver<AssistantReadingSettings>,
    open: OpenSession,
    chat_event: ChatEvent,
    window: AsyncWindowContext,
    generation: u64,
    failed: bool,
    lagged: bool,
    closed: bool,
    ticket_active: bool,
    shown: bool,
    rendered: HashSet<String>,
    sessions: HashMap<String, (SessionDriver, Entity<SessionBlock>)>,
    _watch: Task<()>,
}

impl SessionOwner {
    fn new(
        ticket_id: TicketId,
        domains: DomainServices,
        bridge: DiscussBridge,
        reading: watch::Receiver<AssistantReadingSettings>,
        routing: SessionRouting,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The store re-reads a ticket when it or one of its sessions changes, then announces it.
        let mut events = domains.store.subscribe();
        let watched_ticket = ticket_id.clone();
        let watch = cx.spawn(async move |weak, app| {
            loop {
                let refresh = match events.recv().await {
                    Ok(StoreChange::Ticket { ticket_id, .. }) => ticket_id == watched_ticket,
                    Ok(StoreChange::Tickets | StoreChange::All) => true,
                    Err(RecvError::Lagged(_)) => {
                        if weak
                            .update(app, |owner, cx| {
                                owner.lagged = true;
                                owner.reconcile_visibility(cx);
                                owner.refresh(cx);
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                        false
                    }
                    Err(RecvError::Closed) => {
                        let _ = weak.update(app, |owner, cx| {
                            owner.failed = true;
                            owner.closed = true;
                            owner.generation = owner.generation.wrapping_add(1);
                            owner.reconcile_visibility(cx);
                            for (_, block) in owner.sessions.values() {
                                block.update(cx, |block, cx| block.suspend(cx));
                            }
                            cx.notify();
                        });
                        break;
                    }
                    _ => false,
                };
                if refresh && weak.update(app, |owner, cx| owner.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        let mut owner = Self {
            ticket_id,
            domains,
            bridge,
            reading,
            open: routing.open,
            chat_event: routing.chat_event,
            window: window.to_async(cx),
            generation: 0,
            failed: false,
            lagged: false,
            closed: false,
            ticket_active: false,
            shown: false,
            rendered: HashSet::new(),
            sessions: HashMap::new(),
            _watch: watch,
        };
        owner.refresh(cx);
        owner
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.failed = false;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        for (_, block) in self.sessions.values() {
            block.update(cx, |block, cx| block.suspend(cx));
        }
        let store = self.domains.store.clone();
        let ticket_id = self.ticket_id.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { store.ticket_detail(&ticket_id).await });
        let mut window = self.window.clone();
        cx.spawn(async move |weak, _app| {
            let result = task.await;
            let Some(owner) = weak.upgrade() else {
                return;
            };
            let _ = window.update_window_entity(&owner, |owner, window, cx| {
                if owner.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(detail)) => {
                        owner.failed = false;
                        owner.lagged = false;
                        owner.apply_detail((*detail).clone(), window, cx);
                    }
                    Ok(Err(TicketError::NotFound)) => {
                        owner.failed = true;
                        owner.closed = true;
                        owner.lagged = false;
                        owner.sessions.clear();
                    }
                    _ => {
                        owner.failed = true;
                        owner.lagged = false;
                    }
                }
                owner.reconcile_visibility(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_detail(&mut self, detail: TicketDetail, window: &mut Window, cx: &mut Context<Self>) {
        self.ticket_active = detail.view.ticket.state == TicketState::Active;
        self.closed = !self.ticket_active;
        let stages = detail.stages.unwrap_or_default();
        let mut current = HashMap::new();
        for stage in stages {
            let (Some(id), Some(driver)) = (stage.session_id, stage.controller) else {
                continue;
            };
            let key = id.to_string();
            let view = if let Some((_, view)) = self.sessions.remove(&key) {
                view.update(cx, |view, cx| view.set_driver(driver, !self.ticket_active, cx));
                view
            } else {
                let refresh = cx.weak_entity();
                cx.new(|cx| SessionBlock::new(id, driver, self, refresh, window, cx))
            };
            current.insert(key, (driver, view));
        }
        for (_, block) in self.sessions.values() {
            block.update(cx, |block, cx| {
                if block.shown {
                    block.shown = false;
                    block
                        .page
                        .update(cx, |page, cx| page.set_workspace_shown(false, cx));
                }
            });
        }
        self.sessions = current;
        self.reconcile_visibility(cx);
    }

    fn reconcile_visibility(&self, cx: &mut Context<Self>) {
        for (id, (_, block)) in &self.sessions {
            let shown = self.shown && !self.failed && !self.lagged && self.rendered.contains(id);
            block.update(cx, |block, cx| {
                if block.shown != shown {
                    block.shown = shown;
                    block
                        .page
                        .update(cx, |page, cx| page.set_workspace_shown(shown, cx));
                }
            });
        }
    }
}

struct SessionBlock {
    id: DiscussSessionId,
    driver: SessionDriver,
    domains: DomainServices,
    open: OpenSession,
    refresh: WeakEntity<SessionOwner>,
    page: Entity<ChatPage>,
    _page_events: Subscription,
    pending: bool,
    failed: bool,
    read_only: bool,
    shown: bool,
}

impl SessionBlock {
    fn new(
        id: DiscussSessionId,
        driver: SessionDriver,
        owner: &SessionOwner,
        refresh: WeakEntity<SessionOwner>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let page = cx.new(|cx| {
            ChatPage::new_embedded(
                owner.bridge.clone(),
                &owner.domains,
                (owner.reading.clone(), Default::default()),
                id,
                !owner.ticket_active || driver == SessionDriver::Harness,
                window,
                cx,
            )
        });
        page.update(cx, |page, cx| page.set_workspace_shown(false, cx));
        let chat_event = owner.chat_event.clone();
        let page_events = cx.subscribe(&page, move |_, _, event: &ChatPageEvent, cx| {
            chat_event(event.clone(), cx)
        });
        Self {
            id,
            driver,
            domains: owner.domains.clone(),
            open: owner.open.clone(),
            refresh,
            page,
            _page_events: page_events,
            pending: false,
            failed: false,
            read_only: !owner.ticket_active,
            shown: false,
        }
    }

    fn suspend(&mut self, cx: &mut Context<Self>) {
        self.page
            .update(cx, |page, cx| page.set_embedded_read_only(true, false, cx));
        self.pending = true;
        cx.notify();
    }

    fn set_driver(&mut self, driver: SessionDriver, read_only: bool, cx: &mut Context<Self>) {
        let reconnect = !read_only && self.driver == SessionDriver::Harness && driver == SessionDriver::Yach;
        self.driver = driver;
        self.read_only = read_only;
        self.pending = false;
        self.page.update(cx, |page, cx| {
            page.set_embedded_read_only(read_only || driver == SessionDriver::Harness, reconnect, cx)
        });
        cx.notify();
    }

    fn take_back(&mut self, cx: &mut Context<Self>) {
        if self.read_only || self.pending || self.driver != SessionDriver::Harness {
            return;
        }
        self.pending = true;
        self.failed = false;
        let service = self.domains.ticket.clone();
        let id = self.id;
        let task = self.domains.runtime.spawn(async move {
            service
                .take_back_session(TakeBackSessionInput { session_id: id })
                .await
        });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let refresh = weak.update(app, |block, cx| {
                if matches!(result, Ok(Ok(_))) {
                    cx.notify();
                    Some(block.refresh.clone())
                } else {
                    block.pending = false;
                    block.failed = true;
                    cx.notify();
                    None
                }
            });
            if let Ok(Some(refresh)) = refresh {
                let _ = refresh.update(app, |owner, cx| owner.refresh(cx));
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for SessionBlock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let button = match self.driver {
            SessionDriver::Harness => Button::new("session-take-back")
                .label(labels::BRING_BACK_TO_YACH)
                .disabled(self.pending || self.read_only)
                .on_click(cx.listener(|this, _, _, cx| this.take_back(cx))),
            SessionDriver::Yach => Button::new("session-open-yach")
                .label(labels::OPEN_IN_YACH)
                .disabled(self.pending || self.read_only)
                .on_click(cx.listener(|this, _, window, cx| (this.open)(this.id, window, cx))),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(button)
            .children(self.failed.then_some(labels::SESSION_ACTION_FAILED))
            .child(self.page.clone())
    }
}
