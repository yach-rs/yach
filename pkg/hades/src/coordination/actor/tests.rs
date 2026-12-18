use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use aves::coordination::{
    AUTHORITY_RULES_VERSION, BlobHash, ChainKind, CoordinationApp, CoordinationError, CoordinationEventId,
    CoordinationExecutionId, CoordinationFlowId, DomainId, EncKey, Height, InvitationId, MachineId, NeutralEventSets,
    PayloadOutcome, PublicKey, RecordHash, RegisteredTransaction, RejectionReason, SignedBody, UserId,
    roster_from_inputs,
};
use aves::flow::{FlowExecutionId, FlowId};
use iroh::SecretKey;
use serde_json::json;
use uuid::Uuid;

use crate::coordination::abci::yach_coordination_factory;
use crate::coordination::machine_policy::{self, SignableMachineRecord};
use crate::coordination::projection::{ChainOwner, CommittedProjection};
use crate::coordination::records_execution::{ChangeRegistered, EnvelopeRef};
use crate::coordination::records_identity::{UserRegistered, UserRootRotated};
use crate::coordination::records_machine::{MachineBound, MachineRecord, MachineRegistered, MachineUnbound};
use crate::coordination::records_membership::{
    Acceptance, ChainPolicyChanged, Invitation, MemberAuthority, MemberAuthorityUpdated, MemberIdentityProof,
    MemberMachineSelfRegistration, MemberPowerRecord, MemberRecord, MemberStatus, MemberValidatorSplitChanged,
    MemberValidatorSplitRecord, MembershipDecision, SourceProof, ValidatorSplitPart,
};
use crate::coordination::records_sharing::{
    EnvelopeAddition, PublicationEnvelopeRef, PublicationRecord, PublishedRecordRef, RecordAttestation,
    ScopedPublicationKey, ShareGrantChanged, ShareScope, StoryPublished, VerificationReport,
};
use crate::coordination::registry::CoordinationRegistry;
use crate::coordination::transaction::CoordinationTransaction;

struct TestChain {
    _directory: tempfile::TempDir,
    app: Arc<dyn CoordinationApp>,
    registry: Arc<CoordinationRegistry>,
    domain: DomainId,
    applied: HashSet<CoordinationEventId>,
    rejected: BTreeMap<CoordinationEventId, RejectionReason>,
}

fn activate_chain(domain: DomainId, owner: UserId, root: PublicKey) -> TestChain {
    let directory = tempfile::tempdir().unwrap();
    let registry = Arc::new(CoordinationRegistry::new());
    let app = yach_coordination_factory(registry.clone())();
    app.on_genesis(owner, root, ChainKind::Personal, &[(root, 1)]);
    app.on_install(domain);
    TestChain {
        _directory: directory,
        app,
        registry,
        domain,
        applied: HashSet::new(),
        rejected: BTreeMap::new(),
    }
}

fn pending_transactions(transactions: &[CoordinationTransaction]) -> Vec<(CoordinationEventId, serde_json::Value)> {
    transactions
        .iter()
        .map(|transaction| (transaction.event_id().unwrap(), transaction.to_payload().unwrap()))
        .collect()
}

fn apply_committed(
    chain: &mut TestChain,
    height: Height,
    transactions: &[CoordinationTransaction],
) -> Vec<(CoordinationEventId, PayloadOutcome)> {
    let sets = NeutralEventSets {
        applied: &chain.applied,
        rejected: &chain.rejected,
    };
    let (candidate, outcomes) = chain
        .app
        .begin_commit(
            chain.domain,
            height,
            &json!(null),
            &pending_transactions(transactions),
            &sets,
        )
        .unwrap();
    chain.app.confirm_commit(candidate);
    for (id, outcome) in &outcomes {
        match outcome {
            PayloadOutcome::Applied => {
                chain.applied.insert(*id);
            }
            PayloadOutcome::Rejected(reason) => {
                chain.rejected.insert(*id, *reason);
            }
        }
    }
    outcomes
}

fn signed<T: serde::Serialize + RegisteredTransaction>(
    domain: DomainId,
    body: T,
    key: &iroh::SecretKey,
) -> SignedBody<T> {
    let mut bytes = T::PURPOSE.as_bytes().to_vec();
    bytes.extend_from_slice(domain.as_bytes());
    serde_json::to_writer(&mut bytes, &body).unwrap();
    SignedBody {
        body,
        signer: PublicKey(*key.public().as_bytes()),
        sig: key.sign(&bytes).to_bytes(),
    }
}

#[test]
fn discarded_candidate_preserves_live_typed_reads_and_reports_rejection_reasons() {
    let domain = DomainId::from_bytes([21; 32]);
    let owner = iroh::SecretKey::from_bytes(&[22; 32]);
    let mut chain = activate_chain(domain, UserId([23; 32]), PublicKey(*owner.public().as_bytes()));
    let first = ChainPolicyChanged {
        domain,
        version: 1,
        previous_version: 0,
        rules_version: AUTHORITY_RULES_VERSION,
    };
    let initial = CoordinationTransaction::ChainPolicyChanged(signed(domain, first.clone(), &owner));
    assert_eq!(
        apply_committed(&mut chain, Height(1), &[initial])[0].1,
        PayloadOutcome::Applied
    );
    let before = chain
        .registry
        .with_projection(domain, |state| state.get_chain_policy())
        .unwrap();

    let next = ChainPolicyChanged {
        version: 2,
        previous_version: 1,
        ..first.clone()
    };
    let conflict = ChainPolicyChanged {
        rules_version: AUTHORITY_RULES_VERSION + 1,
        ..next.clone()
    };
    let stale = ChainPolicyChanged {
        version: 3,
        previous_version: 0,
        ..first
    };
    let unauthorized = signed(
        domain,
        ChainPolicyChanged {
            version: 4,
            previous_version: 3,
            ..next.clone()
        },
        &iroh::SecretKey::from_bytes(&[24; 32]),
    );
    let transactions = [
        CoordinationTransaction::ChainPolicyChanged(signed(domain, next, &owner)),
        CoordinationTransaction::ChainPolicyChanged(signed(domain, conflict, &owner)),
        CoordinationTransaction::ChainPolicyChanged(signed(domain, stale, &owner)),
        CoordinationTransaction::ChainPolicyChanged(unauthorized),
    ];
    let mut pending = pending_transactions(&transactions);
    let invalid = CoordinationEventId::from_bytes([25; 32]);
    pending.push((invalid, json!({})));
    let sets = NeutralEventSets {
        applied: &chain.applied,
        rejected: &chain.rejected,
    };
    let (candidate, outcomes) = chain
        .app
        .begin_commit(domain, Height(2), &json!(null), &pending, &sets)
        .unwrap();
    assert_eq!(
        outcomes
            .iter()
            .map(|(_, outcome)| *outcome)
            .collect::<Vec<_>>(),
        vec![
            PayloadOutcome::Applied,
            PayloadOutcome::Rejected(RejectionReason::ConflictingAction),
            PayloadOutcome::Rejected(RejectionReason::StaleRevision),
            PayloadOutcome::Rejected(RejectionReason::UnauthorizedSigner),
            PayloadOutcome::Rejected(RejectionReason::InvalidPayload),
        ]
    );
    let projected = candidate
        .app_state()
        .downcast_ref::<CommittedProjection>()
        .unwrap();
    assert_eq!(projected.get_chain_policy().unwrap().version, 2);
    chain.app.discard_commit(candidate);
    assert_eq!(
        chain
            .registry
            .with_projection(domain, |state| state.get_chain_policy())
            .unwrap(),
        before
    );
}

#[test]
fn application_payloads_are_rejected() {
    let factory = yach_coordination_factory(Arc::new(CoordinationRegistry::new()));
    let app = factory();
    assert!(app.validate_payload(&json!({"value": 1})).is_err());
    assert!(
        app.apply(&mut json!(null), &json!({"value": 1}), aves::coordination::Height(1))
            .is_err()
    );
}

