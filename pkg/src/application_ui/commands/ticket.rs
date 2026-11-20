//! Registered user decisions on the authoritative current ticket stage.

use aves::flow::FlowExecutionId;
use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use crate::application_runtime::Workspace;
use crate::application_ui::labels::project_view::ticket_share as share_labels;
use crate::application_ui::labels::tickets_commands as labels;
use crate::application_ui::shell::{YachUserInterface, services::DomainServices};
use crate::gate::{CastUserVoteInput, OverrideGateInput, StageRunBasis, VoteDecision};
use crate::project::{ListSonyaScopeSessionsInput, SonyaScope, dispatch_list_sonya_scope_sessions};
use crate::ticket::{
    ApprovalBehavior, ApproveStageInput, ChildSource, CurrentGateTargetInput, EntryStatus, GetTicketDetailInput,
    ProjectId, RequestMessagingApprovalInput, RetryReviewInput, SequenceDefinition, TicketDetail, TicketEntry,
    TicketId, TicketState, dispatch_current_gate_target, dispatch_get_ticket_detail,
    dispatch_request_messaging_approval, dispatch_retry_review,
};
use crate::ticket_ui::begin_messaging_review;

use super::{
    COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection, install_handler,
};

pub(crate) const APPROVE_ID: &str = "yach.ticket.approve";
pub(crate) const MOVE_TO_ID: &str = "yach.ticket.move-to";
pub(crate) const DECLINE_ID: &str = "yach.ticket.decline";
pub(crate) const OVERRIDE_ID: &str = "yach.ticket.override";
pub(crate) const SHARE_ID: &str = "yach.ticket.share";

/// Prepared from an authoritative detail read, never from a rendering-time query.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GateControls {
    pub(crate) stage_number: u32,
    pub(crate) approve_enabled: bool,
    pub(crate) approve_reason: Option<&'static str>,
    pub(crate) approval_behavior: Option<ApprovalBehavior>,
    pub(crate) override_enabled: bool,
    pub(crate) decline_explanation: &'static str,
    pub(crate) decline_enabled: bool,
}

pub(crate) fn stage_run(entry: &TicketEntry) -> Option<StageRunBasis> {
    match &entry.definition {
        SequenceDefinition::Stage { stage } if matches!(stage.child, ChildSource::Conversation { .. }) => {
            Some(StageRunBasis::Conversation)
        }
        SequenceDefinition::Stage { .. } => Some(StageRunBasis::Execution {
            flow_id: entry.child_flow_id?,
            execution_id: entry.execution_id?,
        }),
        SequenceDefinition::Publication { .. } => None,
    }
}

pub(crate) fn gate_controls(detail: &TicketDetail) -> GateControls {
    let ticket = &detail.view.ticket;
    let current = ticket
        .entries
        .iter()
        .position(|entry| entry.stage_number == ticket.current_stage);
    let stage = current.and_then(|index| ticket.entries.get(index));
    let active = ticket.state == TicketState::Active
        && stage.is_some_and(|entry| matches!(entry.definition, SequenceDefinition::Stage { .. }));
    let ready_gate = current
        .and_then(|index| detail.view.gates.get(index))
        .and_then(Option::as_ref)
        .is_some_and(|gate| gate.flow_completed || gate.approvable_now);
    let behavior = detail
        .stages
        .as_ref()
        .and_then(|stages| {
            stages
                .iter()
                .find(|stage| stage.stage_number == ticket.current_stage)
        })
        .and_then(|stage| stage.approval_behavior);
    let ready = ready_gate || behavior == Some(ApprovalBehavior::Override);
    let approve_enabled = active
        && ready
        && stage.is_some_and(|entry| match stage_run(entry) {
            Some(StageRunBasis::Conversation) => matches!(entry.status, EntryStatus::Upcoming | EntryStatus::Running),
            Some(StageRunBasis::Execution { .. }) => entry.status == EntryStatus::Running,
            None => false,
        });
    GateControls {
        stage_number: ticket.current_stage,
        approve_enabled,
        approve_reason: (!approve_enabled).then_some(if active && behavior.is_some() {
            labels::WORK_NOT_FINISHED
        } else {
            labels::UNAVAILABLE
        }),
        approval_behavior: behavior,
        override_enabled: active,
        decline_explanation: if stage.is_some_and(|entry| entry.execution_id.is_some()) {
            labels::DECLINE_EXPLANATION
        } else {
            labels::UNAVAILABLE
        },
        decline_enabled: active && stage.is_some_and(|entry| entry.execution_id.is_some()),
    }
}

