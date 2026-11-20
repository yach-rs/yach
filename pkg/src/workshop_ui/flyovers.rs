use gpui::{
    AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName,
    button::ButtonVariants as _,
    input::{Input, InputState},
};

use crate::application_ui::{components::Button, labels::workshop as labels, shell::services::DomainServices, theme};
use crate::ticket::{
    CapabilitySubject, ListTicketViewsInput, ProjectId, ResolveCapabilityAssignmentInput, TicketReadView,
    dispatch_list_ticket_views, dispatch_resolve_capability_assignment,
};
use crate::user::{GetUserStateInput, WorkshopRoom, dispatch_get_user_state};
use crate::utils::events::YachBroadcast;
use crate::workshop::{
    IntentRow, ListWorkshopIntentsInput, ListWorkshopResearchersInput, ListWorkshopSuggestionsInput,
    ListWorkshopTrialsInput, OpenResearcherSessionInput, ResearcherRow, SuggestionKind, SuggestionRow, SuggestionState,
    TrialRow, TrialStatus, dispatch_list_workshop_intents, dispatch_list_workshop_researchers,
    dispatch_list_workshop_suggestions, dispatch_list_workshop_trials, dispatch_open_researcher_session,
};

use super::{WorkshopPage, WorkshopPageEvent, WorkshopSelection, researcher_offer};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Panel {
    Sonya,
    Researcher,
}

struct Data {
    sonya_project: Option<ProjectId>,
    tickets: Vec<TicketReadView>,
    suggestions: Vec<SuggestionRow>,
    intents: Vec<IntentRow>,
    trials: Vec<TrialRow>,
    researchers: Vec<ResearcherRow>,
    capabilities: Option<Vec<String>>,
}

pub(super) struct Flyovers {
    domains: Option<DomainServices>,
    panel: Option<Panel>,
    focus: FocusHandle,
    data: Option<Result<Data, ()>>,
    generation: u64,
    unavailable: bool,
    drafts: [Option<Entity<InputState>>; 6],
    sending: [bool; 6],
    sent: [bool; 6],
    send_errors: [Option<String>; 6],
    _watch: Option<Task<()>>,
}

impl Flyovers {
    pub(super) fn new(domains: Option<DomainServices>, cx: &mut Context<WorkshopPage>) -> Self {
        let watch = domains.as_ref().map(|domains| {
            let mut events = domains.subscribe();
            cx.spawn(async move |weak, cx| {
                loop {
                    match events.recv().await {
                        Ok(YachBroadcast::Workshop(_))
                        | Ok(YachBroadcast::Ticket(_))
                        | Ok(YachBroadcast::User(_))
                        | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if weak
                                .update(cx, |page, cx| page.refresh_flyover(cx))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        _ => {}
                    }
                }
            })
        });
        Self {
            domains,
            panel: None,
            focus: cx.focus_handle(),
            data: None,
            generation: 0,
            unavailable: false,
            drafts: Default::default(),
            sending: [false; 6],
            sent: [false; 6],
            send_errors: Default::default(),
            _watch: watch,
        }
    }

    pub(super) fn close(&mut self) {
        self.panel = None;
    }
}

fn researcher_name(room: WorkshopRoom) -> &'static str {
    match room {
        WorkshopRoom::Stages => labels::STAGE_RESEARCHER_NAME,
        WorkshopRoom::Tasks => labels::TASK_RESEARCHER_NAME,
        WorkshopRoom::Publication => labels::PUBLICATION_RESEARCHER_NAME,
        WorkshopRoom::Context => labels::CONTEXT_RESEARCHER_NAME,
        WorkshopRoom::Terrain => labels::TERRAIN_RESEARCHER_NAME,
    }
}

fn researcher_id(room: WorkshopRoom) -> &'static str {
    match room {
        WorkshopRoom::Stages => "stage-researcher",
        WorkshopRoom::Tasks => "task-researcher",
        WorkshopRoom::Publication => "publication-researcher",
        WorkshopRoom::Context => "context-researcher",
        WorkshopRoom::Terrain => "terrain-researcher",
    }
}

fn trial_status(status: TrialStatus) -> &'static str {
    match status {
        TrialStatus::Pending => labels::FLYOVER_PENDING,
        TrialStatus::Running => labels::FLYOVER_TRIAL_RUNNING,
        TrialStatus::Succeeded => labels::FLYOVER_SUCCEEDED,
        TrialStatus::Failed => labels::FLYOVER_FAILED,
        TrialStatus::Inconclusive => labels::FLYOVER_INCONCLUSIVE,
        TrialStatus::Uncertain => labels::FLYOVER_UNCERTAIN,
    }
}

