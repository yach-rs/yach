//! Registered user decisions on the authoritative current ticket stage.

use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use crate::application_runtime::Workspace;
use crate::application_ui::labels::tickets_commands as labels;
use crate::application_ui::shell::{YachUserInterface, services::DomainServices};
use crate::gate::{DeclineInput, OverrideGateInput};
use crate::ticket::{
    ApprovalBehavior, ApproveStageInput, EntryStatus, GetTicketDetailInput, ProjectId, SequenceDefinition,
    TicketDetail, TicketId, TicketState, dispatch_get_ticket_detail,
};

use super::{
    COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection, install_handler,
};

pub(crate) const APPROVE_ID: &str = "yach.ticket.approve";
pub(crate) const MOVE_TO_ID: &str = "yach.ticket.move-to";
pub(crate) const DECLINE_ID: &str = "yach.ticket.decline";
pub(crate) const OVERRIDE_ID: &str = "yach.ticket.override";

/// Prepared from an authoritative detail read, never from a rendering-time query.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GateControls {
    pub(crate) stage_number: u32,
    pub(crate) approve_enabled: bool,
    pub(crate) approve_reason: Option<&'static str>,
    pub(crate) approval_behavior: Option<ApprovalBehavior>,
    pub(crate) override_enabled: bool,
    pub(crate) decline_explanation: &'static str,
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
    let completed = current
        .and_then(|index| detail.view.gates.get(index))
        .and_then(Option::as_ref)
        .is_some_and(|gate| gate.flow_completed);
    let behavior = detail
        .stages
        .as_ref()
        .and_then(|stages| {
            stages
                .iter()
                .find(|stage| stage.stage_number == ticket.current_stage)
        })
        .and_then(|stage| stage.approval_behavior);
    let ready = completed || behavior == Some(ApprovalBehavior::Override);
    let approve_enabled = active
        && ready
        && stage.is_some_and(|entry| entry.status == EntryStatus::Running && entry.execution_id.is_some());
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
        decline_explanation: labels::DECLINE_EXPLANATION,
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
) -> Result<(), &'static str> {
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
            let execution_id = stage.execution_id.ok_or(labels::WORK_NOT_FINISHED)?;
            // Ticket owns the completion check and maps marked Just do it stages to override.
            domains
                .ticket
                .approve_stage(ApproveStageInput {
                    ticket_id,
                    stage_number: stage.stage_number,
                    execution_id,
                })
                .await
                .map_err(|_| labels::DECISION_FAILED)?;
        }
        Decision::Decline => {
            domains
                .gate
                .decline(DeclineInput {
                    ticket_id: ticket_id.0,
                    stage_number: stage.stage_number,
                })
                .await
                .map_err(|_| labels::DECISION_FAILED)?;
        }
        Decision::Override => {
            domains
                .gate
                .override_gate(OverrideGateInput {
                    ticket_id: ticket_id.0,
                    stage_number: stage.stage_number,
                })
                .await
                .map_err(|_| labels::DECISION_FAILED)?;
        }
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
        ticket_id, project_id, ..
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
    let task = domains
        .runtime
        .spawn(decide(domains.clone(), ticket_id, project_id, decision));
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
