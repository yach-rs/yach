//! Deterministic application of collective membership records.

use std::collections::BTreeSet;

use aves::coordination::{
    AUTHORITY_RULES_VERSION, CoordinationError, MachineId, PayloadOutcome as ApplyOutcome, PublicKey, RejectionReason,
    UserId, roster_from_inputs, validate_validator_roster,
};

use super::projection::CommittedProjection;
use super::records_membership::{
    ChainPolicyRecord, Invitation, InvitationRecord, MemberIdentityProof, MemberMachineCertUpdate, MemberPowerRecord,
    MemberRecord, MemberStatus, MemberValidatorSplitChanged, MemberValidatorSplitRecord, MembershipDecision,
    OwnerAction,
};
use super::transaction::{CoordinationTransaction, verify_body};

impl OwnerAction {
    pub(super) fn same_revision(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Registration(a), Self::Registration(b)) => a.owner == b.owner && a.revision == b.revision,
            (Self::Invitation(a), Self::Invitation(b)) => a.invitation == b.invitation && a.revision == b.revision,
            (Self::Decision(a), Self::Decision(b)) => a.invitation == b.invitation && a.revision == b.revision,
            (Self::Removal(a), Self::Removal(b)) => a.member == b.member && a.revision == b.revision,
            (Self::Power(a), Self::Power(b)) => a.member == b.member && a.revision == b.revision,
            (Self::Policy(a), Self::Policy(b)) => a.domain == b.domain && a.version == b.version,
            (Self::Acceptance(a), Self::Acceptance(b)) => a.invitation == b.invitation && a.revision == b.revision,
            (Self::Split(a), Self::Split(b)) => a.member == b.member && a.revision == b.revision,
            (Self::Certificate(a), Self::Certificate(b)) => {
                a.member == b.member && a.machine == b.machine && a.revision == b.revision
            }
            _ => false,
        }
    }
}

impl CommittedProjection {
    /// Applies power and split changes only when their resulting roster is valid.
    pub(super) fn apply_roster_action(&mut self, transaction: &CoordinationTransaction) -> Option<ApplyOutcome> {
        let member = match transaction {
            CoordinationTransaction::MemberPowerChanged(signed) => signed.body.member,
            CoordinationTransaction::MemberValidatorSplitChanged(signed) => signed.body.member,
            _ => return None,
        };
        let mut candidate = self.clone();
        let outcome = candidate
            .apply_member_action(transaction)
            .or_else(|| candidate.apply_owner_action(transaction))
            .unwrap_or(ApplyOutcome::Rejected(RejectionReason::InvalidPayload));
        if outcome != ApplyOutcome::Applied {
            return Some(outcome);
        }
        if candidate
            .member_power
            .get(&member)
            .is_some_and(|power| power.total > 0)
            && !candidate.member_splits.get(&member).is_some_and(|split| {
                candidate
                    .current_member_authority(member)
                    .is_some_and(|authority| {
                        !split.splits.is_empty()
                            && split.splits.iter().all(|part| {
                                authority
                                    .certified_machines
                                    .iter()
                                    .any(|machine| machine.machine == part.machine)
                            })
                    })
            })
        {
            return Some(ApplyOutcome::Rejected(RejectionReason::InvalidPayload));
        }
        let valid = candidate
            .derive_validator_inputs()
            .and_then(|inputs| roster_from_inputs(&inputs))
            .and_then(|roster| roster.ok_or(CoordinationError::InvalidValidatorSet))
            .and_then(|roster| validate_validator_roster(&roster));
        if valid.is_err() {
            return Some(ApplyOutcome::Rejected(RejectionReason::InvalidPayload));
        }
        *self = candidate;
        Some(ApplyOutcome::Applied)
    }

