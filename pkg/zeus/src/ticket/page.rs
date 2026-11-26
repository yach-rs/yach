use std::{rc::Rc, sync::Arc};

use aves::machine::MachineStatus;
use corv::SessionLaunchConfig;
use gpui::{
    AnyElement, Context, Div, Entity, EventEmitter, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, ScrollHandle, Styled as _, Subscription, Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, button::ButtonVariants as _, tooltip::Tooltip,
};
use tokio::sync::watch;

use super::context_wall::{ContextEvent, ContextWall};
use super::reviews::TicketReviews;
use super::tasks::TaskGraph;
use super::upcoming_stages::UpcomingStages;

use crate::components::project_store::ProjectStore;
use crate::components::sonya_bar::SonyaBar;
use crate::components::task_workbooks::TaskWorkbookChoices;
use hades::project::canvas::{CanvasBuiltins, CanvasSelection, CanvasSelectionKind, CanvasSurface};
use hades::project::{EnsureMode, EnsureSonyaScopeSessionInput, SonyaScope, dispatch_ensure_sonya_scope_session};
use hades::tasks::{ListStageTasksInput, SetTaskPayloadInput, dispatch_list_stage_tasks, dispatch_set_task_payload};
use hades::ticket::{
    CloseReason, EntryStatus, LaunchCurrentStageInput, LaunchFailure, RenameStageInput, RenameTicketInput,
    SequenceDefinition, Ticket, TicketDetail, TicketEntry, TicketError, TicketId, TicketState,
    dispatch_launch_current_stage, dispatch_rename_stage, dispatch_rename_ticket,
};
use hades::user::{GetUserStateInput, dispatch_get_user_state};
use hades::workshop::{LinkMode, ListWorkshopLinksInput, dispatch_list_workshop_links};
use hermes::{DiscussBridge, Scope};
use {
    super::ContinueIn, super::WorkLocation, super::canvas_host, super::review, super::strip, super::ticket_share,
    crate::components::frame, crate::components::machine_row,
};
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::components::Input, crate::components::InputEvent, crate::components::InputState,
    crate::labels::project_view::ticket_share as share_labels, crate::labels::tickets_ui as labels,
    crate::ticket::commands as ticket_commands,
};
use {
    crate::project::canvas::CanvasEvent, crate::project::canvas::CanvasHost, crate::project::canvas::CanvasView,
    crate::project::canvas::LiveSessionBuilder, crate::project::canvas::OpenSession,
    crate::project::canvas::SessionRouting,
};
use {crate::settings::store::AssistantReadingSettings, crate::settings::store::Workspace};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Tab {
    Flows,
    Context,
    Reviews,
}

pub(crate) enum TicketPageEvent {
    Chat(crate::chat::ChatPageEvent),
    Dashboard,
    ExecuteCommand(&'static str, crate::commands::CommandContext),
    OpenSession(corv::DiscussSessionId),
    /// The project flyover.
    OpenProject(hades::ticket::ProjectId),
    /// The project's full page.
    NavigateProject(hades::ticket::ProjectId),
}

pub(crate) struct TicketPage {
    ticket_id: TicketId,
    domains: DomainServices,
    detail: Option<TicketDetail>,
    linked_context: Option<bool>,
    machine: Option<MachineStatus>,
    certification: machine_row::CertificationFacts,
    selected: Option<CanvasSelection>,
    tab: Tab,
    generation: u64,
    failed: bool,
    canvas: Entity<CanvasView>,
    context_wall: Entity<ContextWall>,
    reviews: Option<Entity<TicketReviews>>,
    _context_events: Subscription,
    continuation: Entity<ContinueIn>,
    width: f64,
    capture_unavailable: bool,
    surface: CanvasSurface,
    stage_scroll: ScrollHandle,
    stage_scroll_initial: bool,
    /// Delivers canvas "Ask Sonya" requests into the project's Sonya session; never rendered.
    sonya_bar: Entity<SonyaBar>,
    _project_store: Option<Subscription>,
    share_panel: Option<Entity<ticket_share::View>>,
    _share_events: Option<Subscription>,
    sonya_generation: u64,
    rename_open: bool,
    rename_input: Option<Entity<InputState>>,
    rename_draft: String,
    _rename_events: Option<Subscription>,
    stage_rename: Option<(Entity<InputState>, Subscription)>,
    stage_rename_failed: Option<u32>,
    setup_retry: Option<u32>,
    setup_retry_error: Option<(u32, String)>,
    _canvas_events: Subscription,
    _session_observer: Subscription,
    /// Editor for the stages that have not started, shown on the Changes tab.
    upcoming: Entity<UpcomingStages>,
    tasks: TaskGraph,
    task_generation: u64,
    /// The stored detail last shown, so the same detail is not applied twice.
    store_detail: Option<Arc<TicketDetail>>,
    _ticket_unit: Option<Subscription>,
}

impl EventEmitter<TicketPageEvent> for TicketPage {}

fn render_action_groups(phase: Option<Div>, ticket: Option<Div>, cx: &Context<TicketPage>) -> Option<Div> {
    if phase.is_none() && ticket.is_none() {
        return None;
    }
    let divider = phase.is_some() && ticket.is_some();
    let group = |label, buttons| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(buttons)
    };
    Some(
        div()
            .ml_auto()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap_2()
            .children(phase.map(|actions| group(labels::PHASE_ACTIONS, actions)))
            .children(divider.then(|| div().w(px(1.0)).h_5().bg(cx.theme().border)))
            .children(ticket.map(|actions| group(labels::TICKET_ACTIONS, actions))),
    )
}

impl TicketPage {
    fn interactive(&self) -> bool {
        self.detail
            .as_ref()
            .is_some_and(|detail| detail.view.ticket.state == TicketState::Active)
    }

    pub(crate) fn ticket(&self) -> Option<Ticket> {
        self.detail
            .as_ref()
            .map(|detail| detail.view.ticket.clone())
    }

