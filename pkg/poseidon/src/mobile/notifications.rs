//! Android notifications over the selected host's existing pipe.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Mutex;

use hades::gate::{GateBroadcast, GateEvaluation};
use hades::ticket::{EntryStatus, FinishedStage, LaunchFailure, Ticket, TicketBroadcast, TicketId, TicketState};
use hades::utils::events::YachBroadcast;
use hermes::{ConnectionPhase, DecisionId, HostSelection, NotificationSignal, PipeClient};
use jni::{
    EnvUnowned, JValue, jni_sig, jni_str,
    objects::{JClass, JString},
    sys::{JNI_FALSE, JNI_TRUE, jboolean},
};
use tokio::sync::broadcast::error::RecvError;
use uranus::{ComponentHandle, Interaction, MobileApp, NotificationControls};

use super::labels;
use super::platform::{Context, with_activity};

type OpenView = (slint::Weak<MobileApp>, Interaction);
static OPEN_VIEW: Mutex<Option<OpenView>> = Mutex::new(None);

pub(super) fn bind_open(app: &MobileApp, interaction: Interaction) {
    if let Ok(mut open) = OPEN_VIEW.lock() {
        *open = Some((app.as_weak(), interaction));
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_me_yach_mobile_YachActivity_openNotification<'local>(
    mut env: EnvUnowned<'local>,
    _: JClass<'local>,
    host: JString<'local>,
    target: JString<'local>,
) -> jboolean {
    env.with_env(|env| -> jni::errors::Result<jboolean> {
        let host = host.try_to_string(env)?;
        let target = target.try_to_string(env)?;
        let Some((view, interaction)) = OPEN_VIEW.lock().ok().and_then(|view| view.clone()) else {
            return Ok(JNI_FALSE);
        };
        let snapshot = interaction.state().snapshot();
        if snapshot.connection != ConnectionPhase::ConnectedProof
            || !snapshot
                .selected_host
                .is_some_and(|selected| selected.id.to_string() == host)
        {
            return Ok(JNI_FALSE);
        }
        Ok(flag(
            view.upgrade_in_event_loop(move |app| interaction.open_host_notification(&app, &host, &target))
                .is_ok(),
        ))
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

fn flag(value: bool) -> jboolean {
    if value { JNI_TRUE } else { JNI_FALSE }
}

pub(super) fn controls(context: Context) -> NotificationControls {
    let reader = context.clone();
    NotificationControls {
        read: Rc::new(move |key, fallback| {
            with_activity(&reader, |env, activity| {
                let key = JString::from_str(env, key)?;
                env.call_method(
                    activity,
                    jni_str!("notificationPreference"),
                    jni_sig!("(Ljava/lang/String;Z)Z"),
                    &[JValue::Object(key.as_ref()), JValue::Bool(flag(fallback))],
                )?
                .z()
            })
            .unwrap_or(fallback)
        }),
        write: Rc::new(move |key, value| {
            with_activity(&context, |env, activity| {
                let key = JString::from_str(env, key)?;
                env.call_method(
                    activity,
                    jni_str!("setNotificationPreference"),
                    jni_sig!("(Ljava/lang/String;Z)Z"),
                    &[JValue::Object(key.as_ref()), JValue::Bool(flag(value))],
                )?
                .z()
            })
            .unwrap_or(false)
        }),
    }
}

#[derive(Clone, Copy)]
struct Route(&'static str, bool, &'static str);

impl Route {
    fn post(self, context: &Context, host: &str, target: &str, tag: &str) {
        let result = with_activity(context, |env, activity| {
            let event = JString::from_str(env, self.0)?;
            let host = JString::from_str(env, host)?;
            let target = JString::from_str(env, target)?;
            let tag = JString::from_str(env, tag)?;
            let title = JString::from_str(env, self.2)?;
            env.call_method(
                activity,
                jni_str!("postHostNotification"),
                jni_sig!(
                    "(Ljava/lang/String;ZLjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"
                ),
                &[
                    JValue::Object(event.as_ref()),
                    JValue::Bool(flag(self.1)),
                    JValue::Object(host.as_ref()),
                    JValue::Object(target.as_ref()),
                    JValue::Object(tag.as_ref()),
                    JValue::Object(title.as_ref()),
                ],
            )?;
            Ok(())
        });
        if let Err(error) = result {
            tracing::warn!(%error, "Could not post Android notification");
        }
    }
}

const PERMISSION: Route = Route("discuss-permission-requested", true, labels::NOTIFY_PERMISSION);
const QUESTION: Route = Route("discuss-question-asked", true, labels::NOTIFY_QUESTION);
const SESSION_FAILED: Route = Route("discuss-session-failed", true, labels::NOTIFY_SESSION_FAILED);
const APPROVAL: Route = Route("gate-approval-due", true, labels::NOTIFY_APPROVAL);
const BLOCKED: Route = Route("gate-review-blocked", true, labels::NOTIFY_BLOCKED);
const SETUP: Route = Route("ticket-setup-approval-due", true, labels::NOTIFY_SETUP);
const STARTED: Route = Route("ticket-phase-started", false, labels::NOTIFY_STARTED);
const FINISHED: Route = Route("ticket-phase-finished", false, labels::NOTIFY_FINISHED);
const FAILED: Route = Route("ticket-phase-failed", true, labels::NOTIFY_FAILED);
const CLOSED: Route = Route("ticket-closed", false, labels::NOTIFY_CLOSED);

fn signal(context: &Context, host: &str, signal: NotificationSignal) {
    let decision = |request| match request {
        DecisionId::Permission(id) => (PERMISSION, id),
        DecisionId::Elicitation(id) => (QUESTION, id),
    };
    match signal {
        NotificationSignal::Pending { session, request } => {
            let (route, id) = decision(request);
            let session = session.to_string();
            route.post(
                context,
                host,
                &["chat:", &session].concat(),
                &[route.0, &session, &id].join(":"),
            );
        }
        NotificationSignal::Resolved { session, request } => {
            let (route, id) = decision(request);
            cancel(context, &[route.0, &session.to_string(), &id].join(":"));
        }
        NotificationSignal::SessionFailed { session } => SESSION_FAILED.post(
            context,
            host,
            &["chat:", &session.to_string()].concat(),
            &session.to_string(),
        ),
    }
}

fn cancel(context: &Context, tag: &str) {
    let _ = with_activity(context, |env, activity| {
        let tag = JString::from_str(env, tag)?;
        env.call_method(
            activity,
            jni_str!("cancelHostNotification"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(tag.as_ref())],
        )?;
        Ok(())
    });
}

fn clear(context: &Context) {
    let _ = with_activity(context, |env, activity| {
        env.call_method(activity, jni_str!("clearHostNotifications"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

#[derive(Default)]
struct Tickets {
    marks: HashMap<TicketId, TicketMark>,
    gates: HashMap<(String, u32), GateEvaluation>,
    created: HashSet<TicketId>,
}

struct TicketMark {
    state: TicketState,
    stage: u32,
    setup: bool,
    failing: bool,
    entries: HashMap<u32, EntryStatus>,
}

impl TicketMark {
    fn of(ticket: &Ticket) -> Self {
        Self {
            state: ticket.state,
            stage: ticket.current_stage,
            setup: ticket.setup_approval_due(),
            failing: ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == ticket.current_stage)
                .is_some_and(|entry| {
                    matches!(
                        entry.status,
                        EntryStatus::LaunchFailed
                            | EntryStatus::Finished {
                                outcome: FinishedStage::Failed
                            }
                    ) || entry
                        .launch_failure
                        .is_some_and(|failure| failure != LaunchFailure::SetupNotApproved)
                }),
            entries: ticket
                .entries
                .iter()
                .map(|entry| (entry.stage_number, entry.status))
                .collect(),
        }
    }
}

impl Tickets {
    async fn changed(&mut self, context: &Context, host: &str, store: &hermes::Store, id: TicketId) {
        let Ok(detail) = store.fresh_ticket_detail(&id).await else {
            return;
        };
        let next = TicketMark::of(&detail.view.ticket);
        let previous = self.marks.get(&id);
        let new = self.created.remove(&id);
        let target = ["ticket:", &id.0].concat();
        let post = |route: Route| route.post(context, host, &target, &[route.0, &id.0].join(":"));
        if next.setup && !previous.is_some_and(|mark| mark.setup) {
            post(SETUP);
        }
        if !next.setup {
            cancel(context, &[SETUP.0, &id.0].join(":"));
        }
        if next.failing && !previous.is_some_and(|mark| mark.failing) {
            post(FAILED);
        }
        if previous.is_some_and(|mark| mark.state != next.state) && matches!(next.state, TicketState::Closed { .. }) {
            post(CLOSED);
        }
        let before = |stage| previous.and_then(|mark| mark.entries.get(&stage));
        if (new || previous.is_some())
            && next.entries.get(&next.stage) == Some(&EntryStatus::Running)
            && before(next.stage) != Some(&EntryStatus::Running)
        {
            post(STARTED);
        }
        if previous.is_some()
            && next.entries.iter().any(|(stage, status)| {
                matches!(status, EntryStatus::Finished { .. })
                    && !matches!(before(*stage), Some(EntryStatus::Finished { .. }))
            })
        {
            post(FINISHED);
        }
        self.marks.insert(id, next);
    }

    fn gate(&mut self, context: &Context, host: &str, id: String, stage: u32, evaluation: GateEvaluation) {
        let key = (id.clone(), stage);
        let previous = match evaluation {
            GateEvaluation::WaitingForApproval | GateEvaluation::Blocked => self.gates.insert(key, evaluation),
            _ => self.gates.remove(&key),
        };
        if previous == Some(evaluation) {
            return;
        }
        let tag = ["gate", &id, &stage.to_string()].join(":");
        let target = ["ticket:", &id].concat();
        match evaluation {
            GateEvaluation::WaitingForApproval => APPROVAL.post(context, host, &target, &tag),
            GateEvaluation::Blocked => BLOCKED.post(context, host, &target, &tag),
            _ => cancel(context, &tag),
        }
    }
}

pub(super) async fn run(context: Context, state: HostSelection, client: PipeClient) {
    let mut signals = client.subscribe_notifications();
    let mut changes = state.subscribe();
    let mut active = None;
    let mut tickets = Tickets::default();
    let mut broadcasts = None;
    let mut primed = false;
    clear(&context);
    loop {
        let snapshot = changes.borrow_and_update().clone();
        let selected = snapshot
            .selected_host
            .filter(|_| snapshot.connection == ConnectionPhase::ConnectedProof);
        let next = selected.map(|host| (snapshot.generation, host.id.to_string()));
        if active != next {
            clear(&context);
            active = next;
            broadcasts = None;
            tickets = Tickets::default();
            primed = false;
        }
        if let (None, Some(_), Some(store)) = (&broadcasts, &active, client.store()) {
            broadcasts = Some(store.subscribe_broadcasts());
            client.follow_notifications().await;
            let _ = with_activity(&context, |env, activity| {
                env.call_method(activity, jni_str!("openPendingNotification"), jni_sig!("()V"), &[])?;
                Ok(())
            });
        }
        if !primed && let Some(Ok(held)) = client.store().and_then(|store| store.tickets()) {
            for ticket in held {
                tickets
                    .marks
                    .entry(ticket.view.ticket.id.clone())
                    .or_insert_with(|| TicketMark::of(&ticket.view.ticket));
            }
            primed = true;
        }
        tokio::select! {
            change = changes.changed() => if change.is_err() { return; },
            update = signals.recv() => match update {
                Ok((generation, update)) => if let Some((current, host)) = &active && *current == generation {
                    signal(&context, host, update);
                },
                Err(RecvError::Closed) => return,
                Err(RecvError::Lagged(_)) => {
                    clear(&context);
                    signals = client.subscribe_notifications();
                    client.resync_notifications().await;
                },
            },
            event = async {
                match broadcasts.as_mut() {
                    Some(events) => events.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                let Some((_, host)) = &active else { continue };
                match event {
                    Ok(YachBroadcast::Gate(GateBroadcast::EvaluationChanged { ticket_id, stage_number, evaluation, .. })) =>
                        tickets.gate(&context, host, ticket_id, stage_number, evaluation),
                    Ok(YachBroadcast::Ticket(TicketBroadcast::TicketCreated { ticket_id, .. })) => {
                        tickets.created.insert(ticket_id.clone());
                        if let Some(store) = client.store() { tickets.changed(&context, host, &store, ticket_id).await; }
                    }
                    Ok(YachBroadcast::Ticket(TicketBroadcast::TicketChanged { ticket_id })) =>
                        if let Some(store) = client.store() { tickets.changed(&context, host, &store, ticket_id).await; },
                    Err(RecvError::Closed) => broadcasts = None,
                    Err(RecvError::Lagged(_)) => { clear(&context); tickets = Tickets::default(); },
                    _ => {},
                }
            }
        }
    }
}
