//! What every screen needs: host statuses and marks as view values, and row models that
//! survive from one snapshot to the next.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use hades::gate::{DecisionKind, GateEvaluation, GatePolicySelection};
use hades::ticket::{EntryStatus, FinishedStage, GateReadView, SequenceDefinition, TicketReadView};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{LoadStatus, MobileApp, Reason, StateMark};

/// Why a read or an action on the host did not succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostReason {
    NotAuthorized,
    HostError,
    StaleGeneration,
    TransportUnavailable,
    TooLarge,
    NotAvailable,
    Capacity,
    Unsupported,
    SupportUnknown,
    Locked,
}

/// How a read or an action on the host went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HostStatus {
    #[default]
    Idle,
    Loading,
    Populated,
    Unavailable(HostReason),
    ErrorWithRetry(HostReason),
    OutcomeUnknown,
}

/// Whether a control can be used now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Eligibility {
    Eligible,
    NotReady,
    NoActiveTurn,
}

pub(crate) fn load_status(status: &HostStatus) -> LoadStatus {
    match status {
        HostStatus::Idle => LoadStatus::Idle,
        HostStatus::Loading => LoadStatus::Loading,
        HostStatus::Populated => LoadStatus::Populated,
        HostStatus::Unavailable(_) => LoadStatus::Unavailable,
        HostStatus::ErrorWithRetry(_) => LoadStatus::ErrorWithRetry,
        HostStatus::OutcomeUnknown => LoadStatus::OutcomeUnknown,
    }
}

pub(crate) fn reason_value(reason: HostReason) -> Reason {
    match reason {
        HostReason::NotAuthorized => Reason::NotAuthorized,
        HostReason::HostError => Reason::HostError,
        HostReason::StaleGeneration => Reason::StaleGeneration,
        HostReason::TransportUnavailable => Reason::TransportUnavailable,
        HostReason::TooLarge => Reason::TooLarge,
        HostReason::NotAvailable => Reason::NotAvailable,
        HostReason::Capacity => Reason::CapacityRefused,
        HostReason::Unsupported => Reason::Unsupported,
        HostReason::SupportUnknown => Reason::SupportUnknown,
        HostReason::Locked => Reason::Locked,
    }
}

/// The view's status and reason for a host status.
pub(crate) fn status_reason(status: &HostStatus) -> (LoadStatus, Reason) {
    let reason = match status {
        HostStatus::Unavailable(reason) | HostStatus::ErrorWithRetry(reason) => reason_value(*reason),
        _ => Reason::default(),
    };
    (load_status(status), reason)
}

/// The status of something the store reads: held, failed, or still being read.
pub(crate) fn read_status<T>(held: &Option<T>, failed: bool) -> HostStatus {
    match held {
        Some(_) => HostStatus::Populated,
        None if failed => HostStatus::ErrorWithRetry(HostReason::HostError),
        None => HostStatus::Loading,
    }
}

pub(crate) fn eligible(value: &Eligibility, connected: bool) -> bool {
    connected && matches!(value, Eligibility::Eligible)
}

/// Why a control is disabled, in the user's words; empty when it is enabled.
pub(crate) fn eligibility_reason(app: &MobileApp, value: &Eligibility, connected: bool) -> slint::SharedString {
    let labels = app.global::<crate::MobileLabels>();
    if !connected {
        return labels.get_reason_transport_unavailable();
    }
    match value {
        Eligibility::NotReady => labels.get_eligibility_not_ready(),
        Eligibility::NoActiveTurn => labels.get_eligibility_no_active_turn(),
        Eligibility::Eligible => Default::default(),
    }
}

