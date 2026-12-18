//! Deterministic sharing and verification-report application.

use aves::coordination::{
    ChainKind, Height, MachineId, PayloadOutcome as ApplyOutcome, PublicKey, RecordHash, RejectionReason, UserId,
};
use sha2::{Digest, Sha256};

use super::machine_policy::machine_belongs_to;
use super::projection::CommittedProjection;
use super::records_execution::{ChangeRecord, EnvelopeRef};
use super::records_membership::MemberStatus;
use super::records_sharing::{
    PublicationRecord, PublishedRecordRef, RecordAttestation, ScopedPublicationKey, ShareScope,
};
use super::transaction::{CoordinationTransaction, verify_body};

impl CommittedProjection {
    fn member_root(&self, user: UserId, signer: PublicKey) -> bool {
        if self.owner.as_ref().is_some_and(|owner| owner.user == user) {
            return self.chain_owner_authorized(signer);
        }
        self.current_member_authority(user)
            .is_some_and(|authority| authority.root == signer)
    }

    fn member_exists(&self, user: UserId) -> bool {
        self.owner.as_ref().is_some_and(|owner| owner.user == user)
            || self
                .members
                .get(&user)
                .is_some_and(|member| member.status == MemberStatus::Active)
    }

    fn machine_key(&self, user: UserId, machine: MachineId, revision: u64) -> Option<PublicKey> {
        if !self.member_exists(user) {
            return None;
        }
        if let Some(authority) = self.current_member_authority(user) {
            if authority.proof_revision != revision {
                return None;
            }
            return authority
                .certified_machines
                .iter()
                .find(|cert| cert.machine == machine)
                .map(|cert| cert.machine_key);
        }
        if !self.owner.as_ref().is_some_and(|owner| owner.user == user) {
            return None;
        }
        if revision != 0 {
            return None;
        }
        let record = self.machines.get(&machine)?;
        let user_record = self.users.get(&user)?;
        if user_record.revoked.is_some() || record.unbindings.iter().any(|event| event.user == user) {
            return None;
        }
        let binding = record
            .bindings
            .iter()
            .rev()
            .find(|binding| binding.user == user)?;
        record
            .registrations
            .iter()
            .any(|registration| {
                registration.machine_key == binding.machine_key
                    && registration.sonya_key == binding.sonya_key
                    && registration.enc_key == binding.enc_key
            })
            .then_some(binding.machine_key)
    }

    fn publisher_authorized(&self, user: UserId, machine: MachineId, signer: PublicKey) -> bool {
        let revision = self
            .current_member_authority(user)
            .map_or(0, |authority| authority.proof_revision);
        self.machine_key(user, machine, revision) == Some(signer)
    }

    fn covered(&self, key: ScopedPublicationKey, recipient: UserId, machine: MachineId, revision: u64) -> bool {
        if self.machine_key(recipient, machine, revision).is_none() {
            return false;
        }
        self.share_grants.iter().rev().any(|grant| {
            grant.domain == key.domain
                && grant.grantor == key.origin_owner_user
                && grant.recipient == recipient
                && grant.active
                && (grant.scope == ShareScope::Ticket(key.source_ticket_id)
                    || grant.scope == ShareScope::Project(key.source_project_id))
                && !self.share_grants.iter().any(|later| {
                    later.domain == grant.domain
                        && later.grantor == grant.grantor
                        && later.recipient == grant.recipient
                        && later.scope == grant.scope
                        && later.revision > grant.revision
                })
        })
    }

    /// Resolves a uniquely certified recipient and its current grant.
    pub(super) fn covered_ref(&self, key: ScopedPublicationKey, publisher: MachineId, envelope: &EnvelopeRef) -> bool {
        let Some(recipient) = self.certified_recipient(envelope) else {
            return false;
        };
        if recipient == key.origin_owner_user && envelope.target_machine == publisher {
            return self
                .machine_key(recipient, publisher, envelope.certificate_revision)
                .is_some();
        }
        self.covered(key, recipient, envelope.target_machine, envelope.certificate_revision)
    }

