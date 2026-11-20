use std::path::PathBuf;
use std::rc::Rc;

use aves::machine::MachineStatus;
use corv::SessionLaunchConfig;
use gpui::{
    Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    Styled as _, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, button::ButtonVariants as _};
use tokio::sync::watch;

use super::sonya_bar::SonyaBar;
use super::{ContinueIn, WorkLocation, canvas_host, frame, machine_row, review, strip, ticket_share};
use crate::application_runtime::{AssistantReadingSettings, Workspace};
use crate::application_ui::{
    commands::ticket as ticket_commands,
    components::Button,
    labels::{project_view::ticket_share as share_labels, tickets_ui as labels},
    shell::services::DomainServices,
    theme,
};
use crate::bridges::DiscussBridge;
use crate::canvas_ui::{CanvasEvent, CanvasHost, CanvasView, LiveSessionBuilder, OpenSession};
use crate::enclave::RootStatus;
use crate::project::canvas::{CanvasBuiltins, CanvasSelection, CanvasSelectionKind, CanvasSurface};
use crate::project::{EnsureMode, EnsureSonyaScopeSessionInput, SonyaScope, dispatch_ensure_sonya_scope_session};
use crate::ticket::{GetTicketDetailInput, Ticket, TicketDetail, TicketError, TicketId, dispatch_get_ticket_detail};
use crate::user::{GetUserStateInput, dispatch_get_user_state};
use crate::workshop::{LinkMode, ListWorkshopLinksInput, dispatch_list_workshop_links};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Tab {
    Flows,
    River,
    Context,
    Terrain,
}

pub(crate) enum TicketPageEvent {
    Dashboard,
    Commands,
    ExecuteCommand(&'static str, crate::application_ui::commands::CommandContext),
    OpenSession(corv::DiscussSessionId),
    OpenProject(crate::ticket::ProjectId),
    OpenWorkshop { room: Option<crate::user::WorkshopRoom> },
}

pub(crate) struct TicketPage {
    ticket_id: TicketId,
    domains: DomainServices,
    detail: Option<TicketDetail>,
    linked_context: Option<bool>,
    machine: Option<MachineStatus>,
    root: Option<RootStatus>,
    certification: machine_row::CertificationFacts,
    selected: Option<CanvasSelection>,
    tab: Tab,
    generation: u64,
    failed: bool,
    canvas: Entity<CanvasView>,
    continuation: Entity<ContinueIn>,
    width: f64,
    capture_unavailable: bool,
    surface: CanvasSurface,
    stage_scroll: ScrollHandle,
    stage_scroll_initial: bool,
    sonya_bar: Entity<SonyaBar>,
    share_panel: Option<Entity<ticket_share::View>>,
    _share_events: Option<Subscription>,
    config_dir: Option<PathBuf>,
    sonya_generation: u64,
    workshop_visible: bool,
    _canvas_events: Subscription,
    _session_observer: Subscription,
    _watch: Task<()>,
}

impl EventEmitter<TicketPageEvent> for TicketPage {}

impl TicketPage {
    pub(super) fn ticket(&self) -> Option<Ticket> {
        self.detail
            .as_ref()
            .map(|detail| detail.view.ticket.clone())
    }

