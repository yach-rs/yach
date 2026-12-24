use aves::flow::{FlowDefinition, FlowId, ListFlowsInput, dispatch_list_flows};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div, prelude::*, px, relative,
};
use gpui_kit::component::{
    Disableable as _, Selectable as _,
    button::ButtonVariants as _,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};

use crate::application::shell::services::DomainServices;
use crate::components::frame::cycled;
use crate::components::layout;
use crate::components::{Input, InputEvent, InputState, WindowExt as _};
use aves::auth::MachineIssuerId;
use hades::project::{
    AttachProjectTaskInput, DiscoverProjectRoutineSourcesInput, DiscoveredRoutineSource, ListBuildTargetsInput,
    RoutineSourceDiscovery, RoutineSourceKind, RoutineSourceSelector, dispatch_attach_project_routine,
    dispatch_discover_project_routine_sources, dispatch_list_build_targets,
};
use hades::ticket::TicketId;
use hades::utils::{broadcast_catalog::broadcast_catalog, broadcast_selector::BroadcastSelector};
use hermes::{FLOWS_KEY, Scope};
use {crate::components::Button, crate::labels::project_view as labels};
use {
    crate::project::page::ProjectTab, crate::project::page::ProjectView, crate::project::page::ProjectViewEvent,
    crate::project::page::WORK_CHUNK,
};

/// Work paints its next chunk once the user scrolls within this distance of the bottom.
const WORK_LOAD_MARGIN: f32 = 400.0;

struct RoutineCreated;

#[derive(Clone, PartialEq, Eq)]
struct BroadcastChoice(String);

impl SelectItem for BroadcastChoice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.0.clone().into()
    }
    fn value(&self) -> &String {
        &self.0
    }
}

type BroadcastChoices = SearchableVec<BroadcastChoice>;

struct BroadcastPicker {
    state: Entity<SelectState<BroadcastChoices>>,
    _events: Subscription,
}

struct NewRoutine {
    project_id: String,
    domains: DomainServices,
    flows: Option<Result<Vec<FlowDefinition>, ()>>,
    selected: Option<FlowId>,
    schedule: Entity<InputState>,
    broadcast: bool,
    external: Option<RoutineSourceKind>,
    machines: Option<Result<(MachineIssuerId, Vec<String>), ()>>,
    receiver: Option<String>,
    sources: Option<Result<Vec<DiscoveredRoutineSource>, ()>>,
    source: Option<String>,
    generation: u64,
    senders: Entity<InputState>,
    channels: Entity<InputState>,
    domain: Option<String>,
    variant: Option<String>,
    domain_picker: BroadcastPicker,
    variant_picker: BroadcastPicker,
    busy: bool,
    failed: bool,
}

impl EventEmitter<RoutineCreated> for NewRoutine {}

