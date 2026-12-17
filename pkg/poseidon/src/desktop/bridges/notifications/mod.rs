//! Desktop notifications: routes bus broadcasts and Discuss requests through the catalog, the user's
//! settings and the branded notifier, then carries out the button the user pressed.

mod deliver;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use agent_client_protocol::v1::schema::PermissionOptionKind;
use tokio::sync::{broadcast, broadcast::error::RecvError, mpsc, watch};
use tokio::time::{Instant, sleep_until};

use aves::bus::BusRpcContext;
use aves::flow::{FlowBroadcast, FlowExecutionStatus};
use corv::{
    AnswerPermissionInput, DiscussPermissionOption, DiscussSessionId, DiscussStreamEvent, ListSessionsInput,
    dispatch_list_sessions,
};

use crate::project::{GetProjectInput, dispatch_get_project};
use crate::ticket::{
    ApproveStageInput, EntryStatus, GetTicketInput, LaunchFailure, ListTicketsInput, SequenceDefinition, Ticket,
    TicketBroadcast, TicketEntry, TicketId, TicketState, dispatch_get_ticket, dispatch_list_tickets,
};
use hades::app::YachBackend;
use hades::gate::{GateBroadcast, GateEvaluation, StageRunBasis};
use hades::utils::events::YachBroadcast;
use hermes::{DiscussBridge, Scope, Store};
use zeus::labels::notifications as labels;
use zeus::settings::NotificationRouteSettings;
use zeus::utils::desktop_action::{DesktopAction, OpenTarget};
use zeus::utils::notification_catalog::{self as catalog, NotificationRoute};

use deliver::{OPEN, Shown};

const ALLOW: &str = "allow";
const REJECT: &str = "reject";
const APPROVE: &str = "approve";

/// Ticket changes arrive in bursts; they are read once the burst settles.
const TICKET_SETTLE: Duration = Duration::from_millis(750);

/// What the notifier listens to and acts through.
pub(crate) struct NotificationInputs {
    pub(crate) app: Arc<YachBackend>,
    pub(crate) discuss: DiscussBridge,
    /// The Hermes store the notifier reads session names through.
    pub(crate) store: Store,
    pub(crate) plugins: broadcast::Receiver<(Option<DiscussSessionId>, String, String)>,
    pub(crate) enabled: watch::Receiver<bool>,
    pub(crate) routes: watch::Receiver<NotificationRouteSettings>,
    /// The window loop's action queue; absent for launches without windows.
    pub(crate) actions: Option<mpsc::Sender<DesktopAction>>,
}

/// What a pressed button does.
enum FollowUp {
    Open(OpenTarget),
    Permission {
        session: DiscussSessionId,
        request: corv::PermissionRequestId,
        allow: Option<String>,
        reject: Option<String>,
    },
    Approve {
        ticket_id: TicketId,
        stage_number: u32,
        run: StageRunBasis,
    },
}

/// A ticket's notification-relevant state, compared before and after each change.
#[derive(Clone)]
struct TicketMark {
    state: TicketState,
    current_stage: u32,
    statuses: HashMap<u32, EntryStatus>,
    failing: bool,
    setup_due: bool,
}

impl TicketMark {
    fn of(ticket: &Ticket) -> Self {
        let current = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == ticket.current_stage);
        Self {
            state: ticket.state,
            current_stage: ticket.current_stage,
            statuses: ticket
                .entries
                .iter()
                .map(|entry| (entry.stage_number, entry.status))
                .collect(),
            failing: current.is_some_and(|entry| {
                entry.status == EntryStatus::LaunchFailed
                    || entry
                        .launch_failure
                        .is_some_and(|failure| failure != LaunchFailure::SetupNotApproved)
            }),
            setup_due: ticket.setup_approval_due(),
        }
    }
}

struct Notifier {
    inputs: NotificationInputs,
    context: BusRpcContext,
    tickets: HashMap<TicketId, TicketMark>,
    gates: HashMap<(String, u32), GateEvaluation>,
    projects: HashMap<String, String>,
}