#[derive(Clone, Copy)]
enum Decision {
    Approve,
    Decline,
    Override,
}

async fn decide(
    domains: DomainServices,
    ticket_id: TicketId,
    project_id: ProjectId,
    decision: Decision,
    known_stage: Option<u32>,
) -> Result<(), &'static str> {
    if matches!(decision, Decision::Override) {
        let stage_number = match known_stage {
            Some(stage) => stage,
            None => dispatch_current_gate_target(
                &domains.requests,
                CurrentGateTargetInput {
                    ticket_id: ticket_id.clone(),
                },
            )
            .await
            .map_err(|_| labels::LOAD_FAILED)?
            .stage_number
            .ok_or(labels::UNAVAILABLE)?,
        };
        domains
            .gate
            .override_gate(OverrideGateInput {
                ticket_id: ticket_id.0,
                stage_number,
            })
            .await
            .map_err(|_| labels::DECISION_FAILED)?;
        return Ok(());
    }
    let detail = dispatch_get_ticket_detail(
        &domains.requests,
        GetTicketDetailInput {
            ticket_id: ticket_id.clone(),
        },
    )
    .await
    .map_err(|_| labels::LOAD_FAILED)?
    .detail;
    let ticket = &detail.view.ticket;
    if ticket.project_id != project_id || ticket.state != TicketState::Active {
        return Err(labels::UNAVAILABLE);
    }
    let stage = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == ticket.current_stage)
        .filter(|entry| matches!(entry.definition, SequenceDefinition::Stage { .. }))
        .ok_or(labels::UNAVAILABLE)?;
    match decision {
        Decision::Approve => {
            let controls = gate_controls(&detail);
            if !controls.approve_enabled {
                return Err(controls.approve_reason.unwrap_or(labels::UNAVAILABLE));
            }
            let run = stage_run(stage).ok_or(labels::WORK_NOT_FINISHED)?;
            // Ticket owns the completion check and maps marked Just do it stages to override.
            domains
                .ticket
                .approve_stage(ApproveStageInput {
                    ticket_id,
                    stage_number: stage.stage_number,
                    run,
                })
                .await
                .map_err(|_| labels::DECISION_FAILED)?;
        }
        Decision::Decline => {
            domains
                .gate
                .cast_user_vote(CastUserVoteInput {
                    ticket_id: ticket_id.0,
                    stage_number: stage.stage_number,
                    execution_id: stage.execution_id.ok_or(labels::UNAVAILABLE)?,
                    decision: VoteDecision::No,
                    reason: None,
                })
                .await
                .map_err(|_| labels::DECISION_FAILED)?;
        }
        Decision::Override => unreachable!(),
    }
    Ok(())
}

fn execute(
    shell: &mut YachUserInterface,
    context: CommandContext,
    decision: Decision,
    cx: &mut Context<YachUserInterface>,
) {
    let CommandContext::Ticket {
        ticket_id,
        project_id,
        gate_controls,
    } = context
    else {
        return;
    };
    let Some(domains) = shell.domain_services().cloned() else {
        shell.gate_command_message = Some(labels::UNAVAILABLE);
        cx.notify();
        return;
    };
    shell.gate_command_message = None;
    let task = domains.runtime.spawn(decide(
        domains.clone(),
        ticket_id,
        project_id,
        decision,
        gate_controls.map(|controls| controls.stage_number),
    ));
    cx.spawn(async move |shell, cx| {
        let result = task.await.unwrap_or(Err(labels::DECISION_FAILED));
        let _ = shell.update(cx, |shell, cx| {
            shell.gate_command_message = result.err();
            cx.notify();
        });
    })
    .detach();
}