#[test]
fn invalid_candidate_reports_typed_rejection_and_can_be_discarded() {
    let domain = DomainId::from_bytes([1; 32]);
    let mut chain = activate_chain(domain, UserId([1; 32]), PublicKey([2; 32]));
    assert!(apply_committed(&mut chain, Height(1), &[]).is_empty());
    let applied = HashSet::new();
    let rejected = BTreeMap::new();
    let sets = NeutralEventSets {
        applied: &applied,
        rejected: &rejected,
    };
    let event = CoordinationEventId::from_bytes([8; 32]);
    let (candidate, outcomes) = chain
        .app
        .begin_commit(domain, Height(1), &json!(null), &[(event, json!({}))], &sets)
        .unwrap();
    assert_eq!(
        outcomes,
        vec![(event, PayloadOutcome::Rejected(RejectionReason::InvalidPayload))]
    );
    chain.app.discard_commit(candidate);
    assert!(
        chain
            .registry
            .with_projection(domain, |projection| projection.list_members())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn machine_registration_rejects_wrong_keys_and_pending_conflicts() {
    let domain = DomainId::from_bytes([1; 32]);
    let key = PublicKey([2; 32]);
    let body = MachineRegistered {
        machine: MachineId([3; 32]),
        name: "machine".into(),
        machine_key: key,
        sonya_key: PublicKey([4; 32]),
        enc_key: EncKey([5; 32]),
    };
    let mut state = CommittedProjection::default();
    let record = SignableMachineRecord::MachineRegistered(body.clone());
    assert!(matches!(
        machine_policy::authorize(&state, domain, &record, PublicKey([6; 32]), true, &[]),
        Err(CoordinationError::SignatureInvalid)
    ));
    assert!(machine_policy::authorize(&state, domain, &record, key, true, &[]).is_ok());
    let mut conflicting = body;
    conflicting.name = "different".into();
    let pending = [(
        CoordinationEventId::from_bytes([7; 32]),
        CoordinationTransaction::MachineRegistered(SignedBody {
            body: conflicting,
            signer: key,
            sig: [0; 64],
        }),
    )];
    assert!(matches!(
        machine_policy::authorize(&state, domain, &record, key, true, &pending),
        Err(CoordinationError::SignatureInvalid)
    ));
    let mut committed = match &record {
        SignableMachineRecord::MachineRegistered(body) => body.clone(),
        _ => unreachable!(),
    };
    committed.enc_key = EncKey([9; 32]);
    state.machines.insert(
        committed.machine,
        MachineRecord {
            machine: committed.machine,
            registrations: vec![committed],
            bindings: vec![],
            unbindings: vec![],
        },
    );
    assert!(matches!(
        machine_policy::authorize(&state, domain, &record, key, true, &[]),
        Err(CoordinationError::SignatureInvalid)
    ));
    assert!(matches!(
        machine_policy::authorize(&state, domain, &record, key, false, &[]),
        Err(CoordinationError::ChainNotHosted { .. })
    ));
}

#[test]
fn unhosted_acceptance_requires_matching_signed_invitation() {
    let domain = DomainId::from_bytes([1; 32]);
    let owner = iroh::SecretKey::from_bytes(&[11; 32]);
    let signer = PublicKey(*owner.public().as_bytes());
    let machine = PublicKey([12; 32]);
    let user = UserId([13; 32]);
    let proof = MemberIdentityProof {
        source_domain: domain,
        certificate: SignedBody {
            body: MachineBound {
                user,
                machine: MachineId([14; 32]),
                machine_key: machine,
                sonya_key: machine,
                enc_key: EncKey([15; 32]),
                enc_epoch: 1,
            },
            signer,
            sig: [0; 64],
        },
    };
    let invitation = Invitation {
        domain,
        invitation: InvitationId::from_bytes([16; 32]),
        revision: 1,
        target_user: user,
        target_root: signer,
        proof: proof.clone(),
    };
    let mut bytes = Invitation::PURPOSE.as_bytes().to_vec();
    bytes.extend_from_slice(domain.as_bytes());
    serde_json::to_writer(&mut bytes, &invitation).unwrap();
    let invitation = SignedBody {
        body: invitation,
        signer,
        sig: owner.sign(&bytes).to_bytes(),
    };
    let acceptance = Acceptance {
        domain,
        invitation: invitation.body.invitation,
        revision: 1,
        proof,
    };
    let record = SignableMachineRecord::Acceptance {
        body: acceptance.clone(),
        invitation: Box::new(invitation.clone()),
    };
    assert!(machine_policy::authorize(&CommittedProjection::default(), domain, &record, machine, false, &[]).is_ok());
    let mut mismatch = acceptance;
    mismatch.revision += 1;
    let record = SignableMachineRecord::Acceptance {
        body: mismatch,
        invitation: Box::new(invitation),
    };
    assert!(matches!(
        machine_policy::authorize(&CommittedProjection::default(), domain, &record, machine, false, &[]),
        Err(CoordinationError::SignatureInvalid)
    ));
}

const ACTOR_TEST_DOMAIN: DomainId = DomainId::from_bytes([7; 32]);

fn registration(user: u8, root_key: PublicKey) -> UserRegistered {
    UserRegistered {
        user: UserId([user; 32]),
        root_key,
        enc_key: EncKey([9; 32]),
        enc_epoch: 1,
    }
}

fn sign_actor_record<T: serde::Serialize + RegisteredTransaction>(body: T, signer: &iroh::SecretKey) -> SignedBody<T> {
    signed(ACTOR_TEST_DOMAIN, body, signer)
}

#[test]
fn execution_and_schema_authority_are_recorded_as_rejections() {
    use crate::coordination::records_execution::{
        ExecutionCancelled, ExecutionCreated, ExecutionLanded, SchemaActivated,
    };
    use crate::coordination::records_identity::UserRootRotated;
    use crate::coordination::records_machine::{MachineBound, MachineRegistered, MachineUnbound};
    use aves::coordination::{BlobHash, CoordinationExecutionId, CoordinationFlowId, MachineId, RecordHash};
    use aves::flow::{FlowExecutionId, FlowId};
    use uuid::Uuid;

    let root = iroh::SecretKey::from_bytes(&[41; 32]);
    let rotated = iroh::SecretKey::from_bytes(&[42; 32]);
    let machine_signer = iroh::SecretKey::from_bytes(&[43; 32]);
    let other = iroh::SecretKey::from_bytes(&[44; 32]);
    let key = |secret: &iroh::SecretKey| PublicKey(*secret.public().as_bytes());
    let root_key = key(&root);
    let machine_key = key(&machine_signer);
    let user = UserId([45; 32]);
    let machine = MachineId([46; 32]);
    let other_machine = MachineId([49; 32]);
    let other_key = key(&other);
    let mut chain = activate_chain(ACTOR_TEST_DOMAIN, user, root_key);
    apply_committed(
        &mut chain,
        Height(1),
        &[
            CoordinationTransaction::UserRegistered(sign_actor_record(registration(45, root_key), &root)),
            CoordinationTransaction::MachineRegistered(sign_actor_record(
                MachineRegistered {
                    machine,
                    name: "machine".into(),
                    machine_key,
                    sonya_key: machine_key,
                    enc_key: EncKey([47; 32]),
                },
                &machine_signer,
            )),
            CoordinationTransaction::MachineBound(sign_actor_record(
                MachineBound {
                    user,
                    machine,
                    machine_key,
                    sonya_key: machine_key,
                    enc_key: EncKey([47; 32]),
                    enc_epoch: 1,
                },
                &root,
            )),
            CoordinationTransaction::MachineRegistered(sign_actor_record(
                MachineRegistered {
                    machine: other_machine,
                    name: "other".into(),
                    machine_key: other_key,
                    sonya_key: other_key,
                    enc_key: EncKey([50; 32]),
                },
                &other,
            )),
            CoordinationTransaction::MachineBound(sign_actor_record(
                MachineBound {
                    user,
                    machine: other_machine,
                    machine_key: other_key,
                    sonya_key: other_key,
                    enc_key: EncKey([50; 32]),
                    enc_epoch: 1,
                },
                &root,
            )),
            CoordinationTransaction::UserRootRotated(sign_actor_record(
                UserRootRotated {
                    user,
                    previous_root: root_key,
                    new_root: key(&rotated),
                    effective_at: 1,
                },
                &root,
            )),
        ],
    );
    let execution_id = CoordinationExecutionId(FlowExecutionId(Uuid::from_u128(1)));
    let created = ExecutionCreated {
        execution_id,
        flow_id: CoordinationFlowId(FlowId(Uuid::from_u128(2))),
        machine,
    };
    let wrong = CoordinationTransaction::ExecutionCreated(sign_actor_record(created.clone(), &other));
    let wrong_id = wrong.event_id().unwrap();
    let accepted = CoordinationTransaction::ExecutionCreated(sign_actor_record(created, &rotated));
    let accepted_id = accepted.event_id().unwrap();
    apply_committed(&mut chain, Height(2), &[wrong, accepted]);
    assert_eq!(
        chain.rejected.get(&wrong_id),
        Some(&RejectionReason::UnauthorizedSigner)
    );
    assert!(chain.applied.contains(&accepted_id));
    let landed = CoordinationTransaction::ExecutionLanded(sign_actor_record(
        ExecutionLanded {
            execution_id,
            blob_uri: "blob".into(),
            blob_hash: BlobHash([48; 32]),
            decoding_schema_version: 1,
        },
        &other,
    ));
    let landed_id = landed.event_id().unwrap();
    let schema = SchemaActivated {
        machine,
        schema_version: 1,
        platform_minimum: 1,
        active_from: Height(3),
        schema: "{}".into(),
    };
    let rejected_schema = CoordinationTransaction::SchemaActivated(sign_actor_record(schema.clone(), &other));
    let schema_id = rejected_schema.event_id().unwrap();
    apply_committed(&mut chain, Height(3), &[landed, rejected_schema]);
    assert_eq!(
        chain.rejected.get(&landed_id),
        Some(&RejectionReason::UnauthorizedSigner)
    );
    assert_eq!(
        chain.rejected.get(&schema_id),
        Some(&RejectionReason::UnauthorizedSigner)
    );
    chain
        .registry
        .with_projection(ACTOR_TEST_DOMAIN, |state| {
            assert!(
                state
                    .executions
                    .get(execution_id.0.0.as_bytes())
                    .unwrap()
                    .landed
                    .is_none()
            );
            assert!(state.schemas.is_empty());
        })
        .unwrap();
    apply_committed(
        &mut chain,
        Height(4),
        &[CoordinationTransaction::SchemaActivated(sign_actor_record(
            schema, &rotated,
        ))],
    );
    assert_eq!(
        chain
            .registry
            .with_projection(ACTOR_TEST_DOMAIN, |state| state.schemas.len())
            .unwrap(),
        1
    );
    let cancellation = ExecutionCancelled {
        execution_id,
        record_hash: RecordHash([51; 32]),
        discarded_at: 1,
        expires_at: 2,
    };
    let cancelled = CoordinationTransaction::ExecutionCancelled(sign_actor_record(cancellation.clone(), &other));
    let cancelled_id = cancelled.event_id().unwrap();
    let unbound = CoordinationTransaction::MachineUnbound(sign_actor_record(
        MachineUnbound {
            user,
            machine,
            effective_at: 1,
            compromised_from: None,
        },
        &rotated,
    ));
    let revoked = CoordinationTransaction::ExecutionCreated(sign_actor_record(
        ExecutionCreated {
            execution_id: CoordinationExecutionId(FlowExecutionId(Uuid::from_u128(3))),
            flow_id: CoordinationFlowId(FlowId(Uuid::from_u128(2))),
            machine,
        },
        &machine_signer,
    ));
    let revoked_id = revoked.event_id().unwrap();
    apply_committed(&mut chain, Height(5), &[cancelled, unbound, revoked]);
    assert_eq!(
        chain.rejected.get(&cancelled_id),
        Some(&RejectionReason::UnauthorizedSigner)
    );
    assert_eq!(
        chain.rejected.get(&revoked_id),
        Some(&RejectionReason::UnauthorizedSigner)
    );
    let owner_cancel = CoordinationTransaction::ExecutionCancelled(sign_actor_record(cancellation, &rotated));
    let owner_cancel_id = owner_cancel.event_id().unwrap();
    apply_committed(&mut chain, Height(6), &[owner_cancel]);
    assert!(chain.applied.contains(&owner_cancel_id));
}

#[test]
fn admission_returns_only_pending_and_becomes_visible_after_commit() {
    let owner = iroh::SecretKey::from_bytes(&[3; 32]);
    let key = PublicKey(*owner.public().as_bytes());
    let user = UserId([4; 32]);
    let record = sign_actor_record(registration(4, key), &owner);
    let mut chain = activate_chain(ACTOR_TEST_DOMAIN, UserId([3; 32]), key);
    let transaction = CoordinationTransaction::UserRegistered(record);
    assert!(transaction.verify_signature(ACTOR_TEST_DOMAIN).is_ok());
    assert!(
        chain
            .registry
            .with_projection(ACTOR_TEST_DOMAIN, |state| state.get_user(user))
            .unwrap()
            .unwrap()
            .is_none()
    );

    let outcomes = apply_committed(&mut chain, Height(1), &[transaction]);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].1, PayloadOutcome::Applied);
    let record = chain
        .registry
        .with_projection(ACTOR_TEST_DOMAIN, |state| state.get_user(user))
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(record.user, user);
    assert_eq!(record.registered.enc_epoch, 1);
}