/// A host enum's wire name, shown where the host supplies no display text.
pub(crate) fn wire(value: serde_json::Result<serde_json::Value>) -> String {
    value
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// A ticket's stage line. `selected` is the stage the screen is showing, and the current
/// stage carries the ticket's current fact.
pub(crate) fn stage_line(view: &TicketReadView, selected: u32) -> Vec<crate::StageItem> {
    let ticket = &view.ticket;
    ticket
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let current = entry.stage_number == ticket.current_stage;
            let gate = view.gates.get(index).and_then(Option::as_ref);
            crate::StageItem {
                number: i32::try_from(entry.stage_number).unwrap_or(i32::MAX),
                name: entry.definition.step_name(entry.stage_number).into(),
                current,
                selected: entry.stage_number == selected,
                publication: matches!(entry.definition, SequenceDefinition::Publication { .. }),
                fact: if current {
                    wire(serde_json::to_value(view.current_fact.text)).into()
                } else {
                    Default::default()
                },
                mark: flow_mark(&entry.status, gate),
                gate_mark: gate_mark(gate),
                reached: !matches!(entry.status, EntryStatus::Upcoming),
            }
        })
        .collect()
}

fn flow_mark(status: &EntryStatus, gate: Option<&GateReadView>) -> StateMark {
    match status {
        EntryStatus::Upcoming => StateMark::Upcoming,
        EntryStatus::Running
            if gate.is_some_and(|gate| gate.flow_failed && gate_mark(Some(gate)) != StateMark::Passed) =>
        {
            StateMark::Failed
        }
        EntryStatus::Running if gate.is_some_and(|gate| gate.flow_completed) => StateMark::Passed,
        EntryStatus::Running => StateMark::Active,
        EntryStatus::Finished {
            outcome: FinishedStage::Completed | FinishedStage::OverrideSettled,
        } => StateMark::Passed,
        EntryStatus::Finished { .. } | EntryStatus::LaunchFailed => StateMark::Failed,
        EntryStatus::NeverStartedDeclined | EntryStatus::NeverStartedCancelled => StateMark::Waiting,
    }
}

fn gate_mark(gate: Option<&GateReadView>) -> StateMark {
    match gate
        .and_then(|gate| gate.history.last())
        .map(|decision| decision.kind)
    {
        Some(DecisionKind::Override) => return StateMark::Passed,
        Some(DecisionKind::Decline) => return StateMark::Failed,
        _ => {}
    }
    match gate.and_then(|gate| gate.state) {
        Some(GateEvaluation::WaitingForWork) => StateMark::Waiting,
        Some(GateEvaluation::WaitingForApproval)
            if gate.is_some_and(|gate| matches!(gate.rule, GatePolicySelection::Quorum { .. })) =>
        {
            StateMark::Waiting
        }
        Some(GateEvaluation::WaitingForApproval) => StateMark::Approval,
        Some(GateEvaluation::Blocked) => StateMark::Decision,
        Some(GateEvaluation::Open) => StateMark::Passed,
        None => StateMark::Upcoming,
    }
}

/// A chat mark the host reported as the view's mark, its reason and its subagent count.
pub(crate) fn chat_mark(mark: &hermes::ChatMark) -> (crate::ChatMark, Reason, i32) {
    let (mark, count) = match mark {
        hermes::ChatMark::Unknown => (crate::ChatMark::Loading, 0),
        hermes::ChatMark::NoChat => (crate::ChatMark::NoChat, 0),
        hermes::ChatMark::Idle { .. } => (crate::ChatMark::Idle, 0),
        hermes::ChatMark::Working => (crate::ChatMark::Working, 0),
        hermes::ChatMark::BuildRunning => (crate::ChatMark::BuildRunning, 0),
        hermes::ChatMark::SubagentsWorking { count } => (
            crate::ChatMark::SubagentsWorking,
            i32::try_from(*count).unwrap_or(i32::MAX),
        ),
        hermes::ChatMark::NeedsDecision => (crate::ChatMark::NeedsDecision, 0),
    };
    (mark, Reason::TransportUnavailable, count)
}

/// Decodes the normalized PNG returned by the host's avatar read.
pub(crate) fn avatar_image(bytes: &Option<Vec<u8>>) -> Option<slint::Image> {
    bytes
        .as_deref()
        .and_then(|data| slint::Image::load_from_data(data, Some("png")).ok())
}

