use std::cmp::Ordering;

use aves::auth::MachineIssuerId;

use super::messages::AnnounceProjectRoutineSourceInput;
use super::routine_sources::{
    AnnounceRoutineSourceAction as Action, RoutineSourceAcknowledgement, RoutineSourceAnnounceOutcome as Outcome,
    RoutineSourceAnnounceRefusal as Refusal, RoutineSourceProjection,
};

pub(super) struct AnnounceDecision {
    pub(super) outcome: Outcome,
    pub(super) write: Option<RoutineSourceProjection>,
}

fn result(outcome: Outcome, write: Option<RoutineSourceProjection>) -> AnnounceDecision {
    AnnounceDecision { outcome, write }
}

fn refused(reason: Refusal) -> AnnounceDecision {
    result(Outcome::Refused { reason }, None)
}

fn acknowledged(
    request: &AnnounceProjectRoutineSourceInput,
    receiver: &MachineIssuerId,
    owner: &MachineIssuerId,
    write: Option<RoutineSourceProjection>,
) -> AnnounceDecision {
    result(
        Outcome::Acknowledged {
            proof: RoutineSourceAcknowledgement {
                routine_id: request.routine_id,
                pair: request.pair,
                owner: owner.clone(),
                receiver: receiver.clone(),
            },
        },
        write,
    )
}

fn released(request: &AnnounceProjectRoutineSourceInput, write: Option<RoutineSourceProjection>) -> AnnounceDecision {
    result(Outcome::Released { pair: request.pair }, write)
}

fn pending(
    request: &AnnounceProjectRoutineSourceInput,
    owner: &MachineIssuerId,
    write: Option<RoutineSourceProjection>,
) -> AnnounceDecision {
    result(
        Outcome::CutoverPending {
            new_owner: owner.clone(),
            prepared: request.pair,
        },
        write,
    )
}

fn new_projection(request: &AnnounceProjectRoutineSourceInput, receiver: &MachineIssuerId) -> RoutineSourceProjection {
    let (kind, _, _, source_id) = request
        .source
        .identity()
        .expect("validated source identity");
    RoutineSourceProjection {
        kind,
        receiving_machine: receiver.to_string(),
        source_id,
        routine_id: request.routine_id,
        filter: request.source.clone(),
        owner: request.requester.clone(),
        definition_revision: request.pair.revision,
        high_water: request.pair,
        live: true,
        cutover_pending_owner: None,
        cutover_origin_owner: None,
    }
}

/// Apply the persisted ownership and pair fence without performing I/O.
pub(super) fn decide_announcement(
    row: Option<&RoutineSourceProjection>,
    receiver: &MachineIssuerId,
    request: &AnnounceProjectRoutineSourceInput,
) -> AnnounceDecision {
    if let Action::OwnerChange { prepared, .. } = &request.action
        && *prepared != request.pair
    {
        return refused(Refusal::InvalidConfiguration);
    }
    let Some(row) = row else {
        return if matches!(request.action, Action::Create) {
            acknowledged(
                request,
                receiver,
                &request.requester,
                Some(new_projection(request, receiver)),
            )
        } else {
            refused(Refusal::NotBound)
        };
    };
    match request.pair.cmp(&row.high_water) {
        Ordering::Less => refused(Refusal::StalePair),
        Ordering::Equal => equal_pair(row, receiver, request),
        Ordering::Greater => higher_pair(row, receiver, request),
    }
}