#[test]
fn invalid_signatures_and_unauthorized_registrations_are_rejected() {
    let owner = iroh::SecretKey::from_bytes(&[5; 32]);
    let other = iroh::SecretKey::from_bytes(&[6; 32]);
    let key = PublicKey(*owner.public().as_bytes());
    let body = registration(7, key);
    let mut chain = activate_chain(ACTOR_TEST_DOMAIN, UserId([5; 32]), key);

    let mut wrong_signature = sign_actor_record(body.clone(), &owner);
    wrong_signature.sig = other.sign(b"not the registered body").to_bytes();
    assert!(matches!(
        CoordinationTransaction::UserRegistered(wrong_signature).verify_signature(ACTOR_TEST_DOMAIN),
        Err(CoordinationError::SignatureInvalid)
    ));

    let unauthorized = CoordinationTransaction::UserRegistered(sign_actor_record(body, &other));
    assert!(unauthorized.verify_signature(ACTOR_TEST_DOMAIN).is_ok());
    let event_id = unauthorized.event_id().unwrap();
    let outcomes = apply_committed(&mut chain, Height(1), &[unauthorized]);
    assert_eq!(
        outcomes,
        vec![(event_id, PayloadOutcome::Rejected(RejectionReason::UnauthorizedSigner))]
    );
    assert!(chain.rejected.contains_key(&event_id));
    assert!(
        chain
            .registry
            .with_projection(ACTOR_TEST_DOMAIN, |state| state.get_user(UserId([7; 32])))
            .unwrap()
            .unwrap()
            .is_none()
    );
}

#[test]
fn app_channel_callbacks_propose_decide_and_finalize_signed_records() {
    use aves::coordination::NeutralBookkeeping;
    use std::collections::BTreeMap;

    let owner = iroh::SecretKey::from_bytes(&[10; 32]);
    let key = PublicKey(*owner.public().as_bytes());
    let user = UserId([11; 32]);
    let mut chain = activate_chain(ACTOR_TEST_DOMAIN, UserId([10; 32]), key);
    let transaction = CoordinationTransaction::UserRegistered(sign_actor_record(registration(11, key), &owner));
    apply_committed(&mut chain, Height(1), &[transaction]);
    let read_user = || {
        chain
            .registry
            .with_projection(ACTOR_TEST_DOMAIN, |state| state.get_user(user))
            .unwrap()
            .unwrap()
    };
    assert!(matches!(read_user(), Some(record) if record.user == user));

    let book = NeutralBookkeeping {
        roster_history: BTreeMap::new(),
        roster_owners: BTreeMap::new(),
        height: Height(1),
        applied_events: chain.applied.clone(),
        rejected_events: chain.rejected.clone(),
        event_heights: BTreeMap::new(),
    };
    let json = chain
        .app
        .recovery_json(&serde_json::Value::Null, &book, None)
        .unwrap();
    let restored = activate_chain(ACTOR_TEST_DOMAIN, UserId([10; 32]), key);
    let recovery = restored.app.restore_recovery(&json).unwrap();
    restored.app.confirm_commit(recovery.candidate);
    assert!(
        matches!(restored.registry.with_projection(ACTOR_TEST_DOMAIN, |state| state.get_user(user)).unwrap().unwrap(), Some(record) if record.user == user)
    );
}

#[test]
fn genesis_admission_and_decision_survive_reconstruction() {
    use crate::coordination::records_execution::Regenesis;
    use aves::coordination::{NeutralBookkeeping, RecordHash, ValidatorSet};
    use std::collections::BTreeMap;

    let owner = iroh::SecretKey::from_bytes(&[22; 32]);
    let key = PublicKey(*owner.public().as_bytes());
    let mut chain = activate_chain(ACTOR_TEST_DOMAIN, UserId([22; 32]), key);
    let record = sign_actor_record(registration(23, key), &owner);
    let mut invalid_signature = record.clone();
    invalid_signature.sig[0] ^= 1;
    assert!(matches!(
        CoordinationTransaction::UserRegistered(invalid_signature).verify_signature(ACTOR_TEST_DOMAIN),
        Err(CoordinationError::SignatureInvalid)
    ));
    apply_committed(
        &mut chain,
        Height(0),
        &[CoordinationTransaction::UserRegistered(sign_actor_record(
            registration(22, key),
            &owner,
        ))],
    );
    let invalid_roster = CoordinationTransaction::Regenesis(sign_actor_record(
        Regenesis {
            predecessor: ACTOR_TEST_DOMAIN,
            successor: DomainId::from_bytes([24; 32]),
            predecessor_height: Height(0),
            snapshot_hash: RecordHash([0; 32]),
            validators: ValidatorSet(vec![(key, 0)]),
        },
        &owner,
    ));
    assert!(matches!(
        chain
            .app
            .authorize_successor(&invalid_roster.to_payload().unwrap()),
        Err(CoordinationError::ZeroVotingPower)
    ));
    let user = record.body.user;
    assert!(
        chain
            .registry
            .with_projection(ACTOR_TEST_DOMAIN, |state| state.get_user(user))
            .unwrap()
            .unwrap()
            .is_none()
    );
    apply_committed(
        &mut chain,
        Height(1),
        &[CoordinationTransaction::UserRegistered(record.clone())],
    );
    let book = NeutralBookkeeping {
        roster_history: BTreeMap::new(),
        roster_owners: BTreeMap::new(),
        height: Height(1),
        applied_events: chain.applied.clone(),
        rejected_events: chain.rejected.clone(),
        event_heights: BTreeMap::new(),
    };
    let json = chain
        .app
        .recovery_json(&serde_json::Value::Null, &book, None)
        .unwrap();
    let restored = activate_chain(ACTOR_TEST_DOMAIN, UserId([22; 32]), key);
    let recovery = restored.app.restore_recovery(&json).unwrap();
    restored.app.confirm_commit(recovery.candidate);
    assert!(
        matches!(restored.registry.with_projection(ACTOR_TEST_DOMAIN, |state| state.get_user(user)).unwrap().unwrap(), Some(committed) if committed.registered == record.body)
    );
}

