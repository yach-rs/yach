use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{
    Sizable as _,
    select::{Select, SelectEvent, SelectItem, SelectState},
};
use tyto::{ConnectionRecord, ListConnectionsInput, ListenerType, dispatch_list_connections};

use crate::application::shell::services::DomainServices;
use crate::components::reviews_rail::{ReviewCallbacks, ReviewsRail};
use crate::utils::reviews as review_store;
use hades::gate::{DecisionKind, DecisionSigner, GateIdentity, VoteDecision};
use hades::reviews::{ListReviewSchemasInput, ReviewFinalizationMessage, ReviewResult, dispatch_list_review_schemas};
use hades::ticket::{GateReadView, ReconciliationStatus, ReviewPurpose, ReviewStatus, TicketId};
use hades::utils::response_template::{ResponseContext, expand};
use hermes::{DiscussBridge, GlobalUnit};
use {
    crate::application::shell::YachUserInterface, crate::commands::CommandContext, crate::components::Button,
    crate::components::Input, crate::components::InputState, crate::components::WindowExt as _,
    crate::components::marks::MarkState, crate::components::rail::RailRow, crate::labels::tickets_ui as labels,
    crate::ticket::commands::MessagingReviewArguments, crate::ticket::commands::RequestMessagingCommand,
    crate::ticket::commands::RetryReviewArguments, crate::ticket::commands::RetryReviewCommand,
};

use super::page::{TicketPage, TicketPageEvent};

/// Constructs the shared reviews rail with its ticket-owned operations.
pub(crate) fn reviews_rail(
    ticket: TicketId,
    stage: u32,
    domains: DomainServices,
    bridge: DiscussBridge,
    cx: &mut Context<ReviewsRail>,
) -> ReviewsRail {
    let refresh_domains = domains.clone();
    let refresh_ticket = ticket.clone();
    let schemas_domains = domains.clone();
    let create_domains = domains.clone();
    let decide_domains = domains.clone();
    let decide_ticket = ticket.clone();
    let finalize_ticket = ticket.clone();
    let gallery = domains
        .documents
        .clone()
        .map(|service| crate::components::workbook_gallery::GalleryReader::new(service, domains.runtime.clone()));
    let callbacks = ReviewCallbacks {
        refresh: Rc::new(move |selected| {
            let store = refresh_domains.store.clone();
            let ticket = refresh_ticket.clone();
            refresh_domains.runtime.spawn(async move {
                let list = review_store::list(&store, &ticket).await.map_err(|_| ());
                let detail = match selected {
                    Some(id) => Some(
                        review_store::detail(&store, &ticket, id)
                            .await
                            .map_err(|_| ()),
                    ),
                    None => None,
                };
                let archived = store
                    .ticket_detail(&ticket)
                    .await
                    .map(|ticket| ticket.archived)
                    .map_err(|_| ());
                (list, detail, archived)
            })
        }),
        schemas: Rc::new(move || {
            let store = schemas_domains.store.clone();
            schemas_domains.runtime.spawn(async move {
                store
                    .query_global(GlobalUnit::ReviewSchemas, "schemas", |requests| async move {
                        dispatch_list_review_schemas(&requests, ListReviewSchemasInput {}).await
                    })
                    .await
                    .map(|output| output.schemas.clone())
                    .map_err(|_| ())
            })
        }),
        create: Rc::new(move |input| {
            let service = create_domains.reviews.clone();
            create_domains.runtime.spawn(async move {
                service
                    .create_review_as_user(input)
                    .await
                    .map(|output| output.review.id)
                    .map_err(|error| error.to_string())
            })
        }),
        decide: Rc::new(move |id, decision, reason| {
            let domains = decide_domains.clone();
            let ticket = decide_ticket.clone();
            decide_domains.runtime.spawn(async move {
                review_store::decide(&domains, &ticket, id, decision, reason)
                    .await
                    .map(|_| ())
                    .map_err(|_| ())
            })
        }),
        finalize: Rc::new(move |id| {
            let domains = domains.clone();
            let ticket = finalize_ticket.clone();
            let bridge = bridge.clone();
            let runtime = domains.runtime.clone();
            runtime.spawn(async move {
                let review = review_store::finalize(&domains, &ticket, id)
                    .await
                    .map_err(|_| ())?;
                if matches!(review.result, ReviewResult::Pass | ReviewResult::Fail)
                    && let Some(stage_number) = review.stage_number
                    && let Ok(detail) = domains.store.ticket_detail(&ticket).await
                    && let Some(session) = detail.stages.as_ref().and_then(|stages| {
                        stages
                            .iter()
                            .find(|stage| stage.stage_number == stage_number)?
                            .session_id
                    })
                {
                    let finalization_message = review_store::detail(&domains.store, &ticket, review.id)
                        .await
                        .ok()
                        .and_then(|review| review.schema.as_ref()?.finalization_message.clone());
                    let addition = match finalization_message {
                        Some(ReviewFinalizationMessage::Prompt(prompt)) => Some(prompt),
                        Some(ReviewFinalizationMessage::Command(id)) => domains
                            .store
                            .saved_responses()
                            .and_then(Result::ok)
                            .and_then(|commands| {
                                let command = commands.iter().find(|command| command.id == id)?;
                                let projects = domains.store.projects().and_then(Result::ok);
                                let ticket = &detail.view.ticket;
                                let project = projects.as_ref().and_then(|projects| {
                                    projects
                                        .iter()
                                        .find(|project| project.id == ticket.project_id.0)
                                });
                                Some(expand(
                                    &command.message,
                                    &ResponseContext {
                                        ticket: Some(ticket),
                                        project,
                                    },
                                ))
                            }),
                        None => None,
                    };
                    bridge.enqueue_turn(
                        session,
                        crate::labels::reviews::finalized_message(review.id, addition.as_deref()),
                        Vec::new(),
                    );
                }
                Ok(())
            })
        }),
    };
    ReviewsRail::new(ticket, stage, callbacks, cx).with_gallery(gallery)
}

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

