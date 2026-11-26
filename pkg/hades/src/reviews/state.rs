use super::types::{Decision, DecisionKind, EffectiveState, ReviewResult};

/// Derives the current disposition from the latest decision and its revision marker.
pub(super) fn effective_state(decisions: &[Decision], revision_marker: Option<u32>) -> EffectiveState {
    let Some(latest) = decisions.iter().max_by_key(|decision| decision.sequence) else {
        return EffectiveState::Undecided;
    };
    match latest.kind {
        DecisionKind::Fix => EffectiveState::Fix,
        DecisionKind::NoFix => EffectiveState::NoFix,
        DecisionKind::Reject => EffectiveState::Reject,
        DecisionKind::Modify if revision_marker == Some(latest.sequence) => EffectiveState::Undecided,
        DecisionKind::Modify => EffectiveState::Outstanding,
    }
}

/// Returns whether a disposition is final.
pub(super) fn is_terminal(state: EffectiveState) -> bool {
    matches!(
        state,
        EffectiveState::Fix | EffectiveState::NoFix | EffectiveState::Reject
    )
}

/// Counts terminal findings and all findings, respectively.
pub(super) fn progress(states: impl IntoIterator<Item = EffectiveState>) -> (u32, u32) {
    states.into_iter().fold((0, 0), |(terminal, total), state| {
        (terminal + u32::from(is_terminal(state)), total + 1)
    })
}

/// Derives the final result from this review's findings.
pub(super) fn derive_result(states: impl IntoIterator<Item = EffectiveState>) -> ReviewResult {
    if states.into_iter().any(|state| state == EffectiveState::Fix) {
        ReviewResult::Fail
    } else {
        ReviewResult::Pass
    }
}

/// Returns whether all findings have terminal dispositions.
pub(super) fn is_finalizable(states: impl IntoIterator<Item = EffectiveState>) -> bool {
    states.into_iter().all(is_terminal)
}

/// Only the latest Modify decision can be answered by a revision.
pub(super) fn can_answer(decisions: &[Decision], responds_to: u32) -> bool {
    decisions
        .iter()
        .max_by_key(|decision| decision.sequence)
        .is_some_and(|latest| latest.sequence == responds_to && latest.kind == DecisionKind::Modify)
}

#[cfg(test)]
mod tests {
    use super::{can_answer, derive_result, effective_state, is_finalizable, is_terminal, progress};
    use crate::reviews::types::{Decision, DecisionKind, EffectiveState, ReviewActor, ReviewResult};

    fn decision(sequence: u32, kind: DecisionKind) -> Decision {
        Decision {
            sequence,
            kind,
            actor: ReviewActor::User,
            reason: None,
            decided_at: 0,
        }
    }

    #[test]
    fn effective_state_tracks_decisions_and_revision() {
        assert_eq!(effective_state(&[], None), EffectiveState::Undecided);
        for (kind, expected) in [
            (DecisionKind::Fix, EffectiveState::Fix),
            (DecisionKind::NoFix, EffectiveState::NoFix),
            (DecisionKind::Reject, EffectiveState::Reject),
        ] {
            assert_eq!(effective_state(&[decision(1, kind)], Some(1)), expected);
            assert!(is_terminal(expected));
        }
        let decisions = [decision(1, DecisionKind::Modify)];
        assert_eq!(effective_state(&decisions, None), EffectiveState::Outstanding);
        assert_eq!(effective_state(&decisions, Some(1)), EffectiveState::Undecided);
        assert!(!is_terminal(EffectiveState::Outstanding));
        assert!(!is_terminal(EffectiveState::Undecided));
    }

    #[test]
    fn newest_modify_requires_its_own_revision_even_when_unsorted() {
        let decisions = [decision(2, DecisionKind::Modify), decision(1, DecisionKind::Modify)];
        assert_eq!(effective_state(&decisions, Some(1)), EffectiveState::Outstanding);
        assert_eq!(effective_state(&decisions, Some(2)), EffectiveState::Undecided);
        assert!(!can_answer(&decisions, 1));
        assert!(can_answer(&decisions, 2));
        let superseded = [decision(2, DecisionKind::Fix), decision(1, DecisionKind::Modify)];
        assert!(!can_answer(&superseded, 1));
        assert!(!can_answer(&superseded, 2));
        assert!(!can_answer(&[], 1));
        assert_eq!(effective_state(&superseded, Some(1)), EffectiveState::Fix);
    }

    #[test]
    fn progress_counts_only_terminal_findings() {
        let states = [
            EffectiveState::Fix,
            EffectiveState::NoFix,
            EffectiveState::Reject,
            EffectiveState::Outstanding,
            EffectiveState::Undecided,
        ];
        assert_eq!(progress(states), (3, 5));
        assert!(!is_finalizable(states));
        assert!(is_finalizable([
            EffectiveState::Fix,
            EffectiveState::NoFix,
            EffectiveState::Reject
        ]));
    }

    #[test]
    fn result_and_finalizability_cover_empty_and_decided_reviews() {
        assert_eq!(progress([]), (0, 0));
        assert!(is_finalizable([]));
        assert_eq!(derive_result([]), ReviewResult::Pass);
        assert_eq!(
            derive_result([EffectiveState::NoFix, EffectiveState::Reject]),
            ReviewResult::Pass
        );
        assert_eq!(
            derive_result([EffectiveState::NoFix, EffectiveState::Fix]),
            ReviewResult::Fail
        );
    }
}
