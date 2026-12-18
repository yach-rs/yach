//! Yach's per-chain coordination application.

use std::sync::{Arc, RwLock, RwLockReadGuard};

use aves::coordination::{
    ChainKind, CommitCandidate, CoordinationApp, CoordinationAppFactory, CoordinationAppRejection, CoordinationError,
    CoordinationEventId, DomainId, Height, MachineRecordEnvelope, MachineSigningPlan, NeutralBookkeeping,
    NeutralEventSets, ParticipantKeys, PayloadOutcome, PublicKey, RestoredState, SuccessorPlan, UserId,
    ValidatorInputs,
};
use serde_json::Value;

use super::machine_policy::{self, SignableMachineRecord};
use super::projection::{ChainOwner, CommittedProjection};
use super::registry::{CoordinationRegistry, LiveProjection};
use super::transaction::CoordinationTransaction;

struct Projection(RwLock<CommittedProjection>);

impl LiveProjection for Projection {
    fn read(&self) -> RwLockReadGuard<'_, CommittedProjection> {
        self.0.read().unwrap_or_else(|error| error.into_inner())
    }
}

/// One live business projection for a hosted chain.
pub struct YachCoordinationApp {
    projection: Arc<Projection>,
    registry: Arc<CoordinationRegistry>,
}

impl YachCoordinationApp {
    fn new(registry: Arc<CoordinationRegistry>) -> Self {
        Self {
            projection: Arc::new(Projection(RwLock::new(CommittedProjection::default()))),
            registry,
        }
    }

    fn candidate(candidate: &CommitCandidate) -> Result<&CommittedProjection, CoordinationError> {
        candidate
            .app_state()
            .downcast_ref()
            .ok_or(CoordinationError::Encoding)
    }
}

impl CoordinationApp for YachCoordinationApp {
    fn genesis_state(&self) -> Value {
        Value::Null
    }

    fn validate_payload(&self, _body: &Value) -> Result<(), CoordinationAppRejection> {
        Err(CoordinationAppRejection::InvalidPayload)
    }

    fn apply(&self, _state: &mut Value, _body: &Value, _height: Height) -> Result<(), CoordinationAppRejection> {
        Err(CoordinationAppRejection::InvalidPayload)
    }

    fn query(&self, _state: &Value, _key: &str) -> Option<Value> {
        None
    }

    fn on_genesis(&self, owner: UserId, owner_root: PublicKey, kind: ChainKind, initial_roster: &[(PublicKey, u64)]) {
        let mut projection = self
            .projection
            .0
            .write()
            .unwrap_or_else(|error| error.into_inner());
        projection.owner = Some(ChainOwner {
            user: owner,
            root: owner_root,
        });
        projection.kind = Some(kind);
        projection.initial_roster = initial_roster.to_vec();
    }

    fn participant_keys(&self) -> ParticipantKeys {
        let state = self.projection.read();
        let members = state
            .members
            .keys()
            .filter_map(|user| state.current_member_authority(*user))
            .flat_map(|authority| {
                authority
                    .certified_machines
                    .into_iter()
                    .map(|machine| machine.machine_key)
            })
            .collect();
        let owner_machines = state.owner.as_ref().map_or_else(Vec::new, |owner| {
            state
                .machines
                .values()
                .flat_map(|machine| {
                    machine
                        .bindings
                        .iter()
                        .filter(|binding| {
                            binding.user == owner.user
                                && !machine
                                    .unbindings
                                    .iter()
                                    .any(|unbinding| unbinding.user == owner.user)
                        })
                        .map(|binding| binding.machine_key)
                })
                .collect()
        });
        ParticipantKeys {
            members,
            owner_machines,
            has_initial_roster: !state.initial_roster.is_empty(),
        }
    }

    fn admits_peer(&self, key: PublicKey) -> bool {
        let state = self.projection.read();
        let member = state.members.keys().any(|user| {
            state
                .current_member_authority(*user)
                .is_some_and(|authority| {
                    authority
                        .certified_machines
                        .iter()
                        .any(|machine| machine.machine_key == key)
                })
        });
        let owner_machine = state.owner.as_ref().is_some_and(|owner| {
            state
                .users
                .get(&owner.user)
                .is_none_or(|user| user.revoked.is_none())
                && state.machines.values().any(|machine| {
                    machine
                        .bindings
                        .iter()
                        .any(|binding| binding.user == owner.user && binding.machine_key == key)
                        && !machine
                            .unbindings
                            .iter()
                            .any(|unbinding| unbinding.user == owner.user)
                })
        });
        member || owner_machine
    }

    fn authorize_successor(&self, payload: &Value) -> Result<SuccessorPlan, CoordinationError> {
        let transaction = CoordinationTransaction::from_payload(payload)?;
        let event_id = transaction.event_id()?;
        let CoordinationTransaction::Regenesis(ref signed) = transaction else {
            return Err(CoordinationError::InvalidJson);
        };
        transaction.validate_payload()?;
        transaction.verify_signature(signed.body.predecessor)?;
        let projection = self.projection.read();
        if !projection.regenesis_signer_authorized(signed.signer) {
            return Err(CoordinationError::SignatureInvalid);
        }
        let body = &signed.body;
        Ok(SuccessorPlan {
            event_id,
            predecessor: body.predecessor,
            successor: body.successor,
            predecessor_height: body.predecessor_height,
            snapshot_hash: body.snapshot_hash,
            validators: body.validators.0.clone(),
            already_committed: projection.regenesis.as_ref() == Some(body),
        })
    }