impl WorkshopPage {
    pub(crate) fn workshop_send_finished(
        &mut self,
        room: Option<WorkshopRoom>,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let index = room.map_or(0, |room| super::room_index(room) + 1);
        self.flyovers.sending[index] = false;
        match result {
            Ok(()) => {
                self.flyovers.sent[index] = true;
                self.flyovers.send_errors[index] = None;
            }
            Err(error) => self.flyovers.send_errors[index] = Some(error),
        }
        cx.notify();
    }

    fn send_flyover_message(&mut self, room: Option<WorkshopRoom>, cx: &mut Context<Self>) {
        let index = room.map_or(0, |room| super::room_index(room) + 1);
        if self.flyovers.sending[index] {
            return;
        }
        let Some(input) = &self.flyovers.drafts[index] else {
            return;
        };
        let text = input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.flyovers.sending[index] = true;
        self.flyovers.send_errors[index] = None;
        cx.emit(match room {
            Some(room) => WorkshopPageEvent::SendResearcherMessage { room, text },
            None => WorkshopPageEvent::SendSonyaMessage { text },
        });
        cx.notify();
    }
    fn open_flyover(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        self.flyovers.panel = Some(panel);
        self.flyovers.unavailable = false;
        self.flyovers.data = None;
        window.focus(&self.flyovers.focus, cx);
        self.refresh_flyover(cx);
        cx.notify();
    }