fn equal_pair(
    row: &RoutineSourceProjection,
    receiver: &MachineIssuerId,
    request: &AnnounceProjectRoutineSourceInput,
) -> AnnounceDecision {
    if !row.live {
        return if request.requester != row.owner {
            refused(Refusal::NotOwner)
        } else if matches!(request.action, Action::Release) {
            released(request, None)
        } else {
            refused(Refusal::PairConflict)
        };
    }
    if let Some(target) = &row.cutover_pending_owner {
        return equal_pending(row, target, receiver, request);
    }
    if let Action::OwnerChange { new_owner, .. } = &request.action {
        return if row.cutover_origin_owner.as_ref() == Some(&request.requester) {
            if *new_owner == row.owner && request.source == row.filter {
                pending(request, new_owner, None)
            } else {
                refused(Refusal::PairConflict)
            }
        } else if request.requester == row.owner {
            refused(Refusal::PairConflict)
        } else {
            refused(Refusal::NotOwner)
        };
    }
    if request.requester != row.owner {
        return refused(Refusal::NotOwner);
    }
    match &request.action {
        Action::Create | Action::Change if request.source == row.filter => {
            acknowledged(request, receiver, &row.owner, None)
        }
        Action::Confirm if row.cutover_origin_owner.is_some() => acknowledged(request, receiver, &row.owner, None),
        Action::Release => {
            let mut next = row.clone();
            next.live = false;
            released(request, Some(next))
        }
        _ => refused(Refusal::PairConflict),
    }
}

fn equal_pending(
    row: &RoutineSourceProjection,
    target: &MachineIssuerId,
    receiver: &MachineIssuerId,
    request: &AnnounceProjectRoutineSourceInput,
) -> AnnounceDecision {
    match &request.action {
        Action::Confirm if &request.requester == target => {
            if request.source != row.filter {
                return refused(Refusal::PairConflict);
            }
            let mut next = row.clone();
            next.owner = request.requester.clone();
            next.cutover_pending_owner = None;
            acknowledged(request, receiver, &request.requester, Some(next))
        }
        Action::OwnerChange { new_owner, .. } if row.cutover_origin_owner.as_ref() == Some(&request.requester) => {
            if new_owner == target && request.source == row.filter {
                pending(request, new_owner, None)
            } else {
                refused(Refusal::PairConflict)
            }
        }
        Action::Create | Action::Change | Action::Release if request.requester == row.owner => {
            refused(Refusal::PairConflict)
        }
        _ => refused(Refusal::NotOwner),
    }
}

fn higher_pair(
    row: &RoutineSourceProjection,
    receiver: &MachineIssuerId,
    request: &AnnounceProjectRoutineSourceInput,
) -> AnnounceDecision {
    if matches!(request.action, Action::Confirm) {
        return refused(Refusal::PairConflict);
    }
    if !row.live {
        return higher_released(row, receiver, request);
    }
    if matches!(request.action, Action::Create) {
        return refused(Refusal::AlreadyBound);
    }
    if request.requester != row.owner {
        return refused(Refusal::NotOwner);
    }
    let mut next = row.clone();
    next.high_water = request.pair;
    next.definition_revision = request.pair.revision;
    match &request.action {
        Action::Change => {
            next.filter = request.source.clone();
            next.cutover_pending_owner = None;
            next.cutover_origin_owner = None;
            acknowledged(request, receiver, &row.owner, Some(next))
        }
        Action::Release => {
            next.live = false;
            next.cutover_pending_owner = None;
            released(request, Some(next))
        }
        Action::OwnerChange { new_owner, .. } => {
            if request.pair.generation <= row.high_water.generation {
                return refused(Refusal::PairConflict);
            }
            if request.source != row.filter {
                return refused(Refusal::InvalidConfiguration);
            }
            next.cutover_pending_owner = Some(new_owner.clone());
            next.cutover_origin_owner = Some(row.owner.clone());
            pending(request, new_owner, Some(next))
        }
        _ => refused(Refusal::PairConflict),
    }
}

fn higher_released(
    row: &RoutineSourceProjection,
    receiver: &MachineIssuerId,
    request: &AnnounceProjectRoutineSourceInput,
) -> AnnounceDecision {
    match &request.action {
        Action::Create => acknowledged(
            request,
            receiver,
            &request.requester,
            Some(new_projection(request, receiver)),
        ),
        Action::Release if request.requester == row.owner => {
            let mut next = row.clone();
            next.high_water = request.pair;
            next.definition_revision = request.pair.revision;
            released(request, Some(next))
        }
        Action::Release => refused(Refusal::NotOwner),
        _ => refused(Refusal::NotBound),
    }
}

