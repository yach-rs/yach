//! Committed business projection and its historical recovery representation.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use aves::coordination::{
    ChainKind, CoordinationError, CoordinationEventId, DomainId, Height, InvitationId, MachineId, NeutralBookkeeping,
    PublicKey, RejectionReason, UserId, ValidatorInputs, validate_validator_roster,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::records_execution::{ChangeRecord, ExecutionRecord, Regenesis, SchemaActivated};
use super::records_identity::{OwnerRegistration, UserRecord};
use super::records_machine::MachineRecord;
use super::records_membership::{
    ChainPolicyRecord, InvitationRecord, MemberAuthority, MemberMachineCertUpdate, MemberPowerRecord, MemberRecord,
    MemberValidatorSplitRecord, OwnerAction,
};
use super::records_sharing::{
    EnvelopeAddition, PublicationRecord, ShareGrantChanged, SharingNotice, SharingNoticeKey, VerificationReport,
};

#[derive(Clone)]
pub(super) struct ChainOwner {
    pub(super) user: UserId,
    pub(super) root: PublicKey,
}

/// The business state committed by the coordination application.
#[derive(Clone, Default)]
pub struct CommittedProjection {
    pub(super) initial_roster: Vec<(PublicKey, u64)>,
    pub(super) sharing_notices: BTreeMap<SharingNoticeKey, Vec<SharingNotice>>,
    pub(super) sharing_notice_signers: BTreeMap<SharingNoticeKey, Vec<Option<PublicKey>>>,
    pub(super) share_grants: Vec<ShareGrantChanged>,
    pub(super) publications: Vec<PublicationRecord>,
    pub(super) changes: BTreeMap<(DomainId, [u8; 16]), ChangeRecord>,
    pub(super) envelope_additions: Vec<EnvelopeAddition>,
    pub(super) verification_reports: Vec<VerificationReport>,
    pub(super) owner: Option<ChainOwner>,
    pub(super) kind: Option<ChainKind>,
    pub(super) owner_registration: Option<OwnerRegistration>,
    pub(super) owner_actions: Vec<OwnerAction>,
    pub(super) invitations: BTreeMap<InvitationId, InvitationRecord>,
    pub(super) members: BTreeMap<UserId, MemberRecord>,
    pub(super) member_power: BTreeMap<UserId, MemberPowerRecord>,
    pub(super) member_splits: BTreeMap<UserId, MemberValidatorSplitRecord>,
    pub(super) member_machine_certs: BTreeMap<(UserId, MachineId), MemberMachineCertUpdate>,
    pub(super) member_authorities: BTreeMap<UserId, MemberAuthority>,
    pub(super) policy: Option<ChainPolicyRecord>,
    pub(super) users: BTreeMap<UserId, UserRecord>,
    pub(super) machines: BTreeMap<MachineId, MachineRecord>,
    pub(super) executions: BTreeMap<[u8; 16], ExecutionRecord>,
    pub(super) schemas: Vec<SchemaActivated>,
    pub(super) regenesis: Option<Regenesis>,
}

#[derive(Serialize, Deserialize)]
struct CommittedRecovery {
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    application: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    changes: Vec<((DomainId, [u8; 16]), ChangeRecord)>,
    #[serde(default)]
    roster_history: Vec<(u64, Vec<(PublicKey, u64)>)>,
    #[serde(default)]
    roster_owners: Vec<(u64, Vec<(PublicKey, UserId)>)>,
    #[serde(default)]
    sharing_notices: Vec<(SharingNoticeKey, Vec<SharingNotice>)>,
    #[serde(default)]
    sharing_notice_signers: Vec<(SharingNoticeKey, Vec<Option<PublicKey>>)>,
    #[serde(default)]
    share_grants: Vec<ShareGrantChanged>,
    #[serde(default)]
    publications: Vec<PublicationRecord>,
    #[serde(default)]
    envelope_additions: Vec<EnvelopeAddition>,
    #[serde(default)]
    verification_reports: Vec<VerificationReport>,
    #[serde(default)]
    owner_actions: Vec<OwnerAction>,
    #[serde(default)]
    owner_registration: Option<OwnerRegistration>,
    #[serde(default)]
    invitations: Vec<(InvitationId, InvitationRecord)>,
    #[serde(default)]
    members: Vec<(UserId, MemberRecord)>,
    #[serde(default)]
    member_power: Vec<(UserId, MemberPowerRecord)>,
    #[serde(default)]
    member_splits: Vec<(UserId, MemberValidatorSplitRecord)>,
    #[serde(default)]
    member_machine_certs: Vec<((UserId, MachineId), MemberMachineCertUpdate)>,
    #[serde(default)]
    member_authorities: Vec<(UserId, MemberAuthority)>,
    #[serde(default)]
    policy: Option<ChainPolicyRecord>,
    users: Vec<(UserId, UserRecord)>,
    machines: Vec<(MachineId, MachineRecord)>,
    executions: Vec<([u8; 16], ExecutionRecord)>,
    schemas: Vec<SchemaActivated>,
    regenesis: Option<Regenesis>,
    height: Height,
    applied_events: Vec<CoordinationEventId>,
    #[serde(default)]
    rejected_events: Vec<(CoordinationEventId, RejectionReason)>,
    #[serde(default)]
    event_heights: Vec<(CoordinationEventId, Height)>,
}

