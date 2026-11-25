use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{
    Disableable as _,
    button::ButtonVariants as _,
    select::{Select, SelectEvent, SelectItem, SelectState},
};
use tyto::{ConnectionRecord, ListConnectionsInput, ListenerType, dispatch_list_connections};

use hades::gate::{DecisionKind, DecisionSigner, GateIdentity, VoteDecision};
use hades::ticket::{GateReadView, ReconciliationStatus, ReviewPurpose, ReviewStatus};
use {
    crate::application::shell::YachUserInterface, crate::application::theme, crate::commands::CommandContext,
    crate::components::Button, crate::components::Input, crate::components::InputState,
    crate::components::WindowExt as _, crate::labels::tickets_ui as labels,
    crate::ticket::commands::MessagingReviewArguments, crate::ticket::commands::RequestMessagingCommand,
    crate::ticket::commands::RetryReviewArguments, crate::ticket::commands::RetryReviewCommand,
};

use super::page::{TicketPage, TicketPageEvent};

fn identity(identity: &GateIdentity) -> String {
    match identity {
        GateIdentity::User => labels::YOU.to_owned(),
        GateIdentity::Agent { provider, name } => labels::review_identity(provider, name),
    }
}

fn status(status: ReviewStatus) -> &'static str {
    match status {
        ReviewStatus::Pending => labels::REVIEW_PENDING,
        ReviewStatus::Launched => labels::REVIEW_LAUNCHED,
        ReviewStatus::Answered => labels::REVIEW_ANSWERED,
        ReviewStatus::Expired => labels::REVIEW_EXPIRED,
        ReviewStatus::Superseded => labels::REVIEW_SUPERSEDED,
        ReviewStatus::Failed => labels::REVIEW_FAILED,
        ReviewStatus::LaunchUnknown => labels::REVIEW_UNKNOWN,
        ReviewStatus::CompletedWithoutVote => labels::REVIEW_NO_VOTE,
        ReviewStatus::Quiescing => labels::REVIEW_QUIESCING,
        ReviewStatus::Closed => labels::REVIEW_CLOSED,
    }
}