pub(super) async fn start_notification_bridge(inputs: NotificationInputs) {
    let mut broadcasts = inputs.app.subscribe_broadcasts();
    let mut notices = inputs.discuss.subscribe_notices();
    let context = inputs.app.harness_connection().bus_requests;
    let mut notifier = Notifier {
        inputs,
        context,
        tickets: HashMap::new(),
        gates: HashMap::new(),
        projects: HashMap::new(),
    };
    notifier.prime().await;
    let mut pending: HashSet<TicketId> = HashSet::new();
    let mut deadline: Option<Instant> = None;
    loop {
        tokio::select! {
            broadcast = broadcasts.recv() => match broadcast {
                Ok(YachBroadcast::Ticket(TicketBroadcast::TicketChanged { ticket_id } | TicketBroadcast::TicketCreated { ticket_id, .. })) => {
                    pending.insert(ticket_id);
                    deadline.get_or_insert_with(|| Instant::now() + TICKET_SETTLE);
                }
                Ok(broadcast) => notifier.broadcast(broadcast).await,
                Err(RecvError::Lagged(skipped)) => tracing::warn!(skipped, "Desktop notification bridge missed broadcasts"),
                Err(RecvError::Closed) => break,
            },
            notice = notices.recv() => match notice {
                Ok(event) => notifier.discuss(&event).await,
                Err(broadcast::error::RecvError::Lagged(skipped)) => tracing::warn!(skipped, "Desktop notification bridge missed agent requests"),
                Err(broadcast::error::RecvError::Closed) => break,
            },
            notice = notifier.inputs.plugins.recv() => match notice {
                Ok((session, title, body)) => {
                    let follow = session.map(|id| (OPEN, labels::ACTION_OPEN, FollowUp::Open(OpenTarget::Session(id))))
                        .into_iter().collect();
                    notifier.send_with_title(&catalog::QUESTION, title, body, follow);
                },
                Err(RecvError::Lagged(skipped)) => tracing::warn!(skipped, "Desktop notification bridge missed plugin notifications"),
                Err(RecvError::Closed) => break,
            },
            () = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                deadline = None;
                for ticket_id in std::mem::take(&mut pending) {
                    notifier.ticket_changed(ticket_id).await;
                }
            }
        }
    }
}

impl Notifier {
    /// Records every ticket's current state so only later transitions notify.
    async fn prime(&mut self) {
        match dispatch_list_tickets(&self.context, ListTicketsInput { project_id: None }).await {
            Ok(output) => {
                for ticket in output.tickets {
                    self.tickets
                        .insert(ticket.id.clone(), TicketMark::of(&ticket));
                }
            }
            Err(error) => tracing::warn!(%error, "Notification bridge could not read tickets"),
        }
    }

