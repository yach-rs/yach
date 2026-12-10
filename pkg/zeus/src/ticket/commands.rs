//! Registered user decisions on the authoritative current ticket stage.

use aves::flow::FlowExecutionId;
use gpui::{App, Context, Div, ParentElement as _, Styled as _, Window, div};
use gpui_kit::component::{WindowExt, button::ButtonVariant};
use linkme::distributed_slice;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::application::shell::{YachUserInterface, services::DomainServices};
use crate::components::Button;
use crate::labels::project_view::ticket_share as share_labels;
use crate::labels::ticket as archive_labels;
use crate::labels::tickets_commands as labels;
use crate::settings::store::Workspace;
use crate::ticket::begin_messaging_review;
use hades::gate::{CastUserVoteInput, OverrideGateInput, VoteDecision};
use hades::project::{GetProjectCanvasContextInput, SonyaScope, dispatch_get_project_canvas_context};
use hades::ticket::{
    ApprovalBehavior, ApproveStageInput, ArchiveTicketInput, CancelTicketInput, CloseReason, CurrentGateTargetInput,
    EntryStatus, LaunchCurrentStageInput, ProjectId, RequestMessagingApprovalInput, RerunMergeBackInput,
    ResolveMergeBackSessionInput, RetryReviewInput, ReviewPurpose, ReviewStatus, SequenceDefinition,
    SetTakeoffOverrideInput, ShareArchivedTicketInput, StageWorkspace, TicketDetail, TicketError, TicketId,
    TicketReadView, TicketState, dispatch_current_gate_target, dispatch_launch_current_stage,
    dispatch_request_messaging_approval, dispatch_retry_review,
};

use hermes::{ReopenError, approvable, shared, stage_run};

use {
    crate::commands::COMMANDS, crate::commands::Command, crate::commands::CommandContext,
    crate::commands::CommandScope, crate::commands::MenuPlacement, crate::commands::MenuSection,
    crate::commands::MenuSubsection, crate::commands::install_handler,
};

pub(crate) const APPROVE_ID: &str = "yach.ticket.approve";
pub(crate) const MOVE_TO_ID: &str = "yach.ticket.move-to";
pub(crate) const DECLINE_ID: &str = "yach.ticket.decline";
pub(crate) const OVERRIDE_ID: &str = "yach.ticket.override";
pub(crate) const SHARE_ID: &str = "yach.ticket.share";
pub(crate) const ARCHIVE_ID: &str = "yach.ticket.archive";
pub(crate) const EXPORT_ARCHIVE_ID: &str = "yach.ticket.export-archive";
pub(crate) const REOPEN_ID: &str = "yach.ticket.reopen";
pub(crate) const CANCEL_ID: &str = "yach.ticket.cancel";

/// Has the store read the ticket again from the backend; the store logs what its held copy had wrong.
pub(crate) fn refresh_ticket(domains: &DomainServices, ticket_id: TicketId) {
    let store = domains.store.clone();
    domains.runtime.spawn(async move {
        if let Err(error) = store.reread_ticket(&ticket_id).await {
            tracing::warn!(ticket_id = %ticket_id.0, %error, "Ticket refresh failed");
        }
    });
}

/// The phase being approved determines whether a destination must be offered.
pub(crate) fn approval_needs_destination(view: &TicketReadView, stage_number: u32) -> bool {
    view.ticket.entries.iter().any(|entry| {
        entry.stage_number == stage_number
            && matches!(&entry.definition, SequenceDefinition::Stage { stage } if stage.workspace == StageWorkspace::Agent)
    })
}

/// The same destination picker and confirmation for Ticket and Chat.
pub(crate) fn choose_approval_destination(
    branches: Result<Vec<String>, ()>,
    submit: impl Fn(Option<String>, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    window.open_dialog(cx, move |dialog, _, _| {
        let mut list = div().flex().flex_col().gap_2();
        if branches.is_err() {
            list = list.child(archive_labels::MB_BRANCH_FAILED);
        }
        for (index, destination) in std::iter::once(None)
            .chain(branches.iter().flatten().cloned().map(Some))
            .enumerate()
        {
            let label = destination
                .as_deref()
                .unwrap_or(archive_labels::MB_DEFAULT)
                .to_owned();
            let submit = submit.clone();
            list = list.child(
                Button::new(("approval-branch", index))
                    .outline()
                    .label(label)
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        let destination = destination.clone();
                        let submit = submit.clone();
                        window.open_dialog(cx, move |dialog, _, _| {
                            let destination = destination.clone();
                            let submit = submit.clone();
                            dialog.title(archive_labels::MB_APPROVE).child(
                                Button::new("merge-back-approve")
                                    .outline()
                                    .label(archive_labels::MB_APPROVE)
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        submit(destination.clone(), window, cx);
                                    }),
                            )
                        });
                    }),
            );
        }
        dialog.title(archive_labels::MB_CHOOSE_BRANCH).child(list)
    });
}

