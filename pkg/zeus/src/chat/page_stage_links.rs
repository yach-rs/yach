use crate::chat::page::{ChatPage, ChatPageEvent, Rail, SessionLinks, header};
use crate::chat::page_surface::FlowTrigger;
use crate::components::{Button, Destination, marks::compact_track_window, nav_button, project_store::ProjectStore};
use crate::labels::{
    chat as labels, reviews as reviews_labels, tickets_commands as command_labels, tickets_ui as ticket_labels,
    workshop as workshop_labels,
};
use crate::ticket::commands::{approval_needs_destination, choose_approval_destination, gate_controls, local_branches};
use corv::DiscussSessionId;
use gpui::{Anchor, AnyElement, Context, Div, IntoElement, ParentElement as _, Window, div, prelude::*, px};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
    button::ButtonVariants as _, popover::Popover,
};
use hades::ticket::{
    ApproveStageInput, ProjectId, SequenceDefinition, TicketDetail, TicketId, TicketReadView, TicketState,
};
use hermes::stage_run;
use std::sync::Arc;

impl ChatPage {
    /// The session's project and ticket for the about bar: plain link-back icons, always present and
    /// disabled when the session has no such link, then buttons naming them that dock their details in
    /// the sidebar.
    pub(super) fn render_link_buttons(&self, session: DiscussSessionId, cx: &mut Context<Self>) -> SessionLinks {
        let link = self.session_links.get(&session);
        let project = self
            .project_links
            .get(&session)
            .cloned()
            .or_else(|| link.map(|link| (link.ticket().project_id.clone(), link.project_name().to_owned())));
        let ticket = link.map(header::SessionLink::ticket).cloned();
        let project_id = project.as_ref().map(|(id, _)| id.clone());
        let mut ticket_back = Button::new("chat-ticket-page")
            .ghost()
            .small()
            .icon(Icon::new(IconName::File).with_size(px(16.0)))
            .accessibility_label(ticket_labels::OPEN_FULL_PAGE)
            .disabled(ticket.is_none());
        if let Some(ticket) = ticket.clone() {
            ticket_back = ticket_back
                .tooltip(ticket_labels::OPEN_FULL_PAGE)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPageEvent::OpenTicket(Box::new(ticket.clone())))));
        }
        let back = [
            nav_button("chat-project-page", Destination::Project, ticket_labels::PROJECT_PAGE)
                .small()
                // An embedded chat (Manage) already sits on its project page.
                .disabled(project_id.is_none() || self.embedded_session.is_some())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.embedded_session.is_some() {
                        return;
                    }
                    if let Some(id) = project_id.clone() {
                        cx.emit(ChatPageEvent::OpenProject(id));
                    }
                }))
                .into_any_element(),
            ticket_back.into_any_element(),
        ];
        // An embedded chat (Manage) already sits on its project page, so it needs no project chip.
        let project_details = project
            .filter(|_| self.embedded_session.is_none())
            .map(|(id, name)| {
                let avatar = ProjectStore::global(cx)
                    .and_then(|store| store.read(cx).identity(&id.0))
                    .map(|identity| identity.read(cx).avatar(18.0, cx));
                let open = self.project_panel.is_some();
                Button::new("chat-project-details")
                    .outline()
                    .small()
                    .selected(open)
                    .tooltip(labels::PROJECT_FLYOVER)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(avatar)
                            .child(div().max_w(px(200.0)).truncate().child(name)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.project_panel.is_some() {
                            this.close_sidebar_panels();
                            cx.notify();
                        } else {
                            this.open_project_panel(id.clone(), window, cx);
                        }
                    }))
                    .into_any_element()
            });
        let ticket_details = ticket.map(|ticket| {
            let open = self.ticket_panel.is_some();
            let id = ticket.id.clone();
            Button::new("chat-ticket-details")
                .outline()
                .small()
                .selected(open)
                .tooltip(labels::TICKET_FLYOVER)
                .child(
                    div()
                        .max_w(px(280.0))
                        .truncate()
                        .child(ticket.title.clone()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.ticket_panel.is_some() {
                        this.close_sidebar_panels();
                        cx.notify();
                    } else {
                        this.open_ticket_panel(id.clone(), window, cx);
                    }
                }))
                .into_any_element()
        });
        let plugins = self
            .bridge
            .plugins()
            .is_some_and(|service| !service.session(session).spaces.is_empty())
            .then(|| {
                Button::new("chat-plugins-rail")
                    .ghost()
                    .small()
                    .label(crate::labels::plugin_chat::PLUGINS)
                    .selected(self.plugin_rail.is_open(session))
                    .on_click(cx.listener(|page, _, _, cx| page.toggle_rail(Rail::Plugins, cx)))
            });
        let mut details: Vec<AnyElement> = [project_details, ticket_details]
            .into_iter()
            .flatten()
            .collect();
        if let Some(link) = link {
            details.push(self.render_stage_overview(link, plugins, cx));
        } else {
            details.extend(plugins.map(IntoElement::into_any_element));
        }
        SessionLinks { back, details }
    }

    /// The current detail for a retained session link. The link is for identity, not live stage state.
    pub(super) fn held_stage_ticket(&self, link: &header::SessionLink) -> Option<Arc<TicketDetail>> {
        self.workshop_domains
            .as_ref()?
            .store
            .held_ticket_detail(&link.ticket().id)
    }

    /// The ticket's track from the flow before this session's phase to the flow after it, then Approve when this
    /// session's stage is the current one and a gate follows it.
    fn render_stage_overview(
        &self,
        link: &header::SessionLink,
        plugins: Option<Button>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let detail = self.held_stage_ticket(link);
        let view = detail
            .as_ref()
            .map_or_else(|| link.view(), |detail| &detail.view);
        let here = link.here_in(view);
        let mut overview = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .child(crate::components::frame::rule(cx));
        if let Some(here) = here {
            overview = overview.child(self.render_track(view, here, cx));
        }
        let approvable = link.approvable_entry(view).and_then(|index| {
            let entry = view.ticket.entries.get(index)?;
            (view.ticket.state == TicketState::Active && matches!(entry.definition, SequenceDefinition::Stage { .. }))
                .then_some(entry.stage_number)
        });
        if let Some(stage) = approvable {
            let ticket = view.ticket.id.clone();
            let project = view.ticket.project_id.clone();
            let choose_destination = approval_needs_destination(view, stage);
            let busy = self.approving.as_ref() == Some(&ticket);
            let error = self
                .approve_error
                .as_ref()
                .filter(|(failed, _)| *failed == ticket)
                .map(|(_, reason)| *reason);
            let mut approve = Button::new("chat-stage-approve")
                .primary()
                .small()
                .label(command_labels::APPROVE)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if choose_destination {
                        this.pick_approval_destination(ticket.clone(), project.clone(), stage, window, cx);
                    } else {
                        this.approve_stage(ticket.clone(), project.clone(), stage, None, cx);
                    }
                }));
            if let Some(reason) = error {
                approve = approve.tooltip(reason);
            }
            overview = overview
                .child(if busy {
                    crate::components::layout::loading_line(command_labels::APPROVE, cx).into_any_element()
                } else {
                    approve.into_any_element()
                })
                .children(error.map(|reason| {
                    div()
                        .text_size(px(12.0))
                        .text_color(cx.theme().danger)
                        .child(reason)
                }));
        }
        let phase_rail_session = self.session_id.filter(|_| {
            here.and_then(|index| view.ticket.entries.get(index))
                .is_some_and(|entry| matches!(entry.definition, SequenceDefinition::Stage { .. }))
        });
        if phase_rail_session.is_some() || plugins.is_some() {
            overview = overview
                .child(crate::components::frame::rule(cx))
                .children(plugins);
        }
        if let Some(session) = phase_rail_session {
            overview = overview
                .child(
                    Button::new("chat-workbook-rail")
                        .ghost()
                        .small()
                        .label(workshop_labels::WORKBOOK_RAIL_BUTTON)
                        .selected(self.surface.workbooks.contains_key(&session))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_rail(Rail::Workbooks, cx))),
                )
                .child(
                    Button::new("chat-tasks-rail")
                        .ghost()
                        .small()
                        .label(crate::labels::tasks::RAIL_BUTTON)
                        .selected(self.surface.tasks.contains_key(&session))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_rail(Rail::Tasks, cx))),
                )
                .child(
                    Button::new("chat-reviews-rail")
                        .ghost()
                        .small()
                        .label(reviews_labels::RAIL_BUTTON)
                        .selected(self.surface.reviews.contains_key(&session))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_rail(Rail::Reviews, cx))),
                );
        }
        if let Some(session) = self.session_id {
            let available = Self::builds_available(view);
            let mut button = Button::new("chat-builds-rail")
                .ghost()
                .small()
                .label(labels::BUILDS)
                .selected(self.surface.builds.contains_key(&session))
                .disabled(!available);
            if !available {
                button = button.tooltip(labels::BUILD_NO_CONTEXT);
            }
            overview =
                overview.child(button.on_click(cx.listener(|this, _, _, cx| this.toggle_rail(Rail::Builds, cx))));
        }
        overview.into_any_element()
    }

    pub(super) fn builds_available(view: &TicketReadView) -> bool {
        view.ticket.state == TicketState::Active
            && view.ticket.entries.iter().any(|entry| {
                entry.stage_number == view.ticket.current_stage
                    && entry.status == hades::ticket::EntryStatus::Running
                    && matches!(entry.definition, SequenceDefinition::Stage { .. })
            })
    }

    /// Toggles the selected conversation's rail; historical phase panels give way to its own phase.
    /// The track around this conversation's phase, with a menu on each phase.
    fn render_track(&self, view: &TicketReadView, here: usize, cx: &mut Context<Self>) -> Div {
        let weak = cx.weak_entity();
        let open = self.track_menu;
        let session = self.session_id;
        let ticket = view.ticket.id.clone();
        let project = view.ticket.project_id.0.clone();
        let stages: Vec<_> = view
            .ticket
            .entries
            .iter()
            .map(|entry| match &entry.definition {
                SequenceDefinition::Stage { stage } => Some((
                    entry.stage_number,
                    stage.name.clone().unwrap_or_default(),
                    entry.session_id,
                )),
                _ => None,
            })
            .collect();
        let selection = cx.theme().selection;
        let wrap = move |index: usize, pill: AnyElement| -> AnyElement {
            let (Some(session), Some(Some((number, name, phase_chat)))) = (session, stages.get(index).cloned()) else {
                return pill;
            };
            let toggle = weak.clone();
            let menu = weak.clone();
            let (ticket, project) = (ticket.clone(), project.clone());
            Popover::new(("chat-track-menu", index))
                .anchor(Anchor::TopLeft)
                .open(open == Some(index))
                .on_open_change(move |opened, _, cx| {
                    let _ = toggle.update(cx, |page, cx| {
                        page.track_menu = opened.then_some(index);
                        cx.notify();
                    });
                })
                .trigger(FlowTrigger { pill, selected: false })
                .content(move |_, _, _| {
                    let row = |id: &'static str, label: &'static str| {
                        div()
                            .id(id)
                            .px(px(12.0))
                            .py(px(6.0))
                            .cursor_pointer()
                            .hover(move |row| row.bg(selection))
                            .child(label)
                    };
                    let (tasks, reviews, refresh) = (menu.clone(), menu.clone(), menu.clone());
                    let refresh_ticket = ticket.clone();
                    let (tasks_ticket, tasks_project, tasks_name) = (ticket.clone(), project.clone(), name.clone());
                    let (reviews_ticket, reviews_name) = (ticket.clone(), name.clone());
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(140.0))
                        .children(phase_chat.filter(|id| *id != session).map(|id| {
                            let chat = menu.clone();
                            row("chat-track-menu-chat", labels::PANEL_CHAT).on_click(move |_, window, cx| {
                                let _ = chat.update(cx, |page, cx| {
                                    page.track_menu = None;
                                    page.open_existing_session(id, window, cx);
                                    cx.notify();
                                });
                            })
                        }))
                        .child(
                            row("chat-track-menu-tasks", crate::labels::tasks::RAIL_BUTTON).on_click(
                                move |_, _, cx| {
                                    let _ = tasks.update(cx, |page, cx| {
                                        page.track_menu = None;
                                        page.show_tasks(
                                            session,
                                            tasks_ticket.clone(),
                                            tasks_project.clone(),
                                            (number, tasks_name.clone()),
                                            true,
                                            cx,
                                        );
                                    });
                                },
                            ),
                        )
                        .child(
                            row("chat-track-menu-reviews", reviews_labels::RAIL_BUTTON).on_click(move |_, _, cx| {
                                let _ = reviews.update(cx, |page, cx| {
                                    page.track_menu = None;
                                    page.show_reviews(
                                        session,
                                        reviews_ticket.clone(),
                                        number,
                                        Some(reviews_name.clone()),
                                        cx,
                                    );
                                });
                            }),
                        )
                        .child(row("chat-track-menu-refresh", crate::labels::ticket::REFRESH).on_click(
                            move |_, _, cx| {
                                let _ = refresh.update(cx, |page, cx| {
                                    page.track_menu = None;
                                    if let Some(domains) = &page.workshop_domains {
                                        crate::ticket::commands::refresh_ticket(domains, refresh_ticket.clone());
                                    }
                                    cx.notify();
                                });
                            },
                        ))
                })
                .into_any_element()
        };
        compact_track_window(view, here, &wrap, cx)
    }

    fn pick_approval_destination(
        &mut self,
        ticket: TicketId,
        project: ProjectId,
        stage: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        if self.approving.is_some() || window.has_active_dialog(cx) {
            return;
        }
        self.approving = Some(ticket.clone());
        self.approve_error = None;
        cx.notify();
        let shown = self.session_id;
        let branches = local_branches(domains, project.clone());
        cx.spawn_in(window, async move |weak, cx| {
            let branches = branches.await.unwrap_or(Err(()));
            let _ = weak.update_in(cx, |page, window, cx| {
                page.approving = None;
                cx.notify();
                if page.session_id != shown {
                    return;
                }
                let weak = cx.weak_entity();
                choose_approval_destination(
                    branches,
                    move |destination, _, cx| {
                        let _ = weak.update(cx, |page, cx| {
                            if page.session_id == shown {
                                page.approve_stage(ticket.clone(), project.clone(), stage, destination, cx);
                            }
                        });
                    },
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    /// Approves the current stage's gate after re-reading the ticket, as the dashboard row does: the
    /// ticket, stage and execution must still match and the gate must allow approval now.
    fn approve_stage(
        &mut self,
        ticket: TicketId,
        project: ProjectId,
        stage: u32,
        destination_override: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.approving.is_some() {
            return;
        }
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        self.approving = Some(ticket.clone());
        self.approve_error = None;
        let shown = self.session_id;
        let id = ticket.clone();
        let spawned = domains.runtime.clone().spawn(async move {
            // A fresh read: the approval must not rest on a held ticket.
            let detail = domains
                .store
                .fresh_ticket_detail(&id)
                .await
                .map_err(|_| command_labels::LOAD_FAILED)?;
            let controls = gate_controls(&detail);
            let current = detail
                .view
                .ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == stage);
            // The phase must still be the one shown; its run comes from the fresh read, not the held copy.
            if detail.view.ticket.project_id != project || controls.stage_number != stage {
                return Err(command_labels::UNAVAILABLE);
            }
            if !controls.approve_enabled {
                return Err(controls
                    .approve_reason
                    .unwrap_or(command_labels::UNAVAILABLE));
            }
            let run = current
                .and_then(stage_run)
                .ok_or(command_labels::WORK_NOT_FINISHED)?;
            domains
                .ticket
                .approve_stage(ApproveStageInput {
                    ticket_id: id,
                    stage_number: stage,
                    run,
                    destination_override,
                    prepared_message_edit: None,
                })
                .await
                .map_err(|_| command_labels::DECISION_FAILED)?;
            Ok(detail.view.clone())
        });
        cx.spawn(async move |weak, cx| {
            let result = spawned
                .await
                .unwrap_or(Err(command_labels::DECISION_FAILED));
            let _ = weak.update(cx, |this, cx| {
                this.approving = None;
                match result {
                    Ok(view) => {
                        if let Some(shown) = shown {
                            this.begin_moment(&view, stage, shown, cx);
                        }
                    }
                    Err(reason) => this.approve_error = Some((ticket, reason)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