    pub(crate) fn new(
        ticket_id: TicketId,
        domains: DomainServices,
        bridge: DiscussBridge,
        reading: watch::Receiver<AssistantReadingSettings>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let weak = cx.weak_entity();
        let open: OpenSession = Rc::new(move |id, _, cx| {
            let _ = weak.update(cx, |_, cx| cx.emit(TicketPageEvent::OpenSession(id)));
        });
        let weak = cx.weak_entity();
        let chat_event = Rc::new(move |event, cx: &mut gpui::App| {
            let _ = weak.update(cx, |_, cx| cx.emit(TicketPageEvent::Chat(event)));
        });
        let sonya_bar = cx.new(|cx| SonyaBar::new(bridge.clone(), domains.runtime.clone(), window, cx));
        let host = Rc::new(LiveSessionBuilder::new(
            ticket_id.clone(),
            domains.clone(),
            bridge,
            reading,
            SessionRouting { open, chat_event },
            window,
            cx,
        ));
        let session_observer = host.observe(cx);
        let width = 0.0;
        let mut builtins = CanvasBuiltins::representative();
        builtins.ticket.width = width;
        let capability: Rc<dyn CanvasHost> = host.clone();
        let canvas = cx.new(|_| {
            CanvasView::new(
                None,
                builtins,
                Workspace::Ticket,
                crate::commands::CommandContext::None,
                capability,
            )
        });
        let continuation = cx.new(|cx| ContinueIn::new(domains.clone(), window, cx));
        let context_wall = cx.new(|cx| ContextWall::new(ticket_id.clone(), domains.clone(), cx));
        let context_events = cx.subscribe(&context_wall, |page: &mut Self, _, event, cx| match event {
            ContextEvent::Ask(text) => {
                if page.interactive() {
                    page.sonya_bar
                        .update(cx, |bar, cx| bar.ask(text.clone(), cx));
                }
            }
            ContextEvent::OpenPage => {
                if let Some(ticket) = page.ticket() {
                    cx.emit(TicketPageEvent::Chat(crate::chat::ChatPageEvent::OpenTicket(Box::new(
                        ticket,
                    ))));
                }
            }
        });
        let project_store = ProjectStore::global(cx).map(|store| cx.observe(&store, |_, _, cx| cx.notify()));
        let canvas_events = cx.subscribe(&canvas, |page: &mut Self, _, event, cx| match event {
            CanvasEvent::ExecuteCommand(id, context) => cx.emit(TicketPageEvent::ExecuteCommand(id, context.clone())),
            CanvasEvent::AskSonya => {
                let tab = match page.tab {
                    Tab::Flows => "Flows",
                    Tab::Context => "Context",
                    Tab::Reviews => crate::labels::reviews::TAB_TITLE,
                };
                let surface = if page.surface == CanvasSurface::Flyover {
                    "ticket flyover"
                } else {
                    "ticket page"
                };
                let text = crate::labels::canvas::request_layout(tab, surface);
                page.sonya_bar.update(cx, |bar, cx| bar.ask(text, cx));
            }
        });
        let upcoming = cx.new(|_| UpcomingStages::new(domains.clone()));
        // The page follows its own ticket's unit of the store, so another ticket's changes never reach it. The
        // unit covers the ticket itself and its tasks; a ticket the store let go of is read once more, which
        // notices that it is gone.
        let ticket_unit = ProjectStore::watch_ticket(&ticket_id, cx, |page: &mut Self, cx| {
            page.refresh(cx);
            page.refresh_tasks(cx);
        });
        let mut page = Self {
            ticket_id,
            domains,
            detail: None,
            linked_context: None,
            machine: None,
            certification: machine_row::CertificationFacts::default(),
            selected: None,
            tab: Tab::Flows,
            generation: 0,
            failed: false,
            canvas,
            context_wall,
            reviews: None,
            _context_events: context_events,
            continuation,
            width,
            capture_unavailable: false,
            surface: CanvasSurface::Page,
            stage_scroll: ScrollHandle::new(),
            stage_scroll_initial: false,
            sonya_bar,
            _project_store: project_store,
            share_panel: None,
            _share_events: None,
            sonya_generation: 0,
            rename_open: false,
            rename_input: None,
            rename_draft: String::new(),
            _rename_events: None,
            stage_rename: None,
            stage_rename_failed: None,
            setup_retry: None,
            setup_retry_error: None,
            _canvas_events: canvas_events,
            _session_observer: session_observer,
            upcoming,
            tasks: TaskGraph::new(),
            task_generation: 0,
            store_detail: None,
            _ticket_unit: ticket_unit,
        };
        page.refresh(cx);
        page
    }

    pub(crate) fn set_flyover(&mut self, cx: &mut Context<Self>) {
        self.surface = CanvasSurface::Flyover;
        self.context_wall
            .update(cx, |wall, cx| wall.set_flyover(cx));
        self.sync_canvas(cx);
    }

