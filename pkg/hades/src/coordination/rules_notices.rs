//! Deterministic personal-chain sharing notice application.

use aves::coordination::{
    ChainKind, GenesisFingerprint, PayloadOutcome as ApplyOutcome, PublicKey, RejectionReason, SignedBody, UserId,
};
use sha2::{Digest, Sha256};

use super::projection::CommittedProjection;
use super::records_sharing::{SharingDecision, SharingNotice, SharingNoticeState};
use super::transaction::verify_body;

impl CommittedProjection {
    /// Applies an addressed receipt after the outer signature has been verified.
    pub(super) fn apply_sharing_notice(&mut self, signed: &SignedBody<SharingNotice>) -> ApplyOutcome {
        match self.apply(signed) {
            Ok(()) => ApplyOutcome::Applied,
            Err(reason) => ApplyOutcome::Rejected(reason),
        }
    }

    fn certified(&self, user: UserId, signer: PublicKey) -> bool {
        if self.kind != Some(ChainKind::Personal)
            || !self.owner.as_ref().is_some_and(|owner| owner.user == user)
            || !self
                .users
                .get(&user)
                .is_some_and(|record| record.revoked.is_none())
        {
            return false;
        }
        self.machines.values().any(|machine| {
            !machine
                .unbindings
                .iter()
                .any(|unbinding| unbinding.user == user)
                && machine.bindings.iter().any(|binding| {
                    binding.user == user
                        && binding.machine == machine.machine
                        && binding.machine_key == signer
                        && machine.registrations.iter().any(|registration| {
                            registration.machine == machine.machine
                                && registration.machine_key == binding.machine_key
                                && registration.sonya_key == binding.sonya_key
                                && registration.enc_key == binding.enc_key
                        })
                })
        })
    }

    fn valid_evidence(notice: &SharingNotice) -> bool {
        let key = notice.key;
        let bootstrap = &notice.bootstrap;
        let genesis = &bootstrap.descriptor;
        let invitation = &notice.invitation;
        let fingerprint = serde_json::to_value(genesis)
            .and_then(|value| serde_json::to_vec(&value))
            .ok()
            .map(|bytes| GenesisFingerprint(Sha256::digest(bytes).into()));
        if notice.domain == key.collective_domain
            || genesis.body.domain != key.collective_domain
            || genesis.body.kind != ChainKind::Collective
            || genesis.body.owner_user != bootstrap.owner
            || genesis.body.owner_root != bootstrap.owner_root
            || genesis.signer != bootstrap.owner_root
            || fingerprint != Some(bootstrap.genesis_fingerprint)
            || verify_body(key.collective_domain, genesis).is_err()
            || invitation.signer != bootstrap.owner_root
            || verify_body(key.collective_domain, invitation).is_err()
            || invitation.body.domain != key.collective_domain
            || invitation.body.invitation != key.invitation
            || invitation.body.target_user != key.target_user
            || invitation.body.proof.source_domain != notice.domain
            || invitation.body.proof.certificate.body.user != key.target_user
            || invitation.body.proof.certificate.signer != invitation.body.target_root
            || verify_body(notice.domain, &invitation.body.proof.certificate).is_err()
        {
            return false;
        }
        match (&notice.state, &notice.decision) {
            (SharingNoticeState::Invited, None) => notice.response.is_none(),
            (SharingNoticeState::Responded(response), None) => notice.response == Some(*response),
            (SharingNoticeState::Decided(result), Some(decision)) => {
                decision.signer == bootstrap.owner_root
                    && verify_body(key.collective_domain, decision).is_ok()
                    && decision.body.domain == key.collective_domain
                    && decision.body.invitation == key.invitation
                    && decision.body.member == key.target_user
                    && decision.body.root == invitation.body.target_root
                    && decision.body.proof == invitation.body.proof
                    && decision.body.approved == (*result == SharingDecision::Approved)
            }
            _ => false,
        }
    }

    fn apply(&mut self, signed: &SignedBody<SharingNotice>) -> Result<(), RejectionReason> {
        let notice = &signed.body;
        if !self.certified(notice.key.target_user, signed.signer) {
            return Err(RejectionReason::UnauthorizedSigner);
        }
        let history = self.sharing_notices.get(&notice.key);
        if let Some(previous) = history
            .into_iter()
            .flatten()
            .find(|previous| previous.revision == notice.revision)
        {
            return if previous == notice {
                Ok(())
            } else {
                Err(RejectionReason::ConflictingAction)
            };
        }
        if !Self::valid_evidence(notice) {
            return Err(RejectionReason::InvalidPayload);
        }
        let previous = history.and_then(|records| records.last());
        if previous.map_or(0, |record| record.revision).checked_add(1) != Some(notice.revision) {
            return Err(RejectionReason::StaleRevision);
        }
        if let Some(previous) = previous {
            if previous.invitation != notice.invitation
                || previous.bootstrap != notice.bootstrap
                || matches!(previous.state, SharingNoticeState::Decided(_))
                || matches!(
                    (previous.state, notice.state),
                    (SharingNoticeState::Responded(_), SharingNoticeState::Invited)
                )
                || (matches!(notice.state, SharingNoticeState::Decided(_)) && previous.response != notice.response)
            {
                return Err(RejectionReason::InvalidPayload);
            }
        } else if notice.state != SharingNoticeState::Invited {
            return Err(RejectionReason::InvalidPayload);
        }
        let history_len = self.sharing_notices.get(&notice.key).map_or(0, Vec::len);
        let signers = self.sharing_notice_signers.entry(notice.key).or_default();
        signers.truncate(history_len);
        signers.resize(history_len, None);
        signers.push(Some(signed.signer));
        self.sharing_notices
            .entry(notice.key)
            .or_default()
            .push(notice.clone());
        Ok(())
    }
}
