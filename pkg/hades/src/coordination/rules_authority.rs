//! Verified source-domain authority for collective members.

use aves::coordination::{MachineId, PayloadOutcome as ApplyOutcome, PublicKey, RejectionReason, SignedBody, UserId};

use super::projection::CommittedProjection;
use super::records_identity::UserRecord;
use super::records_membership::{MemberAuthority, MemberAuthorityUpdated, MemberStatus, SourceProof};
use super::transaction::verify_body;

impl CommittedProjection {
    /// Resolves the current root and unrevoked certified machines for an active member.
    pub(super) fn current_member_authority(&self, member: UserId) -> Option<MemberAuthority> {
        if self
            .owner
            .as_ref()
            .is_some_and(|owner| owner.user == member)
            && !self.members.contains_key(&member)
        {
            let owner = self.owner.as_ref()?;
            let user = self.users.get(&member)?;
            if user.revoked.is_some() {
                return None;
            }
            let root = user
                .root_rotations
                .last()
                .map_or(owner.root, |rotation| rotation.new_root);
            let mut certified_machines = self
                .machines
                .values()
                .flat_map(|machine| {
                    machine
                        .bindings
                        .iter()
                        .filter(move |binding| {
                            binding.user == member && !machine.unbindings.iter().any(|event| event.user == member)
                        })
                        .cloned()
                })
                .collect::<Vec<_>>();
            certified_machines.sort_by_key(|machine| machine.machine);
            return Some(MemberAuthority {
                root,
                certified_machines,
                proof_revision: 0,
                history: Vec::new(),
            });
        }
        let record = self
            .members
            .get(&member)
            .filter(|record| record.status == MemberStatus::Active)?;
        if let Some(authority) = self.member_authorities.get(&member) {
            return Some(authority.clone());
        }
        let mut machines = vec![record.proof.certificate.body.clone()];
        for ((user, _), cert) in &self.member_machine_certs {
            if *user == member {
                machines.retain(|machine| machine.machine != cert.machine);
                machines.push(cert.proof.certificate.body.clone());
            }
        }
        machines.retain(|machine| {
            !self
                .machines
                .get(&machine.machine)
                .is_some_and(|record| record.unbindings.iter().any(|event| event.user == member))
        });
        machines.sort_by_key(|machine| machine.machine);
        Some(MemberAuthority {
            root: record.root,
            certified_machines: machines,
            proof_revision: 0,
            history: Vec::new(),
        })
    }

    /// Applies an ordered proof batch only after validating the complete candidate.
    pub(super) fn apply_authority_update(&mut self, signed: &SignedBody<MemberAuthorityUpdated>) -> ApplyOutcome {
        match self.update(signed) {
            Ok(()) => ApplyOutcome::Applied,
            Err(reason) => ApplyOutcome::Rejected(reason),
        }
    }

    pub(super) fn update(&mut self, signed: &SignedBody<MemberAuthorityUpdated>) -> Result<(), RejectionReason> {
        let body = &signed.body;
        let member = self
            .members
            .get(&body.member)
            .ok_or(RejectionReason::InvalidPayload)?;
        if member.proof.source_domain != body.source_domain || body.source_domain == body.domain {
            return Err(RejectionReason::InvalidPayload);
        }
        let mut candidate = self
            .current_member_authority(body.member)
            .ok_or(RejectionReason::InvalidPayload)?;
        if !candidate
            .certified_machines
            .iter()
            .any(|machine| machine.machine_key == signed.signer)
        {
            return Err(RejectionReason::UnauthorizedSigner);
        }
        if body.previous_revision != candidate.proof_revision
            || body.previous_revision.checked_add(1) != Some(body.new_revision)
        {
            return Err(RejectionReason::StaleRevision);
        }
        if body.proofs.is_empty() {
            return Err(RejectionReason::InvalidPayload);
        }
        let mut seen = candidate
            .history
            .iter()
            .flat_map(|record| record.body.proofs.iter())
            .collect::<Vec<_>>();
        for proof in &body.proofs {
            if seen.contains(&proof) {
                return Err(RejectionReason::ConflictingAction);
            }
            match proof {
                SourceProof::MachineBound(cert) => {
                    if cert.signer != candidate.root || cert.body.user != body.member || verify_body(body.source_domain, cert).is_err()
                        || *cert == member.proof.certificate
                        || self.member_machine_certs.iter().any(|((user, _), update)| *user == body.member && update.proof.certificate == *cert)
                        || seen.iter().any(|proof| matches!(proof, SourceProof::MachineUnbound(previous) if previous.body.machine == cert.body.machine))
                        || candidate.certified_machines.iter().any(|machine| machine.machine == cert.body.machine)
                    { return Err(RejectionReason::InvalidPayload); }
                    candidate.certified_machines.push(cert.body.clone());
                }
                SourceProof::MachineUnbound(cert) => {
                    if cert.signer != candidate.root
                        || cert.body.user != body.member
                        || verify_body(body.source_domain, cert).is_err()
                        || !candidate
                            .certified_machines
                            .iter()
                            .any(|machine| machine.machine == cert.body.machine)
                    {
                        return Err(RejectionReason::InvalidPayload);
                    }
                    candidate
                        .certified_machines
                        .retain(|machine| machine.machine != cert.body.machine);
                }
                SourceProof::UserRootRotated(rotation) => {
                    if rotation.signer != candidate.root
                        || rotation.body.user != body.member
                        || rotation.body.previous_root != candidate.root
                        || rotation.body.new_root == candidate.root
                        || verify_body(body.source_domain, rotation).is_err()
                    {
                        return Err(RejectionReason::InvalidPayload);
                    }
                    candidate.root = rotation.body.new_root;
                }
            }
            seen.push(proof);
        }
        candidate
            .certified_machines
            .sort_by_key(|machine| machine.machine);
        candidate.proof_revision = body.new_revision;
        candidate.history.push(signed.clone());
        self.member_authorities.insert(body.member, candidate);
        Ok(())
    }

    pub(super) fn current_root(record: &UserRecord) -> PublicKey {
        record
            .root_rotations
            .last()
            .map_or(record.registered.root_key, |rotation| rotation.new_root)
    }

    pub(super) fn execution_signer_authorized(&self, machine_id: MachineId, signer: PublicKey, terminal: bool) -> bool {
        let Some(machine) = self.machines.get(&machine_id) else {
            return false;
        };
        machine.bindings.iter().any(|binding| {
            let Some(user) = self.users.get(&binding.user) else {
                return false;
            };
            let revoked = machine
                .unbindings
                .iter()
                .any(|unbinding| unbinding.user == binding.user);
            user.revoked.is_none()
                && machine.registrations.iter().any(|registration| {
                    registration.machine_key == binding.machine_key
                        && registration.sonya_key == binding.sonya_key
                        && registration.enc_key == binding.enc_key
                })
                && ((!revoked && signer == binding.machine_key)
                    || ((!revoked || terminal) && signer == Self::current_root(user)))
        })
    }

    pub(super) fn chain_owner_authorized(&self, signer: PublicKey) -> bool {
        let Some(owner) = &self.owner else {
            return false;
        };
        match self.users.get(&owner.user) {
            Some(user) if user.registered.root_key == owner.root && user.revoked.is_none() => {
                signer == Self::current_root(user)
            }
            Some(_) => false,
            None => signer == owner.root,
        }
    }

    /// Authorizes a successor transition against current, unrevoked user roots.
    pub(super) fn regenesis_signer_authorized(&self, signer: PublicKey) -> bool {
        self.users
            .values()
            .any(|user| user.revoked.is_none() && Self::current_root(user) == signer)
    }
}
