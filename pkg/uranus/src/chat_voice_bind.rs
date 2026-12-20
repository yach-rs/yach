//! Bindings between mobile Chat and device-local voice operations.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use corv::DiscussSessionId;
use hermes::{CallError, CallSuccess, ChatLive, QueueResult, VoiceAdmissionRefusal};
use slint::{ComponentHandle, Timer, Weak};
use uuid::Uuid;

use crate::chat_speech::{SpeechAction, SpeechFailure, SpeechPlayback, utterances_for_row};
use crate::chat_transcript::Part;
use crate::chat_voice::{Completion, DictationCompletion, HoldState, StartPlan, VoiceBinding, VoiceHold, VoiceMode};
use crate::common::{HostReason, HostStatus};
use crate::shell::{Interaction, call_status, chat, host_store, with_chat};
use crate::{
    CaptureOutcome, ChatVoice, DictationOutcome, MobileApp, VoiceDevice, VoiceEvent, VoiceRefusal, VoiceToken,
};

#[derive(Clone, Copy, Default)]
struct Availability {
    capture: bool,
    dictation: bool,
    speech: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum VoiceError {
    #[default]
    None,
    Denied,
    Unavailable,
    Failed,
    Limit,
    SendFailed,
    Stale,
}

struct VoiceState {
    hold: VoiceHold,
    speech: SpeechPlayback,
    speech_token: Arc<AtomicU64>,
    speech_generation: Arc<AtomicU64>,
    speech_handoff: Arc<Mutex<()>>,
    device: Option<Arc<dyn VoiceDevice>>,
    interaction: Option<Interaction>,
    availability: Availability,
    query: u64,
    token: Option<VoiceToken>,
    binding: Option<VoiceBinding>,
    waiting: bool,
    pending: Option<Uuid>,
    error: VoiceError,
    press: u64,
    active: Arc<AtomicU64>,
    started: Option<Instant>,
    destination: String,
    outstanding: HashSet<Uuid>,
    early_finished: HashMap<Uuid, QueueResult>,
    finished: HashMap<DiscussSessionId, u64>,
}

impl Default for VoiceState {
    fn default() -> Self {
        Self {
            hold: VoiceHold::new(),
            speech: SpeechPlayback::new(),
            speech_token: Arc::new(AtomicU64::new(0)),
            speech_generation: Arc::new(AtomicU64::new(0)),
            speech_handoff: Arc::new(Mutex::new(())),
            device: None,
            interaction: None,
            availability: Availability::default(),
            query: 0,
            token: None,
            binding: None,
            waiting: false,
            pending: None,
            error: VoiceError::None,
            press: 0,
            active: Arc::new(AtomicU64::new(0)),
            started: None,
            destination: String::new(),
            outstanding: HashSet::new(),
            early_finished: HashMap::new(),
            finished: HashMap::new(),
        }
    }
}

thread_local! {
    static VOICE: RefCell<VoiceState> = RefCell::new(VoiceState::default());
}
static NEXT_QUERY: AtomicU64 = AtomicU64::new(1);

fn elapsed(seconds: u64) -> String {
    let remainder = seconds % 60;
    [
        (seconds / 60).to_string(),
        ":".to_owned(),
        if remainder < 10 { "0" } else { "" }.to_owned(),
        remainder.to_string(),
    ]
    .concat()
}

fn elapsed_readout(started: Option<Instant>) -> String {
    started
        .map(|start| elapsed(start.elapsed().as_secs()))
        .unwrap_or_default()
}

fn finished_voice(submission: Option<Uuid>, result: QueueResult, outstanding: &mut HashSet<Uuid>) -> bool {
    if matches!(result, QueueResult::Deferred) || !submission.is_some_and(|id| outstanding.remove(&id)) {
        return false;
    }
    matches!(result, QueueResult::Failed)
}

/// Buffers a pending submission's terminal result because it may arrive before its Voiced receipt.
fn observe_voice_result(
    submission: Option<Uuid>,
    result: QueueResult,
    pending: Option<Uuid>,
    outstanding: &mut HashSet<Uuid>,
    early: &mut HashMap<Uuid, QueueResult>,
) -> bool {
    if let Some(id) = submission
        && pending == Some(id)
        && !matches!(result, QueueResult::Deferred)
    {
        early.insert(id, result);
        false
    } else {
        finished_voice(submission, result, outstanding)
    }
}

fn tick(app: &MobileApp, token: VoiceToken) {
    let weak = app.as_weak();
    Timer::single_shot(Duration::from_secs(1), move || {
        if let Some(app) = weak.upgrade() {
            VOICE.with(|voice| {
                let mut state = voice.borrow_mut();
                if state.token == Some(token) && state.hold.state() == HoldState::Recording {
                    publish_view(&app, &mut state);
                    tick(&app, token);
                }
            });
        }
    });
}

/// Projects the current conversation without borrowing the screen state again.
pub(crate) fn project_voice(app: &MobileApp, session: DiscussSessionId, agent: &str, live: &ChatLive) {
    VOICE.with(|voice| {
        let mut state = voice.borrow_mut();
        if state.hold.state() == HoldState::Idle && state.press == 0 {
            state.destination = agent.to_owned();
        }
        let mut last = *state.finished.get(&session).unwrap_or(&0);
        for (id, _, _, _, submission, result) in &live.finished_queue {
            if *id <= last {
                continue;
            }
            let pending = state.pending;
            let VoiceState {
                outstanding,
                early_finished,
                ..
            } = &mut *state;
            if observe_voice_result(*submission, *result, pending, outstanding, early_finished) {
                state.error = VoiceError::SendFailed;
            }
            last = *id;
        }
        state.finished.insert(session, last);
        let mut view = app.get_chat_voice();
        view.destination = state.destination.as_str().into();
        view.error = publish(state.error).into();
        app.set_chat_voice(view);
    });
}

/// The lifecycle change that ended an active voice operation.
#[derive(Clone, Copy)]
pub(crate) enum VoiceInterrupt {
    ConversationClosed,
    ConversationChanged,
    ModelChanged,
    HostChanged,
    Backgrounded,
    Limit,
}

fn publish_view(app: &MobileApp, state: &mut VoiceState) {
    let direct = state.availability.capture
        && state
            .interaction
            .as_ref()
            .and_then(Interaction::client)
            .is_some_and(|client| {
                client.proven_binding().is_some()
                    && chat(|open| {
                        client.bridge().is_some_and(|bridge| {
                            bridge
                                .session_snapshot(open.session)
                                .ok()
                                .flatten()
                                .is_some_and(|snapshot| snapshot.direct_audio_available())
                        })
                    })
                    .unwrap_or(false)
            });
    let dictation = state.availability.dictation;
    state.hold.set_availability(direct, dictation);
    let mut view: ChatVoice = app.get_chat_voice();
    view.available = direct || dictation;
    view.direct_offered = direct;
    view.dictation_offered = dictation;
    view.speech_available = state.availability.speech;
    view.mode = match state.hold.mode() {
        VoiceMode::Direct => "direct",
        VoiceMode::Dictation => "dictation",
    }
    .into();
    view.state = match state.hold.state() {
        HoldState::Idle if state.press != 0 => "requesting",
        HoldState::Idle => "idle",
        HoldState::Requesting => "requesting",
        HoldState::Recording => "recording",
        HoldState::Finishing => "finishing",
    }
    .into();
    view.error = publish(state.error).into();
    view.destination = state.destination.as_str().into();
    view.elapsed = elapsed_readout(state.started).into();
    view.speaking_row = state.speech.speaking_row().into();
    app.set_chat_voice(view);
}

fn publish(error: VoiceError) -> &'static str {
    match error {
        VoiceError::None => "",
        VoiceError::Denied => "denied",
        VoiceError::Unavailable => "unavailable",
        VoiceError::Failed => "failed",
        VoiceError::Limit => "limit",
        VoiceError::SendFailed => "send-failed",
        VoiceError::Stale => "stale",
    }
}

