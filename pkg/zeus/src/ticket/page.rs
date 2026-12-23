use std::{rc::Rc, sync::Arc};

use aves::machine::MachineStatus;
use corv::SessionLaunchConfig;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, ScrollHandle, Styled as _, Subscription, Window, div, prelude::*,
    px,
};
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};
use tokio::sync::watch;

use super::context_wall::{ContextEvent, ContextWall};
use super::files_diff::OpenTasks;
use super::tasks::TaskGraph;

use crate::application::shell::services::{attribution_loader, file_loader, reader_settings, stored_room_links};
use crate::components::project_store::ProjectStore;
use crate::components::sonya_bar::SonyaBar;
use crate::components::task_workbooks::TaskWorkbookChoices;
use hades::project::canvas::{CanvasBuiltins, CanvasSelection, CanvasSelectionKind, CanvasSurface};
use hades::project::{EnsureMode, EnsureSonyaScopeSessionInput, SonyaScope, dispatch_ensure_sonya_scope_session};
use hades::tasks::{SetTaskPayloadInput, TaskId, dispatch_set_task_payload};
use hades::ticket::{
    AddTicketTagInput, EntryStatus, LaunchCurrentStageInput, RemoveTicketTagInput, RenameStageInput, RenameTicketInput,
    SequenceDefinition, Ticket, TicketDetail, TicketEntry, TicketError, TicketId, TicketState, dispatch_add_ticket_tag,
    dispatch_launch_current_stage, dispatch_remove_ticket_tag, dispatch_rename_stage, dispatch_rename_ticket,
};
use hades::user::WorkshopRoom;
use hades::workshop::LinkMode;
use hermes::{DiscussBridge, shared};
use {
    super::ContinueIn, super::WorkLocation, super::canvas_host, super::strip, super::ticket_share,
    crate::components::machine_row, crate::components::reviews_rail::ReviewsRail,
};
use {
    crate::application::shell::services::DomainServices,
    crate::application::theme,
    crate::components::Input,
    crate::components::InputEvent,
    crate::components::InputState,
    crate::components::file_viewer::{FileSource, ViewerHost, ViewerInputs},
    crate::labels::tickets_ui as labels,
};
use {
    crate::project::canvas::CanvasEvent, crate::project::canvas::CanvasHost, crate::project::canvas::CanvasView,
    crate::project::canvas::LiveSessionBuilder, crate::project::canvas::OpenSession,
    crate::project::canvas::SessionRouting,
};
use {
    crate::settings::store::AssistantReadingSettings, crate::settings::store::ReaderScope,
    crate::settings::store::Workspace,
};

mod view;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Tab {
    Flows,
    Files,
    Context,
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
    /// A workbook document for the host's file viewer; the full page shows its own.
    OpenFile(FileSource),
}

pub(crate) struct TicketPage {
    ticket_id: TicketId,
    domains: DomainServices,
    bridge: DiscussBridge,
    detail: Option<Arc<TicketDetail>>,
    linked_context: Option<bool>,
    machine: Option<MachineStatus>,
    certification: machine_row::CertificationFacts,
    selected: Option<CanvasSelection>,
    tab: Tab,
    tab_focus: [FocusHandle; 3],
    shown: bool,
    session_host: Rc<LiveSessionBuilder>,
    generation: u64,
    failed: bool,
    canvas: Entity<CanvasView>,
    context_wall: Entity<ContextWall>,
    files: Option<Entity<super::FilesView>>,
    _files_observer: Option<Subscription>,
    open_task_flyover: Option<OpenTasks>,
    /// The selected stage's reviews, made again when another stage is selected.
    reviews: Option<(u32, Entity<ReviewsRail>, Subscription)>,
    /// The full page's file viewer; the flyover hands documents to its host instead.
    viewer: ViewerHost,
    reading: watch::Receiver<AssistantReadingSettings>,
    _context_events: Subscription,
    continuation: Entity<ContinueIn>,
    width: f64,
    capture_unavailable: bool,
    /// The Work body has no blocks, so the page draws no slot for it.
    canvas_empty: bool,
    surface: CanvasSurface,
    docked: bool,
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
    approving: bool,
    setup_retry_error: Option<(u32, String)>,
    _canvas_events: Subscription,
    _session_observer: Subscription,
    tasks: TaskGraph,
    task_generation: u64,
    _ticket_unit: Option<Subscription>,
    tag_input: Option<(Entity<InputState>, Subscription)>,
    tag_error: bool,
    tag_pending: bool,
}