macro_rules! gate_command {
    ($name:ident, $registration:ident, $id:ident, $label:ident, $decision:ident) => {
        #[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
        #[action(namespace = yach, no_json)]
        struct $name;
        #[distributed_slice(COMMANDS)]
        static $registration: &dyn Command = &$name;
        impl Command for $name {
            fn id(&self) -> &'static str {
                $id
            }
            fn label(&self) -> &'static str {
                labels::$label
            }
            fn scope(&self) -> CommandScope {
                CommandScope::Ticket
            }
            fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
                workspace == Workspace::Ticket
                    && match context {
                        CommandContext::Ticket { gate_controls, .. } if $id == APPROVE_ID => {
                            gate_controls.is_some_and(|controls| controls.approve_enabled)
                        }
                        CommandContext::Ticket { gate_controls, .. } if $id == DECLINE_ID => {
                            gate_controls.is_some_and(|controls| controls.decline_enabled)
                        }
                        CommandContext::Ticket { .. } => true,
                        _ => false,
                    }
            }
            fn default_shortcut(&self) -> Option<&'static str> {
                None
            }
            fn menu(&self) -> Option<MenuPlacement> {
                Some(MenuPlacement {
                    section: MenuSection::Tools,
                    subsection: Some(MenuSubsection::Commands),
                    order: 20,
                })
            }
            fn execute(
                &self,
                shell: &mut YachUserInterface,
                context: CommandContext,
                _: &mut Window,
                cx: &mut Context<YachUserInterface>,
            ) {
                execute(shell, context, Decision::$decision, cx);
            }
            fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
                install_handler::<Self>(root, cx)
            }
        }
    };
}

/// Chooses the paired machine for the current unstarted stage; the Ticket owner refuses started stages.
#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct MoveTicketStage;

#[distributed_slice(COMMANDS)]
static MOVE_TICKET_STAGE: &dyn Command = &MoveTicketStage;

impl Command for MoveTicketStage {
    fn id(&self) -> &'static str {
        MOVE_TO_ID
    }
    fn label(&self) -> &'static str {
        labels::MOVE_TO
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Ticket
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::Tools,
            subsection: Some(MenuSubsection::Commands),
            order: 30,
        })
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let CommandContext::Ticket {
            ticket_id,
            gate_controls,
            ..
        } = context
        {
            if let Some(controls) = gate_controls {
                crate::ticket_ui::placement_chooser::begin(shell, ticket_id, controls.stage_number, window, cx);
            } else {
                shell.gate_command_message = Some(labels::LOAD_FAILED);
                cx.notify();
            }
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

gate_command!(ApproveTicketStage, APPROVE_TICKET_STAGE, APPROVE_ID, APPROVE, Approve);
gate_command!(DeclineTicketStage, DECLINE_TICKET_STAGE, DECLINE_ID, DECLINE, Decline);
gate_command!(
    OverrideTicketStage,
    OVERRIDE_TICKET_STAGE,
    OVERRIDE_ID,
    OVERRIDE,
    Override
);

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ShareTicket;

#[distributed_slice(COMMANDS)]
static SHARE_TICKET: &dyn Command = &ShareTicket;

impl Command for ShareTicket {
    fn id(&self) -> &'static str {
        SHARE_ID
    }
    fn label(&self) -> &'static str {
        share_labels::OPEN
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Ticket
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::Tools,
            subsection: Some(MenuSubsection::Commands),
            order: 40,
        })
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let CommandContext::Ticket { ticket_id, .. } = context {
            shell.open_ticket_share(&ticket_id, cx);
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

/// An explicit reviewer and the execution whose review should be retried.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RetryReviewArguments {
    pub(crate) stage_number: u32,
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) member_key: String,
}

/// Explicit messaging destination and execution, supplied by the review dialog.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MessagingReviewArguments {
    pub(crate) stage_number: u32,
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) connection_id: String,
    pub(crate) provider: String,
    pub(crate) destination: String,
    pub(crate) duration_seconds: u64,
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct RetryReviewCommand {
    pub(crate) input: Option<RetryReviewArguments>,
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct RequestMessagingCommand {
    pub(crate) input: Option<MessagingReviewArguments>,
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct OpenReconciliationCommand;

#[distributed_slice(COMMANDS)]
static RETRY_REVIEW: &dyn Command = &RetryReviewCommand { input: None };
#[distributed_slice(COMMANDS)]
static REQUEST_MESSAGING: &dyn Command = &RequestMessagingCommand { input: None };
#[distributed_slice(COMMANDS)]
static OPEN_RECONCILIATION: &dyn Command = &OpenReconciliationCommand;

macro_rules! review_command {
    ($name:ident, $id:literal, $label:ident, $execute:ident) => {
        impl Command for $name {
            fn id(&self) -> &'static str {
                $id
            }
            fn label(&self) -> &'static str {
                labels::$label
            }
            fn scope(&self) -> CommandScope {
                CommandScope::Ticket
            }
            fn default_shortcut(&self) -> Option<&'static str> {
                None
            }
            fn menu(&self) -> Option<MenuPlacement> {
                None
            }
            fn execute(
                &self,
                shell: &mut YachUserInterface,
                context: CommandContext,
                window: &mut Window,
                cx: &mut Context<YachUserInterface>,
            ) {
                self.$execute(shell, context, window, cx);
            }
            fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
                install_handler::<Self>(root, cx)
            }
        }
    };
}