impl NewRoutine {
    fn new(project_id: String, domains: DomainServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let schedule = cx.new(|cx| InputState::new(window, cx));
        let senders = cx.new(|cx| InputState::new(window, cx).placeholder(labels::NEW_ROUTINE_SENDERS));
        let channels = cx.new(|cx| InputState::new(window, cx).placeholder(labels::NEW_ROUTINE_CHANNELS));
        for input in [&senders, &channels] {
            cx.subscribe(input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        let machine_domains = domains.clone();
        let machine_task = domains.runtime.spawn(async move {
            let status = crate::components::machine_row::stored_machine_status(&machine_domains).await?;
            let local = status.transport_identity;
            let targets = dispatch_list_build_targets(&machine_domains.requests, ListBuildTargetsInput {})
                .await
                .map_err(|_| ())?;
            Ok::<_, ()>((local, targets.machines.into_iter().map(|m| m.machine_id).collect()))
        });
        cx.spawn(async move |weak, cx| {
            let result = machine_task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |view, cx| {
                view.machines = Some(result);
                cx.notify();
            });
        })
        .detach();
        cx.subscribe(&schedule, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let mut domains_list: Vec<_> = broadcast_catalog()
            .iter()
            .map(|domain| domain.key)
            .collect();
        domains_list.sort_unstable();
        let domain_state = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(
                    domains_list
                        .into_iter()
                        .map(|key| BroadcastChoice(key.to_owned()))
                        .collect::<Vec<_>>(),
                ),
                None,
                window,
                cx,
            )
            .searchable(true)
        });
        let domain_events = cx.subscribe_in(
            &domain_state,
            window,
            |view, _, event: &SelectEvent<BroadcastChoices>, window, cx| {
                if let SelectEvent::Confirm(Some(value)) = event {
                    if view.domain.as_ref() != Some(value) {
                        view.domain = Some(value.clone());
                        view.variant = None;
                        view.variant_picker = Self::variant_picker(value, window, cx);
                    }
                    cx.notify();
                }
            },
        );
        let domain_picker = BroadcastPicker {
            state: domain_state,
            _events: domain_events,
        };
        let variant_picker = Self::variant_picker("", window, cx);
        // The flow list is held by the store until a flow definition changes.
        let store = domains.store.clone();
        let flows_project = project_id.clone();
        let task = domains.runtime.spawn(async move {
            store
                .query(Scope::Project, &flows_project, FLOWS_KEY, |requests| async move {
                    dispatch_list_flows(&requests, ListFlowsInput {}).await
                })
                .await
                .map(|output| output.flows.clone())
        });
        cx.spawn(async move |weak, cx| {
            let flows = match task.await {
                Ok(Ok(mut flows)) => {
                    flows.sort_by_cached_key(|flow| flow.name.to_lowercase());
                    Ok(flows)
                }
                Ok(Err(_)) => {
                    tracing::warn!("Could not load routine flows");
                    Err(())
                }
                Err(error) => {
                    tracing::warn!(%error, "Routine flow lookup failed");
                    Err(())
                }
            };
            let _ = weak.update(cx, |view, cx| {
                view.flows = Some(flows);
                cx.notify();
            });
        })
        .detach();
        Self {
            project_id,
            domains,
            flows: None,
            selected: None,
            schedule,
            broadcast: false,
            external: None,
            machines: None,
            receiver: None,
            sources: None,
            source: None,
            generation: 0,
            senders,
            channels,
            domain: None,
            variant: None,
            domain_picker,
            variant_picker,
            busy: false,
            failed: false,
        }
    }

    fn choose_kind(&mut self, kind: Option<RoutineSourceKind>, broadcast: bool, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.external = kind;
        self.broadcast = broadcast;
        self.receiver = None;
        self.source = None;
        self.sources = None;
        cx.notify();
    }

    fn discover(&mut self, receiver: String, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.receiver = Some(receiver.clone());
        self.source = None;
        self.sources = None;
        let Some(kind) = self.external else {
            return;
        };
        let Some(Ok((local, _))) = &self.machines else {
            return;
        };
        let Ok(target) = receiver.parse::<MachineIssuerId>() else {
            self.sources = Some(Err(()));
            return;
        };
        let requester = local.clone();
        let target = if target == requester { None } else { Some(target) };
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_discover_project_routine_sources(
                &requests,
                DiscoverProjectRoutineSourcesInput {
                    requester,
                    kind,
                    target,
                },
            )
            .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation
                    || view.external != Some(kind)
                    || !view
                        .receiver
                        .as_ref()
                        .is_some_and(|id| id.eq_ignore_ascii_case(&receiver))
                {
                    return;
                }
                if matches!(&result, Ok(Ok(output)) if !output.machine.eq_ignore_ascii_case(&receiver)) {
                    return;
                }
                view.sources = Some(match result {
                    Ok(Ok(output)) => match output.discovery {
                        RoutineSourceDiscovery::Available { sources } => Ok(sources),
                        RoutineSourceDiscovery::Unavailable => Err(()),
                    },
                    _ => Err(()),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn external_selector(&self, cx: &Context<Self>) -> Option<RoutineSourceSelector> {
        let receiving_machine = self.receiver.clone()?;
        let id = self.source.clone()?;
        match self.external? {
            RoutineSourceKind::Webhook => Some(RoutineSourceSelector::Webhook {
                receiving_machine,
                source_id: id,
            }),
            RoutineSourceKind::TytoMessage => {
                let senders = self.senders.read(cx).value();
                let senders: Vec<_> = senders
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                if senders.is_empty() {
                    return None;
                }
                let channels = self.channels.read(cx).value();
                let channels = if channels.trim().is_empty() {
                    None
                } else {
                    let values: Vec<_> = channels
                        .split(',')
                        .map(str::trim)
                        .map(str::to_owned)
                        .collect();
                    if values.iter().any(String::is_empty) {
                        return None;
                    }
                    Some(values)
                };
                Some(RoutineSourceSelector::TytoMessage {
                    receiving_machine,
                    connection_id: id,
                    allowed_senders: senders,
                    channels,
                })
            }
        }
    }

    fn variant_picker(domain: &str, window: &mut Window, cx: &mut Context<Self>) -> BroadcastPicker {
        let mut variants: Vec<_> = broadcast_catalog()
            .iter()
            .find(|entry| entry.key == domain)
            .into_iter()
            .flat_map(|entry| entry.variants.iter().copied())
            .collect();
        variants.sort_unstable();
        let state = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(
                    variants
                        .into_iter()
                        .map(|key| BroadcastChoice(key.to_owned()))
                        .collect::<Vec<_>>(),
                ),
                None,
                window,
                cx,
            )
            .searchable(true)
        });
        let events = cx.subscribe(&state, |view, _, event: &SelectEvent<BroadcastChoices>, cx| {
            if let SelectEvent::Confirm(Some(value)) = event {
                view.variant = Some(value.clone());
                cx.notify();
            }
        });
        BroadcastPicker { state, _events: events }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(definition) = self
            .flows
            .as_ref()
            .and_then(|flows| flows.as_ref().ok())
            .and_then(|flows| {
                flows
                    .iter()
                    .find(|flow| self.selected == Some(flow.flow_id))
            })
            .cloned()
        else {
            return;
        };
        let source = if self.external.is_some() {
            let Some(source) = self.external_selector(cx) else {
                return;
            };
            Some(source)
        } else {
            None
        };
        let (schedule, event_selector) = if source.is_some() {
            (String::new(), None)
        } else if self.broadcast {
            let (Some(domain), Some(variant)) = (&self.domain, &self.variant) else {
                return;
            };
            (
                String::new(),
                Some(BroadcastSelector {
                    domain: domain.clone(),
                    variant: variant.clone(),
                }),
            )
        } else {
            let schedule = self.schedule.read(cx).value().trim().to_owned();
            if schedule.is_empty() {
                return;
            }
            (schedule, None)
        };
        self.busy = true;
        self.failed = false;
        let input = AttachProjectTaskInput {
            project_id: self.project_id.clone(),
            name: definition.name.clone(),
            schedule,
            event_selector,
            source,
            definition,
        };
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_attach_project_routine(&requests, input).await });
        cx.spawn(async move |weak, cx| {
            let created = match task.await {
                Ok(Ok(_)) => true,
                Ok(Err(error)) => {
                    tracing::warn!(%error, "Could not create routine");
                    false
                }
                Err(error) => {
                    tracing::warn!(%error, "Routine creation failed");
                    false
                }
            };
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                view.failed = !created;
                if created {
                    cx.emit(RoutineCreated);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn external_choices(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut form = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::NEW_ROUTINE_RECEIVER);
        match &self.machines {
            None => form = form.child(labels::NEW_ROUTINE_SOURCES_LOADING),
            Some(Err(())) => form = form.child(labels::NEW_ROUTINE_SOURCES_UNAVAILABLE),
            Some(Ok((local, machines))) => {
                let local_id = local.to_string();
                let mut choices = vec![(local_id.clone(), labels::NEW_ROUTINE_THIS_MACHINE.to_owned())];
                choices.extend(
                    machines
                        .iter()
                        .filter(|id| !id.eq_ignore_ascii_case(&local_id))
                        .map(|id| (id.clone(), self.domains.machine_name(id))),
                );
                for (index, (id, name)) in choices.into_iter().enumerate() {
                    let selected = self
                        .receiver
                        .as_ref()
                        .is_some_and(|current| current.eq_ignore_ascii_case(&id));
                    form = form.child(
                        Button::new(("routine-receiver", index))
                            .label(name.clone())
                            .accessibility_label(name)
                            .outline()
                            .selected(selected)
                            .disabled(self.busy)
                            .on_click(cx.listener(move |view, _, _, cx| view.discover(id.clone(), cx))),
                    );
                }
            }
        }
        if self.receiver.is_some() {
            form = form.child(labels::NEW_ROUTINE_SOURCE);
            match &self.sources {
                None => form = form.child(labels::NEW_ROUTINE_SOURCES_LOADING),
                Some(Err(())) => form = form.child(labels::NEW_ROUTINE_SOURCES_UNAVAILABLE),
                Some(Ok(sources)) if sources.is_empty() => form = form.child(labels::NEW_ROUTINE_SOURCES_EMPTY),
                Some(Ok(sources)) => {
                    for (index, source) in sources.iter().enumerate() {
                        let (id, name, available) = match source {
                            DiscoveredRoutineSource::Webhook {
                                id,
                                display_name,
                                available,
                                ..
                            } if self.external == Some(RoutineSourceKind::Webhook) => (id, display_name, *available),
                            DiscoveredRoutineSource::Connection {
                                id,
                                display_name,
                                available,
                                ..
                            } if self.external == Some(RoutineSourceKind::TytoMessage) => {
                                (id, display_name, *available)
                            }
                            _ => continue,
                        };
                        let id = id.clone();
                        let name = labels::routine_source_name(name, &id);
                        let title = if available {
                            name
                        } else {
                            labels::routine_source_unavailable(&name)
                        };
                        form = form.child(
                            Button::new(("routine-source", index))
                                .label(title.clone())
                                .accessibility_label(title)
                                .outline()
                                .selected(self.source.as_ref() == Some(&id))
                                .disabled(self.busy || !available)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.source = Some(id.clone());
                                    cx.notify();
                                })),
                        );
                    }
                }
            }
            if self.external == Some(RoutineSourceKind::TytoMessage) {
                form = form
                    .child(labels::NEW_ROUTINE_SENDERS)
                    .child(
                        Input::new(&self.senders)
                            .aria_label(labels::NEW_ROUTINE_SENDERS)
                            .disabled(self.busy),
                    )
                    .child(labels::NEW_ROUTINE_CHANNELS)
                    .child(
                        Input::new(&self.channels)
                            .aria_label(labels::NEW_ROUTINE_CHANNELS)
                            .disabled(self.busy),
                    );
            }
        }
        form.into_any_element()
    }

    fn flow_choices(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.flows {
            None => layout::loading_line(labels::NEW_ROUTINE_LOADING, cx).into_any_element(),
            Some(Err(())) => div()
                .child(labels::NEW_ROUTINE_FLOW_FAILED)
                .into_any_element(),
            Some(Ok(flows)) if flows.is_empty() => div().child(labels::NEW_ROUTINE_NO_FLOWS).into_any_element(),
            Some(Ok(flows)) => div()
                .id("routine-flow-list")
                .max_h(px(220.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(flows.iter().enumerate().map(|(index, flow)| {
                    let id = flow.flow_id;
                    Button::new(("routine-flow", index))
                        .label(flow.name.clone())
                        .ghost()
                        .selected(self.selected == Some(id))
                        .disabled(self.busy)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.selected = Some(id);
                            cx.notify();
                        }))
                }))
                .into_any_element(),
        }
    }
}