#[test]
fn recovery_rejects_invalid_requests_and_preserves_retired_pending_on_restart() {
    use crate::coordination::records_execution::Regenesis;
    use aves::coordination::{RecordHash, ValidatorSet};

    let owner = iroh::SecretKey::from_bytes(&[13; 32]);
    let other = iroh::SecretKey::from_bytes(&[14; 32]);
    let key = PublicKey(*owner.public().as_bytes());
    let mut chain = activate_chain(ACTOR_TEST_DOMAIN, UserId([3; 32]), key);
    apply_committed(
        &mut chain,
        Height(0),
        &[CoordinationTransaction::UserRegistered(sign_actor_record(
            registration(3, key),
            &owner,
        ))],
    );
    let body = Regenesis {
        predecessor: ACTOR_TEST_DOMAIN,
        successor: DomainId::from_bytes([9; 32]),
        predecessor_height: Height(0),
        snapshot_hash: RecordHash([8; 32]),
        validators: ValidatorSet(vec![(key, 1)]),
    };
    let unauthorized = CoordinationTransaction::Regenesis(sign_actor_record(body.clone(), &other));
    assert!(
        chain
            .app
            .authorize_successor(&unauthorized.to_payload().unwrap())
            .is_err()
    );
    let authorized = CoordinationTransaction::Regenesis(sign_actor_record(body, &owner));
    assert!(
        chain
            .app
            .authorize_successor(&authorized.to_payload().unwrap())
            .is_ok()
    );
}

fn record_digest(records: &[PublishedRecordRef]) -> RecordHash {
    CommittedProjection::records_digest(records).unwrap()
}

fn addition(story: &StoryPublished, recipient: UserId) -> EnvelopeAddition {
    let record = &story.records[0];
    let envelope = &record.envelopes[0];
    EnvelopeAddition {
        key: story.key,
        publisher: story.publisher,
        envelope: PublicationEnvelopeRef {
            record_root: record.root,
            recipient,
            target_machine: envelope.target_machine,
            certificate_revision: envelope.certificate_revision,
            envelope_ref: envelope.envelope_reference.clone(),
            envelope_digest: envelope.envelope_digest,
        },
    }
}

fn fixture() -> (
    CommittedProjection,
    SecretKey,
    SecretKey,
    ShareGrantChanged,
    StoryPublished,
) {
    let domain = DomainId::from_bytes([1; 32]);
    let root = SecretKey::from_bytes(&[2; 32]);
    let machine = SecretKey::from_bytes(&[3; 32]);
    let owner = UserId([4; 32]);
    let target = UserId([5; 32]);
    let mut state = CommittedProjection::default();
    for (user, machine_id) in [(owner, MachineId([6; 32])), (target, MachineId([7; 32]))] {
        let source = DomainId::from_bytes([8; 32]);
        let key = PublicKey(*machine.public().as_bytes());
        let proof = MemberIdentityProof {
            source_domain: source,
            certificate: sign_rule_record(
                MachineBound {
                    user,
                    machine: machine_id,
                    machine_key: key,
                    sonya_key: key,
                    enc_key: EncKey([9; 32]),
                    enc_epoch: 1,
                },
                &root,
                source,
            ),
        };
        state.members.insert(
            user,
            MemberRecord {
                member: user,
                status: MemberStatus::Active,
                revision: 0,
                root: PublicKey(*root.public().as_bytes()),
                proof,
            },
        );
    }
    let key = ScopedPublicationKey {
        domain,
        origin_owner_user: owner,
        source_project_id: [10; 16],
        source_ticket_id: [11; 16],
        operation_id: [12; 16],
    };
    let grant = ShareGrantChanged {
        domain,
        grantor: owner,
        recipient: target,
        scope: ShareScope::Ticket(key.source_ticket_id),
        revision: 1,
        previous_revision: 0,
        active: true,
    };
    let envelope = EnvelopeRef {
        target_machine: MachineId([7; 32]),
        certificate_revision: 0,
        envelope_reference: "opaque".into(),
        envelope_digest: RecordHash([14; 32]),
    };
    let records = vec![PublishedRecordRef {
        source_flow_id: CoordinationFlowId(FlowId(Uuid::from_u128(1))),
        source_execution_id: CoordinationExecutionId(FlowExecutionId(Uuid::from_u128(2))),
        stage_number: 1,
        root: BlobHash([13; 32]),
        format_version: 1,
        attestation: RecordAttestation::Unattested,
        envelopes: vec![envelope],
    }];
    let digest = record_digest(&records);
    let story = StoryPublished {
        key,
        publisher: MachineId([6; 32]),
        records,
        digest,
    };
    (state, root, machine, grant, story)
}

fn apply(state: &mut CommittedProjection, tx: CoordinationTransaction) -> PayloadOutcome {
    match submit(state, DomainId::from_bytes([1; 32]), tx) {
        Ok(()) => PayloadOutcome::Applied,
        Err(reason) => PayloadOutcome::Rejected(reason),
    }
}

#[test]
fn changes_accept_both_chain_kinds_and_reject_conflicts_and_ambiguous_recipients() {
    let (base, _, machine, _, story) = fixture();
    let domain = story.key.domain;
    let mut envelope = story.records[0].envelopes[0].clone();
    envelope.target_machine = story.publisher;
    let change = ChangeRegistered {
        domain,
        owner: story.key.origin_owner_user,
        publisher: story.publisher,
        change_id: [45; 16],
        blob: BlobHash([46; 32]),
        format_version: 1,
        envelopes: vec![envelope],
    };
    for kind in [ChainKind::Personal, ChainKind::Collective] {
        let mut state = base.clone();
        state.kind = Some(kind);
        let tx = CoordinationTransaction::ChangeRegistered(sign_rule_record(change.clone(), &machine, domain));
        assert_eq!(apply(&mut state, tx.clone()), PayloadOutcome::Applied);
        assert_eq!(apply(&mut state, tx), PayloadOutcome::Applied);
        assert_eq!(state.changes[&(domain, change.change_id)].height, Height(1));
        let mut changed = change.clone();
        changed.blob = BlobHash([47; 32]);
        assert_eq!(
            apply(
                &mut state,
                CoordinationTransaction::ChangeRegistered(sign_rule_record(changed, &machine, domain))
            ),
            PayloadOutcome::Rejected(RejectionReason::ConflictingAction)
        );
    }
    let mut state = base;
    let duplicate_user = UserId([48; 32]);
    let mut duplicate = state.members.get(&change.owner).unwrap().clone();
    duplicate.member = duplicate_user;
    state.members.insert(duplicate_user, duplicate);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::ChangeRegistered(sign_rule_record(change, &machine, domain))
        ),
        PayloadOutcome::Rejected(RejectionReason::InvalidPayload)
    );
}

#[test]
fn producer_envelope_needs_no_grant_but_other_recipients_do() {
    let (mut state, _, machine, _, mut story) = fixture();
    let domain = story.key.domain;
    story.records[0].envelopes[0].target_machine = story.publisher;
    story.digest = record_digest(&story.records);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(story.clone(), &machine, domain))
        ),
        PayloadOutcome::Applied
    );
    let (mut state, _, machine, _, mut other) = fixture();
    other.records[0].envelopes[0].target_machine = MachineId([7; 32]);
    other.digest = record_digest(&other.records);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(other, &machine, domain))
        ),
        PayloadOutcome::Rejected(RejectionReason::InvalidPayload)
    );
}