/// Rechecks device capabilities on a worker and updates the current voice view.
pub(crate) fn refresh_voice(app: &MobileApp) {
    let request = VOICE.with(|voice| {
        let mut state = voice.borrow_mut();
        state.query = NEXT_QUERY.fetch_add(1, Ordering::Relaxed);
        publish_view(app, &mut state);
        Some((
            state.query,
            state.device.clone()?,
            state.interaction.as_ref()?.runtime.clone(),
        ))
    });
    let Some((query, device, runtime)) = request else {
        return;
    };
    let weak = app.as_weak();
    runtime.spawn(async move {
        let result = tokio::task::spawn_blocking(move || Availability {
            capture: device.capture_available(),
            dictation: device.dictation_available(),
            speech: device.speech_available(),
        })
        .await
        .unwrap_or_default();
        let _ = weak.upgrade_in_event_loop(move |app| {
            VOICE.with(|voice| {
                let mut state = voice.borrow_mut();
                if state.query == query {
                    state.availability = result;
                    publish_view(&app, &mut state);
                }
            });
        });
    });
}

/// Cancels an active hold and local playback when its context ends.
pub(crate) fn interrupt_voice(app: &MobileApp, reason: VoiceInterrupt) {
    VOICE.with(|voice| {
        let mut state = voice.borrow_mut();
        let token = state.hold.interrupt();
        state.press = 0;
        state.active.store(0, Ordering::SeqCst);
        state.started = None;
        if matches!(
            reason,
            VoiceInterrupt::ConversationChanged | VoiceInterrupt::ConversationClosed | VoiceInterrupt::HostChanged
        ) {
            state.destination = app.get_chat_model().agent.to_string();
        }
        state.token = None;
        state.binding = None;
        if matches!(
            reason,
            VoiceInterrupt::ConversationClosed | VoiceInterrupt::ConversationChanged | VoiceInterrupt::HostChanged
        ) {
            state.waiting = false;
            state.pending = None;
        }
        let stopped = state.speech.stop_all();
        state.speech_token.store(0, Ordering::SeqCst);
        let generation = state.speech_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let current = Arc::clone(&state.speech_generation);
        let handoff = Arc::clone(&state.speech_handoff);
        if let (Some(device), Some(interaction)) = (state.device.clone(), state.interaction.clone()) {
            interaction.runtime.spawn_blocking(move || {
                if let Some(token) = token {
                    device.cancel(token);
                }
                if stopped {
                    speech_handoff(&handoff, &current, generation, || device.stop_speech());
                }
            });
        }
        state.error = if matches!(reason, VoiceInterrupt::Limit) {
            VoiceError::Limit
        } else {
            VoiceError::None
        };
        publish_view(app, &mut state);
    });
}