#[cfg(test)]
mod tests {
    use super::super::routine_sources::{RoutineSourceKind, RoutineSourcePair, RoutineSourceSelector};
    use super::*;
    use aves::flow::FlowId;
    use uuid::Uuid;

    fn machine(n: u8) -> MachineIssuerId {
        MachineIssuerId::from(iroh::SecretKey::from_bytes(&[n; 32]).public())
    }

    fn selector(receiver: &MachineIssuerId, changed: bool) -> RoutineSourceSelector {
        RoutineSourceSelector::TytoMessage {
            receiving_machine: receiver.to_string(),
            connection_id: Uuid::from_u128(17).to_string(),
            allowed_senders: vec![if changed { "different" } else { "sender" }.into()],
            channels: None,
        }
    }

    fn assert_row(actual: Option<RoutineSourceProjection>, expected: Option<RoutineSourceProjection>, name: &str) {
        match (actual, expected) {
            (None, None) => (),
            (Some(a), Some(b)) => {
                assert_eq!(a.kind, b.kind, "{name}");
                assert_eq!(a.receiving_machine, b.receiving_machine, "{name}");
                assert_eq!(a.source_id, b.source_id, "{name}");
                assert_eq!(a.routine_id, b.routine_id, "{name}");
                assert_eq!(a.filter, b.filter, "{name}");
                assert_eq!(a.owner, b.owner, "{name}");
                assert_eq!(a.definition_revision, b.definition_revision, "{name}");
                assert_eq!(a.high_water, b.high_water, "{name}");
                assert_eq!(a.live, b.live, "{name}");
                assert_eq!(a.cutover_pending_owner, b.cutover_pending_owner, "{name}");
                assert_eq!(a.cutover_origin_owner, b.cutover_origin_owner, "{name}");
            }
            _ => panic!("{name}: incorrect write presence"),
        }
    }

