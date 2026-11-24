//! The ticket Changes tab's editor for stages that have not started: add, reorder and remove them.

use crate::components::layout;
use gpui::{AnyElement, Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div, prelude::*, px};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _,
};

use super::new_ticket::{rearrange, set_option, stage_row};
use hades::ticket::{
    EntryStatus, SequenceDefinition, SetUpcomingStagesInput, StageDefinition, Ticket, TicketState, UpcomingStageEntry,
    dispatch_set_upcoming_stages,
};
use hades::workshop::{LinkedStageSet, ListLinkedStageDefinitionsInput, dispatch_list_linked_stage_definitions};
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::labels::project_view as project_labels, crate::labels::tickets_ui as labels,
};

/// The unstarted suffix of an active ticket, edited as a draft and saved in one replacement.
pub(crate) struct UpcomingStages {
    domains: DomainServices,
    ticket: Option<Ticket>,
    ticket_revision: Option<i64>,
    /// First stage number that can still be replaced; later entries form the draft.
    from_stage: u32,
    draft: Vec<DraftStage>,
    expected_revision: Option<i64>,
    publication: Option<SequenceDefinition>,
    dirty: bool,
    busy: bool,
    error: Option<String>,
    flows: Option<Result<Vec<LinkedStageSet>, ()>>,
    adding: bool,
}

struct DraftStage {
    origin: Option<u32>,
    definition: StageDefinition,
}

/// The first stage whose run has not been claimed, else the position after the last entry.
fn first_replaceable(ticket: &Ticket) -> u32 {
    ticket
        .entries
        .iter()
        .find(|entry| {
            entry.execution_id.is_none()
                && entry.child_flow_id.is_none()
                && matches!(entry.status, EntryStatus::Upcoming | EntryStatus::LaunchFailed)
        })
        .map_or_else(
            || {
                ticket
                    .entries
                    .last()
                    .map_or(1, |entry| entry.stage_number + 1)
            },
            |entry| entry.stage_number,
        )
}

impl UpcomingStages {
    pub(crate) fn new(domains: DomainServices) -> Self {
        Self {
            domains,
            ticket: None,
            ticket_revision: None,
            from_stage: 1,
            draft: Vec::new(),
            expected_revision: None,
            publication: None,
            dirty: false,
            busy: false,
            error: None,
            flows: None,
            adding: false,
        }
    }

    /// Adopt the latest ticket; an unsaved draft is kept until it is saved or discarded.
    pub(crate) fn sync(&mut self, ticket: &Ticket, next_shape_revision: Option<i64>, cx: &mut Context<Self>) {
        let project_changed = self
            .ticket
            .as_ref()
            .is_none_or(|current| current.project_id != ticket.project_id);
        self.ticket = Some(ticket.clone());
        self.ticket_revision = next_shape_revision;
        if project_changed {
            self.flows = None;
        }
        if !self.dirty && !self.busy {
            self.reset(cx);
        }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        let Some(ticket) = &self.ticket else { return };
        self.from_stage = first_replaceable(ticket);
        self.expected_revision = self.ticket_revision;
        self.draft.clear();
        self.publication = None;
        for entry in ticket
            .entries
            .iter()
            .filter(|entry| entry.stage_number >= self.from_stage)
        {
            match &entry.definition {
                SequenceDefinition::Stage { stage } => self.draft.push(DraftStage {
                    origin: self.expected_revision.map(|_| entry.stage_number),
                    definition: stage.clone(),
                }),
                publication @ SequenceDefinition::Publication { .. } => self.publication = Some(publication.clone()),
            }
        }
        self.dirty = false;
        self.error = None;
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.error = None;
        cx.notify();
    }