#[test]
fn revoked_before_publication_is_rejected() {
    let (mut state, root, machine, grant, story) = fixture();
    let domain = grant.domain;
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::ShareGrantChanged(sign_rule_record(grant.clone(), &root, domain))
        ),
        PayloadOutcome::Applied
    );
    let revoke = ShareGrantChanged {
        revision: 2,
        previous_revision: 1,
        active: false,
        ..grant
    };
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::ShareGrantChanged(sign_rule_record(revoke, &root, domain))
        ),
        PayloadOutcome::Applied
    );
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(story, &machine, domain))
        ),
        PayloadOutcome::Rejected(RejectionReason::InvalidPayload)
    );
}

#[test]
fn foreign_member_cannot_overwrite_grant() {
    let (mut state, root, _, grant, _) = fixture();
    let domain = grant.domain;
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::ShareGrantChanged(sign_rule_record(grant.clone(), &root, domain))
        ),
        PayloadOutcome::Applied
    );
    let foreign = SecretKey::from_bytes(&[19; 32]);
    state.members.get_mut(&grant.recipient).unwrap().root = PublicKey(*foreign.public().as_bytes());
    let changed = ShareGrantChanged {
        revision: 2,
        previous_revision: 1,
        active: false,
        ..grant
    };
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::ShareGrantChanged(sign_rule_record(changed, &foreign, domain))
        ),
        PayloadOutcome::Rejected(RejectionReason::UnauthorizedSigner)
    );
}

#[test]
fn differing_digest_conflicts() {
    let (mut state, root, machine, grant, mut story) = fixture();
    let domain = grant.domain;
    apply(
        &mut state,
        CoordinationTransaction::ShareGrantChanged(sign_rule_record(grant, &root, domain)),
    );
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(story.clone(), &machine, domain))
        ),
        PayloadOutcome::Applied
    );
    story.digest = RecordHash([20; 32]);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(story, &machine, domain))
        ),
        PayloadOutcome::Rejected(RejectionReason::ConflictingAction)
    );
}

#[test]
fn ordered_record_descriptors_are_hashed_and_retained() {
    let (mut state, root, machine, grant, mut story) = fixture();
    let domain = grant.domain;
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::ShareGrantChanged(sign_rule_record(grant, &root, domain))
        ),
        PayloadOutcome::Applied
    );
    let mut second = story.records[0].clone();
    second.stage_number = 2;
    second.root = BlobHash([21; 32]);
    story.records.push(second);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(story.clone(), &machine, domain))
        ),
        PayloadOutcome::Rejected(RejectionReason::InvalidPayload)
    );
    story.digest = record_digest(&story.records);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(story.clone(), &machine, domain))
        ),
        PayloadOutcome::Applied
    );
    assert_eq!(state.publications[0].publication.records, story.records);
    let mut reversed = story.records.clone();
    reversed.reverse();
    assert_ne!(record_digest(&reversed), story.digest);
}

#[test]
fn reports_require_matching_source_signature_and_record() {
    let (mut state, root, machine, grant, mut story) = fixture();
    let domain = grant.domain;
    let source = DomainId::from_bytes([8; 32]);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::ShareGrantChanged(sign_rule_record(grant, &root, domain))
        ),
        PayloadOutcome::Applied
    );
    let record = &story.records[0];
    let proof = state
        .members
        .get(&story.key.origin_owner_user)
        .unwrap()
        .proof
        .certificate
        .clone();
    let report = sign_rule_record(
        VerificationReport {
            domain: source,
            user: story.key.origin_owner_user,
            work_id: "work".into(),
            flow_id: record.source_flow_id,
            execution_id: record.source_execution_id,
            revision: 1,
            work_state_id: "commit".into(),
            parquet_root: record.root,
            reporting_machine: story.publisher,
            agent_correlation: None,
            node_correlation: None,
            check_ref: None,
            environment_ref: None,
            policy_ref: None,
        },
        &machine,
        source,
    );
    story.records[0].attestation = RecordAttestation::Reported {
        report: Box::new(report.clone()),
        source_proof: Box::new(proof.clone()),
    };
    story.digest = record_digest(&story.records);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(story.clone(), &machine, domain))
        ),
        PayloadOutcome::Applied
    );
    for case in 0..3 {
        let mut invalid = story.clone();
        invalid.key.operation_id = [case + 30; 16];
        if let RecordAttestation::Reported { report, source_proof } = &mut invalid.records[0].attestation {
            match case {
                0 => report.sig[0] ^= 1,
                1 => source_proof.sig[0] ^= 1,
                _ => {
                    let mut body = report.body.clone();
                    body.parquet_root = BlobHash([31; 32]);
                    **report = sign_rule_record(body, &machine, source);
                }
            }
        }
        invalid.digest = record_digest(&invalid.records);
        assert_eq!(
            apply(
                &mut state,
                CoordinationTransaction::StoryPublished(sign_rule_record(invalid, &machine, domain))
            ),
            PayloadOutcome::Rejected(RejectionReason::InvalidPayload)
        );
    }
}

#[test]
fn shared_machine_identity_is_not_resolved_to_a_granted_member() {
    let (mut state, root, machine, grant, story) = fixture();
    let domain = grant.domain;
    let duplicate_user = UserId([22; 32]);
    let mut duplicate = state.members.get(&grant.recipient).unwrap().clone();
    duplicate.member = duplicate_user;
    state.members.insert(duplicate_user, duplicate);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::ShareGrantChanged(sign_rule_record(grant, &root, domain))
        ),
        PayloadOutcome::Applied
    );
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(story, &machine, domain))
        ),
        PayloadOutcome::Rejected(RejectionReason::InvalidPayload)
    );
}

#[test]
fn addition_without_grant_is_rejected() {
    let (mut state, _, machine, grant, story) = fixture();
    let domain = story.key.domain;
    state.publications.push(PublicationRecord {
        publication: story.clone(),
        height: Height(1),
    });
    let addition = addition(&story, grant.recipient);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::EnvelopeAddition(sign_rule_record(addition, &machine, domain))
        ),
        PayloadOutcome::Rejected(RejectionReason::InvalidPayload)
    );
}

#[test]
fn machine_checks_use_current_authority_revision_and_removal() {
    let (mut state, root, machine, grant, mut story) = fixture();
    let domain = grant.domain;
    let recipient = grant.recipient;
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::ShareGrantChanged(sign_rule_record(grant, &root, domain))
        ),
        PayloadOutcome::Applied
    );
    let mut authority = state.current_member_authority(recipient).unwrap();
    authority.proof_revision = 1;
    state
        .member_authorities
        .insert(recipient, authority.clone());
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(story.clone(), &machine, domain))
        ),
        PayloadOutcome::Rejected(RejectionReason::InvalidPayload)
    );
    story.records[0].envelopes[0].certificate_revision = 1;
    story.digest = record_digest(&story.records);
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::StoryPublished(sign_rule_record(story.clone(), &machine, domain))
        ),
        PayloadOutcome::Applied
    );
    authority.certified_machines.clear();
    authority.proof_revision = 2;
    state.member_authorities.insert(recipient, authority);
    let mut addition = addition(&story, recipient);
    addition.envelope.certificate_revision = 2;
    assert_eq!(
        apply(
            &mut state,
            CoordinationTransaction::EnvelopeAddition(sign_rule_record(addition, &machine, domain))
        ),
        PayloadOutcome::Rejected(RejectionReason::InvalidPayload)
    );
}

fn sign_rule_record<T: serde::Serialize + RegisteredTransaction>(
    body: T,
    signer: &SecretKey,
    domain: DomainId,
) -> SignedBody<T> {
    signed(domain, body, signer)
}

fn submit(
    state: &mut CommittedProjection,
    domain: DomainId,
    tx: CoordinationTransaction,
) -> Result<(), RejectionReason> {
    let applied = HashSet::new();
    let rejected = BTreeMap::new();
    let sets = NeutralEventSets {
        applied: &applied,
        rejected: &rejected,
    };
    let outcomes = state
        .apply_batch(
            domain,
            Height(1),
            &[(tx.event_id().unwrap(), tx.to_payload().unwrap())],
            &sets,
        )
        .unwrap();
    match outcomes[0].1 {
        PayloadOutcome::Applied => Ok(()),
        PayloadOutcome::Rejected(reason) => Err(reason),
    }
}