fn refusal(reason: VoiceRefusal) -> VoiceError {
    match reason {
        VoiceRefusal::Cancelled => VoiceError::None,
        VoiceRefusal::Unavailable => VoiceError::Unavailable,
        VoiceRefusal::PermissionDenied | VoiceRefusal::PermissionUndetermined => VoiceError::Denied,
        VoiceRefusal::Failed => VoiceError::Failed,
    }
}

fn binding(interaction: &Interaction) -> Option<VoiceBinding> {
    let host = interaction.client()?.proven_binding()?;
    chat(|open| VoiceBinding {
        instance: open.instance,
        session: open.session,
        host,
    })
}

fn writable(app: &MobileApp) -> bool {
    app.get_chat_model().send_enabled
}

fn press_mode_unchanged(requested: VoiceMode, selected: VoiceMode) -> bool {
    requested == selected
}

fn voice_press(app: &MobileApp) {
    VOICE.with(|voice| {
        let mut state = voice.borrow_mut();
        let (Some(device), Some(interaction)) = (state.device.clone(), state.interaction.clone()) else {
            return;
        };
        let Some(origin) = binding(&interaction) else { return };
        if state.waiting || state.press != 0 || state.hold.state() != HoldState::Idle {
            return;
        }
        let mode = state.hold.mode();
        let press = NEXT_QUERY.fetch_add(1, Ordering::Relaxed);
        state.press = press;
        publish_view(app, &mut state);
        let weak = app.as_weak();
        interaction.runtime.spawn(async move {
            let permission = tokio::task::spawn_blocking(move || device.permission(mode.kind())).await;
            let _ = weak.upgrade_in_event_loop(move |app| {
                VOICE.with(|voice| {
                    let mut state = voice.borrow_mut();
                    if state.press != press {
                        return;
                    }
                    state.press = 0;
                    if !press_mode_unchanged(mode, state.hold.mode()) {
                        publish_view(&app, &mut state);
                        return;
                    }
                    let Ok(permission) = permission else {
                        state.error = VoiceError::Failed;
                        publish_view(&app, &mut state);
                        return;
                    };
                    begin_voice(&app, &mut state, origin, mode, permission);
                });
            });
        });
    });
}