    /// Resolves exactly one current certified recipient and checks the supplied revision.
    pub(super) fn certified_recipient(&self, envelope: &EnvelopeRef) -> Option<UserId> {
        let owner = self.owner.as_ref().map(|owner| owner.user);
        let users = self
            .members
            .keys()
            .copied()
            .chain(owner.filter(|user| !self.members.contains_key(user)));
        let mut matching = users.filter(|user| {
            let revision = self
                .current_member_authority(*user)
                .map_or(0, |authority| authority.proof_revision);
            self.machine_key(*user, envelope.target_machine, revision)
                .is_some()
        });
        let recipient = matching.next()?;
        if matching.next().is_some() {
            return None;
        }
        self.machine_key(recipient, envelope.target_machine, envelope.certificate_revision)
            .map(|_| recipient)
    }

    /// Computes the digest of the ordered, JSON-encoded publication descriptors.
    pub(super) fn records_digest(records: &[PublishedRecordRef]) -> Option<RecordHash> {
        serde_json::to_vec(records)
            .ok()
            .map(|bytes| RecordHash(Sha256::digest(bytes).into()))
    }

    /// Verifies the source-signed evidence without making a trust claim about its signer.
    pub(super) fn valid_attestation(record: &PublishedRecordRef) -> bool {
        match &record.attestation {
            RecordAttestation::Unattested => true,
            RecordAttestation::Reported { report, source_proof } => {
                let body = &report.body;
                let certificate = &source_proof.body;
                body.parquet_root == record.root
                    && body.flow_id == record.source_flow_id
                    && body.execution_id == record.source_execution_id
                    && body.user == certificate.user
                    && body.reporting_machine == certificate.machine
                    && report.signer == certificate.machine_key
                    && verify_body(body.domain, source_proof).is_ok()
                    && verify_body(body.domain, report).is_ok()
            }
        }
    }