    fn successor_candidate(&self, extension: &Value, payload: &Value) -> Result<CommitCandidate, CoordinationError> {
        let CoordinationTransaction::Regenesis(signed) = CoordinationTransaction::from_payload(payload)? else {
            return Err(CoordinationError::InvalidJson);
        };
        let mut projection = self.projection.read().clone();
        projection.regenesis = Some(signed.body);
        Ok(CommitCandidate::new(extension.clone(), Box::new(projection)))
    }

    fn on_install(&self, domain: DomainId) {
        self.registry.install(domain, self.projection.clone());
    }

    fn on_remove(&self, domain: DomainId) {
        self.registry.remove(domain);
    }

    fn payload_json(&self, payload: &Value) -> Result<String, CoordinationError> {
        let transaction = CoordinationTransaction::from_payload(payload)?;
        serde_json::to_string(&transaction).map_err(|_| CoordinationError::Encoding)
    }

    fn payload_event_id(&self, payload: &Value) -> Result<CoordinationEventId, CoordinationError> {
        CoordinationTransaction::from_payload(payload)?.event_id()
    }

    fn payload_body_json(&self, payload: &Value) -> Result<String, CoordinationError> {
        CoordinationTransaction::from_payload(payload)?.body_json()
    }

    fn verify_payload(&self, domain: DomainId, payload: &Value) -> Result<(), CoordinationError> {
        CoordinationTransaction::from_payload(payload)?.verify_signature(domain)
    }

    fn validate_admission(&self, payload: &Value) -> Result<(), CoordinationError> {
        CoordinationTransaction::from_payload(payload)?.validate_payload()
    }

    fn validate_value(
        &self,
        domain: DomainId,
        height: Height,
        _extension: &Value,
        payloads: &[(CoordinationEventId, Value)],
        sets: &NeutralEventSets<'_>,
    ) -> Result<(), CoordinationError> {
        self.projection
            .read()
            .validate_batch(domain, height, payloads, sets)
    }

    fn begin_commit(
        &self,
        domain: DomainId,
        height: Height,
        extension: &Value,
        payloads: &[(CoordinationEventId, Value)],
        sets: &NeutralEventSets<'_>,
    ) -> Result<(CommitCandidate, Vec<(CoordinationEventId, PayloadOutcome)>), CoordinationError> {
        let mut projection = self.projection.read().clone();
        let outcomes = projection.apply_batch(domain, height, payloads, sets)?;
        Ok((CommitCandidate::new(extension.clone(), Box::new(projection)), outcomes))
    }

    fn confirm_commit(&self, candidate: CommitCandidate) {
        let (_, state) = candidate.into_parts();
        let mut projection = state
            .downcast::<CommittedProjection>()
            .expect("Yach commit candidate type");
        let mut live = self
            .projection
            .0
            .write()
            .unwrap_or_else(|error| error.into_inner());
        projection.owner = live.owner.clone();
        projection.kind = live.kind;
        projection.initial_roster.clone_from(&live.initial_roster);
        *live = *projection;
    }

    fn discard_commit(&self, _candidate: CommitCandidate) {}

    fn validator_inputs(
        &self,
        _extension: &Value,
        candidate: Option<&CommitCandidate>,
    ) -> Result<ValidatorInputs, CoordinationError> {
        match candidate {
            Some(candidate) => Self::candidate(candidate)?.derive_validator_inputs(),
            None => self.projection.read().derive_validator_inputs(),
        }
    }

    fn recovery_json(
        &self,
        extension: &Value,
        book: &NeutralBookkeeping,
        candidate: Option<&CommitCandidate>,
    ) -> Result<String, CoordinationError> {
        match candidate {
            Some(candidate) => Self::candidate(candidate)?.to_json(extension, book),
            None => self.projection.read().to_json(extension, book),
        }
    }

    fn restore_recovery(&self, state_json: &str) -> Result<RestoredState, CoordinationError> {
        let (mut projection, bookkeeping, extension) = CommittedProjection::from_json(state_json)?;
        let live = self.projection.read();
        projection.owner = live.owner.clone();
        projection.kind = live.kind;
        projection.initial_roster.clone_from(&live.initial_roster);
        let candidate = CommitCandidate::new(extension.clone(), Box::new(projection));
        Ok(RestoredState {
            bookkeeping,
            extension,
            candidate,
        })
    }

    fn authorize_machine_record(
        &self,
        domain: DomainId,
        envelope: &MachineRecordEnvelope,
        signer: PublicKey,
        hosted: bool,
        pending: &[(CoordinationEventId, Value)],
    ) -> Result<MachineSigningPlan, CoordinationError> {
        let mut object = serde_json::Map::new();
        object.insert(envelope.kind.clone(), envelope.record.clone());
        let record: SignableMachineRecord =
            serde_json::from_value(Value::Object(object)).map_err(|_| CoordinationError::InvalidJson)?;
        let pending = pending
            .iter()
            .map(|(id, payload)| Ok((*id, CoordinationTransaction::from_payload(payload)?)))
            .collect::<Result<Vec<_>, CoordinationError>>()?;
        machine_policy::authorize(&self.projection.read(), domain, &record, signer, hosted, &pending)
    }

    fn assemble_signed_record(
        &self,
        domain: DomainId,
        plan: &MachineSigningPlan,
        signer: PublicKey,
        signature: [u8; 64],
    ) -> Result<(Vec<u8>, CoordinationEventId), CoordinationError> {
        machine_policy::assemble(domain, plan, signer, signature)
    }
}

/// Creates an independent application for every chain host.
pub fn yach_coordination_factory(registry: Arc<CoordinationRegistry>) -> CoordinationAppFactory {
    Arc::new(move || Arc::new(YachCoordinationApp::new(registry.clone())))
}
