//! Candidate application of committed coordination payloads.

use std::collections::HashSet;

use aves::coordination::{
    ChainKind, CoordinationError, CoordinationEventId, DomainId, Height, NeutralEventSets, PayloadOutcome,
    RejectionReason,
};
use serde_json::Value;

use super::projection::CommittedProjection;
use super::records_execution::ExecutionRecord;
use super::records_identity::UserRecord;
use super::records_machine::MachineRecord;
use super::transaction::CoordinationTransaction;

impl CommittedProjection {
    /// Applies a batch to the caller's isolated candidate projection.
    pub(super) fn apply_batch(
        &mut self,
        domain: DomainId,
        height: Height,
        payloads: &[(CoordinationEventId, Value)],
        sets: &NeutralEventSets<'_>,
    ) -> Result<Vec<(CoordinationEventId, PayloadOutcome)>, CoordinationError> {
        let mut seen = HashSet::new();
        let mut outcomes = Vec::new();
        for (id, payload) in payloads {
            if sets.applied.contains(id) || sets.rejected.contains_key(id) || !seen.insert(*id) {
                continue;
            }
            let outcome = match CoordinationTransaction::from_payload(payload) {
                Err(CoordinationError::InvalidJson) => PayloadOutcome::Rejected(RejectionReason::InvalidPayload),
                Err(error) => return Err(error),
                Ok(transaction) => self.apply_payload(domain, height, transaction)?,
            };
            outcomes.push((*id, outcome));
        }
        Ok(outcomes)
    }

    /// Replays a whole value without changing the committed projection.
    pub(super) fn validate_batch(
        &self,
        domain: DomainId,
        height: Height,
        payloads: &[(CoordinationEventId, Value)],
        sets: &NeutralEventSets<'_>,
    ) -> Result<(), CoordinationError> {
        self.clone()
            .apply_batch(domain, height, payloads, sets)
            .map(|_| ())
    }

    fn apply_payload(
        &mut self,
        domain: DomainId,
        height: Height,
        transaction: CoordinationTransaction,
    ) -> Result<PayloadOutcome, CoordinationError> {
        if matches!(transaction, CoordinationTransaction::Regenesis(_)) {
            return Ok(PayloadOutcome::Rejected(RejectionReason::InvalidPayload));
        }
        if let Err(error) = transaction.validate_payload() {
            return match error {
                CoordinationError::InvalidJson
                | CoordinationError::InvalidValidatorSet
                | CoordinationError::ZeroVotingPower => Ok(PayloadOutcome::Rejected(RejectionReason::InvalidPayload)),
                error => Err(error),
            };
        }
        if let Err(error) = transaction.verify_signature(domain) {
            return match error {
                CoordinationError::SignatureInvalid => {
                    Ok(PayloadOutcome::Rejected(RejectionReason::UnauthorizedSigner))
                }
                error => Err(error),
            };
        }
        if let Some(outcome) = self.apply_roster_action(&transaction) {
            return Ok(outcome);
        }
        if let CoordinationTransaction::MemberAuthorityUpdated(ref signed) = transaction {
            return Ok(self.apply_authority_update(signed));
        }
        if let CoordinationTransaction::SharingNotice(ref signed) = transaction {
            return Ok(self.apply_sharing_notice(signed));
        }
        if let Some(outcome) = self.apply_sharing(&transaction, height) {
            return Ok(outcome);
        }
        if let Some(outcome) = self.apply_member_action(&transaction) {
            return Ok(outcome);
        }
        if let Some(outcome) = self.apply_owner_action(&transaction) {
            return Ok(outcome);
        }
        match self.apply_authorized(transaction) {
            Ok(()) => Ok(PayloadOutcome::Applied),
            Err(CoordinationError::SignatureInvalid) => {
                Ok(PayloadOutcome::Rejected(RejectionReason::UnauthorizedSigner))
            }
            Err(error) => Err(error),
        }
    }