    #[test]
    fn announcement_state_table() {
        let receiver = machine(1);
        let owner = machine(2);
        let target = machine(3);
        let other = machine(4);
        let pair = RoutineSourcePair {
            generation: 2,
            revision: 5,
        };
        let above = RoutineSourcePair {
            generation: 3,
            revision: 1,
        };
        let same_generation = RoutineSourcePair {
            generation: 2,
            revision: 6,
        };
        let below = RoutineSourcePair {
            generation: 1,
            revision: 99,
        };
        let base = AnnounceProjectRoutineSourceInput {
            requester: owner.clone(),
            routine_id: FlowId(Uuid::nil()),
            source: selector(&receiver, false),
            pair,
            action: Action::Create,
        };
        let live = new_projection(&base, &receiver);
        let mut cutover = live.clone();
        cutover.cutover_pending_owner = Some(target.clone());
        cutover.cutover_origin_owner = Some(owner.clone());
        let mut committed = live.clone();
        committed.owner = target.clone();
        committed.cutover_origin_owner = Some(owner.clone());
        let mut dead = live.clone();
        dead.live = false;
        let owner_change = |new_owner: &MachineIssuerId, prepared| Action::OwnerChange {
            new_owner: new_owner.clone(),
            prepared,
        };
        let ack = |who: &MachineIssuerId, p| Outcome::Acknowledged {
            proof: RoutineSourceAcknowledgement {
                routine_id: base.routine_id,
                pair: p,
                owner: who.clone(),
                receiver: receiver.clone(),
            },
        };
        let refuse = |reason| Outcome::Refused { reason };
        let wait = |who: &MachineIssuerId, p| Outcome::CutoverPending {
            new_owner: who.clone(),
            prepared: p,
        };
        let rel = |p| Outcome::Released { pair: p };
        // (name, row, issuer, pair, action, changed selector, expected outcome, expected write)
        let mut changed = live.clone();
        changed.high_water = above;
        changed.definition_revision = above.revision;
        changed.filter = selector(&receiver, true);
        let mut released_equal = live.clone();
        released_equal.live = false;
        let mut released_above = cutover.clone();
        released_above.live = false;
        released_above.high_water = above;
        released_above.definition_revision = above.revision;
        released_above.cutover_pending_owner = None;
        let mut cutover_above = live.clone();
        cutover_above.high_water = above;
        cutover_above.definition_revision = above.revision;
        cutover_above.cutover_pending_owner = Some(target.clone());
        cutover_above.cutover_origin_owner = Some(owner.clone());
        let mut resurrected = new_projection(&base, &receiver);
        resurrected.owner = other.clone();
        resurrected.high_water = above;
        resurrected.definition_revision = above.revision;
        let mut dead_above = dead.clone();
        dead_above.high_water = above;
        dead_above.definition_revision = above.revision;
        let cases = vec![
            (
                "first create",
                None,
                &owner,
                pair,
                Action::Create,
                false,
                ack(&owner, pair),
                Some(live.clone()),
            ),
            (
                "first change",
                None,
                &owner,
                pair,
                Action::Change,
                false,
                refuse(Refusal::NotBound),
                None,
            ),
            (
                "first release",
                None,
                &owner,
                pair,
                Action::Release,
                false,
                refuse(Refusal::NotBound),
                None,
            ),
            (
                "first confirm",
                None,
                &owner,
                pair,
                Action::Confirm,
                false,
                refuse(Refusal::NotBound),
                None,
            ),
            (
                "first cutover",
                None,
                &owner,
                pair,
                owner_change(&target, pair),
                false,
                refuse(Refusal::NotBound),
                None,
            ),
            (
                "invalid prepared before stale",
                Some(&live),
                &owner,
                below,
                owner_change(&target, pair),
                false,
                refuse(Refusal::InvalidConfiguration),
                None,
            ),
            (
                "stale",
                Some(&live),
                &other,
                below,
                Action::Create,
                false,
                refuse(Refusal::StalePair),
                None,
            ),
            (
                "equal create",
                Some(&live),
                &owner,
                pair,
                Action::Create,
                false,
                ack(&owner, pair),
                None,
            ),
            (
                "equal change",
                Some(&live),
                &owner,
                pair,
                Action::Change,
                false,
                ack(&owner, pair),
                None,
            ),
            (
                "equal selector differs",
                Some(&live),
                &owner,
                pair,
                Action::Change,
                true,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "equal outsider",
                Some(&live),
                &other,
                pair,
                Action::Create,
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "equal release",
                Some(&live),
                &owner,
                pair,
                Action::Release,
                false,
                rel(pair),
                Some(released_equal),
            ),
            (
                "equal release outsider",
                Some(&live),
                &other,
                pair,
                Action::Release,
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "confirm without origin",
                Some(&live),
                &owner,
                pair,
                Action::Confirm,
                false,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "confirm replay",
                Some(&committed),
                &target,
                pair,
                Action::Confirm,
                false,
                ack(&target, pair),
                None,
            ),
            (
                "confirm outsider",
                Some(&committed),
                &other,
                pair,
                Action::Confirm,
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "cutover replay",
                Some(&committed),
                &owner,
                pair,
                owner_change(&target, pair),
                false,
                wait(&target, pair),
                None,
            ),
            (
                "cutover wrong target",
                Some(&committed),
                &owner,
                pair,
                owner_change(&other, pair),
                false,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "cutover wrong selector",
                Some(&committed),
                &owner,
                pair,
                owner_change(&target, pair),
                true,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "cutover current owner",
                Some(&committed),
                &target,
                pair,
                owner_change(&other, pair),
                false,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "cutover outsider",
                Some(&committed),
                &other,
                pair,
                owner_change(&target, pair),
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "pending confirm",
                Some(&cutover),
                &target,
                pair,
                Action::Confirm,
                false,
                ack(&target, pair),
                Some(committed.clone()),
            ),
            (
                "pending changed confirm",
                Some(&cutover),
                &target,
                pair,
                Action::Confirm,
                true,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "pending confirm outsider",
                Some(&cutover),
                &owner,
                pair,
                Action::Confirm,
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "pending replay",
                Some(&cutover),
                &owner,
                pair,
                owner_change(&target, pair),
                false,
                wait(&target, pair),
                None,
            ),
            (
                "pending mismatch",
                Some(&cutover),
                &owner,
                pair,
                owner_change(&other, pair),
                false,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "pending outsider cutover",
                Some(&cutover),
                &other,
                pair,
                owner_change(&target, pair),
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "pending owner create",
                Some(&cutover),
                &owner,
                pair,
                Action::Create,
                false,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "pending owner change",
                Some(&cutover),
                &owner,
                pair,
                Action::Change,
                false,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "pending owner release",
                Some(&cutover),
                &owner,
                pair,
                Action::Release,
                false,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "pending other release",
                Some(&cutover),
                &target,
                pair,
                Action::Release,
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "dead replay",
                Some(&dead),
                &owner,
                pair,
                Action::Release,
                false,
                rel(pair),
                None,
            ),
            (
                "dead equal create",
                Some(&dead),
                &owner,
                pair,
                Action::Create,
                false,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "dead outsider",
                Some(&dead),
                &other,
                pair,
                Action::Release,
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "higher confirm",
                Some(&dead),
                &other,
                above,
                Action::Confirm,
                false,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "higher create live",
                Some(&live),
                &other,
                above,
                Action::Create,
                false,
                refuse(Refusal::AlreadyBound),
                None,
            ),
            (
                "higher change outsider",
                Some(&live),
                &other,
                above,
                Action::Change,
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "higher release outsider",
                Some(&live),
                &other,
                above,
                Action::Release,
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "higher cutover outsider",
                Some(&live),
                &other,
                above,
                owner_change(&target, above),
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "higher change clears cutover",
                Some(&cutover),
                &owner,
                above,
                Action::Change,
                true,
                ack(&owner, above),
                Some(changed),
            ),
            (
                "higher release clears pending",
                Some(&cutover),
                &owner,
                above,
                Action::Release,
                false,
                rel(above),
                Some(released_above),
            ),
            (
                "higher cutover",
                Some(&live),
                &owner,
                above,
                owner_change(&target, above),
                false,
                wait(&target, above),
                Some(cutover_above),
            ),
            (
                "generation required",
                Some(&live),
                &owner,
                same_generation,
                owner_change(&target, same_generation),
                false,
                refuse(Refusal::PairConflict),
                None,
            ),
            (
                "cutover selector required",
                Some(&live),
                &owner,
                above,
                owner_change(&target, above),
                true,
                refuse(Refusal::InvalidConfiguration),
                None,
            ),
            (
                "dead create",
                Some(&dead),
                &other,
                above,
                Action::Create,
                false,
                ack(&other, above),
                Some(resurrected),
            ),
            (
                "dead higher release",
                Some(&dead),
                &owner,
                above,
                Action::Release,
                false,
                rel(above),
                Some(dead_above),
            ),
            (
                "dead higher release outsider",
                Some(&dead),
                &other,
                above,
                Action::Release,
                false,
                refuse(Refusal::NotOwner),
                None,
            ),
            (
                "dead higher change",
                Some(&dead),
                &owner,
                above,
                Action::Change,
                false,
                refuse(Refusal::NotBound),
                None,
            ),
            (
                "dead higher cutover",
                Some(&dead),
                &owner,
                above,
                owner_change(&target, above),
                false,
                refuse(Refusal::NotBound),
                None,
            ),
        ];
        for (name, row, issuer, pair, action, different, outcome, write) in cases {
            let request = AnnounceProjectRoutineSourceInput {
                requester: issuer.clone(),
                pair,
                action,
                source: selector(&receiver, different),
                routine_id: base.routine_id,
            };
            let actual = decide_announcement(row, &receiver, &request);
            assert_eq!(actual.outcome, outcome, "{name}");
            assert_row(actual.write, write, name);
        }
        let webhook = AnnounceProjectRoutineSourceInput {
            source: RoutineSourceSelector::Webhook {
                receiving_machine: receiver.to_string(),
                source_id: Uuid::from_u128(18).to_string(),
            },
            ..base
        };
        let write = decide_announcement(None, &receiver, &webhook)
            .write
            .unwrap();
        assert_eq!(write.kind, RoutineSourceKind::Webhook);
        assert_eq!(write.source_id, Uuid::from_u128(18).to_string());
    }
}