impl CommittedProjection {
    pub(super) fn to_json(&self, extension: &Value, book: &NeutralBookkeeping) -> Result<String, CoordinationError> {
        let value = CommittedRecovery {
            application: extension.clone(),
            changes: self.changes.iter().map(|(k, v)| (*k, v.clone())).collect(),
            roster_history: book
                .roster_history
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            roster_owners: book
                .roster_owners
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            sharing_notices: self
                .sharing_notices
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            sharing_notice_signers: self
                .sharing_notice_signers
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            share_grants: self.share_grants.clone(),
            publications: self.publications.clone(),
            envelope_additions: self.envelope_additions.clone(),
            verification_reports: self.verification_reports.clone(),
            owner_actions: self.owner_actions.clone(),
            owner_registration: self.owner_registration.clone(),
            invitations: self
                .invitations
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            members: self.members.iter().map(|(k, v)| (*k, v.clone())).collect(),
            member_power: self
                .member_power
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            member_splits: self
                .member_splits
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            member_machine_certs: self
                .member_machine_certs
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            member_authorities: self
                .member_authorities
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            policy: self.policy.clone(),
            users: self.users.iter().map(|(k, v)| (*k, v.clone())).collect(),
            machines: self.machines.iter().map(|(k, v)| (*k, v.clone())).collect(),
            executions: self
                .executions
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            schemas: self.schemas.clone(),
            regenesis: self.regenesis.clone(),
            height: book.height,
            applied_events: book.applied_events.iter().copied().collect(),
            rejected_events: book.rejected_events.iter().map(|(k, v)| (*k, *v)).collect(),
            event_heights: book.event_heights.iter().map(|(k, v)| (*k, *v)).collect(),
        };
        serde_json::to_string(&value).map_err(|_| CoordinationError::Encoding)
    }

    pub(super) fn from_json(json: &str) -> Result<(Self, NeutralBookkeeping, Value), CoordinationError> {
        let value: CommittedRecovery = serde_json::from_str(json).map_err(|_| CoordinationError::Encoding)?;
        for schema in &value.schemas {
            serde_json::from_str::<Value>(&schema.schema).map_err(|_| CoordinationError::InvalidJson)?;
        }
        if let Some(regenesis) = &value.regenesis {
            validate_validator_roster(&regenesis.validators.0)?;
        }
        let users = unique_map(value.users)?;
        let machines = unique_map(value.machines)?;
        let executions = unique_map(value.executions)?;
        let applied_events: HashSet<_> = value.applied_events.iter().copied().collect();
        if applied_events.len() != value.applied_events.len() {
            return Err(CoordinationError::Encoding);
        }
        let rejected_events = unique_map(value.rejected_events)?;
        let event_heights = unique_map(value.event_heights)?;
        if rejected_events.keys().any(|id| applied_events.contains(id)) {
            return Err(CoordinationError::Encoding);
        }
        let bookkeeping = NeutralBookkeeping {
            roster_history: unique_map(value.roster_history)?,
            roster_owners: unique_map(value.roster_owners)?,
            height: value.height,
            applied_events,
            rejected_events,
            event_heights,
        };
        let projection = Self {
            initial_roster: Vec::new(),
            sharing_notices: unique_map(value.sharing_notices)?,
            sharing_notice_signers: unique_map(value.sharing_notice_signers)?,
            share_grants: value.share_grants,
            publications: value.publications,
            changes: unique_map(value.changes)?,
            envelope_additions: value.envelope_additions,
            verification_reports: value.verification_reports,
            owner: None,
            kind: None,
            owner_registration: value.owner_registration,
            owner_actions: value.owner_actions,
            invitations: unique_map(value.invitations)?,
            members: unique_map(value.members)?,
            member_power: unique_map(value.member_power)?,
            member_splits: unique_map(value.member_splits)?,
            member_machine_certs: unique_map(value.member_machine_certs)?,
            member_authorities: unique_map(value.member_authorities)?,
            policy: value.policy,
            users,
            machines,
            executions,
            schemas: value.schemas,
            regenesis: value.regenesis,
        };
        Ok((projection, bookkeeping, value.application))
    }