/// Render the selected gate's recorded review evidence independently of its controls.
pub(crate) fn render(
    gate: &GateReadView,
    stage_number: u32,
    context: CommandContext,
    cx: &mut Context<TicketPage>,
) -> Option<AnyElement> {
    let progress = gate.progress.as_ref()?;
    let mut section = div().flex().flex_col().gap_2();
    for rule in &progress.rules {
        let reach = gate
            .rule_progress
            .iter()
            .find(|reach| reach.role_id == rule.role_id);
        let mut row = div().flex().gap_2().child(labels::review_rule(
            &rule.role_id,
            rule.yes,
            u64::from(rule.required_approvals),
            rule.eligible,
            reach.map_or(0, |reach| reach.remaining_possible),
        ));
        if reach.is_some_and(|reach| reach.unattainable) {
            row = row.child(labels::UNATTAINABLE);
        }
        section = section.child(row);
    }
    for vote in &progress.votes {
        let mut row = div()
            .flex()
            .gap_2()
            .child(identity(&vote.identity))
            .child(match vote.decision {
                VoteDecision::Yes => labels::YES,
                VoteDecision::No => labels::NO,
            });
        if let Some(reason) = &vote.reason {
            row = row.child(reason.clone());
        }
        if let Some(session) = &vote.discuss_session_id {
            row = row.child(theme::code_text(session.clone()));
        }
        row = row.child(vote.recorded_at.to_string());
        section = section.child(row);
    }
    let current = matches!(&context, CommandContext::Ticket { gate_controls: Some(controls), .. } if controls.override_enabled && controls.stage_number == stage_number);
    for (index, review) in gate.reviews.iter().enumerate() {
        let mut row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(identity(&review.identity))
            .child(status(review.status));
        if matches!(review.purpose, ReviewPurpose::Human) {
            row = row.child(labels::HUMAN_REVIEW);
        }
        if matches!(review.status, ReviewStatus::Failed | ReviewStatus::CompletedWithoutVote) {
            match review.purpose {
                ReviewPurpose::Human => {
                    let request_context = context.clone();
                    row = row.child(
                        Button::new(("review-retry", index))
                            .label(labels::MESSAGE_REQUEST)
                            .ghost()
                            .disabled(!current)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(TicketPageEvent::ExecuteCommand(
                                    "ticket.review.request_messaging",
                                    request_context.clone(),
                                ))
                            })),
                    );
                }
                ReviewPurpose::Agent => {
                    let Some(execution_id) = progress.execution_id() else {
                        section = section.child(row);
                        continue;
                    };
                    let input = RetryReviewArguments {
                        stage_number,
                        execution_id,
                        member_key: review.member_key.clone(),
                    };
                    row = row.child(
                        Button::new(("review-retry", index))
                            .label(labels::RETRY)
                            .ghost()
                            .disabled(!current)
                            .on_click(move |_, window, cx| {
                                window.dispatch_action(
                                    Box::new(RetryReviewCommand {
                                        input: Some(input.clone()),
                                    }),
                                    cx,
                                );
                            }),
                    );
                }
            }
        }
        section = section.child(row);
    }
    let request_context = context.clone();
    section = section.child(
        Button::new("review-request-message")
            .label(labels::MESSAGE_REQUEST)
            .ghost()
            .disabled(!current)
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(TicketPageEvent::ExecuteCommand(
                    "ticket.review.request_messaging",
                    request_context.clone(),
                ))
            })),
    );
    if let Some(reconciliation) = &gate.reconciliation {
        let label = match reconciliation.status {
            ReconciliationStatus::Ready => labels::RECONCILIATION_READY,
            ReconciliationStatus::Claimed => labels::RECONCILIATION_CLAIMED,
            ReconciliationStatus::Sent => labels::RECONCILIATION_SENT,
        };
        section = section.child(
            div().flex().items_center().gap_2().child(label).child(
                Button::new("open-reconciliation")
                    .label(labels::OPEN_RECONCILIATION)
                    .ghost()
                    .disabled(!current)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(TicketPageEvent::ExecuteCommand(
                            "ticket.review.open_reconciliation",
                            context.clone(),
                        ))
                    })),
            ),
        );
    }
    for decision in &gate.history {
        if decision.kind == DecisionKind::Override {
            section = section.child(match decision.signer {
                DecisionSigner::User => labels::REVIEW_OVERRIDE_USER,
                DecisionSigner::Agent => labels::OVERRIDE_AGENT,
            });
        }
    }
    Some(section.into_any_element())
}

#[derive(Clone)]
struct ConnectionChoice {
    id: String,
    provider: &'static str,
    name: String,
}

impl SelectItem for ConnectionChoice {
    type Value = String;
    fn title(&self) -> SharedString {
        self.name.clone().into()
    }
    fn value(&self) -> &String {
        &self.id
    }
}

struct MessagingDialog {
    choices: Vec<ConnectionChoice>,
    select: Entity<SelectState<Vec<ConnectionChoice>>>,
    selected: Option<String>,
    destination: Entity<InputState>,
    duration: Entity<InputState>,
    stage_number: u32,
    execution_id: aves::flow::FlowExecutionId,
    errors: bool,
    _selection: Subscription,
}

impl MessagingDialog {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choice = self
            .selected
            .as_ref()
            .and_then(|id| self.choices.iter().find(|choice| &choice.id == id));
        let destination = self.destination.read(cx).value().trim().to_owned();
        let duration = self
            .duration
            .read(cx)
            .value()
            .parse::<u64>()
            .ok()
            .filter(|value| *value > 0);
        self.errors = true;
        if let (Some(choice), false, Some(duration_seconds)) = (choice, destination.is_empty(), duration) {
            let input = MessagingReviewArguments {
                stage_number: self.stage_number,
                execution_id: self.execution_id,
                connection_id: choice.id.clone(),
                provider: choice.provider.to_owned(),
                destination,
                duration_seconds,
            };
            window.dispatch_action(Box::new(RequestMessagingCommand { input: Some(input) }), cx);
            window.close_dialog(cx);
        } else {
            cx.notify();
        }
    }
}

