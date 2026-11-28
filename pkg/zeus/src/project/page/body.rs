use std::rc::Rc;

use aves::flow::{FlowDefinition, FlowId, ListFlowsInput, dispatch_list_flows};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, prelude::*, px, relative,
};
use gpui_kit::component::{Disableable as _, Selectable as _, button::ButtonVariants as _};

use crate::application::shell::services::DomainServices;
use crate::components::frame::cycled;
use crate::components::layout;
use crate::components::library::LibrarySwitch;
use crate::components::{Input, InputEvent, InputState, WindowExt as _};
use hades::project::{AttachProjectTaskInput, dispatch_attach_project_routine};
use hades::ticket::TicketId;
use hermes::{FLOWS_KEY, Scope};
use {crate::components::Button, crate::labels::project_view as labels};
use {
    crate::components::machine_row, crate::project::page::ProjectTab, crate::project::page::ProjectView,
    crate::project::page::ProjectViewEvent, crate::project::page::WORK_CHUNK,
};

/// Work paints its next chunk once the user scrolls within this distance of the bottom.
const WORK_LOAD_MARGIN: f32 = 400.0;

struct RoutineCreated;

struct NewRoutine {
    project_id: String,
    domains: DomainServices,
    flows: Option<Result<Vec<FlowDefinition>, ()>>,
    selected: Option<FlowId>,
    schedule: Entity<InputState>,
    busy: bool,
    failed: bool,
}

impl EventEmitter<RoutineCreated> for NewRoutine {}

impl NewRoutine {
    fn new(project_id: String, domains: DomainServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let schedule = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&schedule, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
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
            busy: false,
            failed: false,
        }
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
        let schedule = self.schedule.read(cx).value().trim().to_owned();
        if schedule.is_empty() {
            return;
        }
        self.busy = true;
        self.failed = false;
        let input = AttachProjectTaskInput {
            project_id: self.project_id.clone(),
            name: definition.name.clone(),
            schedule,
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
        let disabled = self.busy || self.selected.is_none() || self.schedule.read(cx).value().trim().is_empty();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(labels::NEW_ROUTINE_FLOW)
            .child(self.flow_choices(cx))
            .child(labels::NEW_ROUTINE_SCHEDULE)
            .child(Input::new(&self.schedule).disabled(self.busy))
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
        if self.records.is_some() {
            return self.records_body(cx);
        }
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
            // Machines is native, not a canvas: it never reads or renders a canvas body.
            ProjectTab::Machines => scroll("project-refined-terrain")
                .child(self.terrain_body(cx))
                .child(self.sharing.clone())
                .into_any_element(),
            ProjectTab::Context => {
                if self.failed && self.project.is_none() {
                    return div().child(labels::FAILED).into_any_element();
                }
                // The view switch lives in the shown section's sidebar, under its search field.
                let sections = crate::project::context::Section::ALL;
                let page = cx.weak_entity();
                let switch = LibrarySwitch {
                    id: "project-context-switch",
                    segments: sections.iter().map(|section| section.label()).collect(),
                    current: sections
                        .iter()
                        .position(|section| *section == self.context_section)
                        .unwrap_or_default(),
                    on_select: Rc::new(move |index, _, cx| {
                        if let Some(section) = sections.get(index).copied() {
                            let _ = page.update(cx, |view, cx| view.select_context_section(section, cx));
                        }
                    }),
                };
                let content = match self.context_section {
                    crate::project::context::Section::Workbooks => {
                        self.context_workbooks
                            .update(cx, |view, _| view.set_switch(Some(switch)));
                        self.context_workbooks.clone().into_any_element()
                    }
                    crate::project::context::Section::Docs => {
                        self.context_docs
                            .update(cx, |view, cx| view.set_switch(switch, cx));
                        self.context_docs.clone().into_any_element()
                    }
                    crate::project::context::Section::Instructions => {
                        self.context_instructions
                            .update(cx, |view, _| view.set_switch(switch));
                        self.context_instructions.clone().into_any_element()
                    }
                };
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(content)
                    .into_any_element()
            }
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
                let panel = div().flex_1().min_h_0().flex().flex_col();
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
                            )
                            .child(machine_row::repo_summary(self.repo.as_ref(), cx))
                            .child(
                                Button::new("manage-project-details")
                                    .label(if self.manage_details {
                                        labels::MANAGE_HIDE_DETAILS
                                    } else {
                                        labels::MANAGE_SHOW_DETAILS
                                    })
                                    .ghost()
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.manage_details = !view.manage_details;
                                        cx.notify();
                                    })),
                            )
                            .children(
                                self.manage_details
                                    .then(|| machine_row::repo_rows(self.repo.as_ref())),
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
