use std::{collections::HashMap, rc::Rc};

use aves::bus::BusRpcContext;
use corv::{ListProvidersInput, dispatch_list_providers};
use gpui::{
    Anchor, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Task, Window, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Textarea, TextareaState},
    popover::Popover,
};
use uuid::Uuid;

use crate::ticket::just_do_it::{SeededCompletion, SeededOutcome};
use hades::ticket::{
    CreateJustDoItInput, CreateTicketInput, LaunchCurrentStageInput, ProjectId, SequenceDefinition, TicketError,
    TicketId, dispatch_create_just_do_it, dispatch_create_ticket, dispatch_launch_current_stage,
};
use hades::utils::config::{load_last_chat_provider, save_last_chat_provider};
use hades::workshop::{JUST_DO_IT_SET, LinkedStageSet};
use {
    crate::application::shell::services::DomainServices, crate::components::Button, crate::components::InputEvent,
    crate::components::project_store::stored_linked_sets, crate::labels::dashboard as labels,
};

/// Requests delegated to the dashboard and shell.
pub(crate) enum BuildBoxEvent {
    OpenTicket {
        ticket: TicketId,
        launch_failed: bool,
    },
    ProviderSaveFailed,
    ChooseProvider {
        project: ProjectId,
        title: String,
        instruction: String,
        creation_key: String,
        completion: SeededCompletion,
    },
}

enum LaunchResult {
    ChooseProvider,
    Failed(String, bool),
    Created(TicketId, Option<String>, bool, bool),
}

#[derive(Clone)]
enum FlowList {
    Loading,
    Failed,
    Empty,
    /// The project's linked phase sets, without Just do it, which has its own button.
    Ready(Vec<LinkedStageSet>),
}

/// Retained, project-scoped dashboard composer.
pub(crate) struct BuildBox {
    domains: Option<DomainServices>,
    project: Option<(ProjectId, String)>,
    input: Entity<TextareaState>,
    draft: String,
    parked_drafts: HashMap<ProjectId, (String, Option<String>)>,
    creation_key: Option<String>,
    error: Option<String>,
    busy: bool,
    generation: u64,
    clear_input: bool,
    flow_open: bool,
    flows: FlowList,
    flow_generation: u64,
    _input_events: Subscription,
    task: Option<Task<()>>,
}

impl EventEmitter<BuildBoxEvent> for BuildBox {}