/// Approves the row's current stage after a fresh read confirms it is still the shown, approvable run: an
/// approval never rests on a held ticket.
pub(crate) fn approve_current_stage(
    domains: DomainServices,
    view: &TicketReadView,
    destination_override: Option<String>,
    edited_message: Option<String>,
) -> JoinHandle<Result<(), ()>> {
    let ticket = view.ticket.id.clone();
    let project = view.ticket.project_id.clone();
    let stage = view.ticket.current_stage;
    let execution = view
        .ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage)
        .and_then(|entry| entry.execution_id);
    let runtime = domains.runtime.clone();
    runtime.spawn(async move {
        let detail = domains
            .store
            .fresh_ticket_detail(&ticket)
            .await
            .map_err(|_| ())?;
        let controls = gate_controls(&detail);
        let current = detail
            .view
            .ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == stage);
        if detail.view.ticket.project_id != project
            || !controls.approve_enabled
            || controls.stage_number != stage
            || current.and_then(|entry| entry.execution_id) != execution
        {
            return Err(());
        }
        let run = stage_run(current.ok_or(())?).ok_or(())?;
        domains
            .ticket
            .approve_stage(ApproveStageInput {
                ticket_id: ticket,
                stage_number: stage,
                run,
                destination_override,
                prepared_message_edit: edited_message,
            })
            .await
            .map_err(|_| ())?;
        Ok(())
    })
}

/// Records the user's selected source branch for an unstarted stage.
pub(crate) fn set_takeoff_override(
    domains: DomainServices,
    ticket_id: TicketId,
    stage_number: u32,
    branch: String,
) -> JoinHandle<Result<(), TicketError>> {
    let service = domains.ticket.clone();
    domains.runtime.spawn(async move {
        service
            .set_takeoff_override(SetTakeoffOverrideInput {
                ticket_id,
                stage_number,
                branch,
            })
            .await
            .map(|_| ())
    })
}

/// Resolves the interactive session for the exact merge-back attempt.
pub(crate) fn resolve_merge_back(
    domains: DomainServices,
    ticket_id: TicketId,
    stage_number: u32,
    attempt_id: Uuid,
    returned_commit: String,
) -> JoinHandle<Result<(), TicketError>> {
    let service = domains.ticket.clone();
    domains.runtime.spawn(async move {
        service
            .resolve_merge_back_session(ResolveMergeBackSessionInput {
                ticket_id,
                stage_number,
                attempt_id,
                returned_commit,
            })
            .await
            .map(|_| ())
    })
}

/// Starts another attempt, optionally replacing an unpinned destination.
pub(crate) fn rerun_merge_back(
    domains: DomainServices,
    ticket_id: TicketId,
    stage_number: u32,
    destination: Option<String>,
) -> JoinHandle<Result<(), TicketError>> {
    let service = domains.ticket.clone();
    domains.runtime.spawn(async move {
        service
            .rerun_merge_back(RerunMergeBackInput {
                ticket_id,
                stage_number,
                destination,
            })
            .await
            .map(|_| ())
    })
}

/// Reads the same local branch history used by the project's change map.
pub(crate) fn local_branches(domains: DomainServices, project_id: ProjectId) -> JoinHandle<Result<Vec<String>, ()>> {
    let requests = domains.requests.clone();
    domains.runtime.spawn(async move {
        let context = dispatch_get_project_canvas_context(
            &requests,
            GetProjectCanvasContextInput {
                project_id: project_id.0,
            },
        )
        .await
        .map_err(|_| ())?
        .context;
        Ok(context
            .history
            .branches
            .into_iter()
            .map(|branch| branch.name)
            .collect())
    })
}