    fn apply_authorized(&mut self, transaction: CoordinationTransaction) -> Result<(), CoordinationError> {
        match transaction {
            CoordinationTransaction::ChangeRegistered(_)
            | CoordinationTransaction::SharingNotice(_)
            | CoordinationTransaction::ShareGrantChanged(_)
            | CoordinationTransaction::StoryPublished(_)
            | CoordinationTransaction::EnvelopeAddition(_)
            | CoordinationTransaction::VerificationReport(_)
            | CoordinationTransaction::OwnerRegistration(_)
            | CoordinationTransaction::Invitation(_)
            | CoordinationTransaction::MembershipDecision(_)
            | CoordinationTransaction::MemberRemoved(_)
            | CoordinationTransaction::MemberPowerChanged(_)
            | CoordinationTransaction::MemberValidatorSplitChanged(_)
            | CoordinationTransaction::ChainPolicyChanged(_)
            | CoordinationTransaction::Acceptance(_)
            | CoordinationTransaction::MemberMachineCertUpdate(_)
            | CoordinationTransaction::MemberAuthorityUpdated(_) => return Err(CoordinationError::SignatureInvalid),
            CoordinationTransaction::UserRegistered(signed) => {
                let user = signed.body.user;
                if self.kind == Some(ChainKind::Collective)
                    && (!self.owner.as_ref().is_some_and(|owner| owner.user == user)
                        || !self.chain_owner_authorized(signed.signer))
                {
                    return Err(CoordinationError::SignatureInvalid);
                }
                if self.users.contains_key(&user) || signed.signer != signed.body.root_key {
                    return Err(CoordinationError::SignatureInvalid);
                }
                self.users.insert(
                    user,
                    UserRecord {
                        user,
                        registered: signed.body,
                        encryption_rotations: Vec::new(),
                        root_rotations: Vec::new(),
                        successors: Vec::new(),
                        revoked: None,
                    },
                );
            }
            CoordinationTransaction::UserEncRotated(signed) => {
                let record = self
                    .users
                    .get_mut(&signed.body.user)
                    .ok_or(CoordinationError::SignatureInvalid)?;
                if record.revoked.is_some()
                    || signed.signer != Self::current_root(record)
                    || record
                        .encryption_rotations
                        .last()
                        .map_or(record.registered.enc_epoch, |r| r.enc_epoch)
                        != signed.body.previous_epoch
                    || signed.body.previous_epoch.checked_add(1) != Some(signed.body.enc_epoch)
                {
                    return Err(CoordinationError::SignatureInvalid);
                }
                record.encryption_rotations.push(signed.body);
            }
            CoordinationTransaction::UserRootRotated(signed) => {
                let record = self
                    .users
                    .get_mut(&signed.body.user)
                    .ok_or(CoordinationError::SignatureInvalid)?;
                if record.revoked.is_some()
                    || signed.signer != Self::current_root(record)
                    || signed.body.previous_root != Self::current_root(record)
                {
                    return Err(CoordinationError::SignatureInvalid);
                }
                record.root_rotations.push(signed.body);
            }
            CoordinationTransaction::UserSuccessorLinked(signed) => {
                if self.users.contains_key(&signed.body.successor) {
                    return Err(CoordinationError::SignatureInvalid);
                }
                let record = self
                    .users
                    .get_mut(&signed.body.predecessor)
                    .ok_or(CoordinationError::SignatureInvalid)?;
                if record.revoked.is_some()
                    || signed.signer != Self::current_root(record)
                    || signed.body.predecessor_root != Self::current_root(record)
                    || record
                        .successors
                        .iter()
                        .any(|link| link.successor == signed.body.successor)
                {
                    return Err(CoordinationError::SignatureInvalid);
                }
                record.successors.push(signed.body);
            }
            CoordinationTransaction::UserRevoked(signed) => {
                let record = self
                    .users
                    .get_mut(&signed.body.user)
                    .ok_or(CoordinationError::SignatureInvalid)?;
                if record.revoked.is_some()
                    || signed.signer != Self::current_root(record)
                    || signed.body.root_key != Self::current_root(record)
                {
                    return Err(CoordinationError::SignatureInvalid);
                }
                record.revoked = Some(signed.body);
            }
            CoordinationTransaction::MachineRegistered(signed) => {
                if signed.signer != signed.body.machine_key {
                    return Err(CoordinationError::SignatureInvalid);
                }
                self.machines
                    .entry(signed.body.machine)
                    .or_insert_with(|| MachineRecord {
                        machine: signed.body.machine,
                        registrations: Vec::new(),
                        bindings: Vec::new(),
                        unbindings: Vec::new(),
                    })
                    .registrations
                    .push(signed.body);
            }
            CoordinationTransaction::MachineBound(signed) => {
                let user = self
                    .users
                    .get(&signed.body.user)
                    .ok_or(CoordinationError::SignatureInvalid)?;
                if user.revoked.is_some() || signed.signer != Self::current_root(user) {
                    return Err(CoordinationError::SignatureInvalid);
                }
                self.machines
                    .get_mut(&signed.body.machine)
                    .ok_or(CoordinationError::SignatureInvalid)?
                    .bindings
                    .push(signed.body);
            }
            CoordinationTransaction::MachineUnbound(signed) => {
                let user = self
                    .users
                    .get(&signed.body.user)
                    .ok_or(CoordinationError::SignatureInvalid)?;
                if user.revoked.is_some() || signed.signer != Self::current_root(user) {
                    return Err(CoordinationError::SignatureInvalid);
                }
                self.machines
                    .get_mut(&signed.body.machine)
                    .ok_or(CoordinationError::SignatureInvalid)?
                    .unbindings
                    .push(signed.body);
            }
            CoordinationTransaction::ExecutionCreated(signed) => {
                if !self.execution_signer_authorized(signed.body.machine, signed.signer, false) {
                    return Err(CoordinationError::SignatureInvalid);
                }
                let body = signed.body;
                let key = *body.execution_id.0.0.as_bytes();
                if self.executions.contains_key(&key) {
                    return Err(CoordinationError::SignatureInvalid);
                }
                self.executions.insert(
                    key,
                    ExecutionRecord {
                        execution_id: body.execution_id,
                        flow_id: body.flow_id,
                        machine: body.machine,
                        landed: None,
                        cancelled: None,
                    },
                );
            }
            CoordinationTransaction::ExecutionLanded(signed) => {
                let key = *signed.body.execution_id.0.0.as_bytes();
                let machine = self
                    .executions
                    .get(&key)
                    .ok_or(CoordinationError::SignatureInvalid)?
                    .machine;
                if !self.execution_signer_authorized(machine, signed.signer, true) {
                    return Err(CoordinationError::SignatureInvalid);
                }
                let record = self
                    .executions
                    .get_mut(&key)
                    .ok_or(CoordinationError::SignatureInvalid)?;
                if record.landed.is_some() || record.cancelled.is_some() {
                    return Err(CoordinationError::SignatureInvalid);
                }
                record.landed = Some(signed.body);
            }
            CoordinationTransaction::ExecutionCancelled(signed) => {
                let key = *signed.body.execution_id.0.0.as_bytes();
                let machine = self
                    .executions
                    .get(&key)
                    .ok_or(CoordinationError::SignatureInvalid)?
                    .machine;
                if !self.execution_signer_authorized(machine, signed.signer, true) {
                    return Err(CoordinationError::SignatureInvalid);
                }
                let record = self
                    .executions
                    .get_mut(&key)
                    .ok_or(CoordinationError::SignatureInvalid)?;
                if record.landed.is_some() || record.cancelled.is_some() {
                    return Err(CoordinationError::SignatureInvalid);
                }
                record.cancelled = Some(signed.body);
            }
            CoordinationTransaction::SchemaActivated(signed) => {
                if !self.chain_owner_authorized(signed.signer) {
                    return Err(CoordinationError::SignatureInvalid);
                }
                self.schemas.push(signed.body);
            }
            CoordinationTransaction::Regenesis(signed) => self.regenesis = Some(signed.body),
        }
        Ok(())
    }
}