fn begin_voice(
    app: &MobileApp,
    state: &mut VoiceState,
    origin: VoiceBinding,
    mode: VoiceMode,
    permission: crate::PermissionState,
) {
    let (Some(device), Some(interaction)) = (state.device.clone(), state.interaction.clone()) else {
        return;
    };
    let plan = state.hold.start(origin.clone(), writable(app), permission);
    state.error = if state.hold.denied {
        VoiceError::Denied
    } else {
        VoiceError::None
    };
    let Some(plan) = plan else {
        publish_view(app, state);
        return;
    };
    let token = match plan {
        StartPlan::RequestPermission(token) | StartPlan::Record(token) => token,
    };
    state.token = Some(token);
    state.binding = Some(origin);
    state.destination = app.get_chat_model().agent.to_string();
    state.active.store(token.0, Ordering::SeqCst);
    match plan {
        StartPlan::RequestPermission(token) => {
            let weak = app.as_weak();
            interaction.runtime.spawn(async move {
                let result = tokio::task::spawn_blocking(move || device.request_permission(token, mode.kind())).await;
                let _ = weak.upgrade_in_event_loop(move |app| {
                    VOICE.with(|voice| {
                        let mut state = voice.borrow_mut();
                        if state.token != Some(token) {
                            return;
                        }
                        match result {
                            Ok(permission) => state.hold.permission_resolved(token, permission),
                            Err(_) => {
                                state.hold.interrupt();
                                state.error = VoiceError::Failed;
                            }
                        }
                        if state.hold.denied {
                            state.error = VoiceError::Denied;
                        }
                        state.token = None;
                        state.binding = None;
                        publish_view(&app, &mut state);
                    });
                });
            });
        }
        StartPlan::Record(token) => {
            let weak = app.as_weak();
            let active = Arc::clone(&state.active);
            interaction.runtime.spawn(async move {
                let result = tokio::task::spawn_blocking(move || {
                    let started = match mode {
                        VoiceMode::Direct => device.start_capture(token),
                        VoiceMode::Dictation => device.start_dictation(token),
                    };
                    if let Some(cancel) = cancel_after_start(&active, token, started.is_ok()) {
                        device.cancel(cancel);
                    }
                    started
                })
                .await;
                let _ = weak.upgrade_in_event_loop(move |app| {
                    VOICE.with(|voice| {
                        let mut state = voice.borrow_mut();
                        if state.token != Some(token) {
                            return;
                        }
                        match result {
                            Ok(Ok(())) => {
                                state.hold.recording_started(token);
                                state.started = Some(Instant::now());
                                tick(&app, token);
                            }
                            Ok(Err(reason)) => {
                                state.hold.interrupt();
                                state.token = None;
                                state.binding = None;
                                state.error = refusal(reason);
                            }
                            Err(_) => {
                                state.hold.interrupt();
                                state.token = None;
                                state.binding = None;
                                state.error = VoiceError::Failed;
                            }
                        }
                        publish_view(&app, &mut state);
                    });
                });
            });
        }
    }
    publish_view(app, state);
}

enum Finished {
    Capture(CaptureOutcome),
    Dictation(DictationOutcome),
}

fn voice_release(app: &MobileApp) {
    VOICE.with(|voice| {
        let mut state = voice.borrow_mut();
        if state.press != 0 || state.hold.state() == HoldState::Requesting {
            drop(state);
            interrupt_voice(app, VoiceInterrupt::ConversationClosed);
            return;
        }
        let (Some(device), Some(interaction), Some(origin)) =
            (state.device.clone(), state.interaction.clone(), state.binding.clone())
        else {
            return;
        };
        let Some(token) = state.hold.finish() else { return };
        state.started = None;
        let mode = state.hold.mode();
        publish_view(app, &mut state);
        let weak = app.as_weak();
        interaction.runtime.spawn(async move {
            let result = tokio::task::spawn_blocking(move || match mode {
                VoiceMode::Direct => Finished::Capture(device.finish_capture(token)),
                VoiceMode::Dictation => Finished::Dictation(device.finish_dictation(token)),
            })
            .await;
            let _ = weak.upgrade_in_event_loop(move |app| {
                finish_voice(&app, token, origin, result.ok());
            });
        });
    });
}