    pub(super) fn apply_owner_action(&mut self, transaction: &CoordinationTransaction) -> Option<ApplyOutcome> {
        let (action, signer) = match transaction {
            CoordinationTransaction::OwnerRegistration(s) => (OwnerAction::Registration(s.body.clone()), s.signer),
            CoordinationTransaction::Invitation(s) => (OwnerAction::Invitation(s.body.clone()), s.signer),
            CoordinationTransaction::MembershipDecision(s) => (OwnerAction::Decision(s.body.clone()), s.signer),
            CoordinationTransaction::MemberRemoved(s) => (OwnerAction::Removal(s.body.clone()), s.signer),
            CoordinationTransaction::MemberPowerChanged(s) => (OwnerAction::Power(s.body.clone()), s.signer),
            CoordinationTransaction::ChainPolicyChanged(s) => (OwnerAction::Policy(s.body.clone()), s.signer),
            _ => return None,
        };
        Some(match self.apply_action(action, signer) {
            Ok(()) => ApplyOutcome::Applied,
            Err(reason) => ApplyOutcome::Rejected(reason),
        })
    }

    pub(super) fn apply_action(&mut self, action: OwnerAction, signer: PublicKey) -> Result<(), RejectionReason> {
        if !self.chain_owner_authorized(signer) {
            return Err(RejectionReason::UnauthorizedSigner);
        }
        if let Some(previous) = self
            .owner_actions
            .iter()
            .find(|previous| previous.same_revision(&action))
        {
            return if *previous == action {
                Ok(())
            } else {
                Err(RejectionReason::ConflictingAction)
            };
        }
        match &action {
            OwnerAction::Registration(body) => {
                let owner = self
                    .owner
                    .as_ref()
                    .ok_or(RejectionReason::UnauthorizedSigner)?;
                if body.owner != owner.user
                    || body.root != signer
                    || body.revision != 1
                    || self.owner_registration.is_some()
                {
                    return Err(RejectionReason::StaleRevision);
                }
                self.owner_registration = Some(body.clone());
            }
            OwnerAction::Invitation(body) => self.apply_invitation(body)?,
            OwnerAction::Decision(body) => self.apply_decision(body)?,
            OwnerAction::Removal(body) => {
                let member = self
                    .members
                    .get_mut(&body.member)
                    .ok_or(RejectionReason::InvalidPayload)?;
                if member.status != MemberStatus::Active
                    || body.previous_revision != member.revision
                    || body.previous_revision.checked_add(1) != Some(body.revision)
                {
                    return Err(RejectionReason::StaleRevision);
                }
                member.status = MemberStatus::Removed;
                member.revision = body.revision;
            }
            OwnerAction::Power(body) => {
                if self.current_member_authority(body.member).is_none() {
                    return Err(RejectionReason::InvalidPayload);
                }
                let previous = self
                    .member_power
                    .get(&body.member)
                    .map_or(0, |record| record.revision);
                if body.previous_revision != previous || previous.checked_add(1) != Some(body.revision) {
                    return Err(RejectionReason::StaleRevision);
                }
                self.member_power.insert(
                    body.member,
                    MemberPowerRecord {
                        member: body.member,
                        revision: body.revision,
                        total: body.total,
                    },
                );
            }
            OwnerAction::Policy(body) => {
                if body.rules_version != AUTHORITY_RULES_VERSION {
                    return Err(RejectionReason::InvalidPayload);
                }
                let previous = self.policy.as_ref().map_or(0, |record| record.version);
                if body.previous_version != previous || previous.checked_add(1) != Some(body.version) {
                    return Err(RejectionReason::StaleRevision);
                }
                self.policy = Some(ChainPolicyRecord {
                    version: body.version,
                    rules_version: body.rules_version,
                });
            }
            OwnerAction::Acceptance(_) | OwnerAction::Split(_) | OwnerAction::Certificate(_) => {
                return Err(RejectionReason::UnauthorizedSigner);
            }
        }
        self.owner_actions.push(action);
        Ok(())
    }

    pub(super) fn apply_member_action(&mut self, transaction: &CoordinationTransaction) -> Option<ApplyOutcome> {
        let (action, signer) = match transaction {
            CoordinationTransaction::Acceptance(s) => (OwnerAction::Acceptance(s.body.clone()), s.signer),
            CoordinationTransaction::MemberValidatorSplitChanged(s) => (OwnerAction::Split(s.body.clone()), s.signer),
            CoordinationTransaction::MemberMachineCertUpdate(s) => {
                (OwnerAction::Certificate(Box::new(s.body.clone())), s.signer)
            }
            _ => return None,
        };
        Some(match self.apply_member(action, signer) {
            Ok(()) => ApplyOutcome::Applied,
            Err(reason) => ApplyOutcome::Rejected(reason),
        })
    }