/// Launches the row's current phase; the caller asks for setup approval on `SetupNotApproved`.
pub(crate) fn start_current_stage(domains: DomainServices, ticket_id: TicketId) -> JoinHandle<Result<(), TicketError>> {
    let requests = domains.requests.clone();
    domains.runtime.spawn(async move {
        dispatch_launch_current_stage(&requests, LaunchCurrentStageInput { ticket_id })
            .await
            .map(|_| ())
    })
}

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
    pub(crate) move_enabled: bool,
    share_enabled: bool,
    cancel_enabled: bool,
    archive_enabled: bool,
    export_archive_enabled: bool,
    reopen_enabled: bool,
    retry_review_enabled: bool,
}

fn available_in_ticket(
    workspace: Workspace,
    context: &CommandContext,
    enabled: impl FnOnce(GateControls) -> bool,
) -> bool {
    workspace == Workspace::Ticket
        && matches!(context, CommandContext::Ticket { gate_controls: Some(controls), .. } if enabled(*controls))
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
    let gate = current
        .and_then(|index| detail.view.gates.get(index))
        .and_then(Option::as_ref);
    let behavior = detail
        .stages
        .as_ref()
        .and_then(|stages| {
            stages
                .iter()
                .find(|stage| stage.stage_number == ticket.current_stage)
        })
        .and_then(|stage| stage.approval_behavior);
    let approve_enabled = approvable(detail);
    let (reopen, archive, cancel) = match &ticket.state {
        TicketState::Closed { reason } => (
            true,
            matches!(
                reason,
                CloseReason::Completed | CloseReason::Published | CloseReason::Cancelled
            ),
            false,
        ),
        TicketState::Active if ticket.landing_lost() => (false, true, false),
        TicketState::Active => (false, false, true),
        _ => (false, false, false),
    };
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
        move_enabled: active
            && stage.is_some_and(|entry| entry.status == EntryStatus::Upcoming && !entry.definition.user_workspace()),
        share_enabled: ticket.state == TicketState::Active,
        cancel_enabled: !detail.archived && cancel,
        archive_enabled: !detail.archived && archive,
        export_archive_enabled: detail.archived,
        reopen_enabled: !detail.archived && reopen,
        retry_review_enabled: active
            && gate.is_some_and(|gate| {
                gate.progress
                    .as_ref()
                    .and_then(|progress| progress.execution_id())
                    .is_some()
                    && gate.reviews.iter().any(|review| {
                        matches!(review.purpose, ReviewPurpose::Agent)
                            && matches!(review.status, ReviewStatus::Failed | ReviewStatus::CompletedWithoutVote)
                    })
            }),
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
    // A fresh read: the decision must not rest on a held ticket.
    let detail = domains
        .store
        .fresh_ticket_detail(&ticket_id)
        .await
        .map_err(|_| labels::LOAD_FAILED)?;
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
                    destination_override: None,
                    prepared_message_edit: None,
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
                available_in_ticket(workspace, context, |controls| match $id {
                    APPROVE_ID => controls.approve_enabled,
                    DECLINE_ID => controls.decline_enabled,
                    _ => controls.override_enabled,
                })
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
    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        available_in_ticket(workspace, context, |controls| controls.move_enabled)
    }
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
                crate::components::placement_chooser::begin(shell, ticket_id, controls.stage_number, window, cx);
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
    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        available_in_ticket(workspace, context, |controls| controls.share_enabled)
    }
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

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ExportArchivedTicket;

#[distributed_slice(COMMANDS)]
static EXPORT_ARCHIVED_TICKET: &dyn Command = &ExportArchivedTicket;

impl Command for ExportArchivedTicket {
    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        matches!(workspace, Workspace::Ticket | Workspace::Project)
            && matches!(context, CommandContext::Ticket { gate_controls: Some(controls), .. } if controls.export_archive_enabled)
    }
    fn id(&self) -> &'static str {
        EXPORT_ARCHIVE_ID
    }
    fn label(&self) -> &'static str {
        archive_labels::EXPORT_ARCHIVE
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
            order: 41,
        })
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        let CommandContext::Ticket { ticket_id, .. } = context else {
            return;
        };
        if shell.binding_workspace() == Workspace::Project {
            window.close_dialog(cx);
        }
        if window.has_active_dialog(cx) {
            return;
        }
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let weak = weak.clone();
            let ticket_id = ticket_id.clone();
            alert
                .title(archive_labels::EXPORT_ARCHIVE_TITLE)
                .description(archive_labels::EXPORT_ARCHIVE_BODY)
                .confirm()
                .ok_text(archive_labels::EXPORT_ARCHIVE)
                .cancel_text(labels::CANCEL)
                .on_ok(move |_, _, cx| {
                    let _ = weak.update(cx, |shell, cx| export_archive(shell, ticket_id.clone(), cx));
                    true
                })
        });
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