impl BuildBox {
    /// Creates a composer whose backend calls run on the supplied Tokio runtime.
    pub(crate) fn new(domains: Option<DomainServices>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextareaState::new(window, cx));
        let input_events = cx.subscribe(&input, |this: &mut Self, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.draft = input.read(cx).value().to_string();
                this.clear_input = false;
                this.creation_key = None;
                this.error = None;
                cx.notify();
            }
        });
        Self {
            domains,
            project: None,
            input,
            draft: String::new(),
            parked_drafts: HashMap::new(),
            creation_key: None,
            error: None,
            busy: false,
            generation: 0,
            clear_input: false,
            flow_open: false,
            flows: FlowList::Loading,
            flow_generation: 0,
            _input_events: input_events,
            task: None,
        }
    }

    /// Changes the selected project; refreshing the same project preserves its draft.
    pub(crate) fn set_project(
        &mut self,
        project: Option<(ProjectId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project.as_ref().map(|(id, _)| id) != project.as_ref().map(|(id, _)| id) {
            self.generation = self.generation.wrapping_add(1);
            let outgoing = (std::mem::take(&mut self.draft), self.creation_key.take());
            if let Some((id, _)) = &self.project
                && !outgoing.0.is_empty()
            {
                self.parked_drafts.insert(id.clone(), outgoing);
            }
            (self.draft, self.creation_key) = project
                .as_ref()
                .and_then(|(id, _)| self.parked_drafts.remove(id))
                .unwrap_or_default();
            self.error = None;
            self.clear_input = false;
            self.flow_open = false;
            self.flow_generation = self.flow_generation.wrapping_add(1);
            let draft = self.draft.clone();
            self.input
                .update(cx, |input, cx| input.set_value(draft, window, cx));
        }
        self.project = project;
        let placeholder = labels::build_placeholder(self.project.as_ref().map_or("", |(_, name)| name));
        self.input
            .update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        cx.notify();
    }

    /// Creates a ticket titled by the entry: from `set` when one is chosen, otherwise a Just do it ticket.
    fn start(&mut self, set: Option<LinkedStageSet>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(domains), Some((project, _))) = (self.domains.clone(), self.project.clone()) else {
            return;
        };
        if self.busy || self.draft.trim().is_empty() {
            return;
        }
        let instruction = self.draft.clone();
        let title = instruction.trim().to_owned();
        let key = self
            .creation_key
            .get_or_insert_with(|| Uuid::new_v4().to_string())
            .clone();
        let generation = self.generation;
        self.busy = true;
        self.flow_open = false;
        self.error = None;
        let requests = domains.requests.clone();
        let approval_domains = domains.clone();
        let project_id = project.clone();
        let submission_title = title.clone();
        let submission_instruction = instruction.clone();
        let submission_key = key.clone();
        let task = domains.runtime.spawn(async move {
            launch(
                &requests,
                project_id,
                submission_title,
                submission_instruction,
                submission_key,
                set,
            )
            .await
        });
        self.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |this, window, cx| match result {
                Ok(LaunchResult::ChooseProvider) if this.generation == generation => {
                    let target = cx.entity().downgrade();
                    let submitted_project = project.clone();
                    let submitted_key = key.clone();
                    let completion: SeededCompletion = Rc::new(move |outcome, cx| {
                        let _ = target.update(cx, |this, cx| {
                            this.seeded_complete(generation, &submitted_project, &submitted_key, outcome, cx);
                        });
                    });
                    cx.emit(BuildBoxEvent::ChooseProvider {
                        project,
                        title,
                        instruction,
                        creation_key: key,
                        completion,
                    });
                }
                Ok(LaunchResult::Created(ticket, error, saved, needs_approval)) => {
                    let generation = if this.is_current_submission(&project, &key) {
                        this.generation
                    } else {
                        generation
                    };
                    if error.is_none() {
                        this.clear_parked_submission(&project, &key);
                    }
                    cx.emit(BuildBoxEvent::OpenTicket {
                        ticket: ticket.clone(),
                        launch_failed: error.is_some(),
                    });
                    if needs_approval {
                        crate::project::workspace_setup::open(window, cx, approval_domains, project, Some(ticket));
                    }
                    if !saved {
                        cx.emit(BuildBoxEvent::ProviderSaveFailed);
                    }
                    this.finish(generation, error, window, cx);
                }
                Ok(LaunchResult::Failed(error, definitive)) => {
                    if definitive && this.generation == generation {
                        this.creation_key = None;
                    }
                    this.finish(generation, Some(error), window, cx);
                }
                Err(_) => this.finish(generation, Some(labels::LAUNCH_FAILED.to_owned()), window, cx),
                _ => {
                    this.busy = false;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn clear_parked_submission(&mut self, project: &ProjectId, key: &str) {
        if self
            .parked_drafts
            .get(project)
            .is_some_and(|(_, parked)| parked.as_deref() == Some(key))
        {
            self.parked_drafts.remove(project);
        }
    }

    fn is_current_submission(&self, project: &ProjectId, key: &str) -> bool {
        self.project.as_ref().is_some_and(|(id, _)| id == project) && self.creation_key.as_deref() == Some(key)
    }

    fn open_flows(&mut self, open: bool, cx: &mut Context<Self>) {
        self.flow_open = open;
        self.flow_generation = self.flow_generation.wrapping_add(1);
        if !open || self.busy || self.draft.trim().is_empty() {
            cx.notify();
            return;
        }
        let (Some(domains), Some((project, _))) = (self.domains.clone(), self.project.clone()) else {
            return;
        };
        self.flows = FlowList::Loading;
        let generation = self.flow_generation;
        let store = domains.store.clone();
        let task = domains
            .runtime
            .spawn(async move { stored_linked_sets(&store, &project.0).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.flow_generation != generation {
                    return;
                }
                this.flows = match result {
                    Ok(Ok(sets)) => {
                        let just_do_it = JUST_DO_IT_SET.to_string();
                        let sets: Vec<_> = sets
                            .into_iter()
                            .filter(|set| set.work_item_id != just_do_it)
                            .collect();
                        if sets.is_empty() {
                            FlowList::Empty
                        } else {
                            FlowList::Ready(sets)
                        }
                    }
                    _ => FlowList::Failed,
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn seeded_complete(
        &mut self,
        generation: u64,
        project: &ProjectId,
        key: &str,
        outcome: SeededOutcome,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        if matches!(&outcome, SeededOutcome::Created { launch_error: None }) {
            self.clear_parked_submission(project, key);
        }
        if self.generation == generation || self.is_current_submission(project, key) {
            match outcome {
                SeededOutcome::Cancelled => self.creation_key = None,
                SeededOutcome::Failed(error) => self.error = Some(error),
                SeededOutcome::Created {
                    launch_error: Some(error),
                } => self.error = Some(error),
                SeededOutcome::Created { launch_error: None } => {
                    self.draft.clear();
                    self.creation_key = None;
                    self.clear_input = true;
                }
            }
        }
        cx.notify();
    }

    fn finish(&mut self, generation: u64, error: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = false;
        if self.generation == generation {
            if let Some(error) = error {
                self.error = Some(error);
            } else {
                self.draft.clear();
                self.creation_key = None;
                self.input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        cx.notify();
    }
}

fn create_failure(error: TicketError) -> LaunchResult {
    let definitive = matches!(
        error,
        TicketError::InstructionIneligible
            | TicketError::InstructionIneligibleAtComposition
            | TicketError::StageRequired
            | TicketError::TitleRequired
            | TicketError::PublicationPositionInvalid
            | TicketError::PublicationPinMismatch
            | TicketError::NotFound
            | TicketError::ProjectNotFound
            | TicketError::StageNumberInvalid
    );
    let message = if matches!(
        error,
        TicketError::InstructionIneligible | TicketError::InstructionIneligibleAtComposition
    ) {
        labels::FLOW_INELIGIBLE.to_owned()
    } else {
        error.to_string()
    };
    LaunchResult::Failed(message, definitive)
}

async fn launch(
    requests: &BusRpcContext,
    project: ProjectId,
    title: String,
    instruction: String,
    key: String,
    set: Option<LinkedStageSet>,
) -> LaunchResult {
    let (ticket, provider) = if let Some(set) = set {
        let created = dispatch_create_ticket(
            requests,
            CreateTicketInput {
                project_id: project.0,
                title,
                entries: set
                    .stages
                    .into_iter()
                    .map(|stage| SequenceDefinition::Stage { stage })
                    .collect(),
                publication_pin: None,
                work_instruction: None,
                creation_key: Some(key),
            },
        )
        .await;
        match created {
            Ok(response) => (response.ticket, None),
            Err(error) => return create_failure(error),
        }
    } else {
        let provider = match load_last_chat_provider(requests).await {
            Ok(Some(provider)) => provider,
            Ok(None) => return LaunchResult::ChooseProvider,
            Err(error) => return LaunchResult::Failed(error.to_string(), false),
        };
        match dispatch_list_providers(requests, ListProvidersInput {}).await {
            Ok(providers)
                if providers
                    .providers
                    .iter()
                    .any(|item| item.provider_name == provider) => {}
            Ok(_) => return LaunchResult::ChooseProvider,
            Err(error) => return LaunchResult::Failed(error.to_string(), false),
        }
        let created = dispatch_create_just_do_it(
            requests,
            CreateJustDoItInput {
                project_id: project.0,
                title,
                creation_key: Some(key),
                work_instruction: Some(instruction),
            },
        )
        .await;
        match created {
            Ok(response) => (response.ticket, Some(provider)),
            Err(error) => return create_failure(error),
        }
    };
    let result = dispatch_launch_current_stage(
        requests,
        LaunchCurrentStageInput {
            ticket_id: ticket.id.clone(),
        },
    )
    .await;
    let needs_approval = matches!(&result, Err(TicketError::SetupNotApproved));
    let error = result.err().filter(|_| !needs_approval).map(|error| {
        if matches!(
            error,
            TicketError::InstructionIneligible | TicketError::InstructionIneligibleAtComposition
        ) {
            labels::FLOW_INELIGIBLE.to_owned()
        } else {
            error.to_string()
        }
    });
    let saved = match provider {
        Some(provider) if error.is_none() => save_last_chat_provider(requests, &provider).await.is_ok(),
        _ => true,
    };
    LaunchResult::Created(ticket.id, error, saved, needs_approval)
}

impl Render for BuildBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.clear_input {
            self.clear_input = false;
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        let disabled = self.busy || self.domains.is_none() || self.project.is_none() || self.draft.trim().is_empty();
        let weak = cx.weak_entity();
        let on_open = weak.clone();
        let flows = self.flows.clone();
        let picker = Popover::new("build-flow-picker")
            .anchor(Anchor::BottomRight)
            .open(self.flow_open)
            .on_open_change(move |open, _, cx| {
                let _ = on_open.update(cx, |this, cx| this.open_flows(*open, cx));
            })
            .trigger(
                Button::new("build-choose-flow")
                    .label(labels::CHOOSE_FLOW)
                    .outline()
                    .disabled(disabled),
            )
            .overlay_closable(true)
            .content(move |_, _, _| {
                let mut menu = div().flex().flex_col().gap_2();
                match &flows {
                    FlowList::Loading => menu = menu.child(labels::FLOWS_LOADING),
                    FlowList::Failed => menu = menu.child(labels::FLOWS_FAILED),
                    FlowList::Empty => menu = menu.child(labels::FLOWS_EMPTY),
                    FlowList::Ready(sets) => {
                        for (index, set) in sets.iter().enumerate() {
                            let set = set.clone();
                            let label = set.name.clone();
                            let target = weak.clone();
                            menu = menu.child(Button::new(("build-flow", index)).label(label).on_click(
                                move |_, window, cx| {
                                    let _ = target.update(cx, |this, cx| this.start(Some(set.clone()), window, cx));
                                },
                            ));
                        }
                    }
                }
                menu.into_any_element()
            });
        let content = div()
            .flex()
            .flex_col()
            .w_full()
            .h(px(112.0))
            .bg(cx
                .theme()
                .highlight_theme
                .style
                .editor_background
                .unwrap_or_else(|| cx.theme().input_background()))
            .border_1()
            .border_color(cx.theme().border)
            .rounded(px(2.0))
            .pt(px(16.0))
            .pr(px(12.0))
            .pb(px(12.0))
            .pl(px(18.0))
            .child(
                div().flex_1().min_h_0().child(
                    Textarea::new(&self.input)
                        .disabled(self.busy || self.project.is_none())
                        .appearance(false)
                        .text_size(px(16.0))
                        .w_full()
                        .h_full(),
                ),
            )
            .child(
                div().flex().justify_end().gap_2().child(picker).child(
                    Button::new("build-just-do-it")
                        .label(if self.busy {
                            labels::LAUNCHING
                        } else {
                            labels::JUST_DO_IT
                        })
                        .primary()
                        .px(px(18.0))
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, window, cx| this.start(None, window, cx))),
                ),
            );
        let mut dock = div()
            .w_full()
            .border_t_1()
            .border_color(cx.theme().border)
            .py(px(14.0))
            .child(content);
        if let Some(error) = &self.error {
            dock = dock.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::LAUNCH_FAILED)
                    .child(" ")
                    .child(error.clone()),
            );
        }
        dock
    }
}
