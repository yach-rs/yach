//! Grant and membership selection shared by project publication paths.

use std::collections::{BTreeMap, BTreeSet};

use crate::coordination::{MemberAuthority, MemberRecord, MemberStatus, ShareGrantChanged, ShareScope};
use aves::auth::MachineIssuerId;
use aves::coordination::{DomainId, MachineId, UserId};

use super::types::ProjectError;

/// A certified recipient machine and the authority revision covering it.
pub(crate) struct CoveredMachine {
    pub(crate) machine: MachineId,
    pub(crate) revision: u64,
    pub(crate) issuer: MachineIssuerId,
}

/// Resolve all active grant recipients against their current machine authority.
pub(crate) fn covered_machines(
    domain: DomainId,
    owner: UserId,
    scopes: &[ShareScope],
    grants: &[ShareGrantChanged],
    members: &[MemberRecord],
    authorities: &BTreeMap<UserId, MemberAuthority>,
) -> Result<Vec<CoveredMachine>, ProjectError> {
    let mut machines = BTreeMap::new();
    for user in covered_users(domain, owner, scopes, grants, members) {
        let authority = authorities
            .get(&user)
            .ok_or(ProjectError::SharedRecordPending)?;
        for certificate in &authority.certified_machines {
            let issuer = iroh::PublicKey::from_bytes(&certificate.machine_key.0)
                .map(MachineIssuerId::from)
                .map_err(|_| ProjectError::SharingMalformedRecord)?;
            let machine = CoveredMachine {
                machine: certificate.machine,
                revision: authority.proof_revision,
                issuer,
            };
            if let Some(previous) = machines.insert(certificate.machine, machine) {
                let previous: CoveredMachine = previous;
                if previous.revision != authority.proof_revision
                    || previous.issuer != machines[&certificate.machine].issuer
                {
                    return Err(ProjectError::SharingMalformedRecord);
                }
            }
        }
    }
    Ok(machines.into_values().collect())
}

/// Select active recipients from the latest grant for each explicit scope.
pub(crate) fn covered_users(
    domain: DomainId,
    owner: UserId,
    scopes: &[ShareScope],
    grants: &[ShareGrantChanged],
    members: &[MemberRecord],
) -> BTreeSet<UserId> {
    let mut latest = BTreeMap::<(UserId, ShareScope), &ShareGrantChanged>::new();
    for grant in grants
        .iter()
        .filter(|grant| grant.domain == domain && grant.grantor == owner && scopes.contains(&grant.scope))
    {
        let key = (grant.recipient, grant.scope);
        if latest
            .get(&key)
            .is_none_or(|previous| grant.revision > previous.revision)
        {
            latest.insert(key, grant);
        }
    }
    let active: BTreeSet<_> = members
        .iter()
        .filter(|member| member.status == MemberStatus::Active)
        .map(|member| member.member)
        .collect();
    latest
        .into_iter()
        .filter_map(|((user, _), grant)| (grant.active && user != owner && active.contains(&user)).then_some(user))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::coordination::{
        MachineBound, MemberAuthority, MemberIdentityProof, MemberRecord, MemberStatus, ShareGrantChanged, ShareScope,
    };
    use aves::coordination::{DomainId, EncKey, MachineId, PublicKey, SignedBody, UserId};
    use std::collections::BTreeMap;

    use super::covered_machines;

    #[test]
    fn only_active_scoped_grants_produce_envelope_targets() {
        let domain = DomainId([1; 32]);
        let owner = UserId([2; 32]);
        let allowed = UserId([3; 32]);
        let revoked = UserId([4; 32]);
        let scope = ShareScope::Ticket([5; 16]);
        let make = |user: UserId, seed: u8| {
            let key = *iroh::SecretKey::from_bytes(&[seed; 32]).public().as_bytes();
            let cert = MachineBound {
                user,
                machine: MachineId(key),
                machine_key: PublicKey(key),
                sonya_key: PublicKey([6; 32]),
                enc_key: EncKey([7; 32]),
                enc_epoch: 1,
            };
            let member = MemberRecord {
                member: user,
                status: MemberStatus::Active,
                revision: 1,
                root: PublicKey([8; 32]),
                proof: MemberIdentityProof {
                    source_domain: domain,
                    certificate: SignedBody {
                        body: cert.clone(),
                        signer: PublicKey([8; 32]),
                        sig: [0; 64],
                    },
                },
            };
            let authority = MemberAuthority {
                root: PublicKey([8; 32]),
                certified_machines: vec![cert],
                proof_revision: 3,
                history: vec![],
            };
            (member, authority)
        };
        let (allowed_member, allowed_authority) = make(allowed, 11);
        let (revoked_member, revoked_authority) = make(revoked, 12);
        let grant = |recipient, active| ShareGrantChanged {
            domain,
            grantor: owner,
            recipient,
            scope,
            revision: 1,
            previous_revision: 0,
            active,
        };
        let expected = allowed_authority.certified_machines[0].machine;
        let result = covered_machines(
            domain,
            owner,
            &[scope],
            &[grant(allowed, true), grant(revoked, false)],
            &[allowed_member, revoked_member],
            &BTreeMap::from([(allowed, allowed_authority), (revoked, revoked_authority)]),
        )
        .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].machine, expected);
        assert_eq!(result[0].revision, 3);
    }
}
