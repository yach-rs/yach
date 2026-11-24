//! Per-turn provider evidence and local monotonic dispatch timing.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use corv::{DiscussSessionId, DiscussTurnUsage};

use super::view_model::TurnIdentity;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TurnUsage {
    pub ordinal: i64,
    pub model_id: Option<String>,
    pub output_tokens: Option<u64>,
    pub thought_tokens: Option<u64>,
    pub input_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub end_to_end_ms: Option<i64>,
    pub incomplete: bool,
}

impl From<&DiscussTurnUsage> for TurnUsage {
    fn from(value: &DiscussTurnUsage) -> Self {
        Self {
            ordinal: value.turn_ordinal,
            model_id: value.model_id.clone(),
            output_tokens: value.output_tokens,
            thought_tokens: value.thought_tokens,
            input_tokens: value.input_tokens,
            total_tokens: value.total_tokens,
            end_to_end_ms: value.end_to_end_ms,
            incomplete: value.usage_is_incomplete,
        }
    }
}

impl TurnUsage {
    pub(crate) fn tokens_per_second(&self) -> Option<f64> {
        let millis = self.end_to_end_ms.filter(|ms| *ms > 0)?;
        Some(self.output_tokens? as f64 * 1000.0 / millis as f64)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct UsageStore {
    snapshots: HashMap<(DiscussSessionId, i64), TurnUsage>,
    bindings: HashMap<TurnIdentity, (DiscussSessionId, i64)>,
}

impl UsageStore {
    pub(super) fn record(&mut self, session: DiscussSessionId, usage: &DiscussTurnUsage) {
        let key = (session, usage.turn_ordinal);
        let mut snapshot = TurnUsage::from(usage);
        if let Some(previous) = self.snapshots.get(&key)
            && self.bindings.values().any(|bound| *bound == key)
        {
            snapshot.end_to_end_ms = previous.end_to_end_ms;
        }
        self.snapshots.insert(key, snapshot);
    }

    pub(super) fn bind(&mut self, session: DiscussSessionId, ordinal: i64, identity: TurnIdentity) {
        self.bindings.entry(identity).or_insert((session, ordinal));
    }

    pub(super) fn for_identity(&self, identity: &TurnIdentity) -> Option<&TurnUsage> {
        let key = self.bindings.get(identity)?;
        self.snapshots.get(key)
    }
}

/// Immutable timing for the existing dispatch identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TimingResult {
    pub session: DiscussSessionId,
    pub generation: u64,
    pub event_offset: u64,
    pub dispatch_id: u64,
    pub ttft: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TimingStart {
    pub session: DiscussSessionId,
    pub generation: u64,
    pub dispatch_id: u64,
    pub start: Instant,
}

/// Owned by the composer from queue claim through acknowledgement and first output.
#[derive(Clone, Debug)]
pub(super) struct TimingProbe {
    session: DiscussSessionId,
    generation: u64,
    event_offset: u64,
    dispatch_id: u64,
    start: Arc<OnceLock<Instant>>,
    first: Option<Instant>,
    acknowledged: bool,
    resolved: bool,
}

impl TimingProbe {
    pub(super) fn new(session: DiscussSessionId, generation: u64, event_offset: u64, dispatch_id: u64) -> Self {
        Self {
            session,
            generation,
            event_offset,
            dispatch_id,
            start: Arc::new(OnceLock::new()),
            first: None,
            acknowledged: false,
            resolved: false,
        }
    }

    pub(super) fn start_slot(&self) -> Arc<OnceLock<Instant>> {
        Arc::clone(&self.start)
    }

    pub(super) fn observe(&mut self, at: Instant) -> Option<TimingResult> {
        if self.start.get().is_some_and(|start| at >= *start) && self.first.is_none() {
            self.first = Some(at);
        }
        self.result()
    }

    pub(super) fn acknowledge(&mut self) -> Option<TimingResult> {
        self.acknowledged = true;
        self.result()
    }

    fn result(&mut self) -> Option<TimingResult> {
        if !self.acknowledged || self.resolved {
            return None;
        }
        let ttft = self.first?.checked_duration_since(*self.start.get()?)?;
        self.resolved = true;
        Some(TimingResult {
            session: self.session,
            generation: self.generation,
            event_offset: self.event_offset,
            dispatch_id: self.dispatch_id,
            ttft,
        })
    }
}