impl Render for MessagingDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::MESSAGE_CONNECTION)
            .child(Select::new(&self.select).placeholder(labels::MESSAGE_CONNECTION));
        if self.errors && self.selected.is_none() {
            body = body.child(labels::MESSAGE_CONNECTION_REQUIRED);
        }
        body = body
            .child(labels::MESSAGE_DESTINATION)
            .child(Input::new(&self.destination));
        if self.errors && self.destination.read(cx).value().trim().is_empty() {
            body = body.child(labels::MESSAGE_DESTINATION_REQUIRED);
        }
        body = body
            .child(labels::MESSAGE_DURATION)
            .child(Input::new(&self.duration));
        if self.errors
            && self
                .duration
                .read(cx)
                .value()
                .parse::<u64>()
                .ok()
                .filter(|value| *value > 0)
                .is_none()
        {
            body = body.child(labels::MESSAGE_DURATION_REQUIRED);
        }
        body.child(
            Button::new("review-message-submit")
                .label(labels::MESSAGE_REQUEST)
                .on_click(cx.listener(|view, _, window, cx| view.submit(window, cx))),
        )
    }
}

/// Open the messaging request form after reading the current gate and existing connections.
pub(crate) fn begin(
    shell: &mut YachUserInterface,
    context: CommandContext,
    window: &mut Window,
    cx: &mut Context<YachUserInterface>,
) {
    let (Some(ticket_id), Some(domains)) = (context.ticket_id().cloned(), shell.domain_services().cloned()) else {
        return;
    };
    if window.has_active_dialog(cx) {
        return;
    }
    let requests = domains.requests.clone();
    let store = domains.store.clone();
    let active = ticket_id.clone();
    let task = domains.runtime.spawn(async move {
        // A fresh read: the request names the run it asks about, which must not rest on a held ticket.
        let detail = store
            .fresh_ticket_detail(&ticket_id)
            .await
            .map_err(|_| ())?;
        let stage = detail.view.ticket.current_stage;
        let execution = detail
            .view
            .ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == stage)
            .and_then(|entry| entry.execution_id)
            .ok_or(())?;
        let connections = dispatch_list_connections(&requests, ListConnectionsInput {})
            .await
            .map_err(|_| ())?
            .connections;
        Ok::<_, ()>((stage, execution, connections))
    });
    let window_handle = window.window_handle();
    cx.spawn(async move |shell, cx| {
        let result = task.await.unwrap_or(Err(()));
        let _ = cx.update_window(window_handle, |_, window, cx| {
            let _ = shell.update(cx, |shell, cx| {
                if shell.command_context().ticket_id() != Some(&active) || window.has_active_dialog(cx) {
                    return;
                }
                let Ok((stage_number, execution_id, connections)) = result else {
                    shell.gate_command_message = Some(labels::MESSAGE_LOAD_FAILED);
                    cx.notify();
                    return;
                };
                let choices: Vec<_> = connections
                    .into_iter()
                    .filter_map(|row: ConnectionRecord| {
                        let provider = match row.provider {
                            ListenerType::Slack => "Slack",
                            ListenerType::Telegram => "Telegram",
                            ListenerType::Email => return None,
                        };
                        Some(ConnectionChoice {
                            id: row.id.0.to_string(),
                            provider,
                            name: labels::review_identity(provider, &row.display_name),
                        })
                    })
                    .collect();
                let form = cx.new(|cx| {
                    let select = cx.new(|cx| SelectState::new(choices.clone(), None, window, cx));
                    let selection =
                        cx.subscribe(&select, |view: &mut MessagingDialog, _, event: &SelectEvent<_>, cx| {
                            let SelectEvent::Confirm(value) = event;
                            view.selected = value.clone();
                            cx.notify();
                        });
                    MessagingDialog {
                        choices,
                        select,
                        selected: None,
                        destination: cx.new(|cx| InputState::new(window, cx)),
                        duration: cx.new(|cx| InputState::new(window, cx)),
                        stage_number,
                        execution_id,
                        errors: false,
                        _selection: selection,
                    }
                });
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog
                        .title(labels::MESSAGE_REQUEST)
                        .centered()
                        .child(form.clone())
                });
            });
        });
    })
    .detach();
}
