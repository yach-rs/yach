use std::collections::HashMap;

use aves::flow::{FlowExecutionSnapshot, ListTerminalExecutionsInput, dispatch_list_terminal_executions};
use aves::machine::{
    MachineStatus,
    messages::{ReadMachineStatusInput, dispatch_read_machine_status},
};
use gpui::prelude::FluentBuilder as _;
use gpui::{AppContext as _, Context, Entity, ParentElement as _, Styled as _, Task, Window, div};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName,
    button::ButtonVariants as _,
    input::{Input, InputState},
};

use crate::application_ui::{components::Button, labels::workshop as labels, shell::services::DomainServices, theme};
use crate::project::{ListProjectsInput, Project, dispatch_list_projects};
use crate::publishing::{ConfigurationFacts, ListProfilesInput, dispatch_list_profiles};
use crate::ticket::ProjectId;
use crate::user::WorkshopRoom;
use crate::utils::events::YachBroadcast;
use crate::workshop::{
    DismissSuggestionInput, EvidenceReference, IntentRow, IntentState, LinkRow, ListWorkshopFinishedWorkInput,
    ListWorkshopIntentsInput, ListWorkshopLinksInput, ListWorkshopProjectPatchesInput, ListWorkshopResearchersInput,
    ListWorkshopSuggestionsInput, ListWorkshopTrialsInput, ListWorkshopWorkInput, ProjectPatchRow, StartIntentInput,
    StartSuggestedIntentInput, SuggestionKind, SuggestionRow, SuggestionState, TrialRow, WorkItemRow,
    dispatch_list_workshop_finished_work, dispatch_list_workshop_intents, dispatch_list_workshop_links,
    dispatch_list_workshop_project_patches, dispatch_list_workshop_researchers, dispatch_list_workshop_suggestions,
    dispatch_list_workshop_trials, dispatch_list_workshop_work,
};

use super::{WorkshopPage, WorkshopPageEvent};

const ROOMS: [(WorkshopRoom, &str, &str); 5] = [
    (WorkshopRoom::Stages, "floor-stages", labels::STAGES),
    (WorkshopRoom::Tasks, "floor-tasks", labels::TASKS),
    (WorkshopRoom::Publication, "floor-publication", labels::PUBLICATION),
    (WorkshopRoom::Context, "floor-context", labels::CONTEXT),
    (WorkshopRoom::Terrain, "floor-terrain", labels::TERRAIN),
];

#[derive(Clone)]
pub(super) struct FloorData {
    pub(super) intents: Vec<IntentRow>,
    suggestions: Vec<SuggestionRow>,
    pub(super) trials: Vec<TrialRow>,
    pub(super) work: Vec<WorkItemRow>,
    pub(super) links: Vec<LinkRow>,
    pub(super) projects: Vec<Project>,
    pub(super) patches: Result<Vec<ProjectPatchRow>, ()>,
    pub(super) terminal_executions: Result<Vec<FlowExecutionSnapshot>, ()>,
    pub(super) machine_status: Result<MachineStatus, ()>,
    pub(super) publication_facts: HashMap<String, Result<Vec<(String, ConfigurationFacts)>, ()>>,
}

pub(super) struct Floor {
    pub(super) domains: Option<DomainServices>,
    pub(super) data: Option<Result<FloorData, ()>>,
    pub(super) readiness: HashMap<String, Result<crate::workshop::ReadinessReport, ()>>,
    pub(super) patch_confirmation: Option<uuid::Uuid>,
    pub(super) patch_errors: HashMap<uuid::Uuid, String>,
    pub(super) patch_busy: Option<uuid::Uuid>,
    generation: u64,
    pub(super) room: WorkshopRoom,
    pub(super) input: Option<Entity<InputState>>,
    pub(super) busy: bool,
    pub(super) failed: bool,
    pub(super) dismiss_failed: bool,
    _watch: Option<Task<()>>,
}

