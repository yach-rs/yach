use std::rc::Rc;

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
    ChildSource, CreateJustDoItInput, CreateTicketInput, InstructionEligibility, LaunchCurrentStageInput, ProjectId,
    SequenceDefinition, StageDefinition, TicketError, TicketId, dispatch_create_just_do_it, dispatch_create_ticket,
    dispatch_launch_current_stage, instruction_eligibility,
};
use hades::utils::config::{load_last_chat_provider, save_last_chat_provider};
use hades::workshop::{ListLinkedStageDefinitionsInput, dispatch_list_linked_stage_definitions};
use {
    crate::application::shell::services::DomainServices, crate::components::Button, crate::components::InputEvent,
    crate::labels::dashboard as labels,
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
    NoneEligible,
    Ready(Vec<StageDefinition>),
}

/// Retained, project-scoped dashboard composer.
pub(crate) struct BuildBox {
    domains: Option<DomainServices>,
    project: Option<(ProjectId, String)>,
    input: Entity<TextareaState>,
    draft: String,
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
            self.draft.clear();
            self.creation_key = None;
            self.error = None;
            self.clear_input = false;
            self.flow_open = false;
            self.flow_generation = self.flow_generation.wrapping_add(1);
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.project = project;
        let placeholder = labels::build_placeholder(self.project.as_ref().map_or("", |(_, name)| name));
        self.input
            .update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        cx.notify();
    }

    fn start(&mut self, stage: Option<StageDefinition>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(domains), Some((project, _))) = (self.domains.clone(), self.project.clone()) else {
            return;
        };
        if self.busy || self.draft.trim().is_empty() {
            return;
        }
        let instruction = self.draft.clone();
        let title = labels::short_title(&instruction);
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
                stage,
            )
            .await
        });
        self.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |this, window, cx| match result {
                Ok(LaunchResult::ChooseProvider) if this.generation == generation => {
                    let target = cx.entity().downgrade();
                    let completion: SeededCompletion = Rc::new(move |outcome, cx| {
                        let _ = target.update(cx, |this, cx| this.seeded_complete(generation, outcome, cx));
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
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_list_linked_stage_definitions(&requests, ListLinkedStageDefinitionsInput { project_id: project.0 })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.flow_generation != generation {
                    return;
                }
                this.flows = match result {
                    Ok(Ok(output)) if output.definitions.is_empty() => FlowList::Empty,
                    Ok(Ok(output)) => {
                        let eligible: Vec<_> = output
                            .definitions
                            .into_iter()
                            .filter(|stage| {
                                matches!(&stage.child, ChildSource::Pinned { definition, .. }
                                if matches!(instruction_eligibility(definition), InstructionEligibility::Eligible))
                            })
                            .collect();
                        if eligible.is_empty() {
                            FlowList::NoneEligible
                        } else {
                            FlowList::Ready(eligible)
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

    fn seeded_complete(&mut self, generation: u64, outcome: SeededOutcome, cx: &mut Context<Self>) {
        self.busy = false;
        if self.generation == generation {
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
    stage: Option<StageDefinition>,
) -> LaunchResult {
    let (ticket, provider) = if let Some(stage) = stage {
        let created = dispatch_create_ticket(
            requests,
            CreateTicketInput {
                project_id: project.0,
                title,
                entries: vec![SequenceDefinition::Stage { stage }],
                publication_pin: None,
                work_instruction: Some(instruction),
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
    let error = result.err().filter(|_| !needs_approval)
    .map(|error| {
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
                    FlowList::NoneEligible => menu = menu.child(labels::FLOWS_NONE_ELIGIBLE),
                    FlowList::Ready(stages) => {
                        for (index, stage) in stages.iter().enumerate() {
                            let stage = stage.clone();
                            let label = SequenceDefinition::Stage { stage: stage.clone() }
                                .with_step_name(1)
                                .step_name(1);
                            let target = weak.clone();
                            menu = menu.child(Button::new(("build-flow", index)).label(label).on_click(
                                move |_, window, cx| {
                                    let _ = target.update(cx, |this, cx| this.start(Some(stage.clone()), window, cx));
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
