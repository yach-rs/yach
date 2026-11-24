//! The project page's New ticket dialog: a title, an optional instruction and an ordered list of linked flows.

use crate::components::layout;
use gpui::{
    AnyElement, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, button::ButtonVariants as _, checkbox::Checkbox,
};

use hades::gate::GatePolicySelection;
use hades::project::{ProjectDirtyCount, ReadProjectDirtyCountInput, dispatch_read_project_dirty_count};
use hades::ticket::{
    ChildSource, CreateTicketInput, LaunchCurrentStageInput, ProjectId, PublicationPin, SequenceDefinition,
    StageDefinition, TicketId, dispatch_create_ticket, dispatch_launch_current_stage, publication_child,
};
use hades::user::WorkshopRoom;
use hades::workshop::{
    GetLinkedPublicationPinInput, LinkedStageSet, ListLinkedStageDefinitionsInput, dispatch_get_linked_publication_pin,
    dispatch_list_linked_stage_definitions,
};
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::components::Input, crate::components::InputEvent, crate::components::InputState,
    crate::components::WindowExt as _, crate::labels::project_view as labels,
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

/// Retained dialog body that composes and creates a flow-based ticket.
pub(crate) struct NewTicket {
    project_id: ProjectId,
    domains: DomainServices,
    title: Entity<InputState>,
    instruction: Entity<InputState>,
    flows: Flows,
    /// `Err` when the publication read failed; `Ok(None)` when none is linked.
    publication: Result<Option<PublicationPin>, ()>,
    chosen: Vec<StageDefinition>,
    publish: bool,
    /// Uncommitted changes in the project folder, which the ticket's phases will not see.
    dirty: Option<ProjectDirtyCount>,
    busy: bool,
    error: Option<String>,
    _inputs: [Subscription; 2],
}

impl EventEmitter<NewTicketEvent> for NewTicket {}

/// The name a stage shows: its chosen step name, else its pinned flow's name.
pub(crate) fn stage_name(stage: &StageDefinition) -> String {
    stage
        .name
        .clone()
        .or_else(|| match &stage.child {
            ChildSource::Pinned { definition, .. } => Some(definition.name.clone()),
            _ => None,
        })
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| labels::UNNAMED_FLOW.to_owned())
}

/// The gate a stage's flow is paired with, in plain words.
pub(crate) fn gate_text(stage: &StageDefinition) -> &'static str {
    match stage.gate {
        GatePolicySelection::UserOpen => labels::GATE_USER_OPEN,
        GatePolicySelection::Quorum { .. } => labels::GATE_QUORUM,
    }
}

/// One chosen stage: its ticket stage number, name and gate, then reorder and remove controls.
pub(crate) fn stage_row<T: 'static>(
    index: usize,
    number: usize,
    count: usize,
    stage: &StageDefinition,
    disabled: bool,
    on_move: impl Fn(&mut T, usize, usize, &mut Context<T>) + Clone + 'static,
    cx: &mut Context<T>,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let up = on_move.clone();
    let down = on_move.clone();
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(theme::mono_text(labels::numbered_stage(number, &stage_name(stage)))),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(muted)
                .child(gate_text(stage)),
        )
        .child(
            Button::new(("stage-up", index))
                .label(labels::STAGE_MOVE_UP)
                .ghost()
                .small()
                .disabled(disabled || index == 0)
                .on_click(cx.listener(move |this, _, _, cx| up(this, index, index - 1, cx))),
        )
        .child(
            Button::new(("stage-down", index))
                .label(labels::STAGE_MOVE_DOWN)
                .ghost()
                .small()
                .disabled(disabled || index + 1 >= count)
                .on_click(cx.listener(move |this, _, _, cx| down(this, index, index + 1, cx))),
        )
        .child(
            Button::new(("stage-remove", index))
                .label(labels::STAGE_REMOVE)
                .ghost()
                .small()
                .disabled(disabled)
                .on_click(cx.listener(move |this, _, _, cx| on_move(this, index, usize::MAX, cx))),
        )
        .into_any_element()
}