impl EventEmitter<TicketPageEvent> for TicketPage {}

impl TicketPage {
    pub(crate) fn on_open_task_flyover(&mut self, callback: OpenTasks) {
        self.open_task_flyover = Some(callback);
    }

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
            bridge.clone(),
            reading.clone(),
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
            ContextEvent::OpenFile(source) => page.open_file(source.clone(), cx),
        });
        let project_store = ProjectStore::global(cx).map(|store| cx.observe(&store, |_, _, cx| cx.notify()));
        let canvas_events = cx.subscribe(&canvas, |page: &mut Self, _, event, cx| match event {
            CanvasEvent::ExecuteCommand(id, context) => cx.emit(TicketPageEvent::ExecuteCommand(id, context.clone())),
            CanvasEvent::AskSonya => {
                let tab = match page.tab {
                    Tab::Flows => "Flows",
                    Tab::Files => "Files",
                    Tab::Context => "Context",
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
        // The page follows its own ticket's unit of the store, so another ticket's changes never reach it. The
        // unit covers the ticket itself and its tasks; a ticket the store let go of is read once more, which
        // notices that it is gone.
        let ticket_unit = ProjectStore::watch_ticket(&ticket_id, cx, |page: &mut Self, cx| {
            let generation = page.task_generation;
            page.refresh(cx);
            if generation == page.task_generation {
                page.refresh_tasks(cx);
            }
        });
        let mut page = Self {
            open_task_flyover: None,
            ticket_id,
            domains,
            bridge,
            detail: None,
            linked_context: None,
            machine: None,
            certification: machine_row::CertificationFacts::default(),
            selected: None,
            tab: Tab::Flows,
            tab_focus: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
            shown: false,
            session_host: host,
            generation: 0,
            failed: false,
            canvas,
            context_wall,
            files: None,
            _files_observer: None,
            reviews: None,
            viewer: ViewerHost::default(),
            reading,
            _context_events: context_events,
            continuation,
            width,
            capture_unavailable: false,
            canvas_empty: true,
            surface: CanvasSurface::Page,
            docked: false,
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
            approving: false,
            setup_retry_error: None,
            _canvas_events: canvas_events,
            _session_observer: session_observer,
            tasks: TaskGraph::new(),
            task_generation: 0,
            _ticket_unit: ticket_unit,
            tag_input: None,
            tag_error: false,
            tag_pending: false,
        };
        page.refresh(cx);
        page
    }

    fn open_tag_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tag_input.is_some() || self.tag_pending {
            return;
        }
        let input = cx.new(|cx| {
            let input = InputState::new(window, cx);
            input.focus(window, cx);
            input
        });
        let events = cx.subscribe(&input, |page, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let tag = input.read(cx).value().to_string();
                page.change_tag(tag, true, cx);
            }
        });
        self.tag_input = Some((input, events));
        self.tag_error = false;
        cx.notify();
    }

    fn change_tag(&mut self, tag: String, add: bool, cx: &mut Context<Self>) {
        if self.tag_pending || self.detail.as_ref().is_none_or(|detail| detail.archived) {
            return;
        }
        self.tag_pending = true;
        self.tag_error = false;
        let requests = self.domains.requests.clone();
        let ticket_id = self.ticket_id.clone();
        let spawned = self.domains.runtime.spawn(async move {
            if add {
                dispatch_add_ticket_tag(&requests, AddTicketTagInput { ticket_id, tag })
                    .await
                    .map(|_| ())
            } else {
                dispatch_remove_ticket_tag(&requests, RemoveTicketTagInput { ticket_id, tag })
                    .await
                    .map(|_| ())
            }
        });
        cx.spawn(async move |weak, cx| {
            let success = matches!(spawned.await, Ok(Ok(())));
            let _ = weak.update(cx, |page, cx| {
                page.tag_pending = false;
                page.tag_error = !success;
                if success && add {
                    page.tag_input = None;
                }
                if success {
                    page.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn set_flyover(&mut self, cx: &mut Context<Self>) {
        self.surface = CanvasSurface::Flyover;
        if let Some(files) = &self.files {
            files.update(cx, |files, cx| files.set_shown(false, cx));
        }
        self.context_wall
            .update(cx, |wall, cx| wall.set_flyover(cx));
        self.sync_canvas(cx);
    }

    pub(super) fn dock(&mut self, cx: &mut Context<Self>) {
        self.docked = true;
        cx.notify();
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

    /// The stage shown below the strip: the selected point's stage, or the current one.
    fn shown_stage(&self) -> Option<u32> {
        let detail = self.detail.as_ref()?;
        Some(
            self.selected
                .as_ref()
                .and_then(|selected| u32::try_from(selected.stage_number).ok())
                .unwrap_or(detail.view.ticket.current_stage),
        )
    }

    /// The shown stage's heading: its name (renameable on the live page), on the page its place in the ticket,
    /// then the ranked actions, over one rule.
    fn stage_heading(&self, actions: Div, cx: &mut Context<Self>) -> Option<Div> {
        let detail = self.detail.as_ref()?;
        let number = self.shown_stage()?;
        let ticket = &detail.view.ticket;
        let entry = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == number)?;
        let page = self.surface == CanvasSurface::Page;
        let editable = canvas_host::editable_stage_heading(detail, self.selected.as_ref(), self.surface)
            .filter(|(stage, _)| *stage == number);
        let heading = if let (Some((input, _)), Some(_)) = (&self.stage_rename, &editable) {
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
        } else if let Some((stage_number, name)) = editable {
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
        } else {
            theme::ticket_heading(entry.definition.step_name(number)).into_any_element()
        };
        let status = strip::stage_status(detail, number).unwrap_or_default();
        let place = page.then(|| {
            div()
                .text_size(px(13.0))
                .text_color(cx.theme().muted_foreground)
                .child(labels::stage_of(number, ticket.entries.len(), status))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .mb(px(6.0))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .child(heading)
                        .children(place)
                        .child(div().ml_auto().child(actions)),
                )
                .child(div().h(px(1.0)).bg(cx.theme().border))
                .when(self.stage_rename_failed == Some(number), |view| {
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
                Err(_) => Some(labels::START_FAILED.to_owned()),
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
        let ticket_id = self.ticket_id.clone();
        let domains = self.domains.clone();
        let spawned = self.domains.runtime.spawn(async move {
            let detail = domains.store.ticket_detail(&ticket_id).await;
            let linked_context = if let Ok(detail) = &detail {
                stored_room_links(&domains.store, &detail.view.ticket.project_id.0, WorkshopRoom::Context)
                    .await
                    .ok()
                    .map(|links| {
                        links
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
                        page.refresh_tasks(cx);
                        page.failed = true;
                        page.session_host.set_shown(false, cx);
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
            .detail
            .as_ref()
            .is_some_and(|shown| Arc::ptr_eq(shown, &stored))
        {
            self.apply_detail(stored, cx);
            cx.notify();
        }
    }

    fn apply_detail(&mut self, detail: Arc<TicketDetail>, cx: &mut Context<Self>) {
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
            panel.update(cx, |panel, cx| panel.set_detail((*panel_detail).clone(), cx));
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
                    entry.stage_number == shown && matches!(entry.definition, SequenceDefinition::Stage { .. })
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
        let project_id = self
            .detail
            .as_ref()
            .map(|detail| detail.view.ticket.project_id.0.clone());
        let spawned = self.domains.runtime.spawn(async move {
            let tasks = shared::stage_tasks(&ticket_id, stage_number)
                .ask(&store)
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
                    if page.surface == CanvasSurface::Page {
                        page.layout_tasks(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn layout_tasks(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.tasks.request_layout() else {
            return;
        };
        let key = request.key.clone();
        let job = self
            .domains
            .runtime
            .spawn_blocking(move || request.compute());
        cx.spawn(async move |weak, cx| {
            let placement = job
                .await
                .inspect_err(|error| tracing::warn!(%error, "Task graph layout failed"))
                .ok();
            let _ = weak.update(cx, |page, cx| {
                if page.tasks.finish_layout(&key, placement) {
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
                page.tasks.open(true);
                cx.notify();
            });
        });
        let weak = cx.weak_entity();
        let back = Rc::new(move |_: &mut Window, cx: &mut gpui::App| {
            let _ = weak.update(cx, |page, cx| {
                page.tasks.open(false);
                cx.notify();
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
        self.tasks.render(self.surface, select, back, payload, cx)
    }

    /// Moves `step` tabs along, wrapping at either end (Ctrl+Tab, Ctrl+Shift+Tab).
    pub(crate) fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        // The sidebar has no tabs: its one page carries the workbook too.
        if self.surface == CanvasSurface::Flyover {
            return;
        }
        if let Some(tab) =
            crate::components::frame::cycled(&[Tab::Flows, Tab::Files, Tab::Context], Some(&self.tab), step)
        {
            self.open_tab(tab, cx);
            cx.notify();
        }
    }

    fn open_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.stage_rename = None;
        self.tab = tab;
        if tab == Tab::Files && self.surface == CanvasSurface::Page && self.files.is_none() {
            let callback = self.open_task_flyover.clone();
            self.files = Some(cx.new(|cx| {
                let mut files = super::FilesView::new(
                    self.ticket_id.clone(),
                    self.domains.clone(),
                    Some(self.bridge.clone()),
                    cx,
                );
                files.open_tasks = callback;
                files
            }));
            if let Some(files) = &self.files {
                self._files_observer = Some(cx.observe(files, |_, _, cx| cx.notify()));
            }
        }
        if let Some(files) = &self.files {
            files.update(cx, |files, cx| files.set_shown(self.shown && tab == Tab::Files, cx));
        }
        self.reconcile_session_visibility(cx);
        self.sync_canvas(cx);
    }

    fn files_submission(&self) -> Option<Entity<super::FilesView>> {
        (self.tab == Tab::Files)
            .then(|| self.files.clone())
            .flatten()
    }

    pub(crate) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.shown = shown;
        if let Some(files) = &self.files {
            files.update(cx, |files, cx| {
                files.set_shown(
                    shown && self.surface == CanvasSurface::Page && self.tab == Tab::Files,
                    cx,
                )
            });
        }
        self.reconcile_session_visibility(cx);
    }

    fn reconcile_session_visibility(&self, cx: &mut Context<Self>) {
        let shown = self.shown
            && self.surface == CanvasSurface::Page
            && self.tab == Tab::Flows
            && !self.canvas_empty
            && !self.capture_unavailable
            && self.width > 0.0;
        self.session_host.set_shown(shown, cx);
    }

    /// Opens a workbook document: in the full page's own file viewer, or in the host's when the page is a flyover.
    fn open_file(&mut self, source: FileSource, cx: &mut Context<Self>) {
        if self.surface == CanvasSurface::Flyover {
            cx.emit(TicketPageEvent::OpenFile(source));
            return;
        }
        let reading = self.reading.borrow().clone();
        let domains = self.domains.clone();
        let weak = cx.weak_entity();
        let open_task = Rc::new(move |stage, task, cx: &mut App| {
            let _ = weak.update(cx, |page, cx| {
                page.viewer.close();
                page.open_linked_task(stage, task, cx);
            });
        });
        ViewerHost::open(
            self,
            source,
            reading,
            ViewerInputs {
                load: file_loader(domains.clone()),
                attribution: Some(attribution_loader(domains.clone())),
                open_task: Some(open_task),
                settings: reader_settings(&domains, ReaderScope::SidebarViewer),
            },
            cx,
        );
    }

    /// Opens a task reference in the existing stage task detail.
    fn open_linked_task(&mut self, stage: u32, task: TaskId, cx: &mut Context<Self>) {
        self.open_tab(Tab::Flows, cx);
        if self.shown_stage() != Some(stage) {
            self.select(
                Some(CanvasSelection {
                    stage_number: stage as usize,
                    kind: CanvasSelectionKind::Flow,
                }),
                cx,
            );
        }
        self.tasks.open_linked(task);
        cx.notify();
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
        let provider = self
            .domains
            .store
            .user_state()
            .and_then(Result::ok)
            .and_then(|state| state.first_touch.selected_provider.clone());
        let spawned = self.domains.runtime.spawn(async move {
            let provider = provider?;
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
        if let Some(stage_number) = self
            .detail
            .as_ref()
            .map(|detail| detail.view.ticket.current_stage)
        {
            self.open_tab(Tab::Flows, cx);
            self.reconcile_session_visibility(cx);
            self.select(
                Some(CanvasSelection {
                    stage_number: stage_number as usize,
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
        let panel = cx.new(|cx| ticket_share::View::new((*detail).clone(), self.domains.clone(), cx));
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

    fn sync_canvas(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        self.session_host.clear_rendered(cx);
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
        self.canvas_empty = self.canvas.read(cx).native_is_empty();
        self.reconcile_session_visibility(cx);
        cx.notify();
    }
}