pub(crate) fn relative_time(app: &MobileApp, timestamp_ms: i64) -> slint::SharedString {
    let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
        return Default::default();
    };
    let Ok(now_ms) = i64::try_from(now.as_millis()) else {
        return Default::default();
    };
    let seconds = now_ms.saturating_sub(timestamp_ms).max(0) / 1_000;
    let labels = app.global::<crate::MobileLabels>();
    if seconds < 60 {
        return labels.get_time_just_now();
    }
    if (86_400..172_800).contains(&seconds) {
        return labels.get_time_yesterday();
    }
    let (count, suffix) = if seconds < 3_600 {
        (seconds / 60, labels.get_time_minutes_suffix())
    } else if seconds < 86_400 {
        (seconds / 3_600, labels.get_time_hours_suffix())
    } else {
        (seconds / 86_400, labels.get_time_days_suffix())
    };
    let mut result = count.to_string();
    result.push(' ');
    result.push_str(suffix.as_str());
    result.into()
}

/// Nested row models by key, so a parent row keeps its child model between snapshots.
pub(crate) type Nested<T> = RefCell<HashMap<String, Weak<VecModel<T>>>>;

/// Updates the child model for `key` without resetting rows already on screen.
pub(crate) fn cached<T: Clone + PartialEq + 'static>(cache: &Nested<T>, key: &str, items: Vec<T>) -> ModelRc<T> {
    let mut cache = cache.borrow_mut();
    cache.retain(|_, model| model.strong_count() != 0);
    let model = cache.get(key).and_then(Weak::upgrade).unwrap_or_default();
    for index in (items.len()..model.row_count()).rev() {
        model.remove(index);
    }
    for (index, item) in items.into_iter().enumerate() {
        match model.row_data(index) {
            Some(current) if current != item => model.set_row_data(index, item),
            Some(_) => {}
            None => model.push(item),
        }
    }
    cache.insert(key.to_owned(), Rc::downgrade(&model));
    ModelRc::from(model)
}

/// Reconcile rows by stable identity, preserving the model and unchanged rows.
pub(crate) fn reconcile<K, T>(model: &Rc<VecModel<T>>, old: &mut Vec<(K, T)>, next: Vec<(K, T)>)
where
    K: Eq,
    T: Clone + PartialEq + 'static,
{
    if old.len() == next.len() && old.iter().zip(&next).all(|(old, next)| old.0 == next.0) {
        for (index, ((_, current), (_, value))) in old.iter_mut().zip(next).enumerate() {
            if *current != value {
                model.set_row_data(index, value.clone());
                *current = value;
            }
        }
        return;
    }
    for index in (0..old.len()).rev() {
        if !next.iter().any(|(key, _)| *key == old[index].0) {
            old.remove(index);
            model.remove(index);
        }
    }
    for (index, (key, value)) in next.into_iter().enumerate() {
        if old.get(index).is_some_and(|row| row.0 == key) {
            if old[index].1 != value {
                model.set_row_data(index, value.clone());
                old[index].1 = value;
            }
        } else {
            if let Some(position) = old.iter().position(|row| row.0 == key) {
                old.remove(position);
                model.remove(position);
            }
            model.insert(index, value.clone());
            old.insert(index, (key, value));
        }
    }
}

/// A row list reconciled by identity: the model the view holds and the rows last put in it.
pub(crate) struct Rows<K, T: Clone + 'static> {
    model: Rc<VecModel<T>>,
    rows: Vec<(K, T)>,
}

impl<K, T: Clone + 'static> Default for Rows<K, T> {
    fn default() -> Self {
        Self {
            model: Rc::default(),
            rows: Vec::new(),
        }
    }
}

impl<K: Eq, T: Clone + PartialEq + 'static> Rows<K, T> {
    /// Updates the rows in place and returns the model for the view.
    pub(crate) fn set(&mut self, next: Vec<(K, T)>) -> ModelRc<T> {
        reconcile(&self.model, &mut self.rows, next);
        ModelRc::from(self.model.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::avatar_image;

    #[test]
    fn host_png_decodes_to_a_displayable_avatar() {
        let png = include_bytes!("../../content/logos/yach_tray.png").to_vec();
        let size = avatar_image(&Some(png)).expect("decode the PNG").size();
        assert!(size.width > 0 && size.height > 0);
    }
}