#[test]
fn invitation_acceptance_and_approval_are_authorized_and_idempotent() {
    let domain = DomainId::from_bytes([1; 32]);
    let source = DomainId::from_bytes([2; 32]);
    let owner = SecretKey::from_bytes(&[3; 32]);
    let root = SecretKey::from_bytes(&[4; 32]);
    let machine = SecretKey::from_bytes(&[5; 32]);
    let user = UserId([6; 32]);
    let machine_key = PublicKey(*machine.public().as_bytes());
    let proof = MemberIdentityProof {
        source_domain: source,
        certificate: sign_rule_record(
            MachineBound {
                user,
                machine: MachineId([7; 32]),
                machine_key,
                sonya_key: machine_key,
                enc_key: EncKey([8; 32]),
                enc_epoch: 1,
            },
            &root,
            source,
        ),
    };
    let invitation = Invitation {
        domain,
        invitation: InvitationId::from_bytes([9; 32]),
        revision: 1,
        target_user: user,
        target_root: PublicKey(*root.public().as_bytes()),
        proof: proof.clone(),
    };
    let mut state = CommittedProjection::default();
    state.owner = Some(ChainOwner {
        user: UserId([10; 32]),
        root: PublicKey(*owner.public().as_bytes()),
    });
    assert_eq!(
        submit(
            &mut state,
            domain,
            CoordinationTransaction::Invitation(Box::new(sign_rule_record(invitation.clone(), &root, domain)))
        ),
        Err(RejectionReason::UnauthorizedSigner)
    );
    assert_eq!(
        submit(
            &mut state,
            domain,
            CoordinationTransaction::Invitation(Box::new(sign_rule_record(invitation.clone(), &owner, domain)))
        ),
        Ok(())
    );
    assert_eq!(
        submit(
            &mut state,
            domain,
            CoordinationTransaction::Invitation(Box::new(sign_rule_record(invitation.clone(), &owner, domain)))
        ),
        Ok(())
    );
    let mut conflict = invitation.clone();
    conflict.target_user = UserId([11; 32]);
    assert_eq!(
        submit(
            &mut state,
            domain,
            CoordinationTransaction::Invitation(Box::new(sign_rule_record(conflict, &owner, domain)))
        ),
        Err(RejectionReason::ConflictingAction)
    );
    let mut bad_proof = proof.clone();
    bad_proof.certificate.sig[0] ^= 1;
    let bad = Acceptance {
        domain,
        invitation: invitation.invitation,
        revision: 1,
        proof: bad_proof,
    };
    assert!(
        submit(
            &mut state,
            domain,
            CoordinationTransaction::Acceptance(Box::new(sign_rule_record(bad, &machine, domain)))
        )
        .is_err()
    );
    let acceptance = Acceptance {
        domain,
        invitation: invitation.invitation,
        revision: 1,
        proof: proof.clone(),
    };
    assert_eq!(
        submit(
            &mut state,
            domain,
            CoordinationTransaction::Acceptance(Box::new(sign_rule_record(acceptance, &machine, domain)))
        ),
        Ok(())
    );
    assert!(!state.members.contains_key(&user));
    let decision = MembershipDecision {
        domain,
        invitation: invitation.invitation,
        revision: 1,
        approved: true,
        member: user,
        root: invitation.target_root,
        proof,
    };
    assert_eq!(
        submit(
            &mut state,
            domain,
            CoordinationTransaction::MembershipDecision(Box::new(sign_rule_record(decision, &owner, domain)))
        ),
        Ok(())
    );
    assert_eq!(state.members.get(&user).unwrap().status, MemberStatus::Active);
    assert_eq!(state.member_power.get(&user).unwrap().total, 0);
}

#[test]
fn collective_user_registration_is_owner_only() {
    let domain = DomainId::from_bytes([12; 32]);
    let owner = SecretKey::from_bytes(&[13; 32]);
    let other = SecretKey::from_bytes(&[14; 32]);
    let owner_user = UserId([15; 32]);
    let other_user = UserId([16; 32]);
    let owner_key = PublicKey(*owner.public().as_bytes());
    let other_key = PublicKey(*other.public().as_bytes());
    let other_registration = UserRegistered {
        user: other_user,
        root_key: other_key,
        enc_key: EncKey([17; 32]),
        enc_epoch: 1,
    };
    let mut collective = CommittedProjection::default();
    collective.kind = Some(ChainKind::Collective);
    collective.owner = Some(ChainOwner {
        user: owner_user,
        root: owner_key,
    });
    assert_eq!(
        submit(
            &mut collective,
            domain,
            CoordinationTransaction::UserRegistered(sign_rule_record(other_registration.clone(), &other, domain))
        ),
        Err(RejectionReason::UnauthorizedSigner)
    );
    assert!(!collective.users.contains_key(&other_user));
    let owner_registration = UserRegistered {
        user: owner_user,
        root_key: owner_key,
        enc_key: EncKey([18; 32]),
        enc_epoch: 1,
    };
    assert_eq!(
        submit(
            &mut collective,
            domain,
            CoordinationTransaction::UserRegistered(sign_rule_record(owner_registration, &owner, domain))
        ),
        Ok(())
    );
    let mut personal = CommittedProjection::default();
    personal.kind = Some(ChainKind::Personal);
    personal.owner = Some(ChainOwner {
        user: owner_user,
        root: owner_key,
    });
    assert_eq!(
        submit(
            &mut personal,
            domain,
            CoordinationTransaction::UserRegistered(sign_rule_record(other_registration, &other, domain))
        ),
        Ok(())
    );
}

#[test]
fn addressed_receipts_reject_foreign_signers_and_conflicts_but_accept_retries() {
    use crate::coordination::records_machine::MachineRegistered;
    use crate::coordination::records_sharing::{
        SharingBootstrap, SharingNotice, SharingNoticeKey, SharingNoticeState, SharingResponse,
    };
    use aves::coordination::{AUTHORITY_RULES_VERSION, BlobHash, GenesisDescriptor, GenesisFingerprint, RecordHash};
    use sha2::{Digest, Sha256};

    let personal = DomainId::from_bytes([1; 32]);
    let collective = DomainId::from_bytes([2; 32]);
    let root = SecretKey::from_bytes(&[3; 32]);
    let owner = SecretKey::from_bytes(&[4; 32]);
    let machine = SecretKey::from_bytes(&[5; 32]);
    let foreign = SecretKey::from_bytes(&[6; 32]);
    let user = UserId([7; 32]);
    let foreign_user = UserId([15; 32]);
    let foreign_machine = MachineId([16; 32]);
    let foreign_key = PublicKey(*foreign.public().as_bytes());
    let owner_user = UserId([8; 32]);
    let machine_id = MachineId([9; 32]);
    let machine_key = PublicKey(*machine.public().as_bytes());
    let root_key = PublicKey(*root.public().as_bytes());
    let owner_key = PublicKey(*owner.public().as_bytes());
    let binding = MachineBound {
        user,
        machine: machine_id,
        machine_key,
        sonya_key: machine_key,
        enc_key: EncKey([10; 32]),
        enc_epoch: 1,
    };
    let mut state = CommittedProjection::default();
    state.kind = Some(ChainKind::Personal);
    state.owner = Some(ChainOwner { user, root: root_key });
    let transactions = vec![
        CoordinationTransaction::UserRegistered(sign_rule_record(
            UserRegistered {
                user,
                root_key,
                enc_key: EncKey([10; 32]),
                enc_epoch: 1,
            },
            &root,
            personal,
        )),
        CoordinationTransaction::MachineRegistered(sign_rule_record(
            MachineRegistered {
                machine: machine_id,
                name: String::new(),
                machine_key,
                sonya_key: machine_key,
                enc_key: EncKey([10; 32]),
            },
            &machine,
            personal,
        )),
        CoordinationTransaction::MachineBound(sign_rule_record(binding.clone(), &root, personal)),
        CoordinationTransaction::UserRegistered(sign_rule_record(
            UserRegistered {
                user: foreign_user,
                root_key: foreign_key,
                enc_key: EncKey([17; 32]),
                enc_epoch: 1,
            },
            &foreign,
            personal,
        )),
        CoordinationTransaction::MachineRegistered(sign_rule_record(
            MachineRegistered {
                machine: foreign_machine,
                name: String::new(),
                machine_key: foreign_key,
                sonya_key: foreign_key,
                enc_key: EncKey([17; 32]),
            },
            &foreign,
            personal,
        )),
        CoordinationTransaction::MachineBound(sign_rule_record(
            MachineBound {
                user: foreign_user,
                machine: foreign_machine,
                machine_key: foreign_key,
                sonya_key: foreign_key,
                enc_key: EncKey([17; 32]),
                enc_epoch: 1,
            },
            &foreign,
            personal,
        )),
    ];
    for tx in transactions {
        let _ = submit(&mut state, personal, tx);
    }
    let descriptor = sign_rule_record(
        GenesisDescriptor {
            domain: collective,
            kind: ChainKind::Collective,
            owner_user,
            owner_root: owner_key,
            creator_machine: owner_key,
            initial_roster: vec![(owner_key, 1)],
            rules_version: AUTHORITY_RULES_VERSION,
        },
        &owner,
        collective,
    );
    let fingerprint = GenesisFingerprint(
        Sha256::digest(serde_json::to_vec(&serde_json::to_value(&descriptor).unwrap()).unwrap()).into(),
    );
    let invitation_id = InvitationId::from_bytes([11; 32]);
    let invitation = sign_rule_record(
        Invitation {
            domain: collective,
            invitation: invitation_id,
            revision: 1,
            target_user: user,
            target_root: root_key,
            proof: MemberIdentityProof {
                source_domain: personal,
                certificate: sign_rule_record(binding, &root, personal),
            },
        },
        &owner,
        collective,
    );
    let notice = SharingNotice {
        domain: personal,
        key: SharingNoticeKey {
            collective_domain: collective,
            invitation: invitation_id,
            target_user: user,
        },
        revision: 1,
        state: SharingNoticeState::Invited,
        response: None,
        invitation,
        decision: None,
        bootstrap: SharingBootstrap {
            descriptor_ref: BlobHash([12; 32]),
            descriptor,
            genesis_fingerprint: fingerprint,
            expected_snapshot_hash: RecordHash([13; 32]),
            owner: owner_user,
            owner_root: owner_key,
        },
    };
    let tx = |body, signer| CoordinationTransaction::SharingNotice(Box::new(sign_rule_record(body, signer, personal)));
    assert_eq!(
        submit(&mut state, personal, tx(notice.clone(), &foreign)),
        Err(RejectionReason::UnauthorizedSigner)
    );
    let original = tx(notice.clone(), &machine);
    submit(&mut state, personal, original.clone()).unwrap();
    assert_eq!(
        state.apply_sharing_notice(match &original {
            CoordinationTransaction::SharingNotice(signed) => signed,
            _ => unreachable!(),
        }),
        PayloadOutcome::Applied
    );
    let mut conflict = notice.clone();
    conflict.bootstrap.expected_snapshot_hash = RecordHash([14; 32]);
    assert_eq!(
        submit(&mut state, personal, tx(conflict, &machine)),
        Err(RejectionReason::ConflictingAction)
    );
    let mut response = notice;
    response.revision = 2;
    response.state = SharingNoticeState::Responded(SharingResponse::Accept);
    response.response = Some(SharingResponse::Accept);
    let response_tx = tx(response.clone(), &machine);
    assert_eq!(
        state.apply_sharing_notice(match &response_tx {
            CoordinationTransaction::SharingNotice(signed) => signed,
            _ => unreachable!(),
        }),
        PayloadOutcome::Applied
    );
    response.revision = 1;
    let response_tx = tx(response, &machine);
    assert_eq!(
        state.apply_sharing_notice(match &response_tx {
            CoordinationTransaction::SharingNotice(signed) => signed,
            _ => unreachable!(),
        }),
        PayloadOutcome::Rejected(RejectionReason::ConflictingAction)
    );
}