review_command!(RetryReviewCommand, "ticket.review.retry", RETRY_REVIEW, run);
review_command!(
    RequestMessagingCommand,
    "ticket.review.request_messaging",
    REQUEST_MESSAGING,
    run
);
review_command!(
    OpenReconciliationCommand,
    "ticket.review.open_reconciliation",
    OPEN_RECONCILIATION,
    run
);

impl RetryReviewCommand {
    fn run(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if self.input.is_none() {
            shell.focus_ticket_review(cx);
            return;
        }
        let (Some(ticket_id), Some(input), Some(domains)) = (
            context.ticket_id(),
            self.input.as_ref(),
            shell.domain_services().cloned(),
        ) else {
            shell.gate_command_message = Some(labels::REVIEW_INPUT_REQUIRED);
            cx.notify();
            return;
        };
        let request = RetryReviewInput {
            ticket_id: ticket_id.0.clone(),
            stage_number: input.stage_number,
            execution_id: input.execution_id,
            member_key: input.member_key.clone(),
        };
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            dispatch_retry_review(&domains.requests, request)
                .await
                .map(|_| ())
                .map_err(|_| labels::DECISION_FAILED)
        });
        report_review_result(shell, task, cx);
    }
}

impl RequestMessagingCommand {
    fn run(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if self.input.is_none() {
            begin_messaging_review(shell, context, window, cx);
            return;
        }
        let (Some(ticket_id), Some(input), Some(domains)) = (
            context.ticket_id(),
            self.input.as_ref(),
            shell.domain_services().cloned(),
        ) else {
            shell.gate_command_message = Some(labels::REVIEW_INPUT_REQUIRED);
            cx.notify();
            return;
        };
        let request = RequestMessagingApprovalInput {
            ticket_id: ticket_id.0.clone(),
            stage_number: input.stage_number,
            execution_id: input.execution_id,
            connection_id: input.connection_id.clone(),
            provider: input.provider.clone(),
            destination: input.destination.clone(),
            duration_seconds: input.duration_seconds,
        };
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            dispatch_request_messaging_approval(&domains.requests, request)
                .await
                .map(|_| ())
                .map_err(|_| labels::DECISION_FAILED)
        });
        report_review_result(shell, task, cx);
    }
}

fn report_review_result(
    shell: &mut YachUserInterface,
    task: tokio::task::JoinHandle<Result<(), &'static str>>,
    cx: &mut Context<YachUserInterface>,
) {
    shell.gate_command_message = None;
    cx.spawn(async move |shell, cx| {
        let result = task.await.unwrap_or(Err(labels::DECISION_FAILED));
        let _ = shell.update(cx, |shell, cx| {
            shell.gate_command_message = result.err();
            cx.notify();
        });
    })
    .detach();
}

impl OpenReconciliationCommand {
    fn run(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        let (Some(ticket_id), Some(domains)) = (context.ticket_id(), shell.domain_services().cloned()) else {
            shell.gate_command_message = Some(labels::RECONCILIATION_UNAVAILABLE);
            cx.notify();
            return;
        };
        let ticket_id = ticket_id.clone();
        let active_ticket = ticket_id.clone();
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            dispatch_list_sonya_scope_sessions(&domains.requests, ListSonyaScopeSessionsInput {})
                .await
                .map_err(|_| labels::RECONCILIATION_UNAVAILABLE)?
                .sessions
                .into_iter()
                .find(
                    |session| matches!(&session.scope, SonyaScope::Ticket { ticket_id: owner } if owner == &ticket_id),
                )
                .map(|session| session.session_id)
                .ok_or(labels::RECONCILIATION_UNAVAILABLE)
        });
        cx.spawn(async move |shell, cx| {
            let result = task
                .await
                .unwrap_or(Err(labels::RECONCILIATION_UNAVAILABLE));
            let _ = shell.update(cx, |shell, cx| {
                if shell.command_context().ticket_id() != Some(&active_ticket) {
                    return;
                }
                match result {
                    Ok(id) => {
                        shell.gate_command_message = None;
                        shell.open_review_session(id, cx);
                    }
                    Err(error) => shell.gate_command_message = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