    pub(crate) fn new(
        ticket_id: TicketId,
        domains: DomainServices,
        bridge: DiscussBridge,
        reading: watch::Receiver<AssistantReadingSettings>,
        config_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let weak = cx.weak_entity();
        let open: OpenSession = Rc::new(move |id, _, cx| {
            let _ = weak.update(cx, |_, cx| cx.emit(TicketPageEvent::OpenSession(id)));
        });
        let sonya_bar = cx.new(|cx| SonyaBar::new(bridge.clone(), domains.runtime.clone(), window, cx));
        let host = Rc::new(LiveSessionBuilder::new(
            ticket_id.clone(),
            domains.clone(),
            bridge,
            reading,
            open,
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
                crate::application_ui::commands::CommandContext::None,
                capability,
            )
        });
        let continuation = cx.new(|cx| ContinueIn::new(domains.clone(), window, cx));
        let canvas_events = cx.subscribe(&canvas, |page: &mut Self, _, event, cx| match event {
            CanvasEvent::ExecuteCommand(id, context) => cx.emit(TicketPageEvent::ExecuteCommand(id, context.clone())),
            CanvasEvent::AskSonya => {
                let tab = match page.tab {
                    Tab::Flows => "Flows",
                    Tab::River => "River",
                    Tab::Context => "Context",
                    Tab::Terrain => "Terrain",
                };
                let surface = if page.surface == CanvasSurface::Flyover {
                    "ticket flyover"
                } else {
                    "ticket page"
                };
                let text = crate::application_ui::labels::canvas::request_layout(tab, surface);
                page.sonya_bar.update(cx, |bar, cx| bar.ask(text, cx));
            }
        });
        let mut updates = domains.generation();
        let watch = cx.spawn(async move |weak, cx| {
            while updates.changed().await.is_ok() {
                if weak
                    .update(cx, |page: &mut Self, cx| page.refresh(cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut page = Self {
            ticket_id,
            domains,
            detail: None,
            linked_context: None,
            machine: None,
            root: None,
            certification: machine_row::CertificationFacts::default(),
            selected: None,
            tab: Tab::Flows,
            generation: 0,
            failed: false,
            canvas,
            continuation,
            width,
            capture_unavailable: false,
            surface: CanvasSurface::Page,
            stage_scroll: ScrollHandle::new(),
            stage_scroll_initial: false,
            sonya_bar,
            share_panel: None,
            _share_events: None,
            config_dir,
            sonya_generation: 0,
            workshop_visible: false,
            _canvas_events: canvas_events,
            _session_observer: session_observer,
            _watch: watch,
        };
        page.refresh(cx);
        page
    }

    pub(super) fn set_flyover(&mut self, cx: &mut Context<Self>) {
        self.surface = CanvasSurface::Flyover;
        self.sync_canvas(cx);
    }

    pub(crate) fn set_workshop_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.workshop_visible = visible;
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let ticket_id = self.ticket_id.clone();
        let domains = self.domains.clone();
        let task = self.domains.runtime.spawn(async move {
            let detail = dispatch_get_ticket_detail(&requests, GetTicketDetailInput { ticket_id }).await;
            let linked_context = if let Ok(output) = &detail {
                dispatch_list_workshop_links(
                    &requests,
                    ListWorkshopLinksInput {
                        project_id: Some(output.detail.view.ticket.project_id.0.clone()),
                        room: Some(crate::user::WorkshopRoom::Context),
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
            let (machine, root) = machine_row::read_machine_facts(&domains).await;
            let certification = machine_row::read_certification(&domains).await;
            (detail, machine, root, certification, linked_context)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                if generation != page.generation {
                    return;
                }
                match result {
                    Ok((Ok(output), machine, root, certification, linked_context)) => {
                        page.linked_context = linked_context;
                        page.machine = machine;
                        page.root = root;
                        page.certification = certification;
                        let detail = output.detail;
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
                                    gate.flow_completed
                                        && matches!(gate.state, Some(crate::gate::GateEvaluation::WaitingForApproval))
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
                        page.detail = Some(detail);
                        page.failed = false;
                        if let Some(panel) = &page.share_panel {
                            panel.update(cx, |panel, cx| panel.set_detail(panel_detail, cx));
                        }
                        page.sync_canvas(cx);
                        page.bind_sonya(cx);
                    }
                    Ok((Err(TicketError::NotFound), ..)) => cx.emit(TicketPageEvent::Dashboard),
                    _ => {
                        page.machine = None;
                        page.root = None;
                        page.certification = machine_row::CertificationFacts::default();
                        page.detail = None;
                        page.failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn bind_sonya(&mut self, cx: &mut Context<Self>) {
        self.sonya_generation = self.sonya_generation.wrapping_add(1);
        let generation = self.sonya_generation;
        self.sonya_bar.update(cx, |bar, cx| bar.bind(None, cx));
        if self.config_dir.is_none() {
            return;
        }
        let requests = self.domains.requests.clone();
        let ticket_id = self.ticket_id.clone();
        let task = self.domains.runtime.spawn(async move {
            let user = dispatch_get_user_state(&requests, GetUserStateInput {})
                .await
                .ok()?;
            let provider = user.state.first_touch.selected_provider?;
            dispatch_ensure_sonya_scope_session(
                &requests,
                EnsureSonyaScopeSessionInput {
                    scope: SonyaScope::Ticket { ticket_id },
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
            let result = task.await.ok().flatten();
            let _ = weak.update(cx, |page, cx| {
                if page.sonya_generation == generation {
                    page.sonya_bar.update(cx, |bar, cx| bar.bind(result, cx));
                }
            });
        })
        .detach();
    }

    pub(super) fn select(&mut self, selected: Option<CanvasSelection>, cx: &mut Context<Self>) {
        self.selected = selected;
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
        let script = canvas_host::script(detail, self.selected.as_ref(), self.tab, self.surface);
        self.capture_unavailable = script.is_err();
        let builtins = detail.canvas_builtins(self.surface, self.width, self.selected.clone());
        let context = crate::application_ui::commands::CommandContext::Ticket {
            ticket_id: detail.view.ticket.id.clone(),
            project_id: detail.view.ticket.project_id.clone(),
            gate_controls: Some(crate::application_ui::commands::ticket::gate_controls(detail)),
        };
        self.canvas.update(cx, |canvas, cx| {
            canvas.update(script.ok().flatten(), builtins, Workspace::Ticket, context, cx)
        });
        cx.notify();
    }
}

impl Render for TicketPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div().size_full().flex().flex_col().gap_4();
        if self.surface == CanvasSurface::Page {
            root = root.gap(px(28.0));
            let toolbar = frame::toolbar(
                cx,
                self.detail
                    .as_ref()
                    .map(|detail| detail.view.project_name.clone()),
                self.detail
                    .as_ref()
                    .map(|detail| detail.view.ticket.title.clone()),
                self.workshop_visible,
            );
            root = root.child(frame::toolbar_row(toolbar, cx));
        }
        let sonya = frame::sonya_bar(self.sonya_bar.clone(), cx).into_any_element();
        if self.failed {
            return root.child(labels::LOAD_FAILED).child(sonya);
        }
        let Some(detail) = &self.detail else {
            return root.child(labels::LOADING).child(sonya);
        };
        let context = crate::application_ui::commands::CommandContext::Ticket {
            ticket_id: detail.view.ticket.id.clone(),
            project_id: detail.view.ticket.project_id.clone(),
            gate_controls: Some(crate::application_ui::commands::ticket::gate_controls(detail)),
        };
        let share_context = context.clone();
        let project_id = detail.view.ticket.project_id.clone();
        // The same source as the dashboard row's Open chat: the current entry's recorded session.
        let session = detail
            .view
            .ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == detail.view.ticket.current_stage)
            .and_then(|entry| entry.session_id);
        let record = &detail.view.record;
        let badge = match record.level {
            crate::ticket::RecordDisplayLevel::Full => None,
            crate::ticket::RecordDisplayLevel::Raw => Some(labels::OLDER_RECORD),
            crate::ticket::RecordDisplayLevel::GitOnly => Some(labels::GIT_ONLY),
        };
        let reason = record.reason.clone();
        let title = div()
            .flex()
            .items_center()
            .gap_3()
            .child(theme::page_heading(detail.view.ticket.title.clone()))
            .child(
                Button::new("ticket-share-open")
                    .label(share_labels::OPEN)
                    .outline()
                    .small()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(TicketPageEvent::ExecuteCommand(
                            ticket_commands::SHARE_ID,
                            share_context.clone(),
                        ));
                    })),
            )
            .child(
                Button::new("ticket-open-chat")
                    .label(labels::OPEN_CHAT)
                    .outline()
                    .small()
                    .disabled(session.is_none())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(id) = session {
                            cx.emit(TicketPageEvent::OpenSession(id));
                        }
                    })),
            )
            // A record below the full display level is a quiet note on the title; its reason shows on hover.
            .children(badge.map(|badge| {
                Button::new("ticket-record-level")
                    .label(badge)
                    .ghost()
                    .xsmall()
                    .when_some(reason, |button, reason| button.tooltip(reason))
            }));
        let project_link = Button::new("ticket-project")
            .label(labels::up_to(&detail.view.project_name))
            .link()
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(TicketPageEvent::OpenProject(project_id.clone()))));
        let mut tabs = div().flex().items_stretch().gap_3();
        for (tab, id, label, icon) in [
            (Tab::Flows, "ticket-tab-flows", labels::FLOWS, frame::TabIcon::Flows),
            (Tab::River, "ticket-tab-river", labels::RIVER, frame::TabIcon::River),
            (
                Tab::Context,
                "ticket-tab-context",
                labels::CONTEXT,
                frame::TabIcon::Context,
            ),
            (
                Tab::Terrain,
                "ticket-tab-terrain",
                labels::TERRAIN,
                frame::TabIcon::Terrain,
            ),
        ] {
            let item = div()
                .flex()
                .items_center()
                .gap_1()
                .pb_2()
                .when(self.tab == tab, |item| {
                    item.border_b_2().border_color(cx.theme().primary)
                })
                .child(frame::tab_icon(icon, true, cx))
                .child(
                    Button::new(id)
                        .label(label)
                        .ghost()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.tab = tab;
                            page.sync_canvas(cx);
                        })),
                );
            tabs = tabs.child(item);
        }
        let controls = crate::application_ui::commands::ticket::gate_controls(detail);
        // Decisions belong to a selected gate, never to a flow that is still working.
        let gate_selected = self
            .selected
            .as_ref()
            .is_some_and(|selection| selection.kind == CanvasSelectionKind::Gate);
        let show_decisions = gate_selected && (controls.approve_enabled || controls.override_enabled);
        let mut decisions = div().flex().items_center().gap_3();
        for (id, label, enabled) in [
            (
                crate::application_ui::commands::ticket::APPROVE_ID,
                crate::application_ui::labels::tickets_commands::APPROVE,
                controls.approve_enabled,
            ),
            (
                crate::application_ui::commands::ticket::DECLINE_ID,
                labels::VOTE_NO,
                controls.decline_enabled,
            ),
            (
                crate::application_ui::commands::ticket::OVERRIDE_ID,
                crate::application_ui::labels::tickets_commands::OVERRIDE,
                controls.override_enabled,
            ),
        ] {
            let context = context.clone();
            if show_decisions {
                // Approve is the gate's one filled action; Vote no and Override stay quiet links beside it.
                let approve = id == crate::application_ui::commands::ticket::APPROVE_ID;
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
        // Terrain is native: shared machine rows from this page's own machine read, never placeholder machines.
        let canvas = if self.tab == Tab::Terrain {
            let can_move = detail.view.ticket.entries.iter().any(|entry| {
                entry.stage_number == detail.view.ticket.current_stage
                    && entry.status == crate::ticket::EntryStatus::Upcoming
                    && matches!(entry.definition, crate::ticket::SequenceDefinition::Stage { .. })
            });
            let move_context = context.clone();
            machine_row::ticket_terrain(
                self.machine.as_ref(),
                self.root.as_ref(),
                &self.certification,
                detail,
                cx,
            )
            .child(
                Button::new("ticket-terrain-move")
                    .label(crate::application_ui::labels::tickets_commands::MOVE_TO)
                    .disabled(!can_move)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(TicketPageEvent::ExecuteCommand(
                            crate::application_ui::commands::ticket::MOVE_TO_ID,
                            move_context.clone(),
                        ));
                    })),
            )
        } else if self.capture_unavailable {
            div().child(labels::CAPTURE_UNAVAILABLE)
        } else if self.width <= 0.0 {
            div().child(labels::MEASURING)
        } else {
            div().child(self.canvas.clone())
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
                    crate::ticket::SequenceDefinition::Stage { stage } if matches!(&stage.child,
                        crate::ticket::ChildSource::Interactive { config } if config.subject.is_none()))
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
        let title = div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(title)
            .child(project_link);
        let root = if self.surface == CanvasSurface::Page {
            // Title and project link left; tabs and the ticket's Continue in on the right of the same ruled row.
            let trailing = div()
                .flex()
                .items_center()
                .gap_6()
                .child(tabs)
                .child(div().h_6().border_l_1().border_color(cx.theme().border))
                .child(self.continuation.clone());
            root.child(frame::title_tabs(title, trailing, cx)).child(
                div()
                    .w_full()
                    .pb_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(stage_map),
            )
        } else {
            // Flyover: tabs first (the panel's own actions sit beside them), then the title, then the map.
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
                            .child(crate::application_ui::labels::ticket::CONTEXT_PLAIN_SESSION_LIMITATION),
                    )
                })
                .when(plain_session && self.linked_context.is_none(), |content| {
                    content.child(
                        div()
                            .text_color(muted)
                            .child(crate::application_ui::labels::workshop::CONTEXT_DELIVERY_UNAVAILABLE),
                    )
                })
                .child(canvas)
                .children(review)
                .child(decisions),
        )
        .child(sonya)
    }
}