#[test]
fn relay_rotation_unbinding_and_order_are_verified_atomically() {
    let domain = DomainId::from_bytes([1; 32]);
    let source = DomainId::from_bytes([2; 32]);
    let user = UserId([3; 32]);
    let root = SecretKey::from_bytes(&[4; 32]);
    let next = SecretKey::from_bytes(&[5; 32]);
    let third = SecretKey::from_bytes(&[10; 32]);
    let machine = SecretKey::from_bytes(&[6; 32]);
    let other = SecretKey::from_bytes(&[7; 32]);
    let root_key = PublicKey(*root.public().as_bytes());
    let next_key = PublicKey(*next.public().as_bytes());
    let third_key = PublicKey(*third.public().as_bytes());
    let machine_key = PublicKey(*machine.public().as_bytes());
    let machine_id = MachineId([8; 32]);
    let proof = MemberIdentityProof {
        source_domain: source,
        certificate: sign_rule_record(
            MachineBound {
                user,
                machine: machine_id,
                machine_key,
                sonya_key: machine_key,
                enc_key: EncKey([9; 32]),
                enc_epoch: 1,
            },
            &root,
            source,
        ),
    };
    let mut state = CommittedProjection::default();
    state.members.insert(
        user,
        MemberRecord {
            member: user,
            status: MemberStatus::Active,
            revision: 0,
            root: root_key,
            proof,
        },
    );
    let rotation = SourceProof::UserRootRotated(sign_rule_record(
        UserRootRotated {
            user,
            previous_root: root_key,
            new_root: next_key,
            effective_at: 1,
        },
        &root,
        source,
    ));
    let unbound = SourceProof::MachineUnbound(sign_rule_record(
        MachineUnbound {
            user,
            machine: machine_id,
            effective_at: 2,
            compromised_from: None,
        },
        &third,
        source,
    ));
    let second_rotation = SourceProof::UserRootRotated(sign_rule_record(
        UserRootRotated {
            user,
            previous_root: next_key,
            new_root: third_key,
            effective_at: 2,
        },
        &next,
        source,
    ));
    let mut body = MemberAuthorityUpdated {
        domain,
        member: user,
        source_domain: source,
        previous_revision: 0,
        new_revision: 1,
        proofs: vec![rotation.clone(), second_rotation, unbound.clone()],
    };
    let bad = sign_rule_record(body.clone(), &other, domain);
    assert_eq!(
        state.apply_authority_update(&bad),
        PayloadOutcome::Rejected(RejectionReason::UnauthorizedSigner)
    );
    body.proofs.reverse();
    let wrong_order = sign_rule_record(body.clone(), &machine, domain);
    assert_eq!(
        state.apply_authority_update(&wrong_order),
        PayloadOutcome::Rejected(RejectionReason::InvalidPayload)
    );
    assert_eq!(state.current_member_authority(user).unwrap().root, root_key);
    body.proofs.reverse();
    let update = sign_rule_record(body, &machine, domain);
    let tx = CoordinationTransaction::MemberAuthorityUpdated(update);
    let applied = HashSet::new();
    let rejected = BTreeMap::new();
    let sets = NeutralEventSets {
        applied: &applied,
        rejected: &rejected,
    };
    state
        .apply_batch(
            domain,
            Height(1),
            &[(tx.event_id().unwrap(), tx.to_payload().unwrap())],
            &sets,
        )
        .unwrap();
    let authority = state.current_member_authority(user).unwrap();
    assert_eq!(authority.root, third_key);
    assert_eq!(authority.proof_revision, 1);
    assert!(authority.certified_machines.is_empty());
    let repeat = MemberAuthorityUpdated {
        domain,
        member: user,
        source_domain: source,
        previous_revision: 1,
        new_revision: 2,
        proofs: vec![rotation],
    };
    assert_eq!(
        state.apply_authority_update(&sign_rule_record(repeat, &machine, domain)),
        PayloadOutcome::Rejected(RejectionReason::UnauthorizedSigner)
    );
}

const SIGNING_TEST_DOMAIN: DomainId = DomainId::from_bytes([31; 32]);

fn member(state: &mut CommittedProjection, id: u8, total: u64) {
    let user = UserId([id; 32]);
    let machine = MachineId([id; 32]);
    let key = PublicKey([id; 32]);
    state.members.insert(
        user,
        MemberRecord {
            member: user,
            status: MemberStatus::Active,
            revision: 0,
            root: key,
            proof: MemberIdentityProof {
                source_domain: DomainId::from_bytes([9; 32]),
                certificate: SignedBody {
                    signer: key,
                    sig: [0; 64],
                    body: MachineBound {
                        user,
                        machine,
                        machine_key: key,
                        sonya_key: key,
                        enc_key: EncKey([id; 32]),
                        enc_epoch: 1,
                    },
                },
            },
        },
    );
    state.member_power.insert(
        user,
        MemberPowerRecord {
            member: user,
            revision: 1,
            total,
        },
    );
    state.member_splits.insert(
        user,
        MemberValidatorSplitRecord {
            member: user,
            revision: 1,
            splits: vec![ValidatorSplitPart { machine, parts: 1 }],
        },
    );
}

fn roster(state: &CommittedProjection) -> Option<Vec<(PublicKey, u64)>> {
    roster_from_inputs(&state.derive_validator_inputs().unwrap()).unwrap()
}

#[test]
fn removed_member_cannot_remain_a_validator() {
    let mut state = CommittedProjection::default();
    member(&mut state, 1, 3);
    assert_eq!(roster(&state), Some(vec![(PublicKey([1; 32]), 1)]));
    state.members.get_mut(&UserId([1; 32])).unwrap().status = MemberStatus::Removed;
    assert_eq!(roster(&state), None);
}