    pub(super) fn apply_member(&mut self, action: OwnerAction, signer: PublicKey) -> Result<(), RejectionReason> {
        match &action {
            OwnerAction::Acceptance(body) => {
                let invitation = self
                    .invitations
                    .get(&body.invitation)
                    .ok_or(RejectionReason::InvalidPayload)?;
                if !Self::valid_proof(
                    &invitation.invitation.proof,
                    invitation.invitation.target_user,
                    invitation.invitation.target_root,
                ) || invitation.invitation.proof.certificate.body.machine_key != signer
                {
                    return Err(RejectionReason::UnauthorizedSigner);
                }
            }
            OwnerAction::Split(body) => {
                let authority = self
                    .current_member_authority(body.member)
                    .ok_or(RejectionReason::InvalidPayload)?;
                if signer != authority.root && !self.certified_signer(body.member, signer) {
                    return Err(RejectionReason::UnauthorizedSigner);
                }
            }
            OwnerAction::Certificate(body) => {
                let authority = self
                    .current_member_authority(body.member)
                    .ok_or(RejectionReason::InvalidPayload)?;
                if signer != authority.root {
                    return Err(RejectionReason::UnauthorizedSigner);
                }
            }
            _ => return Err(RejectionReason::InvalidPayload),
        }
        if let Some(previous) = self
            .owner_actions
            .iter()
            .find(|previous| previous.same_revision(&action))
        {
            return if *previous == action {
                Ok(())
            } else {
                Err(RejectionReason::ConflictingAction)
            };
        }
        match &action {
            OwnerAction::Acceptance(body) => {
                let invitation = self
                    .invitations
                    .get_mut(&body.invitation)
                    .ok_or(RejectionReason::InvalidPayload)?;
                if invitation.decision.is_some()
                    || body.revision != invitation.invitation.revision
                    || invitation.acceptance.is_some()
                {
                    return Err(RejectionReason::StaleRevision);
                }
                if body.proof != invitation.invitation.proof
                    || !Self::valid_proof(
                        &body.proof,
                        invitation.invitation.target_user,
                        invitation.invitation.target_root,
                    )
                {
                    return Err(RejectionReason::InvalidPayload);
                }
                invitation.acceptance = Some(body.clone());
            }
            OwnerAction::Split(body) => self.apply_split(body)?,
            OwnerAction::Certificate(body) => self.apply_certificate(body)?,
            _ => return Err(RejectionReason::InvalidPayload),
        }
        self.owner_actions.push(action);
        Ok(())
    }

    pub(super) fn valid_proof(proof: &MemberIdentityProof, user: UserId, root: PublicKey) -> bool {
        proof.certificate.signer == root
            && proof.certificate.body.user == user
            && verify_body(proof.source_domain, &proof.certificate).is_ok()
    }

    pub(super) fn active_member(&self, user: UserId) -> Result<&MemberRecord, RejectionReason> {
        self.members
            .get(&user)
            .filter(|member| member.status == MemberStatus::Active)
            .ok_or(RejectionReason::InvalidPayload)
    }

    pub(super) fn certified_machine(&self, user: UserId, machine: MachineId) -> Option<PublicKey> {
        self.current_member_authority(user)?
            .certified_machines
            .into_iter()
            .find(|entry| entry.machine == machine)
            .map(|entry| entry.machine_key)
    }

    pub(super) fn certified_signer(&self, user: UserId, signer: PublicKey) -> bool {
        self.current_member_authority(user)
            .is_some_and(|authority| {
                authority
                    .certified_machines
                    .iter()
                    .any(|machine| machine.machine_key == signer)
            })
    }

    pub(super) fn apply_split(&mut self, body: &MemberValidatorSplitChanged) -> Result<(), RejectionReason> {
        let previous = self
            .member_splits
            .get(&body.member)
            .map_or(0, |record| record.revision);
        if body.previous_revision != previous || previous.checked_add(1) != Some(body.revision) {
            return Err(RejectionReason::StaleRevision);
        }
        let mut machines = BTreeSet::new();
        if body.splits.iter().any(|part| {
            part.parts == 0
                || !machines.insert(part.machine)
                || self.certified_machine(body.member, part.machine).is_none()
        }) {
            return Err(RejectionReason::InvalidPayload);
        }
        self.member_splits.insert(
            body.member,
            MemberValidatorSplitRecord {
                member: body.member,
                revision: body.revision,
                splits: body.splits.clone(),
            },
        );
        Ok(())
    }