fn finish_voice(app: &MobileApp, token: VoiceToken, origin: VoiceBinding, result: Option<Finished>) {
    VOICE.with(|voice| {
        let mut state = voice.borrow_mut();
        if state.token != Some(token) {
            return;
        }
        let Some(interaction) = state.interaction.clone() else {
            return;
        };
        let current = binding(&interaction);
        let valid = current.as_ref() == Some(&origin) && writable(app);
        let mut send = None;
        let submission = Uuid::new_v4();
        match result {
            Some(Finished::Capture(outcome)) => {
                let limit = matches!(outcome, CaptureOutcome::Limit(_));
                let completion =
                    state
                        .hold
                        .complete_capture(token, outcome, current.as_ref().unwrap_or(&origin), valid, submission);
                match completion {
                    Completion::Voice { call, binding } => send = Some((call, binding)),
                    Completion::Stale => state.error = VoiceError::Stale,
                    Completion::Failed(reason) => state.error = refusal(reason),
                    Completion::Discarded if limit => state.error = VoiceError::Limit,
                    Completion::Discarded => {}
                }
            }
            Some(Finished::Dictation(outcome)) => {
                let limit = matches!(outcome, DictationOutcome::Limit(_));
                if !valid {
                    state.hold.interrupt();
                    state.error = VoiceError::Stale;
                } else {
                    match state.hold.complete_dictation(token, outcome) {
                        DictationCompletion::Insert(text) => {
                            let draft = app.get_chat_draft();
                            app.set_chat_draft([draft.as_str(), text.as_str()].concat().into());
                        }
                        DictationCompletion::Failed(reason) => state.error = refusal(reason),
                        DictationCompletion::Discarded if limit => state.error = VoiceError::Limit,
                        DictationCompletion::Discarded => {}
                    }
                }
            }
            None => {
                state.hold.interrupt();
                state.error = VoiceError::Failed;
            }
        }
        state.token = None;
        state.binding = None;
        if let Some((call, host)) = send {
            if let Some(client) = interaction.client() {
                state.waiting = true;
                state.pending = Some(submission);
                let weak = app.as_weak();
                interaction.runtime.spawn(async move {
                    let result = client.request_bound(&host, call).await;
                    let _ = weak.upgrade_in_event_loop(move |app| voice_receipt(&app, &origin, submission, result));
                });
            } else {
                state.error = VoiceError::Stale;
            }
        }
        publish_view(app, &mut state);
    });
}

fn voice_receipt(app: &MobileApp, origin: &VoiceBinding, submission: Uuid, result: Result<CallSuccess, CallError>) {
    VOICE.with(|voice| {
        let mut state = voice.borrow_mut();
        if state.pending != Some(submission) {
            return;
        }
        if chat(|open| open.instance) != Some(origin.instance) {
            state.waiting = false;
            state.pending = None;
            return;
        }
        let status = match result {
            Ok(CallSuccess::Voiced {
                enqueued: true,
                submission: receipt,
            }) if receipt.is_none() || receipt == Some(submission) => {
                state.waiting = false;
                state.outstanding.insert(submission);
                if let Some(result) = state.early_finished.remove(&submission)
                    && finished_voice(Some(submission), result, &mut state.outstanding)
                {
                    state.error = VoiceError::SendFailed;
                }
                HostStatus::Populated
            }
            Ok(CallSuccess::VoiceRefused { refusal: reason }) => {
                state.waiting = false;
                state.error = if matches!(
                    reason,
                    VoiceAdmissionRefusal::Unavailable | VoiceAdmissionRefusal::NotReady
                ) {
                    VoiceError::Unavailable
                } else {
                    VoiceError::Failed
                };
                HostStatus::Unavailable(HostReason::HostError)
            }
            Err(CallError::OutcomeUnknown) => HostStatus::OutcomeUnknown,
            Err(error) => {
                state.waiting = false;
                state.error = if matches!(error, CallError::StaleGeneration) {
                    VoiceError::Stale
                } else {
                    VoiceError::SendFailed
                };
                call_status(Err(error))
            }
            Ok(_) => {
                state.waiting = false;
                state.error = VoiceError::Failed;
                HostStatus::Unavailable(HostReason::HostError)
            }
        };
        if !state.waiting {
            state.pending = None;
        }
        let instance = origin.instance;
        let _ = app.as_weak().upgrade_in_event_loop(move |app| {
            with_chat(&app, |open| {
                if open.instance == instance {
                    open.outcome = status;
                }
            });
        });
        publish_view(app, &mut state);
    });
}