#[test]
fn rejected_revoked_split_does_not_change_the_roster() {
    let mut state = CommittedProjection::default();
    member(&mut state, 1, 3);
    let user = UserId([1; 32]);
    let revoked = MachineId([2; 32]);
    let mut binding = state.members[&user].proof.certificate.body.clone();
    binding.machine = revoked;
    binding.machine_key = PublicKey([2; 32]);
    state.machines.insert(
        revoked,
        MachineRecord {
            machine: revoked,
            registrations: Vec::new(),
            bindings: vec![binding],
            unbindings: vec![MachineUnbound {
                user,
                machine: revoked,
                effective_at: 1,
                compromised_from: None,
            }],
        },
    );
    let before = roster(&state);
    let split = MemberValidatorSplitChanged {
        domain: DomainId::from_bytes([9; 32]),
        member: user,
        previous_revision: 1,
        revision: 2,
        splits: vec![ValidatorSplitPart {
            machine: revoked,
            parts: 1,
        }],
    };
    assert_eq!(state.apply_split(&split), Err(RejectionReason::InvalidPayload));
    assert_eq!(roster(&state), before);
}

#[test]
fn derives_two_member_splits_in_canonical_order() {
    let mut state = CommittedProjection::default();
    for (id, total) in [(1, 3), (3, 5)] {
        member(&mut state, id, total);
        let user = UserId([id; 32]);
        let first = state.members[&user].proof.certificate.body.clone();
        let mut second = first.clone();
        second.machine = MachineId([id + 1; 32]);
        second.machine_key = PublicKey([id + 1; 32]);
        state.member_authorities.insert(
            user,
            MemberAuthority {
                root: first.machine_key,
                certified_machines: vec![second.clone(), first],
                proof_revision: 1,
                history: Vec::new(),
            },
        );
        state
            .member_splits
            .get_mut(&user)
            .unwrap()
            .splits
            .push(ValidatorSplitPart {
                machine: second.machine,
                parts: 2,
            });
    }
    assert_eq!(
        roster(&state),
        Some(vec![
            (PublicKey([1; 32]), 3),
            (PublicKey([2; 32]), 6),
            (PublicKey([3; 32]), 5),
            (PublicKey([4; 32]), 10)
        ])
    );
}

fn self_registration(key: PublicKey) -> SignableMachineRecord {
    SignableMachineRecord::MachineSelfRegistration(MemberMachineSelfRegistration {
        domain: SIGNING_TEST_DOMAIN,
        member: UserId([1; 32]),
        machine: MachineId([6; 32]),
        machine_key: key,
        revision: 1,
    })
}

#[test]
fn wrong_machine_key_is_refused() {
    let mut state = CommittedProjection::default();
    member(&mut state, 1, 3);
    assert!(
        machine_policy::authorize(
            &state,
            SIGNING_TEST_DOMAIN,
            &self_registration(PublicKey([3; 32])),
            PublicKey([17; 32]),
            true,
            &[]
        )
        .is_err()
    );
}

#[test]
fn non_member_machine_is_refused() {
    let key = PublicKey([17; 32]);
    assert!(
        machine_policy::authorize(
            &CommittedProjection::default(),
            SIGNING_TEST_DOMAIN,
            &self_registration(key),
            key,
            true,
            &[]
        )
        .is_err()
    );
}

#[test]
fn member_machine_self_registration_needs_membership_but_not_prior_certification() {
    let key = PublicKey([21; 32]);
    let mut state = CommittedProjection::default();
    member(&mut state, 1, 3);
    let body = self_registration(key);
    assert!(machine_policy::authorize(&state, SIGNING_TEST_DOMAIN, &body, key, true, &[]).is_ok());
    assert!(
        machine_policy::authorize(
            &CommittedProjection::default(),
            SIGNING_TEST_DOMAIN,
            &body,
            key,
            true,
            &[]
        )
        .is_err()
    );
}

fn sign_record(
    state: &CommittedProjection,
    record: &SignableMachineRecord,
    key: &iroh::SecretKey,
    hosted: bool,
) -> Result<(Vec<u8>, CoordinationEventId), CoordinationError> {
    let signer = PublicKey(*key.public().as_bytes());
    let plan = machine_policy::authorize(state, SIGNING_TEST_DOMAIN, record, signer, hosted, &[])?;
    let mut preimage = plan.purpose.as_bytes().to_vec();
    preimage.extend_from_slice(SIGNING_TEST_DOMAIN.as_bytes());
    preimage.extend_from_slice(&plan.body_json);
    machine_policy::assemble(SIGNING_TEST_DOMAIN, &plan, signer, key.sign(&preimage).to_bytes())
}

fn acceptance_fixture() -> (iroh::SecretKey, Acceptance, SignedBody<Invitation>) {
    let machine = iroh::SecretKey::from_bytes(&[17; 32]);
    let owner = iroh::SecretKey::from_bytes(&[18; 32]);
    let key = PublicKey(*machine.public().as_bytes());
    let proof = MemberIdentityProof {
        source_domain: DomainId::from_bytes([32; 32]),
        certificate: SignedBody {
            body: MachineBound {
                user: UserId([1; 32]),
                machine: MachineId([2; 32]),
                machine_key: key,
                sonya_key: key,
                enc_key: EncKey([3; 32]),
                enc_epoch: 1,
            },
            signer: key,
            sig: [0; 64],
        },
    };
    let invitation = Invitation {
        domain: SIGNING_TEST_DOMAIN,
        invitation: InvitationId::from_bytes([4; 32]),
        revision: 1,
        target_user: UserId([1; 32]),
        target_root: key,
        proof: proof.clone(),
    };
    let acceptance = Acceptance {
        domain: SIGNING_TEST_DOMAIN,
        invitation: invitation.invitation,
        revision: invitation.revision,
        proof,
    };
    let mut preimage = Invitation::PURPOSE.as_bytes().to_vec();
    preimage.extend_from_slice(SIGNING_TEST_DOMAIN.as_bytes());
    serde_json::to_writer(&mut preimage, &invitation).unwrap();
    let signed = SignedBody {
        body: invitation,
        signer: PublicKey(*owner.public().as_bytes()),
        sig: owner.sign(&preimage).to_bytes(),
    };
    (machine, acceptance, signed)
}

#[test]
fn unhosted_invitee_signs_the_delivered_invitation_deterministically() {
    let (machine, body, invitation) = acceptance_fixture();
    let record = SignableMachineRecord::Acceptance {
        body,
        invitation: Box::new(invitation),
    };
    let state = CommittedProjection::default();
    let first = sign_record(&state, &record, &machine, false).unwrap();
    let second = sign_record(&state, &record, &machine, false).unwrap();
    assert_eq!(first, second);
    let signed: SignedBody<Acceptance> = serde_json::from_slice(&first.0).unwrap();
    assert_eq!(signed.signer, PublicKey(*machine.public().as_bytes()));
    assert!(crate::coordination::transaction::verify_body(SIGNING_TEST_DOMAIN, &signed).is_ok());
}

#[test]
fn unhosted_acceptance_rejects_mismatched_proof_key_and_signature() {
    let (machine, body, invitation) = acceptance_fixture();
    let mut changed = body.clone();
    changed.proof.certificate.body.enc_epoch += 1;
    let state = CommittedProjection::default();
    let record = SignableMachineRecord::Acceptance {
        body: changed,
        invitation: Box::new(invitation.clone()),
    };
    assert!(sign_record(&state, &record, &machine, false).is_err());
    let record = SignableMachineRecord::Acceptance {
        body: body.clone(),
        invitation: Box::new(invitation.clone()),
    };
    assert!(sign_record(&state, &record, &iroh::SecretKey::from_bytes(&[19; 32]), false).is_err());
    let mut tampered = invitation;
    tampered.sig[0] ^= 1;
    let record = SignableMachineRecord::Acceptance {
        body,
        invitation: Box::new(tampered),
    };
    assert!(sign_record(&state, &record, &machine, false).is_err());
}

#[test]
fn machine_registration_bootstraps_from_the_local_key_and_is_deterministic() {
    let signer = iroh::SecretKey::from_bytes(&[19; 32]);
    let key = PublicKey(*signer.public().as_bytes());
    let record = SignableMachineRecord::MachineRegistered(MachineRegistered {
        machine: MachineId([22; 32]),
        name: "bootstrap".to_owned(),
        machine_key: key,
        sonya_key: key,
        enc_key: EncKey([23; 32]),
    });
    let state = CommittedProjection::default();
    assert!(machine_policy::authorize(&state, SIGNING_TEST_DOMAIN, &record, key, true, &[]).is_ok());
    assert_eq!(
        sign_record(&state, &record, &signer, true).unwrap(),
        sign_record(&state, &record, &signer, true).unwrap()
    );
}

#[test]
fn typed_body_signatures_are_deterministic() {
    let signer = iroh::SecretKey::from_bytes(&[17; 32]);
    let key = PublicKey(*signer.public().as_bytes());
    let mut state = CommittedProjection::default();
    member(&mut state, 1, 3);
    let record = self_registration(key);
    assert_eq!(
        sign_record(&state, &record, &signer, true).unwrap(),
        sign_record(&state, &record, &signer, true).unwrap()
    );
}