impl Render for NewRoutine {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let trigger_incomplete = if self.external.is_some() {
            self.external_selector(cx).is_none()
        } else if self.broadcast {
            self.domain.is_none() || self.variant.is_none()
        } else {
            self.schedule.read(cx).value().trim().is_empty()
        };
        let disabled = self.busy || self.selected.is_none() || trigger_incomplete;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(labels::NEW_ROUTINE_FLOW)
            .child(self.flow_choices(cx))
            .child(labels::NEW_ROUTINE_TRIGGER)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("routine-schedule")
                            .label(labels::NEW_ROUTINE_SCHEDULE_CHOICE)
                            .outline()
                            .selected(!self.broadcast && self.external.is_none())
                            .disabled(self.busy)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.choose_kind(None, false, cx);
                            })),
                    )
                    .child(
                        Button::new("routine-broadcast")
                            .label(labels::NEW_ROUTINE_BROADCAST)
                            .outline()
                            .selected(self.broadcast && self.external.is_none())
                            .disabled(self.busy)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.choose_kind(None, true, cx);
                            })),
                    )
                    .child(
                        Button::new("routine-webhook")
                            .label(labels::NEW_ROUTINE_WEBHOOK)
                            .accessibility_label(labels::NEW_ROUTINE_WEBHOOK)
                            .outline()
                            .selected(self.external == Some(RoutineSourceKind::Webhook))
                            .disabled(self.busy)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.choose_kind(Some(RoutineSourceKind::Webhook), false, cx)
                            })),
                    )
                    .child(
                        Button::new("routine-message")
                            .label(labels::NEW_ROUTINE_MESSAGE)
                            .accessibility_label(labels::NEW_ROUTINE_MESSAGE)
                            .outline()
                            .selected(self.external == Some(RoutineSourceKind::TytoMessage))
                            .disabled(self.busy)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.choose_kind(Some(RoutineSourceKind::TytoMessage), false, cx)
                            })),
                    ),
            )
            .when(!self.broadcast && self.external.is_none(), |form| {
                form.child(labels::NEW_ROUTINE_SCHEDULE)
                    .child(Input::new(&self.schedule).disabled(self.busy))
            })
            .when(self.broadcast, |form| {
                form.child(labels::NEW_ROUTINE_DOMAIN)
                    .child(
                        Select::new(&self.domain_picker.state)
                            .placeholder(labels::NEW_ROUTINE_DOMAIN)
                            .disabled(self.busy),
                    )
                    .child(labels::NEW_ROUTINE_VARIANT)
                    .child(
                        Select::new(&self.variant_picker.state)
                            .placeholder(labels::NEW_ROUTINE_VARIANT)
                            .disabled(self.busy || self.domain.is_none()),
                    )
            })
            .when(self.external.is_some(), |form| form.child(self.external_choices(cx)))
            .when(self.failed, |form| form.child(labels::NEW_ROUTINE_FAILED))
            .child(
                Button::new("routine-create")
                    .label(labels::NEW_ROUTINE_CREATE)
                    .primary()
                    .disabled(disabled)
                    .on_click(cx.listener(|view, _, _, cx| view.create(cx))),
            )
    }
}