    pub(super) fn derive_validator_inputs(&self) -> Result<ValidatorInputs, CoordinationError> {
        let mut fractions = Vec::new();
        let mut initial_roster = Vec::new();
        let owner_has_power = self.owner.as_ref().is_some_and(|owner| {
            self.member_power
                .get(&owner.user)
                .is_some_and(|power| power.revision > 0)
        });
        if !owner_has_power {
            let mut initial = self.initial_roster.clone();
            initial.sort_by_key(|(key, _)| *key);
            for (key, weight) in initial {
                let revoked = self.owner.as_ref().is_some_and(|owner| {
                    self.users
                        .get(&owner.user)
                        .is_some_and(|user| user.revoked.is_some())
                        || self.machines.values().any(|machine| {
                            machine
                                .bindings
                                .iter()
                                .any(|binding| binding.user == owner.user && binding.machine_key == key)
                                && machine
                                    .unbindings
                                    .iter()
                                    .any(|unbinding| unbinding.user == owner.user)
                        })
                        || self
                            .member_authorities
                            .get(&owner.user)
                            .is_some_and(|authority| {
                                !authority
                                    .certified_machines
                                    .iter()
                                    .any(|machine| machine.machine_key == key)
                            })
                });
                if !revoked {
                    initial_roster.push((key, weight));
                }
            }
        }
        for (member, power) in &self.member_power {
            if power.total == 0 {
                continue;
            }
            let Some(authority) = self.current_member_authority(*member) else {
                continue;
            };
            let Some(split) = self.member_splits.get(member) else {
                continue;
            };
            let mut parts = split.splits.clone();
            parts.sort_by_key(|part| part.machine);
            let mut seen = BTreeSet::new();
            let mut eligible = Vec::new();
            for part in parts {
                if part.parts == 0 || !seen.insert(part.machine) {
                    return Err(CoordinationError::InvalidValidatorSet);
                }
                if let Some(machine) = authority
                    .certified_machines
                    .iter()
                    .find(|machine| machine.machine == part.machine)
                {
                    eligible.push((machine.machine_key, part.parts));
                }
            }
            let denominator = eligible.iter().try_fold(0_u128, |sum, (_, part)| {
                sum.checked_add(u128::from(*part))
                    .ok_or(CoordinationError::InvalidValidatorSet)
            })?;
            for (key, part) in eligible {
                let numerator = u128::from(power.total)
                    .checked_mul(u128::from(part))
                    .ok_or(CoordinationError::InvalidValidatorSet)?;
                fractions.push((key, numerator, denominator));
            }
        }
        let mut owners = Vec::new();
        for key in initial_roster
            .iter()
            .map(|(key, _)| *key)
            .chain(fractions.iter().map(|(key, _, _)| *key))
        {
            let owner = self
                .owner
                .as_ref()
                .filter(|_| {
                    !owner_has_power
                        && self
                            .initial_roster
                            .iter()
                            .any(|(initial, _)| *initial == key)
                })
                .map(|owner| owner.user)
                .or_else(|| {
                    self.member_power
                        .iter()
                        .filter(|(_, power)| power.total > 0)
                        .find_map(|(member, _)| {
                            self.current_member_authority(*member)
                                .filter(|authority| {
                                    authority.certified_machines.iter().any(|machine| {
                                        machine.machine_key == key
                                            && self.member_splits.get(member).is_some_and(|split| {
                                                split
                                                    .splits
                                                    .iter()
                                                    .any(|part| part.machine == machine.machine)
                                            })
                                    })
                                })
                                .map(|_| *member)
                        })
                })
                .ok_or(CoordinationError::InvalidValidatorSet)?;
            owners.push((key, owner));
        }
        Ok(ValidatorInputs {
            fractions,
            initial_roster,
            owners,
            successor: self
                .regenesis
                .as_ref()
                .map(|regenesis| regenesis.validators.0.clone()),
        })
    }
}

pub(super) fn unique_map<K: Ord, V>(entries: Vec<(K, V)>) -> Result<BTreeMap<K, V>, CoordinationError> {
    let len = entries.len();
    let map: BTreeMap<_, _> = entries.into_iter().collect();
    if map.len() != len {
        return Err(CoordinationError::Encoding);
    }
    Ok(map)
}