/// The selected gate's review as shared rail rows: each quorum rule with its progress, each vote, each review
/// session (Retry beside a failed one), any reconciliation brief, and any override. The decisions themselves are
/// the stage heading's actions; this only shows the evidence.
pub(crate) fn render(
    gate: &GateReadView,
    stage_number: u32,
    context: CommandContext,
    cx: &mut Context<TicketPage>,
) -> Option<AnyElement> {
    let progress = gate.progress.as_ref()?;
    let mut section = div().flex().flex_col();
    for (index, rule) in progress.rules.iter().enumerate() {
        let reach = gate
            .rule_progress
            .iter()
            .find(|reach| reach.role_id == rule.role_id);
        let required = u64::from(rule.required_approvals);
        let unattainable = reach.is_some_and(|reach| reach.unattainable);
        let mark = if rule.yes >= required {
            MarkState::Landed
        } else if unattainable {
            MarkState::Failed
        } else {
            MarkState::Waiting
        };
        let mut meta = labels::review_rule(
            rule.yes,
            required,
            rule.eligible,
            reach.map_or(0, |reach| reach.remaining_possible),
        );
        if unattainable {
            meta = labels::review_rule_unattainable(&meta);
        }
        section = section.child(
            RailRow::new(("gate-rule", index), rule.role_id.clone())
                .mark(mark)
                .meta(meta)
                .render(cx),
        );
    }
    for (index, vote) in progress.votes.iter().enumerate() {
        let (mark, answer) = match vote.decision {
            VoteDecision::Yes => (MarkState::Landed, labels::YES),
            VoteDecision::No => (MarkState::Failed, labels::NO),
        };
        let when = crate::labels::reviews::decided_at(vote.recorded_at);
        section = section.child(
            RailRow::new(("gate-vote", index), identity(&vote.identity))
                .mark(mark)
                .meta(labels::vote_meta(answer, vote.reason.as_deref(), &when))
                .render(cx),
        );
    }
    let current = matches!(&context, CommandContext::Ticket { gate_controls: Some(controls), .. } if controls.override_enabled && controls.stage_number == stage_number);
    for (index, review) in gate.reviews.iter().enumerate() {
        let failed = matches!(review.status, ReviewStatus::Failed | ReviewStatus::CompletedWithoutVote);
        let mark = match review.status {
            ReviewStatus::Answered | ReviewStatus::Closed => MarkState::Landed,
            ReviewStatus::Failed | ReviewStatus::CompletedWithoutVote => MarkState::Failed,
            ReviewStatus::Launched | ReviewStatus::Quiescing => MarkState::Running,
            _ => MarkState::Waiting,
        };
        let human = matches!(review.purpose, ReviewPurpose::Human);
        let mut row = RailRow::new(("gate-review", index), identity(&review.identity))
            .mark(mark)
            .meta(labels::review_session_meta(status(review.status), human));
        if failed && current {
            let retry = Button::new(("review-retry", index))
                .outline()
                .xsmall()
                .label(labels::RETRY);
            if human {
                let request_context = context.clone();
                row = row.trailing(retry.on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(TicketPageEvent::ExecuteCommand(
                        "ticket.review.request_messaging",
                        request_context.clone(),
                    ))
                })));
            } else if let Some(execution_id) = progress.execution_id() {
                let input = RetryReviewArguments {
                    stage_number,
                    execution_id,
                    member_key: review.member_key.clone(),
                };
                row = row.trailing(retry.on_click(move |_, window, cx| {
                    window.dispatch_action(
                        Box::new(RetryReviewCommand {
                            input: Some(input.clone()),
                        }),
                        cx,
                    );
                }));
            }
        }
        section = section.child(row.render(cx));
    }
    if let Some(reconciliation) = &gate.reconciliation {
        let label = match reconciliation.status {
            ReconciliationStatus::Ready => labels::RECONCILIATION_READY,
            ReconciliationStatus::Claimed => labels::RECONCILIATION_CLAIMED,
            ReconciliationStatus::Sent => labels::RECONCILIATION_SENT,
        };
        let mut row = RailRow::new("gate-reconciliation", label).mark(MarkState::DecisionDue);
        if current {
            row = row.trailing(
                Button::new("open-reconciliation")
                    .outline()
                    .xsmall()
                    .label(labels::OPEN_RECONCILIATION)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(TicketPageEvent::ExecuteCommand(
                            "ticket.review.open_reconciliation",
                            context.clone(),
                        ))
                    })),
            );
        }
        section = section.child(row.render(cx));
    }
    for (index, decision) in gate.history.iter().enumerate() {
        if decision.kind == DecisionKind::Override {
            let signer = match decision.signer {
                DecisionSigner::User => labels::REVIEW_OVERRIDE_USER,
                DecisionSigner::Agent => labels::OVERRIDE_AGENT,
            };
            section = section.child(
                RailRow::new(("gate-override", index), signer)
                    .mark(MarkState::Landed)
                    .render(cx),
            );
        }
    }
    // A gate with nothing recorded yet has no section at all.
    let empty = progress.rules.is_empty()
        && progress.votes.is_empty()
        && gate.reviews.is_empty()
        && gate.reconciliation.is_none()
        && !gate
            .history
            .iter()
            .any(|decision| decision.kind == DecisionKind::Override);
    (!empty).then(|| section.into_any_element())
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