/// One linked stage set: its name, its stages in order, and Add, which appends every stage.
pub(crate) fn set_option<T: 'static>(
    index: usize,
    set: &LinkedStageSet,
    disabled: bool,
    on_add: impl Fn(&mut T, Vec<StageDefinition>, &mut Context<T>) + 'static,
    cx: &mut Context<T>,
) -> AnyElement {
    let names: Vec<String> = set.stages.iter().map(stage_name).collect();
    let stages = set.stages.clone();
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_1()
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(theme::mono_text(set.name.clone())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(cx.theme().muted_foreground)
                .child(labels::stage_chain(&names)),
        )
        .child(
            Button::new(("stage-set-add", index))
                .label(labels::NEW_TICKET_ADD)
                .outline()
                .small()
                .disabled(disabled)
                .on_click(cx.listener(move |this, _, _, cx| on_add(this, stages.clone(), cx))),
        )
        .into_any_element()
}

/// Apply a row action: `to == usize::MAX` removes, otherwise the stage moves to `to`.
pub(crate) fn rearrange<S>(stages: &mut Vec<S>, from: usize, to: usize) {
    if from >= stages.len() {
        return;
    }
    let stage = stages.remove(from);
    if to != usize::MAX {
        stages.insert(to.min(stages.len()), stage);
    }
}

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
        let instruction = cx.new(|cx| InputState::new(window, cx).placeholder(labels::NEW_TICKET_INSTRUCTION_HINT));
        let clear = |input: &Entity<InputState>, cx: &mut Context<Self>| {
            cx.subscribe(input, |dialog: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && dialog.error.take().is_some() {
                    cx.notify();
                }
            })
        };
        let inputs = [clear(&title, cx), clear(&instruction, cx)];
        let mut dialog = Self {
            project_id,
            domains,
            title,
            instruction,
            flows: Flows::Loading,
            publication: Ok(None),
            chosen: Vec::new(),
            publish: false,
            dirty: None,
            busy: false,
            error: None,
            _inputs: inputs,
        };
        dialog.load(cx);
        dialog
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.flows = Flows::Loading;
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            let flows = dispatch_list_linked_stage_definitions(
                &requests,
                ListLinkedStageDefinitionsInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map(|output| output.sets)
            .map_err(|_| ());
            let publication = dispatch_get_linked_publication_pin(
                &requests,
                GetLinkedPublicationPinInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map(|output| output.pin)
            .map_err(|_| ());
            let dirty = dispatch_read_project_dirty_count(&requests, ReadProjectDirtyCountInput { project_id })
                .await
                .ok()
                .map(|output| output.count);
            (flows, publication, dirty)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |dialog, cx| {
                match result {
                    Ok((flows, publication, dirty)) => {
                        dialog.flows = flows.map_or(Flows::Failed, Flows::Ready);
                        dialog.publication = publication;
                        dialog.dirty = dirty;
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
        if self.chosen.is_empty() {
            self.error = Some(labels::NEW_TICKET_STAGE_REQUIRED.to_owned());
            cx.notify();
            return;
        }
        let instruction = self.instruction.read(cx).value().trim().to_owned();
        let mut entries: Vec<SequenceDefinition> = self
            .chosen
            .iter()
            .cloned()
            .map(|stage| SequenceDefinition::Stage { stage })
            .collect();
        let mut pin = None;
        if self.publish
            && let Ok(Some(publication)) = &self.publication
        {
            match publication_child(publication) {
                Ok(child) => {
                    entries.push(SequenceDefinition::Publication { child, name: None });
                    pin = Some(publication.clone());
                }
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                    return;
                }
            }
        }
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
                    publication_pin: pin,
                    creation_key: None,
                    work_instruction: (!instruction.is_empty()).then_some(instruction),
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
            Ok::<_, hades::ticket::TicketError>((ticket.id, needs_approval))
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

    /// The chosen stages, then the linked flows that can be added after them.
    fn stages(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: &'static str| {
            div()
                .py_1()
                .text_size(px(12.0))
                .text_color(muted)
                .child(text)
        };
        let flows = match &self.flows {
            Flows::Loading => return layout::loading_line(labels::NEW_TICKET_FLOWS_LOADING, cx).into_any_element(),
            Flows::Failed => {
                return Self::inset(cx)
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
                    .into_any_element();
            }
            Flows::Ready(flows) if flows.is_empty() => {
                return Self::inset(cx)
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
                    .into_any_element();
            }
            Flows::Ready(flows) => flows,
        };
        let count = self.chosen.len();
        let mut panel = Self::inset(cx);
        if self.chosen.is_empty() {
            panel = panel.child(note(labels::NEW_TICKET_NO_STAGES));
        }
        for (index, stage) in self.chosen.iter().enumerate() {
            panel = panel.child(stage_row(
                index,
                index + 1,
                count,
                stage,
                self.busy,
                |dialog: &mut Self, from, to, cx| {
                    rearrange(&mut dialog.chosen, from, to);
                    cx.notify();
                },
                cx,
            ));
        }
        let mut add = div()
            .flex()
            .flex_col()
            .pt_3()
            .child(note(labels::NEW_TICKET_FLOWS));
        for (index, set) in flows.iter().enumerate() {
            add = add.child(set_option(
                index,
                set,
                self.busy,
                |dialog: &mut Self, stages, cx| {
                    dialog.chosen.extend(stages);
                    dialog.error = None;
                    cx.notify();
                },
                cx,
            ));
        }
        div()
            .flex()
            .flex_col()
            .child(panel)
            .child(add)
            .into_any_element()
    }

    /// The publication toggle, shown only when the project links a publication.
    fn publication(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let muted = cx.theme().muted_foreground;
        match &self.publication {
            Err(()) => Some(
                div()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(labels::NEW_TICKET_PUBLICATION_FAILED)
                    .into_any_element(),
            ),
            Ok(None) => None,
            Ok(Some(pin)) => Some(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Checkbox::new("new-ticket-publish")
                            .label(labels::NEW_TICKET_PUBLISH)
                            .checked(self.publish)
                            .disabled(self.busy)
                            .on_change(cx.listener(|dialog, value: &bool, _, cx| {
                                dialog.publish = *value;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(theme::mono_text(pin.destination.clone())),
                    )
                    .into_any_element(),
            ),
        }
    }

    /// Says that uncommitted changes stay out of the ticket; quiet when the tree is clean or unreadable.
    fn dirty_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = match self.dirty.as_ref()? {
            ProjectDirtyCount::Available { files: 0 } | ProjectDirtyCount::Unavailable => return None,
            ProjectDirtyCount::Available { files } => labels::new_ticket_uncommitted(*files),
            ProjectDirtyCount::Truncated { at_least } => labels::new_ticket_uncommitted_at_least(*at_least),
        };
        Some(
            div()
                .text_size(px(12.0))
                .text_color(cx.theme().warning)
                .child(text)
                .into_any_element(),
        )
    }
}

impl Render for NewTicket {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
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
                    .disabled(self.busy || self.chosen.is_empty())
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
                Input::new(&self.title).disabled(self.busy),
            ))
            .child(field(
                div()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .child(label(labels::NEW_TICKET_INSTRUCTION))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(labels::NEW_TICKET_OPTIONAL),
                    ),
                Input::new(&self.instruction).disabled(self.busy),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(label(labels::NEW_TICKET_STAGES))
                    .child(self.stages(cx)),
            )
            .children(self.publication(cx))
            .children(self.dirty_notice(cx))
            .child(footer)
    }
}