fn voice_toggle(app: &MobileApp) {
    if VOICE.with(|voice| voice.borrow().hold.state() == HoldState::Recording) {
        voice_release(app);
    } else {
        voice_press(app);
    }
}

fn speech_is_current(current: &AtomicU64, token: VoiceToken) -> bool {
    current.load(Ordering::SeqCst) == token.0 && token.0 != 0
}

/// Serializes the generation check and short handoff action, not native playback registration
/// or blocking playback, under the lock.
fn speech_handoff(lock: &Mutex<()>, current: &AtomicU64, generation: u64, action: impl FnOnce()) -> bool {
    let Ok(_guard) = lock.lock() else { return false };
    if current.load(Ordering::SeqCst) != generation {
        return false;
    }
    action();
    true
}

fn cancel_after_start(current: &AtomicU64, token: VoiceToken, started: bool) -> Option<VoiceToken> {
    (started && !speech_is_current(current, token)).then_some(token)
}

fn read_aloud(app: &MobileApp, row: &str) {
    VOICE.with(|voice| {
        let mut state = voice.borrow_mut();
        let (Some(device), Some(interaction)) = (state.device.clone(), state.interaction.clone()) else {
            return;
        };
        let utterances = chat(|open| {
            let store = host_store();
            let turn = open
                .turns(store.as_ref())
                .into_iter()
                .find(|turn| turn.id.key() == row)?;
            let prose: Vec<_> = turn
                .parts
                .iter()
                .filter_map(|part| match part {
                    Part::Text(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            Some(utterances_for_row(&prose))
        })
        .flatten()
        .unwrap_or_default();
        let available = (state.availability.speech && !utterances.is_empty()) || state.speech.speaking_row() == row;
        let action = state.speech.toggle(row, available);
        let generation = state.speech_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let current_generation = Arc::clone(&state.speech_generation);
        let handoff = Arc::clone(&state.speech_handoff);
        let mut view = app.get_chat_voice();
        view.speech_failure_row = Default::default();
        view.speech_failure = Default::default();
        app.set_chat_voice(view);
        let switching = matches!(&action, SpeechAction::Switch { .. });
        match action {
            SpeechAction::Stop => {
                state.speech_token.store(0, Ordering::SeqCst);
                interaction.runtime.spawn_blocking(move || {
                    speech_handoff(&handoff, &current_generation, generation, || device.stop_speech());
                });
            }
            SpeechAction::Speak { token, .. } | SpeechAction::Switch { token, .. } => {
                state.speech_token.store(token.0, Ordering::SeqCst);
                let current = Arc::clone(&state.speech_token);
                let weak = app.as_weak();
                interaction.runtime.spawn(async move {
                    let result = tokio::task::spawn_blocking(move || {
                        if !speech_handoff(&handoff, &current_generation, generation, || {
                            if switching {
                                device.stop_speech();
                            }
                        }) {
                            return crate::SpeechEnd::Cancelled;
                        }
                        if !device.speech_available() {
                            crate::SpeechEnd::Refused
                        } else if speech_is_current(&current, token) {
                            let end = device.speak(token, utterances);
                            if speech_is_current(&current, token) {
                                end
                            } else {
                                crate::SpeechEnd::Cancelled
                            }
                        } else {
                            crate::SpeechEnd::Cancelled
                        }
                    })
                    .await
                    .unwrap_or(crate::SpeechEnd::Failed);
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        VOICE.with(|voice| {
                            let mut state = voice.borrow_mut();
                            if speech_is_current(&state.speech_token, token) {
                                state.speech_token.store(0, Ordering::SeqCst);
                            }
                            if let Some((row, failure)) = state.speech.finished(token, result) {
                                let mut view = app.get_chat_voice();
                                view.speech_failure_row = row.into();
                                view.speech_failure = match failure {
                                    SpeechFailure::Refused => "refused",
                                    SpeechFailure::Failed => "failed",
                                }
                                .into();
                                app.set_chat_voice(view);
                            }
                            publish_view(&app, &mut state);
                        });
                    });
                });
            }
            SpeechAction::Unavailable => {
                let mut view = app.get_chat_voice();
                view.speech_failure_row = row.into();
                view.speech_failure = "refused".into();
                app.set_chat_voice(view);
            }
        }
        publish_view(app, &mut state);
    });
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{
        VoiceError, cancel_after_start, elapsed, elapsed_readout, finished_voice, observe_voice_result,
        press_mode_unchanged, publish, refusal, speech_handoff, speech_is_current,
    };
    use crate::{VoiceRefusal, VoiceToken};

    #[test]
    fn device_refusals_map_to_voice_feedback() {
        assert_eq!(refusal(VoiceRefusal::Cancelled), VoiceError::None);
        assert_eq!(refusal(VoiceRefusal::Unavailable), VoiceError::Unavailable);
        assert_eq!(refusal(VoiceRefusal::PermissionDenied), VoiceError::Denied);
        assert_eq!(refusal(VoiceRefusal::PermissionUndetermined), VoiceError::Denied);
        assert_eq!(refusal(VoiceRefusal::Failed), VoiceError::Failed);
    }

    #[test]
    fn voice_errors_publish_the_expected_tokens() {
        for (error, expected) in [
            (VoiceError::None, ""),
            (VoiceError::Denied, "denied"),
            (VoiceError::Unavailable, "unavailable"),
            (VoiceError::Failed, "failed"),
            (VoiceError::Limit, "limit"),
            (VoiceError::SendFailed, "send-failed"),
            (VoiceError::Stale, "stale"),
        ] {
            assert_eq!(publish(error), expected);
        }
    }

    #[test]
    fn stopped_or_replaced_speech_cannot_start_on_a_worker() {
        let current = AtomicU64::new(7);
        assert!(speech_is_current(&current, VoiceToken(7)));
        current.store(8, Ordering::SeqCst);
        assert!(!speech_is_current(&current, VoiceToken(7)));
        assert!(speech_is_current(&current, VoiceToken(8)));
        current.store(0, Ordering::SeqCst);
        assert!(!speech_is_current(&current, VoiceToken(8)));
        assert!(!speech_is_current(&current, VoiceToken(0)));
    }

    #[test]
    fn interrupted_start_is_not_current_after_it_returns() {
        let active = AtomicU64::new(12);
        assert_eq!(cancel_after_start(&active, VoiceToken(12), true), None);
        active.store(0, Ordering::SeqCst);
        assert_eq!(cancel_after_start(&active, VoiceToken(12), true), Some(VoiceToken(12)));
        assert_eq!(cancel_after_start(&active, VoiceToken(12), false), None);
    }

    #[test]
    fn changed_mode_discards_pending_permission_answer() {
        use crate::chat_voice::VoiceMode;
        assert!(press_mode_unchanged(VoiceMode::Direct, VoiceMode::Direct));
        assert!(!press_mode_unchanged(VoiceMode::Direct, VoiceMode::Dictation));
    }

    #[test]
    fn elapsed_formats_and_clears() {
        assert_eq!(elapsed(0), "0:00");
        assert_eq!(elapsed(65), "1:05");
        assert_eq!(elapsed_readout(None), "");
    }

    #[test]
    fn only_failed_outstanding_voice_is_reported() {
        let id = uuid::Uuid::new_v4();
        let other = uuid::Uuid::new_v4();
        let mut outstanding = HashSet::from([id]);
        assert!(!finished_voice(
            Some(other),
            hermes::QueueResult::Failed,
            &mut outstanding
        ));
        assert!(!finished_voice(
            Some(id),
            hermes::QueueResult::Deferred,
            &mut outstanding
        ));
        assert!(finished_voice(Some(id), hermes::QueueResult::Failed, &mut outstanding));
        assert!(!finished_voice(Some(id), hermes::QueueResult::Failed, &mut outstanding));
    }

    #[test]
    fn stale_speech_jobs_skip_and_switch_stops_under_handoff() {
        let lock = Mutex::new(());
        let generation = AtomicU64::new(2);
        assert!(!speech_handoff(&lock, &generation, 1, || panic!("stale stop")));
        assert!(!speech_handoff(&lock, &generation, 1, || panic!("stale speak")));
        assert!(speech_handoff(&lock, &generation, 2, || assert!(
            lock.try_lock().is_err()
        )));
    }

    #[test]
    fn result_before_receipt_is_correlated_without_claimed_rows() {
        let id = uuid::Uuid::new_v4();
        let other = uuid::Uuid::new_v4();
        let mut outstanding = HashSet::new();
        let mut early = HashMap::new();
        assert!(!observe_voice_result(
            Some(other),
            hermes::QueueResult::Failed,
            Some(id),
            &mut outstanding,
            &mut early
        ));
        assert!(!observe_voice_result(
            Some(id),
            hermes::QueueResult::Failed,
            Some(id),
            &mut outstanding,
            &mut early
        ));
        outstanding.insert(id);
        assert!(finished_voice(Some(id), early.remove(&id).unwrap(), &mut outstanding));
        assert!(early.is_empty());
    }
}

impl Interaction {
    pub(crate) fn bind_voice(&self, app: &Weak<MobileApp>, device: Option<Arc<dyn VoiceDevice>>) {
        let Some(window) = app.upgrade() else { return };
        VOICE.with(|voice| {
            let mut state = voice.borrow_mut();
            state.active.store(0, Ordering::SeqCst);
            if let (Some(token), Some(previous)) = (state.hold.interrupt(), state.device.clone()) {
                self.runtime.spawn_blocking(move || previous.cancel(token));
            }
            state.speech_token.store(0, Ordering::SeqCst);
            let generation = state.speech_generation.fetch_add(1, Ordering::SeqCst) + 1;
            if state.speech.stop_all()
                && let Some(previous) = &state.device
            {
                let previous = Arc::clone(previous);
                let current = Arc::clone(&state.speech_generation);
                let handoff = Arc::clone(&state.speech_handoff);
                self.runtime.spawn_blocking(move || {
                    speech_handoff(&handoff, &current, generation, || previous.stop_speech());
                });
            }
            let speech_generation = Arc::clone(&state.speech_generation);
            let speech_handoff = Arc::clone(&state.speech_handoff);
            *state = VoiceState {
                device: device.clone(),
                interaction: Some(self.clone()),
                speech_generation,
                speech_handoff,
                ..VoiceState::default()
            };
        });
        if let Some(device) = device {
            let weak = app.clone();
            let events = Arc::new(move |event| {
                let _ = weak.upgrade_in_event_loop(move |app| match event {
                    VoiceEvent::Backgrounded => interrupt_voice(&app, VoiceInterrupt::Backgrounded),
                    VoiceEvent::LimitReached(token, _) => {
                        if VOICE.with(|voice| voice.borrow().token == Some(token)) {
                            interrupt_voice(&app, VoiceInterrupt::Limit);
                        }
                    }
                });
            });
            self.runtime
                .spawn_blocking(move || device.bind_events(events));
        }
        let weak = app.clone();
        window.on_chat_voice_press(move || {
            if let Some(app) = weak.upgrade() {
                voice_press(&app);
            }
        });
        let weak = app.clone();
        window.on_chat_voice_release(move || {
            if let Some(app) = weak.upgrade() {
                voice_release(&app);
            }
        });
        let weak = app.clone();
        window.on_chat_voice_toggle(move || {
            if let Some(app) = weak.upgrade() {
                voice_toggle(&app);
            }
        });
        let weak = app.clone();
        window.on_chat_voice_cancel(move || {
            if let Some(app) = weak.upgrade() {
                interrupt_voice(&app, VoiceInterrupt::ConversationClosed);
            }
        });
        let weak = app.clone();
        window.on_chat_voice_mode(move |mode| {
            if let Some(app) = weak.upgrade() {
                VOICE.with(|voice| {
                    let mut state = voice.borrow_mut();
                    if state.press != 0 {
                        return;
                    }
                    match mode.as_str() {
                        "direct" => state.hold.select_mode(VoiceMode::Direct),
                        "dictation" => state.hold.select_mode(VoiceMode::Dictation),
                        _ => return,
                    }
                    publish_view(&app, &mut state);
                });
            }
        });
        let weak = app.clone();
        window.on_chat_read_aloud(move |row| {
            if let Some(app) = weak.upgrade() {
                read_aloud(&app, row.as_str());
            }
        });
        refresh_voice(&window);
    }
}