    /// The ticket's title; clicking it edits the name in place (Enter saves, Escape cancels), as chat does.
    fn title_heading(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let title = self
            .detail
            .as_ref()
            .map(|detail| detail.view.ticket.title.clone())
            .unwrap_or_default();
        if !self.interactive() {
            return theme::ticket_heading(title).into_any_element();
        }
        if self.rename_open {
            let input = self.rename_input(title, window, cx);
            input.update(cx, |state, cx| state.focus(window, cx));
            return div()
                .w(px(360.0))
                .on_key_down(cx.listener(|page, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        page.rename_open = false;
                        page.rename_input = None;
                        page._rename_events = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    Input::new(&input)
                        .focus_bordered(false)
                        .aria_label(labels::RENAME_TICKET),
                )
                .into_any_element();
        }
        div()
            .id("ticket-title")
            .cursor_pointer()
            .tooltip(|window, cx| Tooltip::new(labels::RENAME_TICKET).build(window, cx))
            .min_w_0()
            .truncate()
            .child(theme::ticket_heading(title))
            .on_click(cx.listener(|page, _, _, cx| {
                page.rename_open = true;
                cx.notify();
            }))
            .into_any_element()
    }

    /// The rename input, reset to the current title each time renaming opens.
    fn rename_input(&mut self, title: String, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(input) = &self.rename_input {
            return input.clone();
        }
        self.rename_draft = title.clone();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(title, window, cx);
            state
        });
        self._rename_events = Some(cx.subscribe(&input, |page, input, event: &InputEvent, cx| match event {
            InputEvent::Change => page.rename_draft = input.read(cx).value().to_string(),
            InputEvent::PressEnter { .. } => page.rename(cx),
            _ => {}
        }));
        self.rename_input = Some(input.clone());
        input
    }

    /// Saves the drafted title; an empty or unchanged draft simply closes the editor.
    fn rename(&mut self, cx: &mut Context<Self>) {
        if !self.interactive() {
            return;
        }
        self.rename_open = false;
        self.rename_input = None;
        self._rename_events = None;
        let title = std::mem::take(&mut self.rename_draft).trim().to_owned();
        let unchanged = self
            .detail
            .as_ref()
            .is_none_or(|detail| detail.view.ticket.title == title);
        if title.is_empty() || unchanged {
            cx.notify();
            return;
        }
        let requests = self.domains.requests.clone();
        let ticket_id = self.ticket_id.clone();
        let spawned = self
            .domains
            .runtime
            .spawn(async move { dispatch_rename_ticket(&requests, RenameTicketInput { ticket_id, title }).await });
        cx.spawn(async move |weak, cx| {
            if matches!(spawned.await, Ok(Ok(_))) {
                let _ = weak.update(cx, |page, cx| page.refresh(cx));
            }
        })
        .detach();
        cx.notify();
    }

    fn stage_heading(&self, actions: Option<Div>, cx: &mut Context<Self>) -> Option<Div> {
        if self.tab != Tab::Flows || self.width <= 0.0 {
            return None;
        }
        let Some((stage_number, name)) =
            canvas_host::editable_stage_heading(self.detail.as_ref()?, self.selected.as_ref(), self.surface)
        else {
            return actions.map(|actions| {
                div()
                    .child(actions)
                    .child(div().h(px(1.0)).bg(cx.theme().border))
            });
        };
        let heading = if let Some((input, _)) = &self.stage_rename {
            div()
                .w(px(360.0))
                .max_w_full()
                .on_key_down(cx.listener(|page, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        page.stage_rename = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    Input::new(input)
                        .focus_bordered(false)
                        .aria_label(labels::RENAME_STAGE),
                )
                .into_any_element()
        } else {
            div()
                .id("ticket-stage-name")
                .cursor_pointer()
                .tooltip(|window, cx| Tooltip::new(labels::RENAME_STAGE).build(window, cx))
                .child(theme::ticket_heading(name.clone()))
                .on_click(cx.listener(move |page, _, window, cx| {
                    let input = cx.new(|cx| {
                        let mut state = InputState::new(window, cx);
                        state.set_value(name.clone(), window, cx);
                        state.focus(window, cx);
                        state
                    });
                    let name = name.clone();
                    let events = cx.subscribe(&input, move |page, input, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            let draft = input.read(cx).value().trim().to_owned();
                            page.save_stage_name(stage_number, &name, draft, cx);
                        }
                    });
                    page.stage_rename_failed = None;
                    page.stage_rename = Some((input, events));
                    cx.notify();
                }))
                .into_any_element()
        };
        Some(
            div()
                .mt_4()
                .flex()
                .flex_col()
                .child(
                    div()
                        .mb(px(6.0))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(heading)
                        .children(actions),
                )
                .child(div().h(px(1.0)).bg(cx.theme().border))
                .when(self.stage_rename_failed == Some(stage_number), |view| {
                    view.child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(labels::STAGE_RENAME_FAILED),
                    )
                }),
        )
    }

    fn setup_retry_available(ticket: &Ticket, entry: &TicketEntry) -> bool {
        ticket.state == TicketState::Active
            && entry.stage_number == ticket.current_stage
            && entry.status == EntryStatus::LaunchFailed
            && entry.execution_id.is_none()
            && entry.launch_failure == Some(LaunchFailure::SetupFailed)
    }

    fn retry_setup(&mut self, stage_number: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup_retry.is_some()
            || !self.detail.as_ref().is_some_and(|detail| {
                let ticket = &detail.view.ticket;
                !detail.archived
                    && ticket
                        .entries
                        .iter()
                        .any(|entry| entry.stage_number == stage_number && Self::setup_retry_available(ticket, entry))
            })
        {
            return;
        }
        self.setup_retry = Some(stage_number);
        self.setup_retry_error = None;
        let requests = self.domains.requests.clone();
        let domains = self.domains.clone();
        let Some(project_id) = self
            .detail
            .as_ref()
            .map(|detail| detail.view.ticket.project_id.clone())
        else {
            return;
        };
        let ticket_id = self.ticket_id.clone();
        let launch_ticket = ticket_id.clone();
        let spawned = self.domains.runtime.spawn(async move {
            dispatch_launch_current_stage(
                &requests,
                LaunchCurrentStageInput {
                    ticket_id: launch_ticket,
                },
            )
            .await
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = spawned.await;
            let needs_approval = matches!(&result, Ok(Err(TicketError::SetupNotApproved)));
            let error = match result {
                Ok(Ok(_)) => None,
                Ok(Err(TicketError::SetupNotApproved)) => None,
                Ok(Err(TicketError::StartFailed(_))) | Err(_) => Some(labels::SETUP_FAILED.to_owned()),
                Ok(Err(error)) => Some(error.to_string()),
            };
            let _ = weak.update_in(cx, |page, window, cx| {
                page.setup_retry = None;
                page.setup_retry_error = error.map(|error| (stage_number, error));
                page.refresh(cx);
                if needs_approval {
                    crate::project::workspace_setup::open(window, cx, domains, project_id, Some(ticket_id));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_stage_name(&mut self, stage_number: u32, previous: &str, name: String, cx: &mut Context<Self>) {
        self.stage_rename = None;
        cx.notify();
        if !self.interactive() || name.is_empty() || name == previous {
            return;
        }
        let requests = self.domains.requests.clone();
        let input = RenameStageInput {
            ticket_id: self.ticket_id.clone(),
            stage_number,
            name,
        };
        let spawned = self
            .domains
            .runtime
            .spawn(async move { dispatch_rename_stage(&requests, input).await });
        cx.spawn(async move |weak, cx| {
            let succeeded = matches!(spawned.await, Ok(Ok(_)));
            let _ = weak.update(cx, |page, cx| {
                if succeeded {
                    page.refresh(cx);
                } else {
                    page.stage_rename_failed = Some(stage_number);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Shows the ticket the store holds, reading it through the store when it holds none, which also notices a
    /// ticket that is gone; then reads what the store does not hold.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.sync_store(cx);
        let requests = self.domains.requests.clone();
        let ticket_id = self.ticket_id.clone();
        let domains = self.domains.clone();
        let spawned = self.domains.runtime.spawn(async move {
            let detail = domains.store.ticket_detail(&ticket_id).await;
            let linked_context = if let Ok(detail) = &detail {
                dispatch_list_workshop_links(
                    &requests,
                    ListWorkshopLinksInput {
                        project_id: Some(detail.view.ticket.project_id.0.clone()),
                        room: Some(hades::user::WorkshopRoom::Context),
                    },
                )
                .await
                .ok()
                .map(|output| {
                    output
                        .links
                        .iter()
                        .any(|link| !link.detached && link.mode == LinkMode::Linked)
                })
            } else {
                None
            };
            let (machine, _) = machine_row::read_machine_facts(&domains).await;
            let certification = machine_row::read_certification(&domains).await;
            (detail, machine, certification, linked_context)
        });
        cx.spawn(async move |weak, cx| {
            let result = spawned.await;
            let _ = weak.update(cx, |page, cx| {
                if generation != page.generation {
                    return;
                }
                match result {
                    Ok((Err(TicketError::NotFound), ..)) => cx.emit(TicketPageEvent::Dashboard),
                    Ok((Ok(detail), machine, certification, linked_context)) => {
                        page.linked_context = linked_context;
                        page.machine = machine;
                        page.certification = certification;
                        page.show_detail(detail, cx);
                    }
                    _ => {
                        page.machine = None;
                        page.certification = machine_row::CertificationFacts::default();
                        page.detail = None;
                        page.store_detail = None;
                        page.refresh_tasks(cx);
                        page.failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes the ticket's detail from the store when it holds one; returns whether it did. Nothing is read
    /// here.
    fn sync_store(&mut self, cx: &mut Context<Self>) -> bool {
        let stored = self
            .domains
            .store
            .ticket(&self.ticket_id)
            .and_then(|ticket| ticket.detail);
        let Some(stored) = stored else {
            return false;
        };
        self.show_detail(stored, cx);
        true
    }

    /// Shows a stored detail; one already shown is not applied again.
    fn show_detail(&mut self, stored: Arc<TicketDetail>, cx: &mut Context<Self>) {
        if !self
            .store_detail
            .as_ref()
            .is_some_and(|shown| Arc::ptr_eq(shown, &stored))
        {
            self.apply_detail((*stored).clone(), cx);
            self.store_detail = Some(stored);
            cx.notify();
        }
    }

    fn apply_detail(&mut self, detail: TicketDetail, cx: &mut Context<Self>) {
        let page = self;
        let current = detail.view.ticket.current_stage as usize;
        if page.detail.is_none()
            && let Some(index) = detail
                .view
                .ticket
                .entries
                .iter()
                .position(|entry| entry.stage_number as usize == current)
        {
            page.stage_scroll.scroll_to_item(index + 1);
            page.stage_scroll_initial = true;
        }
        let selection_survives = page
            .selected
            .as_ref()
            .map_or(page.detail.is_some(), |selected| {
                let previous = page.detail.as_ref().and_then(|old| {
                    old.view
                        .ticket
                        .entries
                        .iter()
                        .find(|entry| entry.stage_number as usize == selected.stage_number)
                });
                let next = detail
                    .view
                    .ticket
                    .entries
                    .iter()
                    .find(|entry| entry.stage_number as usize == selected.stage_number);
                match (previous, next) {
                    (Some(previous), Some(next)) => serde_json::to_value(&previous.definition)
                        .ok()
                        .zip(serde_json::to_value(&next.definition).ok())
                        .is_some_and(|(left, right)| left == right),
                    _ => false,
                }
            });
        if !selection_survives {
            let gate_current = detail
                .view
                .ticket
                .entries
                .iter()
                .position(|entry| entry.stage_number as usize == current)
                .and_then(|index| detail.view.gates.get(index))
                .and_then(Option::as_ref)
                .is_some_and(|gate| {
                    gate.flow_completed && matches!(gate.state, Some(hades::gate::GateEvaluation::WaitingForApproval))
                });
            page.selected = Some(CanvasSelection {
                stage_number: current,
                kind: if gate_current {
                    CanvasSelectionKind::Gate
                } else {
                    CanvasSelectionKind::Flow
                },
            });
        }
        let panel_detail = detail.clone();
        if let Some(reviews) = &page.reviews {
            reviews.update(cx, |reviews, cx| reviews.set_archived(detail.archived, cx));
        }
        page.upcoming.update(cx, |editor, cx| {
            editor.sync(&detail.view.ticket, detail.next_shape_revision, cx)
        });
        if page
            .detail
            .as_ref()
            .is_some_and(|previous| previous.view.ticket.current_stage != detail.view.ticket.current_stage)
        {
            page.tasks.set(None);
        }
        page.detail = Some(detail);
        page.refresh_tasks(cx);
        page.failed = false;
        if let Some(panel) = &page.share_panel {
            panel.update(cx, |panel, cx| panel.set_detail(panel_detail, cx));
        }
        page.sync_canvas(cx);
        if page.interactive() && page.sonya_generation == 0 {
            page.bind_sonya(cx);
        } else if !page.interactive() {
            page.sonya_generation = page.sonya_generation.wrapping_add(1);
            page.rename_open = false;
            page.rename_input = None;
            page._rename_events = None;
            page.sonya_bar.update(cx, |bar, cx| bar.bind(None, cx));
        }
    }

    fn refresh_tasks(&mut self, cx: &mut Context<Self>) {
        self.task_generation = self.task_generation.wrapping_add(1);
        let generation = self.task_generation;
        // The tasks follow the selected phase, falling back to the current one.
        let shown = self.selected.as_ref().map(|selected| selected.stage_number);
        let stage = self.detail.as_ref().and_then(|detail| {
            let ticket = &detail.view.ticket;
            let shown = shown
                .and_then(|number| u32::try_from(number).ok())
                .unwrap_or(ticket.current_stage);
            ticket
                .entries
                .iter()
                .find(|entry| {
                    entry.stage_number == shown
                        && matches!(entry.definition, hades::ticket::SequenceDefinition::Stage { .. })
                })
                .map(|entry| entry.stage_number)
        });
        let Some(stage_number) = stage else {
            self.tasks.set(None);
            cx.notify();
            return;
        };
        let store = self.domains.store.clone();
        let ticket_id = self.ticket_id.clone();
        let project_id = self.ticket().map(|ticket| ticket.project_id.0);
        let spawned = self.domains.runtime.spawn(async move {
            let tasks = store
                .query(Scope::Ticket, &ticket_id.0, &stage_number.to_string(), |requests| {
                    let ticket_id = ticket_id.clone();
                    async move {
                        dispatch_list_stage_tasks(
                            &requests,
                            ListStageTasksInput {
                                ticket_id,
                                stage_number,
                            },
                        )
                        .await
                    }
                })
                .await
                .ok()
                .map(|output| output.tasks.clone());
            let workbooks = match project_id {
                Some(project_id) => TaskWorkbookChoices::load(&store, project_id, ticket_id).await,
                None => TaskWorkbookChoices::default(),
            };
            (tasks, workbooks)
        });
        cx.spawn(async move |weak, cx| {
            let Ok((result, workbooks)) = spawned.await else { return };
            let _ = weak.update(cx, |page, cx| {
                if page.task_generation == generation {
                    page.tasks.set(result);
                    page.tasks.set_workbooks(workbooks);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn render_tasks(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let weak = cx.weak_entity();
        let select = Rc::new(move |id, _: &mut Window, cx: &mut gpui::App| {
            let _ = weak.update(cx, |page, cx| {
                page.tasks.select(id);
                cx.notify();
            });
        });
        let weak = cx.weak_entity();
        let open = Rc::new(move |_: &mut Window, cx: &mut gpui::App| {
            let _ = weak.update(cx, |page, cx| {
                if let Some(ticket) = page.ticket() {
                    cx.emit(TicketPageEvent::Chat(crate::chat::ChatPageEvent::OpenTicket(Box::new(
                        ticket,
                    ))));
                }
            });
        });
        let requests = self.domains.requests.clone();
        let runtime = self.domains.runtime.clone();
        let payload = Rc::new(move |task_id, payload, _: &mut Window, _: &mut gpui::App| {
            let requests = requests.clone();
            runtime.spawn(async move {
                if let Err(error) = dispatch_set_task_payload(&requests, SetTaskPayloadInput { task_id, payload }).await
                {
                    tracing::warn!(%error, "task workbooks could not be saved");
                }
            });
        });
        self.tasks.render(self.surface, select, open, payload, cx)
    }

    /// Moves `step` tabs along, wrapping at either end (Ctrl+Tab, Ctrl+Shift+Tab).
    pub(crate) fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        let tabs: &[Tab] = if self.surface == CanvasSurface::Flyover {
            &[Tab::Flows, Tab::Context]
        } else {
            &[Tab::Flows, Tab::Context, Tab::Reviews]
        };
        if let Some(tab) = crate::components::frame::cycled(tabs, Some(&self.tab), step) {
            self.open_tab(tab, cx);
            cx.notify();
        }
    }

    fn open_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.stage_rename = None;
        if tab == Tab::Reviews && self.reviews.is_none() {
            let archived = self.detail.as_ref().is_none_or(|detail| detail.archived);
            self.reviews =
                Some(cx.new(|cx| TicketReviews::new(self.ticket_id.clone(), self.domains.clone(), archived, cx)));
        }
        self.tab = tab;
        self.sync_canvas(cx);
    }

    /// Binds the "Ask Sonya" bar to the project's Sonya; tickets have no Sonya of their own.
    fn bind_sonya(&mut self, cx: &mut Context<Self>) {
        let Some(project_id) = self
            .detail
            .as_ref()
            .map(|detail| detail.view.ticket.project_id.clone())
        else {
            return;
        };
        self.sonya_generation = self.sonya_generation.wrapping_add(1);
        let generation = self.sonya_generation;
        let requests = self.domains.requests.clone();
        let spawned = self.domains.runtime.spawn(async move {
            let user = dispatch_get_user_state(&requests, GetUserStateInput {})
                .await
                .ok()?;
            let provider = user.state.first_touch.selected_provider?;
            dispatch_ensure_sonya_scope_session(
                &requests,
                EnsureSonyaScopeSessionInput {
                    scope: SonyaScope::Project { project_id },
                    mode: EnsureMode::Launch,
                    provider,
                    tooling: SessionLaunchConfig::default(),
                },
            )
            .await
            .ok()
            .map(|output| output.session_id)
        });
        cx.spawn(async move |weak, cx| {
            let result = spawned.await.ok().flatten();
            let _ = weak.update(cx, |page, cx| {
                if page.sonya_generation == generation {
                    page.sonya_bar.update(cx, |bar, cx| bar.bind(result, cx));
                }
            });
        })
        .detach();
    }

    pub(crate) fn select(&mut self, selected: Option<CanvasSelection>, cx: &mut Context<Self>) {
        self.stage_rename = None;
        let changed_stage = self.selected.as_ref().map(|s| s.stage_number) != selected.as_ref().map(|s| s.stage_number);
        self.selected = selected;
        if changed_stage {
            self.tasks.set(None);
            self.refresh_tasks(cx);
        }
        self.sync_canvas(cx);
        cx.notify();
    }

    pub(crate) fn focus_review(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = &self.detail {
            self.tab = Tab::Flows;
            self.select(
                Some(CanvasSelection {
                    stage_number: detail.view.ticket.current_stage as usize,
                    kind: CanvasSelectionKind::Gate,
                }),
                cx,
            );
        }
    }

    pub(crate) fn open_share_panel(&mut self, ticket_id: &TicketId, cx: &mut Context<Self>) {
        if !self.interactive() {
            return;
        }
        if &self.ticket_id != ticket_id || self.share_panel.is_some() {
            return;
        }
        let Some(detail) = self.detail.clone() else {
            return;
        };
        let panel = cx.new(|cx| ticket_share::View::new(detail, self.domains.clone(), cx));
        let events = cx.subscribe(&panel, |page: &mut Self, _, event, cx| match event {
            ticket_share::Event::Close => {
                page.share_panel = None;
                page._share_events = None;
                cx.notify();
            }
        });
        self.share_panel = Some(panel);
        self._share_events = Some(events);
        cx.notify();
    }

    fn scroll_stages(&mut self, direction: f32, cx: &mut Context<Self>) {
        let mut offset = self.stage_scroll.offset();
        let max = self.stage_scroll.max_offset().x;
        let step = self.stage_scroll.bounds().size.width * 0.75;
        offset.x = (offset.x + step * direction).max(-max).min(px(0.0));
        self.stage_scroll.set_offset(offset);
        cx.notify();
    }

    fn sync_canvas(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        let location = WorkLocation::from_detail(detail.view.ticket.project_id.0.clone(), detail);
        self.continuation
            .update(cx, |continuation, _| continuation.set_location(location));
        let context = crate::commands::CommandContext::Ticket {
            ticket_id: detail.view.ticket.id.clone(),
            project_id: detail.view.ticket.project_id.clone(),
            gate_controls: Some(crate::ticket::commands::gate_controls(detail)),
        };
        self.capture_unavailable = canvas_host::show(
            &self.canvas,
            detail,
            self.selected.clone(),
            self.tab,
            (self.surface, self.width),
            context,
            cx,
        );
        cx.notify();
    }
}

impl Render for TicketPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div().size_full().flex().flex_col().gap_4();
        let page = self.surface == CanvasSurface::Page;
        let identity = self.detail.as_ref().and_then(|detail| {
            ProjectStore::global(cx)?
                .read(cx)
                .identity(&detail.view.ticket.project_id.0)
        });
        if page {
            root = root.gap(px(28.0));
        }
        if self.failed || self.detail.is_none() {
            if page {
                let toolbar = frame::toolbar(cx, identity, None, None, None);
                root = root.child(frame::toolbar_row(toolbar, cx));
            }
            let state = if self.failed {
                labels::LOAD_FAILED
            } else {
                labels::LOADING
            };
            return root.child(state);
        }
        let heading = self.title_heading(window, cx);
        let Some(detail) = &self.detail else {
            return root.child(labels::LOADING);
        };
        let context = crate::commands::CommandContext::Ticket {
            ticket_id: detail.view.ticket.id.clone(),
            project_id: detail.view.ticket.project_id.clone(),
            gate_controls: Some(crate::ticket::commands::gate_controls(detail)),
        };
        let share_context = context.clone();
        let project_id = detail.view.ticket.project_id.clone();
        let record = &detail.view.record;
        let badge = match record.level {
            hades::ticket::RecordDisplayLevel::Full => None,
            hades::ticket::RecordDisplayLevel::Raw => Some(labels::OLDER_RECORD),
            hades::ticket::RecordDisplayLevel::GitOnly => Some(labels::GIT_ONLY),
        };
        let reason = record.reason.map(crate::labels::ticket::record_note);
        let share = Button::new("ticket-share-open")
            .label(share_labels::OPEN)
            .outline()
            .small()
            .disabled(!self.interactive())
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(TicketPageEvent::ExecuteCommand(
                    ticket_commands::SHARE_ID,
                    share_context.clone(),
                ));
            }));
        // The page puts Share among the right-hand actions; the flyover keeps it beside the title.
        let (share, flyover_share) = if page { (Some(share), None) } else { (None, Some(share)) };
        // A closed ticket ends its Work tab with Reopen, then Archive once it finished or was cancelled; a
        // ticket stuck on a phase whose work was lost offers Archive alone; any other active ticket offers
        // Cancel.
        let ticket = &detail.view.ticket;
        let closing = match &ticket.state {
            TicketState::Closed { reason } => Some((
                true,
                matches!(
                    reason,
                    CloseReason::Completed | CloseReason::Published | CloseReason::Cancelled
                ),
                false,
            )),
            TicketState::Active if ticket.landing_lost() => Some((false, true, false)),
            TicketState::Active => Some((false, false, true)),
            _ => None,
        };
        let ticket_actions = match closing {
            Some((reopenable, archivable, cancellable)) if self.tab == Tab::Flows && !detail.archived => {
                let mut actions = div().flex().items_center().gap_3();
                for (id, label, command) in [
                    (
                        "ticket-cancel",
                        crate::labels::ticket::CANCEL_TICKET,
                        ticket_commands::CANCEL_ID,
                    ),
                    (
                        "ticket-reopen",
                        crate::labels::ticket::REOPEN_TICKET,
                        ticket_commands::REOPEN_ID,
                    ),
                    (
                        "ticket-archive",
                        crate::labels::ticket::ARCHIVE_TICKET,
                        ticket_commands::ARCHIVE_ID,
                    ),
                ] {
                    if (command == ticket_commands::ARCHIVE_ID && !archivable)
                        || (command == ticket_commands::REOPEN_ID && !reopenable)
                        || (command == ticket_commands::CANCEL_ID && !cancellable)
                    {
                        continue;
                    }
                    let context = context.clone();
                    actions = actions.child(Button::new(id).label(label).outline().on_click(cx.listener(
                        move |_, _, _, cx| cx.emit(TicketPageEvent::ExecuteCommand(command, context.clone())),
                    )));
                }
                Some(actions)
            }
            _ => None,
        };
        // A phase waiting on workspace setup offers the approval dialog; approving launches it.
        let setup_action = (ticket.setup_approval_due() && self.tab == Tab::Flows && !detail.archived).then(|| {
            let (ticket_id, project) = (ticket.id.clone(), ticket.project_id.clone());
            Button::new("ticket-approve-setup")
                .label(crate::labels::project_view::SETUP_APPROVE_SETUP)
                .primary()
                .on_click(cx.listener(move |page, _, window, cx| {
                    crate::project::workspace_setup::open(
                        window,
                        cx,
                        page.domains.clone(),
                        project.clone(),
                        Some(ticket_id.clone()),
                    );
                }))
        });
        let record_banner = badge.filter(|_| page).map(|badge| {
            let git_only = matches!(record.level, hades::ticket::RecordDisplayLevel::GitOnly);
            let title = if git_only {
                labels::FULL_RECORD_UNAVAILABLE
            } else {
                badge
            };
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().muted)
                .px_3()
                .py_2()
                .child(theme::ticket_heading(title.to_owned()))
                .children(reason)
                .when(git_only, |banner| banner.child(labels::SHOWING_GIT_ONLY))
        });
        let badge = badge.filter(|_| !page).map(|badge| {
            Button::new("ticket-record-level")
                .label(badge)
                .ghost()
                .xsmall()
                .when_some(reason, |button, reason| button.tooltip(reason))
        });
        let title = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_3()
            .child(heading)
            .children(flyover_share)
            .children(badge);
        let project_link = Button::new("ticket-project")
            .label(labels::up_to(&detail.view.project_name))
            .link()
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(TicketPageEvent::OpenProject(project_id.clone()))));
        let mut tabs = frame::tab_group(cx);
        for (index, (tab, id, label, icon)) in [
            (
                Tab::Flows,
                "ticket-tab-changes",
                labels::CHANGES,
                frame::TabIcon::Changes,
            ),
            (
                Tab::Context,
                "ticket-tab-context",
                labels::CONTEXT,
                frame::TabIcon::Context,
            ),
            (
                Tab::Reviews,
                "ticket-tab-reviews",
                crate::labels::reviews::TAB_TITLE,
                frame::TabIcon::Now,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            if !page && tab == Tab::Reviews {
                continue;
            }
            tabs = tabs.child(
                frame::tab_segment(id, label, icon, true, self.tab == tab, index == 0, cx)
                    .on_click(cx.listener(move |page, _, _, cx| page.open_tab(tab, cx))),
            );
        }
        let controls = crate::ticket::commands::gate_controls(detail);
        // Decisions belong to a selected gate, never to a flow that is still working.
        let gate_selected = self
            .selected
            .as_ref()
            .is_some_and(|selection| selection.kind == CanvasSelectionKind::Gate);
        let show_decisions = gate_selected && (controls.approve_enabled || controls.override_enabled);
        let mut decisions = div().flex().items_center().gap_3();
        for (id, label, enabled) in [
            (
                crate::ticket::commands::APPROVE_ID,
                crate::labels::tickets_commands::APPROVE,
                controls.approve_enabled,
            ),
            (
                crate::ticket::commands::DECLINE_ID,
                labels::VOTE_NO,
                controls.decline_enabled,
            ),
            (
                crate::ticket::commands::OVERRIDE_ID,
                crate::labels::tickets_commands::OVERRIDE,
                controls.override_enabled,
            ),
        ] {
            let context = context.clone();
            if show_decisions {
                // Approve is the gate's one filled action; Vote no and Override stay quiet links beside it.
                let approve = id == crate::ticket::commands::APPROVE_ID;
                let button = Button::new(id).label(label).disabled(!enabled);
                let button = if approve { button.primary() } else { button.link() };
                decisions = decisions.child(button.on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(TicketPageEvent::ExecuteCommand(id, context.clone()))),
                ));
            }
        }
        if show_decisions && let Some(reason) = controls.approve_reason {
            decisions = decisions.child(
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(reason),
            );
        }
        let weak = cx.weak_entity();
        let measured = gpui::canvas(
            move |bounds, _, cx| {
                let width = f64::from(f32::from(bounds.size.width));
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |page, cx| {
                        if page.width != width && width > 0.0 {
                            page.width = width;
                            page.sync_canvas(cx);
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .w_full()
        .h_0();
        // A selected flow's details in Flows carry where it runs, from this page's own machine read.
        let selected_phase = self
            .selected
            .as_ref()
            .filter(|selection| self.tab == Tab::Flows && selection.kind == CanvasSelectionKind::Flow)
            .and_then(|selection| {
                detail
                    .view
                    .ticket
                    .entries
                    .iter()
                    .find(|entry| entry.stage_number as usize == selection.stage_number)
            })
            .filter(|entry| matches!(entry.definition, SequenceDefinition::Stage { .. }));
        let retry_phase = (page && self.tab == Tab::Flows && !detail.archived)
            .then(|| {
                if self.selected.is_none() {
                    ticket
                        .entries
                        .iter()
                        .find(|entry| Self::setup_retry_available(ticket, entry))
                } else {
                    selected_phase.filter(|entry| Self::setup_retry_available(ticket, entry))
                }
            })
            .flatten();
        let retry_button = retry_phase.map(|entry| {
            let stage_number = entry.stage_number;
            Button::new("ticket-retry-setup")
                .label(labels::RETRY_SETUP)
                .outline()
                .disabled(self.setup_retry.is_some())
                .on_click(cx.listener(move |page, _, window, cx| page.retry_setup(stage_number, window, cx)))
        });
        let phase_actions = selected_phase.map(|entry| {
            // Move to acts on the current stage, only before it starts, and never on a user workspace.
            let can_move = entry.stage_number == detail.view.ticket.current_stage
                && self.interactive()
                && entry.status == EntryStatus::Upcoming
                && !entry.definition.user_workspace();
            let move_context = context.clone();
            let move_to = Button::new("ticket-flow-move")
                .label(crate::labels::tickets_commands::MOVE_TO)
                .outline()
                .when(!page, |button| button.small())
                .disabled(!can_move)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(TicketPageEvent::ExecuteCommand(
                        crate::ticket::commands::MOVE_TO_ID,
                        move_context.clone(),
                    ));
                }));
            // A flow's own interactive session opens from its details, beside Move to.
            let session = entry.session_id;
            let open_chat = session.map(|id| {
                Button::new("ticket-flow-open-chat")
                    .label(labels::OPEN_CHAT)
                    .outline()
                    .when(!page, |button| button.small())
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(TicketPageEvent::OpenSession(id))))
            });
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(open_chat)
                .child(move_to)
        });
        let phase_actions = match (phase_actions, retry_button) {
            (actions, Some(button)) => Some(actions.unwrap_or_else(div).child(button)),
            (actions, None) => actions,
        };
        let (heading_actions, bottom_phase_actions, bottom_ticket_actions) = if page {
            let actions = render_action_groups(phase_actions, ticket_actions, cx);
            (actions, None, None)
        } else {
            (None, phase_actions, ticket_actions)
        };
        let placement = selected_phase.map(|entry| {
            machine_row::stage_placement(
                self.machine.as_ref(),
                &self.certification,
                detail,
                entry.stage_number,
                bottom_phase_actions.map(IntoElement::into_any_element),
                cx,
            )
        });
        let stage_heading = self.stage_heading(heading_actions, cx);
        let setup_error = selected_phase
            .or(retry_phase)
            .filter(|_| page)
            .and_then(|entry| {
                self.setup_retry_error
                    .as_ref()
                    .filter(|(stage, _)| *stage == entry.stage_number)
                    .map(|(_, error)| error.clone())
                    .or_else(|| Self::setup_retry_available(ticket, entry).then(|| labels::SETUP_FAILED.to_owned()))
            });
        let canvas = if self.capture_unavailable {
            div().child(labels::CAPTURE_UNAVAILABLE)
        } else if self.width <= 0.0 {
            div().child(labels::MEASURING)
        } else {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .children(stage_heading)
                .children(setup_error.map(|error| div().text_color(cx.theme().danger).child(error)))
                .child(self.canvas.clone())
        };
        if self.stage_scroll_initial {
            self.stage_scroll_initial = false;
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let offset = self.stage_scroll.offset().x;
        let max = self.stage_scroll.max_offset().x;
        let can_left = offset < px(0.0);
        let can_right = -offset < max;
        let scroll = self.stage_scroll.clone();
        let stage_strip = strip::render(detail, self.selected.as_ref(), &scroll, cx);
        // Only the flyover's narrow map offers ‹ ›; the page's map scrolls on its own.
        let arrows = self.surface == CanvasSurface::Flyover;
        let stage_map = div()
            .flex()
            .items_center()
            .min_w_0()
            .w_full()
            .when(arrows, |map| {
                map.child(
                    Button::new("ticket-stages-left")
                        .label(labels::SCROLL_LEFT)
                        .ghost()
                        .disabled(!can_left)
                        .on_click(cx.listener(|page, _, _, cx| page.scroll_stages(1.0, cx))),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .on_scroll(cx.listener(|_, _, window, cx| cx.on_next_frame(window, |_, _, cx| cx.notify())))
                    .child(stage_strip)
                    .children(can_left.then(|| {
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px(8.0))
                            .bg(cx.theme().background.opacity(0.65))
                    }))
                    .children(can_right.then(|| {
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .bottom_0()
                            .w(px(8.0))
                            .bg(cx.theme().background.opacity(0.65))
                    })),
            )
            .when(arrows, |map| {
                map.child(
                    Button::new("ticket-stages-right")
                        .label(labels::SCROLL_RIGHT)
                        .ghost()
                        .disabled(!can_right)
                        .on_click(cx.listener(|page, _, _, cx| page.scroll_stages(-1.0, cx))),
                )
            });
        let muted = cx.theme().muted_foreground;
        let plain_session = self.tab == Tab::Flows
            && self
                .selected
                .as_ref()
                .filter(|selection| selection.kind == CanvasSelectionKind::Flow)
                .is_some_and(|selection| {
                    detail.view.ticket.entries.iter().any(|entry| {
                        entry.stage_number as usize == selection.stage_number
                            && matches!(&entry.definition,
                    hades::ticket::SequenceDefinition::Stage { stage } if matches!(&stage.child,
                        hades::ticket::ChildSource::Interactive { config } if config.subject.is_none()))
                    })
                });
        let review = self
            .selected
            .as_ref()
            .filter(|selection| selection.kind == CanvasSelectionKind::Gate)
            .and_then(|selection| {
                detail
                    .view
                    .ticket
                    .entries
                    .iter()
                    .position(|entry| entry.stage_number as usize == selection.stage_number)
            })
            .and_then(|index| {
                detail
                    .view
                    .gates
                    .get(index)
                    .and_then(Option::as_ref)
                    .map(|gate| (index, gate))
            })
            .and_then(|(index, gate)| {
                review::render(
                    gate,
                    detail.view.ticket.entries[index].stage_number,
                    context.clone(),
                    cx,
                )
            });
        let root = if page {
            // One bar: project icon, identity | title left; tabs | Continue in, Share right.
            let actions = div()
                .flex()
                .items_center()
                .gap_2()
                .when(self.interactive(), |actions| actions.child(self.continuation.clone()))
                .children(share)
                .into_any_element();
            let toolbar = frame::toolbar(
                cx,
                identity,
                Some(title.into_any_element()),
                Some(tabs.into_any_element()),
                Some(actions),
            );
            root.child(frame::toolbar_row(toolbar, cx))
                .child(
                    div()
                        .w_full()
                        .pb_3()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(stage_map),
                )
                .children(record_banner)
        } else {
            // Flyover: tabs first (the panel's own actions sit beside them), then the title, then the map.
            let title = div()
                .flex()
                .flex_col()
                .items_start()
                .gap_1()
                .child(title)
                .child(project_link);
            let hint = div()
                .w_full()
                .flex()
                .justify_center()
                .text_size(px(12.0))
                .text_color(muted)
                .child(labels::CLICK_FOR_DETAILS);
            root.child(
                div()
                    .w_full()
                    .pr(px(160.0))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(tabs),
            )
            .child(title)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pb_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(stage_map)
                    .child(hint),
            )
        };
        let root = if let Some(panel) = self.share_panel.clone() {
            root.child(panel)
        } else {
            root
        };
        if self.tab == Tab::Context {
            return root.child(
                div()
                    .id("ticket-context-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(self.context_wall.clone()),
            );
        }
        if self.tab == Tab::Reviews {
            return root.child(
                div()
                    .id("ticket-reviews-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .children(self.reviews.clone()),
            );
        }
        root.child(
            div()
                .id("ticket-canvas-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_4()
                .child(measured)
                .when(plain_session && self.linked_context == Some(true), |content| {
                    content.child(
                        div()
                            .text_color(muted)
                            .child(crate::labels::ticket::CONTEXT_PLAIN_SESSION_LIMITATION),
                    )
                })
                .when(plain_session && self.linked_context.is_none(), |content| {
                    content.child(
                        div()
                            .text_color(muted)
                            .child(crate::labels::workshop::CONTEXT_DELIVERY_UNAVAILABLE),
                    )
                })
                .child(canvas)
                .children(
                    (self.tab == Tab::Flows)
                        .then(|| self.render_tasks(cx))
                        .flatten(),
                )
                .when(page && self.tab == Tab::Flows && self.interactive(), |content| {
                    content.child(self.upcoming.clone())
                })
                .children(placement)
                .children(review)
                .child(decisions)
                .children(setup_action.map(|button| div().flex().child(button)))
                .children(bottom_ticket_actions),
        )
    }
}