fn export_archive(shell: &mut YachUserInterface, ticket_id: TicketId, cx: &mut Context<YachUserInterface>) {
    let Some(domains) = shell.domain_services().cloned() else {
        shell.gate_command_message = Some(archive_labels::EXPORT_ARCHIVE_FAILED);
        cx.notify();
        return;
    };
    shell.gate_command_message = None;
    let task = domains.runtime.spawn(async move {
        domains
            .ticket
            .share_archived_ticket(ShareArchivedTicketInput { ticket_id })
            .await
    });
    cx.spawn(async move |shell, cx| {
        let result = task.await;
        let _ = shell.update(cx, |shell, cx| {
            if !matches!(result, Ok(Ok(_))) {
                shell.gate_command_message = Some(archive_labels::EXPORT_ARCHIVE_FAILED);
            }
            cx.notify();
        });
    })
    .detach();
}

/// Permanently removes a ticket from user-facing lists after confirmation.
#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ArchiveTicket;

#[distributed_slice(COMMANDS)]
static ARCHIVE_TICKET: &dyn Command = &ArchiveTicket;

impl Command for ArchiveTicket {
    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        available_in_ticket(workspace, context, |controls| controls.archive_enabled)
    }
    fn id(&self) -> &'static str {
        ARCHIVE_ID
    }
    fn label(&self) -> &'static str {
        labels::ARCHIVE_TICKET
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
        let CommandContext::Ticket {
            ticket_id, project_id, ..
        } = context
        else {
            return;
        };
        confirm_archive(shell, ticket_id, Some(project_id), window, cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

/// Asks before archiving; `return_to` is the project page to open afterwards, when archiving from the ticket.
pub(crate) fn confirm_archive(
    shell: &mut YachUserInterface,
    ticket_id: TicketId,
    return_to: Option<ProjectId>,
    window: &mut Window,
    cx: &mut Context<YachUserInterface>,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    let weak = cx.weak_entity();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let weak = weak.clone();
        let ticket_id = ticket_id.clone();
        let return_to = return_to.clone();
        alert
            .title(labels::ARCHIVE_CONFIRM_TITLE)
            .description(labels::ARCHIVE_CONFIRM_BODY)
            .confirm()
            .ok_text(labels::ARCHIVE_TICKET)
            .cancel_text(labels::CANCEL)
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, _, cx| {
                let _ = weak.update(cx, |shell, cx| archive(shell, ticket_id.clone(), return_to.clone(), cx));
                true
            })
    });
    shell.gate_command_message = None;
}

/// Removes the ticket from the user's workspace after durable archive admission.
fn archive(
    shell: &mut YachUserInterface,
    ticket_id: TicketId,
    return_to: Option<ProjectId>,
    cx: &mut Context<YachUserInterface>,
) {
    let Some(domains) = shell.domain_services().cloned() else {
        return;
    };
    let task = domains.runtime.spawn(async move {
        domains
            .ticket
            .archive_ticket(ArchiveTicketInput { ticket_id })
            .await
    });
    cx.spawn(async move |shell, cx| {
        let result = task.await;
        let _ = shell.update(cx, |shell, cx| {
            if matches!(result, Ok(Ok(_))) {
                shell.refresh_chat_sessions(cx);
                if let Some(project_id) = return_to {
                    shell.request_project_page(project_id, cx);
                }
            } else {
                shell.gate_command_message = Some(labels::ARCHIVE_FAILED);
            }
            cx.notify();
        });
    })
    .detach();
}

/// Stops an active ticket's remaining work and closes it as cancelled, after confirmation.
#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct CancelTicket;

#[distributed_slice(COMMANDS)]
static CANCEL_TICKET: &dyn Command = &CancelTicket;

impl Command for CancelTicket {
    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        available_in_ticket(workspace, context, |controls| controls.cancel_enabled)
    }
    fn id(&self) -> &'static str {
        CANCEL_ID
    }
    fn label(&self) -> &'static str {
        labels::CANCEL_TICKET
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
        let CommandContext::Ticket { ticket_id, .. } = context else {
            return;
        };
        confirm_cancel(shell, ticket_id, window, cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

/// Asks before cancelling `ticket_id`; the ticket command and a ticket row's ⋯ menu both come here.
pub(crate) fn confirm_cancel(
    shell: &mut YachUserInterface,
    ticket_id: TicketId,
    window: &mut Window,
    cx: &mut Context<YachUserInterface>,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    let weak = cx.weak_entity();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let weak = weak.clone();
        let ticket_id = ticket_id.clone();
        alert
            .title(labels::CANCEL_CONFIRM_TITLE)
            .description(labels::CANCEL_CONFIRM_BODY)
            .confirm()
            .ok_text(labels::CANCEL_TICKET)
            .cancel_text(labels::CANCEL_KEEP)
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, _, cx| {
                let _ = weak.update(cx, |shell, cx| cancel(shell, ticket_id.clone(), cx));
                true
            })
    });
    shell.gate_command_message = None;
}