    fn refresh_flyover(&mut self, cx: &mut Context<Self>) {
        if self.flyovers.panel.is_none() {
            return;
        }
        let Some(domains) = self.flyovers.domains.clone() else {
            self.flyovers.data = Some(Err(()));
            cx.notify();
            return;
        };
        let room = self.researcher_room();
        self.flyovers.generation = self.flyovers.generation.wrapping_add(1);
        let generation = self.flyovers.generation;
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            let sonya_project = dispatch_get_user_state(&requests, GetUserStateInput {})
                .await
                .map_err(|_| ())?
                .state
                .sonya_project_id;
            let tickets = dispatch_list_ticket_views(&requests, ListTicketViewsInput { project_id: None })
                .await
                .map_err(|_| ())?
                .tickets;
            let suggestions = dispatch_list_workshop_suggestions(&requests, ListWorkshopSuggestionsInput {})
                .await
                .map_err(|_| ())?
                .suggestions;
            let intents = dispatch_list_workshop_intents(&requests, ListWorkshopIntentsInput {})
                .await
                .map_err(|_| ())?
                .intents;
            let trials = dispatch_list_workshop_trials(&requests, ListWorkshopTrialsInput { intent_id: None })
                .await
                .map_err(|_| ())?
                .trials;
            let researchers = dispatch_list_workshop_researchers(&requests, ListWorkshopResearchersInput {})
                .await
                .map_err(|_| ())?
                .researchers;
            let capabilities = if let Some(researcher) = researchers.iter().find(|row| row.room == room) {
                dispatch_resolve_capability_assignment(
                    &requests,
                    ResolveCapabilityAssignmentInput {
                        project_id: researcher.project_id.clone(),
                        subject: CapabilitySubject::Agent(researcher_id(room).to_owned()),
                    },
                )
                .await
                .ok()
                .map(|output| {
                    output
                        .permission_sets
                        .into_iter()
                        .map(|set| set.name)
                        .collect()
                })
            } else {
                None
            };
            Ok(Data {
                sonya_project,
                tickets,
                suggestions,
                intents,
                trials,
                researchers,
                capabilities,
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |page, cx| {
                if page.flyovers.generation == generation && page.flyovers.panel.is_some() {
                    page.flyovers.data = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open_researcher_project(&mut self, room: WorkshopRoom, cx: &mut Context<Self>) {
        if let Some(project_id) = self
            .flyovers
            .data
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .and_then(|data| data.researchers.iter().find(|row| row.room == room))
            .map(|row| row.project_id.clone())
        {
            cx.emit(WorkshopPageEvent::OpenProject {
                project_id: ProjectId(project_id),
            });
            return;
        }
        let Some(domains) = self.flyovers.domains.clone() else {
            self.flyovers.unavailable = true;
            cx.notify();
            return;
        };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_open_researcher_session(&requests, OpenResearcherSessionInput { room }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| match result {
                Ok(Ok(output)) => cx.emit(WorkshopPageEvent::OpenProject {
                    project_id: ProjectId(output.session.project_id),
                }),
                _ => {
                    page.flyovers.unavailable = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn flyover_toolbar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut toolbar = div()
            .id("workshop-toolbar-actions")
            .flex()
            .items_center()
            .gap_2();
        toolbar = toolbar.child(
            Button::new("workshop-sonya-chip")
                .label(labels::FLYOVER_SONYA)
                .outline()
                .on_click(cx.listener(|page, _, window, cx| page.open_flyover(Panel::Sonya, window, cx))),
        );
        if let WorkshopSelection::Room(room) = self.selection {
            toolbar = toolbar.child(
                Button::new("workshop-researcher-chip")
                    .label(researcher_name(room))
                    .outline()
                    .on_click(cx.listener(|page, _, window, cx| page.open_flyover(Panel::Researcher, window, cx))),
            );
        }
        toolbar
    }

    pub(super) fn render_flyover(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let panel = self.flyovers.panel?;
        let room = self.researcher_room();
        let target = (panel == Panel::Researcher).then_some(room);
        let index = target.map_or(0, |room| super::room_index(room) + 1);
        let placeholder = if target.is_some() {
            researcher_offer(room)
        } else {
            labels::FLYOVER_ASK_SONYA
        };
        let input = self.flyovers.drafts[index]
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)))
            .clone();
        if self.flyovers.sent[index] {
            input.update(cx, |input, cx| input.set_value(String::new(), window, cx));
            self.flyovers.sent[index] = false;
        }
        let width = (window.bounds().size.width.as_f32() * 0.4)
            .clamp(540.0, 800.0)
            .min(window.bounds().size.width.as_f32() * 0.92);
        let mut content = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(theme::ticket_heading(if panel == Panel::Sonya {
                labels::FLYOVER_SONYA
            } else {
                researcher_name(room)
            }));
        if panel == Panel::Sonya {
            content = content.child(labels::FLYOVER_SONYA_ROLE);
        }
        match &self.flyovers.data {
            None => content = content.child(labels::FLYOVER_LOADING),
            Some(Err(())) => content = content.child(labels::FLYOVER_UNAVAILABLE),
            Some(Ok(data)) if panel == Panel::Sonya => {
                if let Some(error) = &self.researcher_error {
                    content = content.child(error.clone());
                }
                if let Some(project_id) = data.sonya_project.clone() {
                    content = content.child(
                        Button::new("sonya-project")
                            .label(labels::FLYOVER_OPEN_SONYA_PROJECT)
                            .link()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(WorkshopPageEvent::OpenProject {
                                    project_id: project_id.clone(),
                                })
                            })),
                    );
                }
                content = content.child(theme::ticket_heading(labels::FLYOVER_ACROSS_PROJECTS));
                if data.tickets.is_empty() {
                    content = content.child(labels::FLYOVER_NONE);
                }
                for (index, ticket) in data.tickets.iter().enumerate() {
                    let project_id = ticket.ticket.project_id.clone();
                    content = content.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .p_2()
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(ticket.project_name.clone())
                            .child(ticket.ticket.title.clone())
                            .child(ticket.current_fact.text.clone())
                            .child(div().flex_1())
                            .child(
                                Button::new(("sonya-project-row", index))
                                    .label(labels::FLYOVER_GO)
                                    .link()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(WorkshopPageEvent::OpenProject {
                                            project_id: project_id.clone(),
                                        })
                                    })),
                            ),
                    );
                }
                content = content.child(theme::ticket_heading(labels::FLYOVER_SUGGESTIONS));
                let rows: Vec<_> = data
                    .suggestions
                    .iter()
                    .filter(|row| row.room == room && row.state == SuggestionState::Open)
                    .collect();
                if rows.is_empty() {
                    content = content.child(labels::FLYOVER_NONE);
                }
                for (index, row) in rows.into_iter().enumerate() {
                    let id = row.id.clone();
                    content =
                        content.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .p_2()
                                .border_1()
                                .border_color(cx.theme().border)
                                .child(div().flex_1().child(row.objective.clone()))
                                .child(
                                    Button::new(("flyover-try", index))
                                        .label(labels::FLYOVER_TRY)
                                        .link()
                                        .disabled(row.kind != SuggestionKind::Intent || self.floor.busy)
                                        .on_click(cx.listener(move |page, _, _, cx| {
                                            page.start_floor_intent(Some(id.clone()), cx)
                                        })),
                                ),
                        );
                }
                if self.floor.failed {
                    content = content.child(labels::FLOOR_START_FAILED);
                }
            }
            Some(Ok(data)) => {
                content = content.child(
                    Button::new("researcher-project")
                        .label(labels::FLYOVER_OPEN_RESEARCHER_PROJECT)
                        .link()
                        .disabled(self.flyovers.unavailable)
                        .on_click(cx.listener(move |page, _, _, cx| page.open_researcher_project(room, cx))),
                );
                if self.flyovers.unavailable {
                    content = content.child(labels::RESEARCHER_UNAVAILABLE);
                }
                if let Some(error) = &self.researcher_error {
                    content = content.child(error.clone());
                }
                content = content.child(theme::ticket_heading(labels::FLYOVER_CAN_USE));
                match &data.capabilities {
                    None => content = content.child(labels::FLYOVER_UNAVAILABLE),
                    Some(sets) if sets.is_empty() => content = content.child(labels::FLYOVER_NONE),
                    Some(sets) => {
                        for set in sets {
                            content = content.child(set.clone());
                        }
                    }
                }
                let rows: Vec<_> = data
                    .trials
                    .iter()
                    .filter_map(|trial| {
                        data.intents
                            .iter()
                            .find(|intent| intent.id == trial.intent_id && intent.room == room)
                            .map(|intent| (trial, intent))
                    })
                    .collect();
                content = content.child(theme::ticket_heading(labels::FLYOVER_RUNNING));
                if !rows
                    .iter()
                    .any(|(trial, _)| trial.status == TrialStatus::Running)
                {
                    content = content.child(labels::FLYOVER_NONE);
                }
                for (trial, intent) in rows
                    .iter()
                    .filter(|(trial, _)| trial.status == TrialStatus::Running)
                {
                    content = content.child(
                        div()
                            .child(intent.objective.clone())
                            .child(trial_status(trial.status)),
                    );
                }
                content = content.child(theme::ticket_heading(labels::FLYOVER_WEEK));
                let since = chrono::Utc::now().timestamp() - 7 * 24 * 60 * 60;
                if !rows.iter().any(|(trial, _)| trial.created_at >= since) {
                    content = content.child(labels::FLYOVER_NONE);
                }
                for (trial, intent) in rows.iter().filter(|(trial, _)| trial.created_at >= since) {
                    content = content.child(
                        div()
                            .child(intent.objective.clone())
                            .child(trial_status(trial.status)),
                    );
                }
            }
        }
        Some(
            div()
                .id("workshop-flyover-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(cx.theme().background.opacity(0.38))
                .on_click(cx.listener(|page, _, _, cx| {
                    page.flyovers.close();
                    cx.notify();
                }))
                .child(
                    div()
                        .id("workshop-flyover-panel")
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(px(width))
                        .p(px(24.0))
                        .flex()
                        .flex_col()
                        .bg(cx.theme().background)
                        .border_l_1()
                        .border_color(cx.theme().border)
                        .track_focus(&self.flyovers.focus)
                        .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                page.flyovers.close();
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div().w_full().flex().justify_end().child(
                                Button::new("workshop-flyover-close")
                                    .icon(IconName::Close)
                                    .accessibility_label(labels::FLYOVER_CLOSE)
                                    .ghost()
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        page.flyovers.close();
                                        cx.notify();
                                    })),
                            ),
                        )
                        .child(
                            div()
                                .id("workshop-flyover-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(content),
                        )
                        .children(
                            self.flyovers.send_errors[index]
                                .clone()
                                .map(|error| div().child(error)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .pt_3()
                                .child(
                                    div().flex_1().child(
                                        Input::new(&input)
                                            .aria_label(placeholder)
                                            .disabled(self.flyovers.sending[index]),
                                    ),
                                )
                                .child(
                                    Button::new("workshop-flyover-send")
                                        .label(labels::FLYOVER_SEND)
                                        .primary()
                                        .disabled(self.flyovers.sending[index])
                                        .on_click(
                                            cx.listener(move |page, _, _, cx| page.send_flyover_message(target, cx)),
                                        ),
                                ),
                        ),
                ),
        )
    }
}