    fn open_flows(&mut self, cx: &mut Context<Self>) {
        self.adding = !self.adding;
        if !self.adding || matches!(self.flows, Some(Ok(_))) {
            cx.notify();
            return;
        }
        let Some(ticket) = &self.ticket else { return };
        self.flows = None;
        let requests = self.domains.requests.clone();
        let project_id = ticket.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_list_linked_stage_definitions(&requests, ListLinkedStageDefinitionsInput { project_id })
                .await
                .map(|output| output.sets)
                .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |editor, cx| {
                editor.flows = Some(result.unwrap_or(Err(())));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(ticket) = &self.ticket else { return };
        if self.busy || !self.dirty {
            return;
        }
        let mut entries: Vec<UpcomingStageEntry> = self
            .draft
            .iter()
            .map(|entry| UpcomingStageEntry {
                origin: entry.origin,
                definition: SequenceDefinition::Stage {
                    stage: entry.definition.clone(),
                },
            })
            .collect();
        entries.extend(
            self.publication
                .clone()
                .map(|definition| UpcomingStageEntry {
                    origin: None,
                    definition,
                }),
        );
        self.busy = true;
        self.error = None;
        let requests = self.domains.requests.clone();
        let input = SetUpcomingStagesInput {
            ticket_id: ticket.id.clone(),
            from_stage: self.from_stage,
            entries,
            expected_revision: self.expected_revision,
        };
        let task = self.domains.runtime.spawn(async move {
            dispatch_set_upcoming_stages(&requests, input)
                .await
                .map(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |editor, cx| {
                editor.busy = false;
                match result {
                    // The ticket broadcast refreshes the page, which resyncs the draft.
                    Ok(Ok(())) => editor.dirty = false,
                    Ok(Err(error)) => editor.error = Some(error.to_string()),
                    Err(_) => editor.error = Some(labels::UPCOMING_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn flow_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: &'static str| {
            div()
                .py_2()
                .text_size(px(12.0))
                .text_color(muted)
                .child(text)
        };
        match &self.flows {
            None => layout::loading_line(project_labels::NEW_TICKET_FLOWS_LOADING, cx).into_any_element(),
            Some(Err(())) => note(project_labels::NEW_TICKET_FLOWS_FAILED).into_any_element(),
            Some(Ok(flows)) if flows.is_empty() => note(project_labels::NEW_TICKET_FLOWS_EMPTY).into_any_element(),
            Some(Ok(flows)) => {
                let mut list = div().flex().flex_col().pl_4();
                for (index, set) in flows.iter().enumerate() {
                    list = list.child(set_option(
                        index,
                        set,
                        self.busy,
                        |editor: &mut Self, stages, cx| {
                            editor
                                .draft
                                .extend(stages.into_iter().map(|definition| DraftStage {
                                    origin: None,
                                    definition,
                                }));
                            editor.changed(cx);
                        },
                        cx,
                    ));
                }
                list.into_any_element()
            }
        }
    }
}

impl Render for UpcomingStages {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ticket) = &self.ticket else {
            return div().into_any_element();
        };
        if ticket.state != TicketState::Active {
            return div().into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let first = usize::try_from(self.from_stage).unwrap_or(1);
        let count = self.draft.len();
        let mut rows = div().flex().flex_col();
        if self.draft.is_empty() && self.publication.is_none() {
            rows = rows.child(
                div()
                    .py_2()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(labels::UPCOMING_NONE),
            );
        }
        for (index, stage) in self.draft.iter().enumerate() {
            rows = rows.child(stage_row(
                index,
                first + index,
                count,
                &stage.definition,
                self.busy,
                |editor: &mut Self, from, to, cx| {
                    rearrange(&mut editor.draft, from, to);
                    editor.changed(cx);
                },
                cx,
            ));
        }
        if let Some(publication) = &self.publication {
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().min_w_0().truncate().child(theme::mono_text(
                        publication.step_name(self.from_stage + u32::try_from(count).unwrap_or(0)),
                    )))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(labels::UPCOMING_PUBLICATION),
                    )
                    .child(
                        Button::new("upcoming-remove-publication")
                            .label(project_labels::STAGE_REMOVE)
                            .ghost()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|editor, _, _, cx| {
                                editor.publication = None;
                                editor.changed(cx);
                            })),
                    ),
            );
        }
        let actions = div()
            .flex()
            .items_center()
            .gap_3()
            .pt_3()
            .child(
                Button::new("upcoming-add")
                    .label(labels::UPCOMING_ADD)
                    .outline()
                    .selected(self.adding)
                    .disabled(self.busy)
                    .on_click(cx.listener(|editor, _, _, cx| editor.open_flows(cx))),
            )
            .child(div().flex_1())
            .when(self.dirty, |actions| {
                actions
                    .child(
                        Button::new("upcoming-discard")
                            .label(labels::UPCOMING_DISCARD)
                            .ghost()
                            .disabled(self.busy)
                            .on_click(cx.listener(|editor, _, _, cx| editor.reset(cx))),
                    )
                    .child(
                        Button::new("upcoming-save")
                            .label(labels::UPCOMING_SAVE)
                            .primary()
                            .disabled(self.busy)
                            .on_click(cx.listener(|editor, _, _, cx| editor.save(cx))),
                    )
            });
        div()
            .flex()
            .flex_col()
            .child(layout::section_header(labels::UPCOMING_STAGES, cx))
            .child(rows)
            .child(actions)
            .children(self.adding.then(|| self.flow_picker(cx)))
            .children(
                self.busy
                    .then(|| layout::loading_line(labels::UPCOMING_SAVING, cx)),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().pt_2().text_color(cx.theme().danger).child(error)),
            )
            .into_any_element()
    }
}