    async fn broadcast(&mut self, broadcast: YachBroadcast) {
        match broadcast {
            YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged { flow_name, snapshot }) => {
                let route = match snapshot.status {
                    FlowExecutionStatus::Succeeded => &catalog::FLOW_SUCCEEDED,
                    FlowExecutionStatus::Failed => &catalog::FLOW_FAILED,
                    FlowExecutionStatus::Active | FlowExecutionStatus::Aborting | FlowExecutionStatus::Aborted => {
                        return;
                    }
                };
                self.send(route, flow_name.to_string(), Vec::new());
            }
            YachBroadcast::Gate(GateBroadcast::EvaluationChanged {
                ticket_id,
                stage_number,
                evaluation,
                ..
            }) => {
                let previous = self
                    .gates
                    .insert((ticket_id.clone(), stage_number), evaluation);
                if previous == Some(evaluation) {
                    return;
                }
                let route = match evaluation {
                    GateEvaluation::WaitingForApproval => &catalog::APPROVAL,
                    GateEvaluation::Blocked => &catalog::REVIEW_BLOCKED,
                    GateEvaluation::WaitingForWork | GateEvaluation::Open => return,
                };
                if !self.allowed(route) {
                    return;
                }
                let ticket_id = TicketId(ticket_id);
                let Some(ticket) = self.read_ticket(&ticket_id).await else {
                    return;
                };
                let body = self.ticket_body(&ticket, stage_number).await;
                let approve = (evaluation == GateEvaluation::WaitingForApproval)
                    .then(|| {
                        let entry = ticket
                            .entries
                            .iter()
                            .find(|entry| entry.stage_number == stage_number)?;
                        Some(FollowUp::Approve {
                            ticket_id: ticket_id.clone(),
                            stage_number,
                            run: stage_run(entry)?,
                        })
                    })
                    .flatten();
                let mut follow = vec![(OPEN, labels::ACTION_OPEN, FollowUp::Open(OpenTarget::Ticket(ticket_id)))];
                if let Some(approve) = approve {
                    follow.push((APPROVE, labels::ACTION_APPROVE, approve));
                }
                self.send(route, body, follow);
            }
            _ => {}
        }
    }

    async fn discuss(&mut self, event: &DiscussStreamEvent) {
        match event {
            DiscussStreamEvent::PermissionRequested {
                discuss_session_id,
                permission_request_id,
                payload,
                ..
            } => {
                if !self.allowed(&catalog::PERMISSION) {
                    return;
                }
                let option = |kinds: &[PermissionOptionKind]| {
                    kinds.iter().find_map(|kind| {
                        payload
                            .options
                            .iter()
                            .find(|option| option.kind == *kind)
                            .map(|option| option.option_id.to_string())
                    })
                };
                let allow = option(&[PermissionOptionKind::AllowOnce]);
                let reject = option(&[PermissionOptionKind::RejectOnce, PermissionOptionKind::RejectAlways]);
                let detail = payload
                    .tool_call
                    .fields
                    .title
                    .clone()
                    .unwrap_or_else(|| labels::PERMISSION_DESCRIPTION.to_owned());
                let body = labels::session_body(&self.session_name(*discuss_session_id).await, &detail);
                let mut follow = vec![(
                    OPEN,
                    labels::ACTION_OPEN,
                    FollowUp::Open(OpenTarget::Session(*discuss_session_id)),
                )];
                for (key, label, present) in [
                    (ALLOW, labels::ACTION_ALLOW_ONCE, allow.is_some()),
                    (REJECT, labels::ACTION_REJECT, reject.is_some()),
                ] {
                    if present {
                        follow.push((
                            key,
                            label,
                            FollowUp::Permission {
                                session: *discuss_session_id,
                                request: *permission_request_id,
                                allow: allow.clone().filter(|_| key == ALLOW),
                                reject: reject.clone().filter(|_| key == REJECT),
                            },
                        ));
                    }
                }
                self.send(&catalog::PERMISSION, body, follow);
            }
            DiscussStreamEvent::ElicitationRequested {
                discuss_session_id,
                payload,
                ..
            } => {
                if !self.allowed(&catalog::QUESTION) {
                    return;
                }
                let body = labels::session_body(&self.session_name(*discuss_session_id).await, &payload.message);
                let open = FollowUp::Open(OpenTarget::Session(*discuss_session_id));
                self.send(&catalog::QUESTION, body, vec![(OPEN, labels::ACTION_OPEN, open)]);
            }
            DiscussStreamEvent::SessionFailed {
                discuss_session_id,
                error,
                ..
            } => {
                if !self.allowed(&catalog::SESSION_FAILED) {
                    return;
                }
                let body = labels::session_body(&self.session_name(*discuss_session_id).await, &error.to_string());
                let open = FollowUp::Open(OpenTarget::Session(*discuss_session_id));
                self.send(&catalog::SESSION_FAILED, body, vec![(OPEN, labels::ACTION_OPEN, open)]);
            }
            DiscussStreamEvent::AgentMessage { .. } | DiscussStreamEvent::UtilityUpdate { .. } => {}
        }
    }

    /// Compares a changed ticket with its last known state and notifies each new transition.
    async fn ticket_changed(&mut self, ticket_id: TicketId) {
        let Some(ticket) = self.read_ticket(&ticket_id).await else {
            return;
        };
        let now = TicketMark::of(&ticket);
        let before = self.tickets.insert(ticket_id.clone(), now.clone());
        let open = || OpenTarget::Ticket(ticket_id.clone());
        let mut notices: Vec<(&'static NotificationRoute, u32)> = Vec::new();
        let was = |check: &dyn Fn(&TicketMark) -> bool| before.as_ref().is_some_and(check);
        if now.setup_due && !was(&|mark| mark.setup_due) {
            notices.push((&catalog::SETUP, now.current_stage));
        }
        if now.failing && !was(&|mark| mark.failing) {
            notices.push((&catalog::PHASE_FAILED, now.current_stage));
        }
        if now.statuses.get(&now.current_stage) == Some(&EntryStatus::Running)
            && before
                .as_ref()
                .and_then(|mark| mark.statuses.get(&now.current_stage))
                != Some(&EntryStatus::Running)
        {
            notices.push((&catalog::PHASE_STARTED, now.current_stage));
        }
        for (stage, status) in &now.statuses {
            let finished = |status: &EntryStatus| matches!(status, EntryStatus::Finished { .. });
            if finished(status)
                && !before
                    .as_ref()
                    .and_then(|mark| mark.statuses.get(stage))
                    .is_some_and(finished)
            {
                notices.push((&catalog::PHASE_FINISHED, *stage));
            }
        }
        if matches!(now.state, TicketState::Closed { .. })
            && !was(&|mark| matches!(mark.state, TicketState::Closed { .. }))
        {
            notices.push((&catalog::TICKET_CLOSED, now.current_stage));
        }
        for (route, stage) in notices {
            if self.allowed(route) {
                let body = self.ticket_body(&ticket, stage).await;
                self.send(route, body, vec![(OPEN, labels::ACTION_OPEN, FollowUp::Open(open()))]);
            }
        }
    }

    fn allowed(&self, route: &NotificationRoute) -> bool {
        *self.inputs.enabled.borrow() && route.enabled(&self.inputs.routes.borrow())
    }

    /// Shows one notification off the listening loop and carries out the button pressed.
    fn send(
        &self,
        route: &'static NotificationRoute,
        body: String,
        follow: Vec<(&'static str, &'static str, FollowUp)>,
    ) {
        self.send_with_title(route, route.title.to_owned(), body, follow);
    }

    fn send_with_title(
        &self,
        route: &'static NotificationRoute,
        title: String,
        body: String,
        follow: Vec<(&'static str, &'static str, FollowUp)>,
    ) {
        if !self.allowed(route) {
            return;
        }
        let openable = follow.iter().any(|(key, ..)| *key == OPEN) && self.inputs.actions.is_some();
        let shown = Shown {
            title,
            body,
            urgent: route.urgent,
            actions: follow
                .iter()
                .filter(|(key, ..)| *key != OPEN)
                .map(|(key, label, _)| (*key, *label))
                .collect(),
            openable,
        };
        let actions = self.inputs.actions.clone();
        let discuss = self.inputs.discuss.clone();
        let tickets = self.inputs.app.ticket_sudo_service();
        tokio::spawn(async move {
            let Some(chosen) = deliver::show(shown).await else {
                return;
            };
            let Some((_, _, follow_up)) = follow.into_iter().find(|(key, ..)| *key == chosen) else {
                return;
            };
            match follow_up {
                FollowUp::Open(target) => {
                    if let Some(actions) = actions
                        && actions
                            .send(DesktopAction::OpenTarget(target))
                            .await
                            .is_err()
                    {
                        tracing::warn!("Notification could not open its target");
                    }
                }
                FollowUp::Permission {
                    session,
                    request,
                    allow,
                    reject,
                } => {
                    let Some(option_id) = allow.or(reject) else { return };
                    let answer = AnswerPermissionInput {
                        discuss_session_id: session,
                        permission_request_id: request,
                        option: DiscussPermissionOption::Select { option_id },
                    };
                    if let Err(error) = discuss.answer_permission(answer).await {
                        tracing::warn!(%error, "Permission answer from a notification failed");
                    }
                }
                FollowUp::Approve {
                    ticket_id,
                    stage_number,
                    run,
                } => {
                    let input = ApproveStageInput {
                        ticket_id,
                        stage_number,
                        run,
                        destination_override: None,
                        prepared_message_edit: None,
                    };
                    if let Err(error) = tickets.approve_stage(input).await {
                        tracing::warn!(%error, "Approval from a notification failed");
                    }
                }
            }
        });
    }

    async fn read_ticket(&self, ticket_id: &TicketId) -> Option<Ticket> {
        dispatch_get_ticket(
            &self.context,
            GetTicketInput {
                ticket_id: ticket_id.clone(),
            },
        )
        .await
        .map(|output| output.ticket)
        .map_err(|error| tracing::debug!(%error, "Notification bridge could not read a ticket"))
        .ok()
    }

    /// `project · ticket · phase`.
    async fn ticket_body(&mut self, ticket: &Ticket, stage_number: u32) -> String {
        let project_id = ticket.project_id.0.clone();
        if !self.projects.contains_key(&project_id) {
            let name = dispatch_get_project(
                &self.context,
                GetProjectInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map(|output| output.project.name)
            .unwrap_or_default();
            self.projects.insert(project_id.clone(), name);
        }
        let project = self.projects.get(&project_id).cloned().unwrap_or_default();
        let phase = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == stage_number)
            .map(|entry| entry.definition.step_name(stage_number))
            .unwrap_or_default();
        labels::ticket_body(&project, &ticket.title, &phase)
    }

    async fn session_name(&self, id: DiscussSessionId) -> String {
        self.inputs
            .store
            .query(Scope::Sessions, "", "", |requests| async move {
                dispatch_list_sessions(&requests, ListSessionsInput {}).await
            })
            .await
            .ok()
            .and_then(|output| {
                output
                    .sessions
                    .iter()
                    .find(|session| session.discuss_session_id == id)
                    .map(|session| {
                        session
                            .display_title
                            .clone()
                            .unwrap_or_else(|| session.session_name.clone())
                    })
            })
            .unwrap_or_else(|| labels::UNKNOWN_SESSION.to_owned())
    }
}

/// The run an approval names: the stage's current execution.
fn stage_run(entry: &TicketEntry) -> Option<StageRunBasis> {
    match &entry.definition {
        SequenceDefinition::Stage { .. } => Some(StageRunBasis::Execution {
            flow_id: entry.child_flow_id?,
            execution_id: entry.execution_id?,
        }),
        SequenceDefinition::Publication { .. } => None,
    }
}