impl ProjectView {
    /// The ticket rows the Work tab shows, in their order.
    fn shown_ticket_ids(&self) -> Vec<TicketId> {
        let Some(rows) = &self.rows else {
            return Vec::new();
        };
        self.order
            .iter()
            .filter(|id| {
                rows.iter()
                    .any(|row| row.view.ticket.id == **id && self.filter.matches_ticket(&row.view))
            })
            .cloned()
            .collect()
    }

    /// Moves the keyboard selection `step` rows along the Work tab's tickets.
    pub(crate) fn move_ticket_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.current_tab() != ProjectTab::Changes {
            return;
        }
        self.selected_ticket = cycled(&self.shown_ticket_ids(), self.selected_ticket.as_ref(), step);
        cx.notify();
    }

    /// Opens the selected ticket's page, or its flyover when `flyover` is set.
    pub(crate) fn open_selected_ticket(&mut self, flyover: bool, cx: &mut Context<Self>) {
        if self.current_tab() != ProjectTab::Changes {
            return;
        }
        let Some(id) = self
            .selected_ticket
            .clone()
            .filter(|id| self.shown_ticket_ids().contains(id))
        else {
            return;
        };
        cx.emit(if flyover {
            ProjectViewEvent::OpenTicket(id)
        } else {
            ProjectViewEvent::OpenTicketPage(id)
        });
    }

    pub(super) fn open_new_routine(&self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let body = cx.new(|cx| NewRoutine::new(self.project_id.0.clone(), self.domains.clone(), window, cx));
        cx.subscribe_in(&body, window, |view, _, _: &RoutineCreated, window, cx| {
            window.close_dialog(cx);
            view.refresh(cx);
        })
        .detach();
        let weak = body.downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title(labels::NEW_ROUTINE)
                .width(px(520.0))
                .centered()
                .overlay_closable(false)
                .on_cancel(move |_, _, cx| weak.read_with(cx, |body, _| !body.busy).unwrap_or(true))
                .child(body.clone())
        });
    }

    pub(super) fn selected_body(&self, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let scroll = |id: &'static str| {
            div()
                .id(id)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(28.0))
        };
        match self.tab {
            // Tickets stay at the top, routines dock at the bottom above the status bar, and only the change
            // map between them scrolls, painting a chunk of commits at a time as the user nears its end.
            ProjectTab::Changes => {
                let map = div()
                    .id("project-change-map-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.work_scroll)
                    .on_scroll(cx.listener(|view, _, _, cx| {
                        let offset = -view.work_scroll.offset().y;
                        let max = view.work_scroll.max_offset().y;
                        if offset + px(WORK_LOAD_MARGIN) >= max {
                            view.work_limit += WORK_CHUNK;
                            cx.notify();
                        }
                    }))
                    .child(self.change_map(self.work_limit, cx));
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(28.0))
                    // A long ticket list scrolls within its own half rather than pushing the map away.
                    .child(
                        div()
                            .id("project-tickets-scroll")
                            .flex_none()
                            .max_h(relative(0.5))
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .child(map)
                    .child(self.routines_body(cx))
                    .into_any_element()
            }
            ProjectTab::Files => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(self.files.clone())
                .into_any_element(),
            ProjectTab::Context => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(self.context.clone())
                .into_any_element(),
            ProjectTab::Now => {
                let mut panel = scroll("project-canvas-scroll").child(self.canvases[0].clone());
                if let Some(rows) = &self.rows
                    && rows.len() == 1
                    && rows[0].location.is_some()
                    && let Some(control) = self.controls.get(&rows[0].view.ticket.id)
                {
                    panel = panel.child(control.clone());
                }
                panel.into_any_element()
            }
            ProjectTab::Manage => {
                // Manage is a focused chat: its project actions sit in the chat's own info bar.
                let panel =
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .when(self.manage_chat.is_none(), |panel| {
                            panel.child(div().flex().flex_wrap().gap_2().children(
                                self.manage_actions(cx).into_iter().map(|action| {
                                    Button::new(action.id)
                                        .outline()
                                        .label(action.label)
                                        .on_click(move |_, window, cx| (action.on_click)(window, cx))
                                }),
                            ))
                        });
                let panel = if let Some(chat) = &self.manage_chat {
                    panel.child(div().flex_1().min_h_0().child(chat.clone()))
                } else if self.manage_loading {
                    panel.child(layout::loading_line(labels::MANAGE_LOADING, cx))
                } else if self.user_failed {
                    panel.child(labels::USER_LOAD_FAILED)
                } else if self.user.is_none() {
                    panel.child(layout::loading_line(labels::MANAGE_LOADING, cx))
                } else if self.manage_failed {
                    panel.child(
                        div()
                            .id("project-manage-recovery")
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_3()
                                    .child(labels::MANAGE_FAILED)
                                    .child(
                                        Button::new("retry-project-sonya")
                                            .label(labels::MANAGE_RETRY)
                                            .ghost()
                                            .on_click(cx.listener(|view, _, _, cx| {
                                                if let Some(provider) = view.manage_provider.clone() {
                                                    view.bind_manage_provider(provider, cx);
                                                }
                                            })),
                                    ),
                            ),
                    )
                } else {
                    panel.child(labels::MANAGE_PROVIDER_REQUIRED)
                };
                panel.into_any_element()
            }
        }
    }
}
