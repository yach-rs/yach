//! Typed reads of the committed coordination projection.

use aves::coordination::{CoordinationError, CoordinationExecutionId, DomainId, Height, MachineId, UserId};

use super::projection::CommittedProjection;
use super::{
    ChainPolicyRecord, ChangeRecord, EnvelopeAddition, ExecutionRecord, InvitationRecord, MachineRecord,
    MemberAuthority, MemberPowerRecord, MemberRecord, MemberValidatorSplitRecord, PublicationRecord, Regenesis,
    SchemaActivated, ScopedPublicationKey, ShareGrantChanged, ShareScope, SharingNoticeKey, SharingNoticeRecord,
    UserRecord, VerificationReport,
};

impl CommittedProjection {
    pub(super) fn get_user(&self, user: UserId) -> Result<Option<UserRecord>, CoordinationError> {
        Ok(self.users.get(&user).cloned())
    }

    pub(super) fn get_machine(&self, machine: MachineId) -> Result<Option<MachineRecord>, CoordinationError> {
        Ok(self.machines.get(&machine).cloned())
    }

    pub(super) fn list_machines(&self) -> Result<Vec<MachineRecord>, CoordinationError> {
        Ok(self.machines.values().cloned().collect())
    }

    pub(super) fn get_execution(
        &self,
        execution: CoordinationExecutionId,
    ) -> Result<Option<ExecutionRecord>, CoordinationError> {
        Ok(self.executions.get(execution.0.0.as_bytes()).cloned())
    }

    pub(super) fn list_executions(&self) -> Result<Vec<ExecutionRecord>, CoordinationError> {
        Ok(self.executions.values().cloned().collect())
    }

    pub(super) fn get_schema(&self, at: Height) -> Result<Option<SchemaActivated>, CoordinationError> {
        Ok(self
            .schemas
            .iter()
            .filter(|schema| schema.active_from <= at)
            .max_by_key(|schema| schema.active_from)
            .cloned())
    }

    pub(super) fn get_schema_history(&self) -> Result<Vec<SchemaActivated>, CoordinationError> {
        Ok(self.schemas.clone())
    }

    pub(super) fn get_regenesis(&self) -> Result<Option<Regenesis>, CoordinationError> {
        Ok(self.regenesis.clone())
    }

    pub(super) fn list_changes(&self) -> Vec<ChangeRecord> {
        self.changes.values().cloned().collect()
    }

    pub(super) fn get_change(&self, domain: DomainId, change_id: [u8; 16]) -> Option<ChangeRecord> {
        self.changes.get(&(domain, change_id)).cloned()
    }

    pub(super) fn list_share_grants(
        &self,
        scope: Option<ShareScope>,
        recipient: Option<UserId>,
    ) -> Vec<ShareGrantChanged> {
        let grants = &self.share_grants;
        grants
            .iter()
            .filter(|grant| {
                scope.is_none_or(|scope| grant.scope == scope)
                    && recipient.is_none_or(|recipient| grant.recipient == recipient)
                    && !grants.iter().any(|later| {
                        later.domain == grant.domain
                            && later.grantor == grant.grantor
                            && later.recipient == grant.recipient
                            && later.scope == grant.scope
                            && later.revision > grant.revision
                    })
            })
            .cloned()
            .collect()
    }

    pub(super) fn list_publications(&self) -> Vec<PublicationRecord> {
        self.publications.clone()
    }

    pub(super) fn get_publication(&self, key: ScopedPublicationKey) -> Option<PublicationRecord> {
        self.publications
            .iter()
            .find(|record| record.publication.key == key)
            .cloned()
    }

    pub(super) fn list_envelope_additions(&self, key: ScopedPublicationKey) -> Vec<EnvelopeAddition> {
        self.envelope_additions
            .iter()
            .filter(|record| record.key == key)
            .cloned()
            .collect()
    }

    pub(super) fn list_verification_reports(&self) -> Vec<VerificationReport> {
        self.verification_reports.clone()
    }

    pub(super) fn list_sharing_notices(&self, target_user: UserId) -> Vec<SharingNoticeRecord> {
        self.sharing_notices
            .iter()
            .filter(|(key, _)| key.target_user == target_user)
            .filter_map(|(key, history)| {
                let notice = history.last()?.clone();
                let signer = self
                    .sharing_notice_signers
                    .get(key)
                    .and_then(|signers| signers.get(history.len().saturating_sub(1)))
                    .cloned()
                    .flatten();
                Some(SharingNoticeRecord { notice, signer })
            })
            .collect()
    }

    pub(super) fn get_sharing_notice(&self, key: SharingNoticeKey) -> Option<SharingNoticeRecord> {
        self.sharing_notices.get(&key).and_then(|history| {
            let notice = history.last()?.clone();
            let signer = self
                .sharing_notice_signers
                .get(&key)
                .and_then(|signers| signers.get(history.len().saturating_sub(1)))
                .cloned()
                .flatten();
            Some(SharingNoticeRecord { notice, signer })
        })
    }

    pub(super) fn get_member_authority(&self, member: UserId) -> Option<MemberAuthority> {
        self.current_member_authority(member)
    }

    pub(super) fn list_members(&self) -> Vec<MemberRecord> {
        self.members.values().cloned().collect()
    }

    pub(super) fn list_invitations_for_user(&self, target_user: UserId) -> Vec<InvitationRecord> {
        self.invitations
            .values()
            .filter(|record| record.invitation.target_user == target_user)
            .cloned()
            .collect()
    }

    pub(super) fn get_member_power(
        &self,
        member: UserId,
    ) -> (Option<MemberPowerRecord>, Option<MemberValidatorSplitRecord>) {
        (
            self.member_power.get(&member).cloned(),
            self.member_splits.get(&member).cloned(),
        )
    }

    pub(super) fn get_chain_policy(&self) -> Option<ChainPolicyRecord> {
        self.policy.clone()
    }
}