impl Floor {
    pub(super) fn new(domains: Option<DomainServices>, cx: &mut Context<WorkshopPage>) -> Self {
        let watch = domains.as_ref().map(|domains| {
            let mut events = domains.subscribe();
            cx.spawn(async move |weak, cx| {
                loop {
                    match events.recv().await {
                        Ok(
                            YachBroadcast::Workshop(_)
                            | YachBroadcast::Flow(_)
                            | YachBroadcast::Publishing(_)
                            | YachBroadcast::Machine(_),
                        )
                        | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if weak.update(cx, |page, cx| page.refresh_floor(cx)).is_err() {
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
            data: None,
            readiness: HashMap::new(),
            patch_confirmation: None,
            patch_errors: HashMap::new(),
            patch_busy: None,
            generation: 0,
            room: WorkshopRoom::Stages,
            input: None,
            busy: false,
            failed: false,
            dismiss_failed: false,
            _watch: watch,
        }
    }
}

impl WorkshopPage {
    pub(super) fn refresh_floor(&mut self, cx: &mut Context<Self>) {
        use crate::workshop::AppliedTarget;

        let Some(domains) = self.floor.domains.clone() else {
            self.floor.data = Some(Err(()));
            return;
        };
        self.floor.generation = self.floor.generation.wrapping_add(1);
        let generation = self.floor.generation;
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            let intents = dispatch_list_workshop_intents(&requests, ListWorkshopIntentsInput {})
                .await
                .map_err(|_| ())?
                .intents;
            let suggestions = dispatch_list_workshop_suggestions(&requests, ListWorkshopSuggestionsInput {})
                .await
                .map_err(|_| ())?
                .suggestions;
            let trials = dispatch_list_workshop_trials(&requests, ListWorkshopTrialsInput { intent_id: None })
                .await
                .map_err(|_| ())?
                .trials;
            let work = dispatch_list_workshop_work(&requests, ListWorkshopWorkInput { room: None })
                .await
                .map_err(|_| ())?
                .items;
            let links = dispatch_list_workshop_links(
                &requests,
                ListWorkshopLinksInput {
                    project_id: None,
                    room: None,
                },
            )
            .await
            .map_err(|_| ())?
            .links;
            let has_applied_task = links.iter().any(|link| {
                !link.detached
                    && matches!(&link.target, Some(AppliedTarget::Tasks(_)))
                    && work
                        .iter()
                        .any(|item| item.room == WorkshopRoom::Tasks && item.id == link.work_item_id)
            });
            let terminal_executions = if has_applied_task {
                dispatch_list_terminal_executions(&requests, ListTerminalExecutionsInput {})
                    .await
                    .map(|output| output.executions)
                    .map_err(|_| ())
            } else {
                Ok(Vec::new())
            };
            let projects = dispatch_list_projects(&requests, ListProjectsInput {})
                .await
                .map_err(|_| ())?
                .projects;
            let machine_status = dispatch_read_machine_status(&requests, ReadMachineStatusInput {})
                .await
                .map(|output| output.status)
                .map_err(|_| ());
            let mut publication_facts = HashMap::new();
            for link in links
                .iter()
                .filter(|link| !link.detached && matches!(&link.target, Some(AppliedTarget::Publication { .. })))
            {
                if publication_facts.contains_key(&link.project_id) {
                    continue;
                }
                let result = dispatch_list_profiles(
                    &requests,
                    ListProfilesInput {
                        project_id: Some(ProjectId(link.project_id.clone())),
                    },
                )
                .await
                .map_err(|_| ())
                .map(|output| {
                    output
                        .facts
                        .into_iter()
                        .filter_map(|fact| {
                            output
                                .profiles
                                .iter()
                                .find(|profile| profile.id == fact.profile_id && profile.provider == fact.provider)
                                .map(|profile| (profile.name.clone(), fact))
                        })
                        .collect()
                });
                publication_facts.insert(link.project_id.clone(), result);
            }
            let patches = dispatch_list_workshop_project_patches(
                &requests,
                ListWorkshopProjectPatchesInput {
                    project_id: None,
                    status: None,
                },
            )
            .await
            .map(|output| output.patches)
            .map_err(|_| ());
            dispatch_list_workshop_finished_work(&requests, ListWorkshopFinishedWorkInput { project_id: None })
                .await
                .map_err(|_| ())?;
            dispatch_list_workshop_researchers(&requests, ListWorkshopResearchersInput {})
                .await
                .map_err(|_| ())?;
            Ok(FloorData {
                intents,
                suggestions,
                trials,
                work,
                links,
                projects,
                patches,
                terminal_executions,
                machine_status,
                publication_facts,
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |page, cx| {
                if page.floor.generation == generation {
                    page.floor.data = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn start_floor_intent(&mut self, suggestion_id: Option<String>, cx: &mut Context<Self>) {
        let Some(domains) = self.floor.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.floor.failed = true;
            cx.notify();
            return;
        };
        let objective = self
            .floor
            .input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if suggestion_id.is_none() && objective.is_empty() {
            return;
        }
        let room = self.floor.room;
        self.floor.busy = true;
        self.floor.failed = false;
        let task = domains.runtime.spawn(async move {
            if let Some(suggestion_id) = suggestion_id {
                service
                    .start_suggested_intent(StartSuggestedIntentInput { suggestion_id })
                    .await
                    .map(|_| ())
                    .map_err(|_| ())
            } else {
                service
                    .start_intent(StartIntentInput { room, objective })
                    .await
                    .map(|_| ())
                    .map_err(|_| ())
            }
        });
        cx.spawn(async move |weak, cx| {
            let ok = matches!(task.await, Ok(Ok(())));
            let _ = weak.update(cx, |page, cx| {
                page.floor.busy = false;
                page.floor.failed = !ok;
                if ok {
                    page.refresh_floor(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Dismisses one open tweak; the floor refreshes from the Workshop broadcast.
    pub(super) fn dismiss_floor_suggestion(&mut self, suggestion_id: String, cx: &mut Context<Self>) {
        let Some(domains) = self.floor.domains.clone() else {
            self.floor.dismiss_failed = true;
            cx.notify();
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.floor.dismiss_failed = true;
            cx.notify();
            return;
        };
        self.floor.busy = true;
        self.floor.dismiss_failed = false;
        let task = domains.runtime.spawn(async move {
            service
                .dismiss_suggestion(DismissSuggestionInput { suggestion_id })
                .await
                .map(|_| ())
                .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let ok = matches!(task.await, Ok(Ok(())));
            let _ = weak.update(cx, |page, cx| {
                page.floor.busy = false;
                page.floor.dismiss_failed = !ok;
                page.refresh_floor(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_floor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let input = self
            .floor
            .input
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx)))
            .clone();
        let mut suggestions = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(theme::section_heading(labels::FLOOR_SUGGESTIONS));
        let mut tweaks = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(theme::section_heading(labels::FLOOR_TWEAKS));
        let mut done = div()
            .flex()
            .flex_col()
            .gap_2()
            .mt_4()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(theme::section_heading(labels::FLOOR_DONE));
        match &self.floor.data {
            None => suggestions = suggestions.child(labels::FLOOR_LOADING),
            Some(Err(())) => suggestions = suggestions.child(labels::FLOOR_FAILED),
            Some(Ok(data)) => {
                let mut suggestion_count = 0;
                let mut tweak_count = 0_usize;
                for (room, _, room_label) in ROOMS {
                    for row in data
                        .suggestions
                        .iter()
                        .filter(|row| row.room == room && row.state == SuggestionState::Open)
                    {
                        let id = row.id.clone();
                        let mut header = div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(row.objective.clone()))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(room_label),
                            );
                        if let Some(author) = row
                            .attribution
                            .agent
                            .as_ref()
                            .filter(|author| !author.is_empty())
                        {
                            header = header.child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(labels::FLOOR_ATTRIBUTION)
                                    .child(author.clone()),
                            );
                        }
                        let button_id = gpui::ElementId::Name(id.clone().into());
                        if row.kind == SuggestionKind::Intent {
                            let suggestion_id = id.clone();
                            header = header.child(
                                Button::new(button_id.clone())
                                    .label(labels::FLOOR_START)
                                    .ghost()
                                    .disabled(self.floor.busy)
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.start_floor_intent(Some(suggestion_id.clone()), cx)
                                    })),
                            );
                        }
                        let mut card = div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_2()
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(header);
                        if !row.evidence.is_empty() {
                            card = card.child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(labels::FLOOR_EVIDENCE),
                            );
                        }
                        for evidence in &row.evidence {
                            card = match evidence {
                                EvidenceReference::Ticket { project_id, ticket_id } => card
                                    .child(labels::EVIDENCE_TICKET)
                                    .child(project_id.clone())
                                    .child(ticket_id.clone()),
                                EvidenceReference::TaskJob {
                                    project_id,
                                    flow_id,
                                    execution_id,
                                } => card
                                    .child(labels::EVIDENCE_TASK_JOB)
                                    .child(project_id.clone())
                                    .child(flow_id.to_string())
                                    .child(execution_id.clone()),
                                EvidenceReference::Session { session_id } => card
                                    .child(labels::EVIDENCE_SESSION)
                                    .child(session_id.clone()),
                            };
                        }
                        match row.kind {
                            SuggestionKind::Tweak => {
                                tweak_count += 1;
                                let not_now_id = id.clone();
                                card = card
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(
                                                Button::new(button_id)
                                                    .label(labels::FLOOR_ACCEPT)
                                                    .primary()
                                                    .disabled(true),
                                            )
                                            .child(
                                                Button::new(("tweak-not-now", tweak_count))
                                                    .label(labels::FLOOR_NOT_NOW)
                                                    .ghost()
                                                    .disabled(self.floor.busy)
                                                    .on_click(cx.listener(move |page, _, _, cx| {
                                                        page.dismiss_floor_suggestion(not_now_id.clone(), cx)
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(labels::FLOOR_TWEAK_UNAVAILABLE),
                                    );
                                tweaks = tweaks.child(card);
                            }
                            SuggestionKind::Intent => {
                                suggestion_count += 1;
                                suggestions = suggestions.child(card);
                            }
                        }
                    }
                }
                if suggestion_count == 0 {
                    suggestions = suggestions.child(labels::FLOOR_NO_SUGGESTIONS);
                }
                if tweak_count == 0 {
                    tweaks = tweaks.child(labels::FLOOR_NO_TWEAKS);
                }
                let finished: Vec<_> = data
                    .intents
                    .iter()
                    .filter(|row| matches!(row.state, IntentState::Won | IntentState::Accepted))
                    .collect();
                if finished.is_empty() {
                    done = done.child(labels::FLOOR_NO_FINISHED);
                }
                for intent in finished {
                    let room_label = ROOMS
                        .iter()
                        .find(|(room, _, _)| *room == intent.room)
                        .map(|(_, _, label)| *label)
                        .unwrap_or(labels::FLOOR);
                    let mut row = div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .p_2()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(Icon::new(IconName::Check))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(room_label),
                        )
                        .child(intent.objective.clone());
                    for item in &data.work {
                        for revision in &item.revisions {
                            if revision.trial_id.as_ref().is_some_and(|id| {
                                data.trials
                                    .iter()
                                    .any(|trial| &trial.id == id && trial.intent_id == intent.id)
                            }) {
                                row = row
                                    .child(labels::FLOOR_REVISION)
                                    .child(labels::floor_revision(&item.id, revision.revision));
                            }
                        }
                    }
                    done = done.child(row);
                }
            }
        }
        let mut choices = div().flex().flex_wrap().gap_2();
        let mut researchers = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap_2();
        for (room, id, label) in ROOMS {
            let icon = match room {
                WorkshopRoom::Stages => IconName::Network,
                WorkshopRoom::Tasks => IconName::Cpu,
                WorkshopRoom::Publication => IconName::ArrowUp,
                WorkshopRoom::Context => IconName::BookOpen,
                WorkshopRoom::Terrain => IconName::HardDrive,
            };
            let button = Button::new(id)
                .label(label)
                .outline()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.floor.room = room;
                    cx.notify();
                }));
            choices = choices.child(if self.floor.room == room {
                button.primary()
            } else {
                button
            });
            researchers = researchers.child(
                Button::new(gpui::ElementId::Name(room.as_str().into()))
                    .label(label)
                    .icon(icon)
                    .outline()
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(WorkshopPageEvent::CallResearcher { room }))),
            );
        }
        let narrow = window.bounds().size.width.as_f32() < 900.0;
        let start_intent = div()
            .flex()
            .flex_col()
            .gap_2()
            .mt_4()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(theme::section_heading(labels::FLOOR_START_INTENT))
            .child(choices)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&input).aria_label(labels::FLOOR_OBJECTIVE)),
                    )
                    .child(
                        Button::new("floor-start-intent")
                            .label(labels::FLOOR_START)
                            .primary()
                            .disabled(self.floor.busy)
                            .on_click(cx.listener(|page, _, _, cx| page.start_floor_intent(None, cx))),
                    ),
            );
        let columns = div()
            .flex()
            .when(narrow, |view| view.flex_col())
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(suggestions)
                    .child(done)
                    .child(start_intent),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(!narrow, |view| view.pl_4().border_l_1().border_color(cx.theme().border))
                    .when(narrow, |view| view.pt_3().border_t_1().border_color(cx.theme().border))
                    .child(tweaks),
            );
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(columns)
            .when(self.floor.failed, |view| view.child(labels::FLOOR_START_FAILED))
            .when(self.floor.dismiss_failed, |view| {
                view.child(labels::FLOOR_NOT_NOW_FAILED)
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(theme::section_heading(labels::FLOOR_RESEARCHERS))
                    .child(researchers)
                    .child(
                        Button::new("workshop-bills")
                            .label(labels::FLOOR_BILLS)
                            .link()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(WorkshopPageEvent::OpenAllBills))),
                    ),
            )
    }
}
