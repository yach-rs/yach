//! The project page's New ticket dialog: a title and one of the project's linked phase sets.

use crate::components::layout;
use gpui::{
    AnyElement, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Textarea, TextareaState},
};

use crate::application::shell::services::stored_linked_sets;
use hades::ticket::{
    CreateTicketInput, LaunchCurrentStageInput, ProjectId, SequenceDefinition, TicketId, dispatch_create_ticket,
    dispatch_launch_current_stage,
};
use hades::user::WorkshopRoom;
use hades::utils::error::YachError;
use hades::workshop::{JUST_DO_IT_SET, LinkedStageSet};
use {
    crate::application::shell::services::DomainServices, crate::components::Button, crate::components::Input,
    crate::components::InputEvent, crate::components::InputState, crate::components::WindowExt as _,
    crate::labels::project_view as labels,
};
use {crate::project::page::ProjectView, crate::project::page::ProjectViewEvent};

/// What the dialog asks its host to do; the host closes the dialog.
pub(crate) enum NewTicketEvent {
    Created(TicketId, bool),
    OpenWorkshop,
    Cancel,
}

enum Flows {
    Loading,
    Failed,
    Ready(Vec<LinkedStageSet>),
}

/// Retained dialog body that creates a ticket from one linked phase set.
pub(crate) struct NewTicket {
    project_id: ProjectId,
    domains: DomainServices,
    title: Entity<InputState>,
    instruction: Entity<TextareaState>,
    /// The project's linked phase sets, without Just do it, which has its own button.
    flows: Flows,
    /// The chosen set's work item; the only set is chosen without asking.
    selected: Option<String>,
    busy: bool,
    error: Option<String>,
    _title_input: Subscription,
}

impl EventEmitter<NewTicketEvent> for NewTicket {}

/// Open the New ticket dialog over the project page; a created ticket opens its full page.
pub(crate) fn open(project_id: ProjectId, domains: DomainServices, window: &mut Window, cx: &mut Context<ProjectView>) {
    if window.has_active_dialog(cx) {
        return;
    }
    let body = cx.new(|cx| NewTicket::new(project_id.clone(), domains.clone(), window, cx));
    cx.subscribe_in(&body, window, move |_, _, event: &NewTicketEvent, window, cx| {
        window.close_dialog(cx);
        match event {
            NewTicketEvent::Created(id, needs_approval) => {
                cx.emit(ProjectViewEvent::OpenTicketPage(id.clone()));
                if *needs_approval {
                    crate::project::workspace_setup::open(
                        window,
                        cx,
                        domains.clone(),
                        project_id.clone(),
                        Some(id.clone()),
                    );
                }
            }
            NewTicketEvent::OpenWorkshop => cx.emit(ProjectViewEvent::OpenWorkshop {
                room: Some(WorkshopRoom::Stages),
                schemas: false,
            }),
            NewTicketEvent::Cancel => {}
        }
    })
    .detach();
    let weak = body.downgrade();
    window.open_dialog(cx, move |dialog, _, _| {
        let weak = weak.clone();
        dialog
            .title(labels::NEW_TICKET)
            .width(px(560.0))
            .centered()
            .close_button(false)
            .overlay_closable(false)
            .on_cancel(move |_, _, cx| weak.read_with(cx, |body, _| !body.busy).unwrap_or(true))
            .child(body.clone())
    });
}