/// Requests cancellation; Ticket stops running work and closes the ticket once it has settled.
fn cancel(shell: &mut YachUserInterface, ticket_id: TicketId, cx: &mut Context<YachUserInterface>) {
    let Some(domains) = shell.domain_services().cloned() else {
        return;
    };
    let task = domains.runtime.spawn(async move {
        domains
            .ticket
            .cancel_ticket(CancelTicketInput { ticket_id })
            .await
    });
    cx.spawn(async move |shell, cx| {
        let result = task.await;
        let _ = shell.update(cx, |shell, cx| {
            if !matches!(result, Ok(Ok(_))) {
                shell.gate_command_message = Some(labels::CANCEL_FAILED);
            }
            cx.notify();
        });
    })
    .detach();
}

/// Makes a closed ticket active again with one Just-do-it-style stage after its last gate.
#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ReopenTicket;

#[distributed_slice(COMMANDS)]
static REOPEN_TICKET: &dyn Command = &ReopenTicket;

impl Command for ReopenTicket {
    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        available_in_ticket(workspace, context, |controls| controls.reopen_enabled)
    }
    fn id(&self) -> &'static str {
        REOPEN_ID
    }
    fn label(&self) -> &'static str {
        labels::REOPEN_TICKET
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
            order: 51,
        })
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        let CommandContext::Ticket { ticket_id, .. } = context else {
            return;
        };
        reopen(shell, ticket_id, cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

/// Appends the built-in Just do it phase after the last stage; Ticket launches it on save.
pub(crate) fn reopen(shell: &mut YachUserInterface, ticket_id: TicketId, cx: &mut Context<YachUserInterface>) {
    let Some(domains) = shell.domain_services().cloned() else {
        return;
    };
    shell.gate_command_message = None;
    let store = domains.store.clone();
    let task = domains.runtime.spawn(async move {
        store
            .reopen_ticket(ticket_id)
            .await
            .map_err(|error| match error {
                ReopenError::NoProvider => labels::REOPEN_NO_PROVIDER,
                ReopenError::Failed => labels::REOPEN_FAILED,
            })
    });
    cx.spawn(async move |shell, cx| {
        let result = task.await.unwrap_or(Err(labels::REOPEN_FAILED));
        let _ = shell.update(cx, |shell, cx| {
            if let Err(message) = result {
                shell.gate_command_message = Some(message);
            }
            cx.notify();
        });
    })
    .detach();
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
    ($name:ident, $id:literal, $label:ident, $execute:ident, $enabled:ident) => {
        impl Command for $name {
            fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
                available_in_ticket(workspace, context, |controls| controls.$enabled)
            }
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

review_command!(
    RetryReviewCommand,
    "ticket.review.retry",
    RETRY_REVIEW,
    run,
    retry_review_enabled
);
review_command!(
    RequestMessagingCommand,
    "ticket.review.request_messaging",
    REQUEST_MESSAGING,
    run,
    override_enabled
);
review_command!(
    OpenReconciliationCommand,
    "ticket.review.open_reconciliation",
    OPEN_RECONCILIATION,
    run,
    override_enabled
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
        let (Some(ticket_id), Some(project_id), Some(domains)) = (
            context.ticket_id(),
            context.project_id().cloned(),
            shell.domain_services().cloned(),
        ) else {
            shell.gate_command_message = Some(labels::RECONCILIATION_UNAVAILABLE);
            cx.notify();
            return;
        };
        let ticket_id = ticket_id.clone();
        let active_ticket = ticket_id.clone();
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            shared::scopes()
                .ask(&domains.store)
                .await
                .map_err(|_| labels::RECONCILIATION_UNAVAILABLE)?
                .sessions
                .iter()
                .find(
                    |session| matches!(&session.scope, SonyaScope::Project { project_id: owner } if owner == &project_id),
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