    pub(super) fn apply_sharing(&mut self, tx: &CoordinationTransaction, height: Height) -> Option<ApplyOutcome> {
        let result = match tx {
            CoordinationTransaction::ChangeRegistered(signed) => {
                let body = &signed.body;
                if !machine_belongs_to(self, body.owner, body.publisher, signed.signer) {
                    Err(RejectionReason::UnauthorizedSigner)
                } else if let Some(existing) = self.changes.get(&(body.domain, body.change_id)) {
                    if existing.change == *body {
                        Ok(())
                    } else {
                        Err(RejectionReason::ConflictingAction)
                    }
                } else if body
                    .envelopes
                    .iter()
                    .any(|envelope| self.certified_recipient(envelope).is_none())
                {
                    Err(RejectionReason::InvalidPayload)
                } else {
                    self.changes.insert(
                        (body.domain, body.change_id),
                        ChangeRecord {
                            change: body.clone(),
                            height,
                        },
                    );
                    Ok(())
                }
            }
            CoordinationTransaction::ShareGrantChanged(signed) => {
                let body = &signed.body;
                if !self.member_root(body.grantor, signed.signer) {
                    Err(RejectionReason::UnauthorizedSigner)
                } else if !self.member_exists(body.recipient) {
                    Err(RejectionReason::InvalidPayload)
                } else {
                    let previous = self
                        .share_grants
                        .iter()
                        .filter(|grant| {
                            grant.domain == body.domain
                                && grant.grantor == body.grantor
                                && grant.recipient == body.recipient
                                && grant.scope == body.scope
                        })
                        .max_by_key(|grant| grant.revision);
                    if let Some(existing) = self.share_grants.iter().find(|grant| {
                        grant.domain == body.domain
                            && grant.grantor == body.grantor
                            && grant.recipient == body.recipient
                            && grant.scope == body.scope
                            && grant.revision == body.revision
                    }) {
                        if existing == body {
                            Ok(())
                        } else {
                            Err(RejectionReason::ConflictingAction)
                        }
                    } else if body.previous_revision != previous.map_or(0, |grant| grant.revision)
                        || body.previous_revision.checked_add(1) != Some(body.revision)
                    {
                        Err(RejectionReason::StaleRevision)
                    } else {
                        self.share_grants.push(body.clone());
                        Ok(())
                    }
                }
            }
            CoordinationTransaction::StoryPublished(signed) => {
                let body = &signed.body;
                if !self.publisher_authorized(body.key.origin_owner_user, body.publisher, signed.signer) {
                    Err(RejectionReason::UnauthorizedSigner)
                } else if let Some(existing) = self
                    .publications
                    .iter()
                    .find(|record| record.publication.key == body.key)
                {
                    if existing.publication == *body {
                        Ok(())
                    } else {
                        Err(RejectionReason::ConflictingAction)
                    }
                } else if Self::records_digest(&body.records) != Some(body.digest)
                    || body.records.iter().any(|record| {
                        !Self::valid_attestation(record)
                            || record
                                .envelopes
                                .iter()
                                .any(|envelope| !self.covered_ref(body.key, body.publisher, envelope))
                    })
                {
                    Err(RejectionReason::InvalidPayload)
                } else {
                    self.publications.push(PublicationRecord {
                        publication: body.clone(),
                        height,
                    });
                    Ok(())
                }
            }
            CoordinationTransaction::EnvelopeAddition(signed) => {
                let body = &signed.body;
                if !self.publisher_authorized(body.key.origin_owner_user, body.publisher, signed.signer) {
                    Err(RejectionReason::UnauthorizedSigner)
                } else if !self.publications.iter().any(|record| {
                    record.publication.key == body.key
                        && record
                            .publication
                            .records
                            .iter()
                            .any(|item| item.root == body.envelope.record_root)
                }) || !self.covered(
                    body.key,
                    body.envelope.recipient,
                    body.envelope.target_machine,
                    body.envelope.certificate_revision,
                ) {
                    Err(RejectionReason::InvalidPayload)
                } else if let Some(existing) = self.envelope_additions.iter().find(|entry| {
                    entry.key == body.key
                        && entry.envelope.record_root == body.envelope.record_root
                        && entry.envelope.target_machine == body.envelope.target_machine
                }) {
                    if existing == body {
                        Ok(())
                    } else {
                        Err(RejectionReason::ConflictingAction)
                    }
                } else if self.publications.iter().any(|record| {
                    record.publication.key == body.key
                        && record.publication.records.iter().any(|item| {
                            item.root == body.envelope.record_root
                                && item
                                    .envelopes
                                    .iter()
                                    .any(|entry| entry.target_machine == body.envelope.target_machine)
                        })
                }) {
                    Err(RejectionReason::ConflictingAction)
                } else {
                    self.envelope_additions.push(body.clone());
                    Ok(())
                }
            }
            CoordinationTransaction::VerificationReport(signed) => {
                let body = &signed.body;
                if self.kind != Some(ChainKind::Personal)
                    || !self
                        .owner
                        .as_ref()
                        .is_some_and(|owner| owner.user == body.user)
                    || !self.publisher_authorized(body.user, body.reporting_machine, signed.signer)
                {
                    Err(RejectionReason::UnauthorizedSigner)
                } else if let Some(existing) = self
                    .verification_reports
                    .iter()
                    .find(|report| report.execution_id == body.execution_id && report.revision == body.revision)
                {
                    if existing == body {
                        Ok(())
                    } else {
                        Err(RejectionReason::ConflictingAction)
                    }
                } else if self
                    .verification_reports
                    .iter()
                    .filter(|report| report.execution_id == body.execution_id)
                    .map(|report| report.revision)
                    .max()
                    .unwrap_or(0)
                    .checked_add(1)
                    != Some(body.revision)
                {
                    Err(RejectionReason::StaleRevision)
                } else {
                    self.verification_reports.push(body.clone());
                    Ok(())
                }
            }
            _ => return None,
        };
        Some(match result {
            Ok(()) => ApplyOutcome::Applied,
            Err(reason) => ApplyOutcome::Rejected(reason),
        })
    }
}