impl NewTicket {
    fn new(project_id: ProjectId, domains: DomainServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(labels::NEW_TICKET_TITLE_HINT));
        let instruction = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(4)
                .submit_on_enter(false)
        });
        let title_input = cx.subscribe(&title, |dialog: &mut Self, _, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                dialog.error = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => dialog.create(cx),
            _ => {}
        });
        let mut dialog = Self {
            project_id,
            domains,
            title,
            instruction,
            flows: Flows::Loading,
            selected: None,
            busy: false,
            error: None,
            _title_input: title_input,
        };
        dialog.load(cx);
        dialog
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.flows = Flows::Loading;
        let store = self.domains.store.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            stored_linked_sets(&store, &project_id).await.map(|sets| {
                sets.into_iter()
                    .filter(|set| set.work_item_id != JUST_DO_IT_SET.to_string())
                    .collect::<Vec<_>>()
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |dialog, cx| {
                match result {
                    Ok(flows) => {
                        // With one set there is nothing to choose.
                        if let Ok([only]) = flows.as_deref() {
                            dialog.selected = Some(only.work_item_id.clone());
                        }
                        dialog.flows = flows.map_or(Flows::Failed, Flows::Ready);
                    }
                    Err(_) => dialog.flows = Flows::Failed,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let title = self.title.read(cx).value().trim().to_owned();
        if title.is_empty() {
            self.error = Some(labels::NEW_TICKET_TITLE_REQUIRED.to_owned());
            cx.notify();
            return;
        }
        let Some(set) = self.selected_set() else {
            self.error = Some(labels::NEW_TICKET_STAGE_REQUIRED.to_owned());
            cx.notify();
            return;
        };
        let entries: Vec<SequenceDefinition> = set
            .stages
            .iter()
            .cloned()
            .map(|stage| SequenceDefinition::Stage { stage: Box::new(stage) })
            .chain(set.publication.clone())
            .collect();
        let instruction = self.instruction.read(cx).value().to_string();
        let work_instruction = (!instruction.trim().is_empty()).then_some(instruction);
        self.busy = true;
        self.error = None;
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            let ticket = dispatch_create_ticket(
                &requests,
                CreateTicketInput {
                    project_id,
                    title,
                    entries,
                    creation_key: None,
                    work_instruction,
                },
            )
            .await?
            .ticket;
            // The ticket exists once created; a failed first launch shows on the ticket itself.
            let launch = dispatch_launch_current_stage(
                &requests,
                LaunchCurrentStageInput {
                    ticket_id: ticket.id.clone(),
                },
            )
            .await;
            let needs_approval = matches!(&launch, Err(hades::ticket::TicketError::SetupNotApproved));
            if let Err(error) = launch
                && !needs_approval
            {
                tracing::warn!(ticket_id = %ticket.id.0, %error, "New ticket's first stage did not launch");
            }
            Ok::<_, YachError>((ticket.id, needs_approval))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |dialog, cx| {
                dialog.busy = false;
                match result {
                    Ok(Ok((id, needs_approval))) => cx.emit(NewTicketEvent::Created(id, needs_approval)),
                    Ok(Err(error)) => dialog.error = Some(error.to_string()),
                    Err(_) => dialog.error = Some(labels::FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A darker inset panel with a thin edge, holding the stage list or its empty state.
    fn inset(cx: &Context<Self>) -> gpui::Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .px_3()
            .py_2()
            .bg(cx.theme().secondary)
            .border_1()
            .border_color(cx.theme().border)
    }

    /// The chosen linked phase set, while it is still listed.
    fn selected_set(&self) -> Option<&LinkedStageSet> {
        let Flows::Ready(sets) = &self.flows else {
            return None;
        };
        sets.iter()
            .find(|set| Some(&set.work_item_id) == self.selected.as_ref())
    }

    /// The linked phase sets to pick from; hidden when only one exists, since it is already chosen.
    fn stages(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let note = |text: &'static str| {
            div()
                .py_1()
                .text_size(px(12.0))
                .text_color(muted)
                .child(text)
        };
        let sets = match &self.flows {
            Flows::Loading => {
                return Some(layout::loading_line(labels::NEW_TICKET_FLOWS_LOADING, cx).into_any_element());
            }
            Flows::Failed => {
                return Some(
                    Self::inset(cx)
                        .child(note(labels::NEW_TICKET_FLOWS_FAILED))
                        .child(
                            div().pt_2().flex().child(
                                Button::new("new-ticket-retry")
                                    .label(labels::NEW_TICKET_RETRY)
                                    .outline()
                                    .small()
                                    .on_click(cx.listener(|dialog, _, _, cx| dialog.load(cx))),
                            ),
                        )
                        .into_any_element(),
                );
            }
            Flows::Ready(sets) if sets.is_empty() => {
                return Some(
                    Self::inset(cx)
                        .py_4()
                        .gap_1()
                        .child(labels::NEW_TICKET_FLOWS_EMPTY)
                        .child(note(labels::NEW_TICKET_FLOWS_EMPTY_HINT))
                        .child(
                            div().pt_2().flex().child(
                                Button::new("new-ticket-workshop")
                                    .label(labels::NEW_TICKET_OPEN_WORKSHOP)
                                    .outline()
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NewTicketEvent::OpenWorkshop))),
                            ),
                        )
                        .into_any_element(),
                );
            }
            Flows::Ready(sets) if sets.len() == 1 => return None,
            Flows::Ready(sets) => sets,
        };
        let mut list = div().flex().flex_col().gap_1();
        for (index, set) in sets.iter().enumerate() {
            let id = set.work_item_id.clone();
            let selected = self.selected.as_ref() == Some(&id);
            list = list.child(
                Button::new(("new-ticket-set", index))
                    .label(set.name.clone())
                    .ghost()
                    .w_full()
                    .justify_start()
                    .selected(selected)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |dialog, _, _, cx| {
                        dialog.selected = Some(id.clone());
                        dialog.error = None;
                        cx.notify();
                    })),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().text_size(px(13.0)).child(labels::NEW_TICKET_FLOWS))
                .child(list)
                .into_any_element(),
        )
    }
}

impl Render for NewTicket {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = |text: &'static str| div().text_size(px(13.0)).child(text);
        let field = |head: gpui::Div, input: Input| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(head)
                .child(input)
        };
        let footer = div()
            .flex()
            .items_center()
            .gap_3()
            .pt_4()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(match (&self.error, self.busy) {
                (_, true) => layout::loading_line(labels::NEW_TICKET_CREATING, cx)
                    .py_0()
                    .flex_1(),
                (Some(error), false) => div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.0))
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
                (None, false) => div().flex_1(),
            })
            .child(
                Button::new("new-ticket-cancel")
                    .label(labels::NEW_TICKET_CANCEL)
                    .outline()
                    .disabled(self.busy)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NewTicketEvent::Cancel))),
            )
            .child(
                Button::new("new-ticket-create")
                    .label(labels::NEW_TICKET_CREATE)
                    .primary()
                    .disabled(
                        self.busy || self.selected_set().is_none() || self.title.read(cx).value().trim().is_empty(),
                    )
                    .on_click(cx.listener(|dialog, _, _, cx| dialog.create(cx))),
            );
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .pt_2()
            .child(field(
                label(labels::NEW_TICKET_TITLE),
                Input::new(&self.title)
                    .aria_label(labels::NEW_TICKET_TITLE)
                    .disabled(self.busy),
            ))
            .children(self.stages(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(label(labels::NEW_TICKET_WORK))
                    .child(
                        div()
                            .capture_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, window, cx| {
                                if event.keystroke.key == "tab" {
                                    if event.keystroke.modifiers.shift {
                                        window.focus_prev(cx);
                                    } else {
                                        window.focus_next(cx);
                                    }
                                    cx.stop_propagation();
                                }
                            }))
                            .child(
                                Textarea::new(&self.instruction)
                                    .aria_label(labels::NEW_TICKET_WORK)
                                    .disabled(self.busy)
                                    .w_full(),
                            ),
                    ),
            )
            .child(footer)
    }
}