    pub(super) fn apply_certificate(&mut self, body: &MemberMachineCertUpdate) -> Result<(), RejectionReason> {
        let member = self.active_member(body.member)?;
        let authority = self
            .current_member_authority(body.member)
            .ok_or(RejectionReason::InvalidPayload)?;
        let previous = self
            .member_machine_certs
            .get(&(body.member, body.machine))
            .map_or(0, |record| record.revision);
        if body.previous_revision != previous || previous.checked_add(1) != Some(body.revision) {
            return Err(RejectionReason::StaleRevision);
        }
        let registration = &body.registration;
        if body.proof.source_domain != member.proof.source_domain
            || body.proof.source_domain == body.domain
            || !Self::valid_proof(&body.proof, body.member, authority.root)
            || (self.member_authorities.contains_key(&body.member)
                && !authority
                    .certified_machines
                    .iter()
                    .any(|machine| machine == &body.proof.certificate.body))
            || body.proof.certificate.body.machine != body.machine
            || registration.body.domain != body.domain
            || registration.body.member != body.member
            || registration.body.machine != body.machine
            || registration.body.revision != body.revision
            || registration.body.machine_key != body.proof.certificate.body.machine_key
            || registration.signer != registration.body.machine_key
            || verify_body(body.domain, registration).is_err()
        {
            return Err(RejectionReason::InvalidPayload);
        }
        self.member_machine_certs
            .insert((body.member, body.machine), body.clone());
        if let Some(authority) = self.member_authorities.get_mut(&body.member) {
            authority
                .certified_machines
                .retain(|machine| machine.machine != body.machine);
            authority
                .certified_machines
                .push(body.proof.certificate.body.clone());
            authority
                .certified_machines
                .sort_by_key(|machine| machine.machine);
        }
        Ok(())
    }

    pub(super) fn apply_invitation(&mut self, body: &Invitation) -> Result<(), RejectionReason> {
        let previous = self.invitations.get(&body.invitation);
        let revision = previous.map_or(0, |record| record.invitation.revision);
        if revision.checked_add(1) != Some(body.revision) || previous.is_some_and(|record| record.decision.is_some()) {
            return Err(RejectionReason::StaleRevision);
        }
        if body.proof.source_domain == body.domain
            || body.proof.certificate.signer != body.target_root
            || body.proof.certificate.body.user != body.target_user
            || verify_body(body.proof.source_domain, &body.proof.certificate).is_err()
        {
            return Err(RejectionReason::InvalidPayload);
        }
        self.invitations.insert(
            body.invitation,
            InvitationRecord {
                invitation: body.clone(),
                acceptance: None,
                decision: None,
            },
        );
        Ok(())
    }

    pub(super) fn apply_decision(&mut self, body: &MembershipDecision) -> Result<(), RejectionReason> {
        let invitation = self
            .invitations
            .get(&body.invitation)
            .ok_or(RejectionReason::InvalidPayload)?;
        if body.revision != 1 || invitation.decision.is_some() {
            return Err(RejectionReason::StaleRevision);
        }
        if body.member != invitation.invitation.target_user
            || body.root != invitation.invitation.target_root
            || body.proof != invitation.invitation.proof
        {
            return Err(RejectionReason::InvalidPayload);
        }
        if body.approved {
            let acceptance = invitation
                .acceptance
                .as_ref()
                .ok_or(RejectionReason::InvalidPayload)?;
            if acceptance.proof != body.proof || self.members.contains_key(&body.member) {
                return Err(RejectionReason::InvalidPayload);
            }
            self.members.insert(
                body.member,
                MemberRecord {
                    member: body.member,
                    status: MemberStatus::Active,
                    revision: 0,
                    root: body.root,
                    proof: acceptance.proof.clone(),
                },
            );
            self.member_power.insert(
                body.member,
                MemberPowerRecord {
                    member: body.member,
                    revision: 0,
                    total: 0,
                },
            );
        }
        self.invitations
            .get_mut(&body.invitation)
            .ok_or(RejectionReason::InvalidPayload)?
            .decision = Some(body.clone());
        Ok(())
    }
}
