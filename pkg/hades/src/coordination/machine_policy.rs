//! Authorization and assembly of machine-signed coordination records.

use aves::coordination::{
    ChainKind, CoordinationError, CoordinationEventId, DomainId, MachineId, MachineSigningPlan, PayloadOutcome,
    PublicKey, RegisteredTransaction, SignedBody, UserId,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use specta::Type;

use super::projection::CommittedProjection;
use super::records_execution::{ChangeRegistered, ExecutionCancelled, ExecutionCreated, ExecutionLanded};
use super::records_machine::MachineRegistered;
use super::records_membership::{
    Acceptance, Invitation, MemberAuthorityUpdated, MemberMachineSelfRegistration, MemberValidatorSplitChanged,
    OwnerAction,
};
use super::records_sharing::{
    EnvelopeAddition, PublicationEnvelopeRef, ScopedPublicationKey, ShareScope, SharingNotice, StoryPublished,
    VerificationReport,
};
use super::transaction::{CoordinationTransaction, verify_body};

/// Closed set of records authorized for local machine-key signing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub enum SignableMachineRecord {
    ChangeRegistered(ChangeRegistered),
    ExecutionCreated(ExecutionCreated),
    ExecutionLanded(ExecutionLanded),
    ExecutionCancelled(ExecutionCancelled),
    Acceptance {
        body: Acceptance,
        invitation: Box<SignedBody<Invitation>>,
    },
    MachineRegistered(MachineRegistered),
    MachineSelfRegistration(MemberMachineSelfRegistration),
    StoryPublished(StoryPublished),
    EnvelopeAddition(EnvelopeAddition),
    VerificationReport(VerificationReport),
    MemberValidatorSplitChanged(MemberValidatorSplitChanged),
    SharingNotice(Box<SharingNotice>),
    MemberAuthorityUpdated(MemberAuthorityUpdated),
}

pub(super) fn authorize(
    projection: &CommittedProjection,
    domain: DomainId,
    record: &SignableMachineRecord,
    signer: PublicKey,
    hosted: bool,
    pending: &[(CoordinationEventId, CoordinationTransaction)],
) -> Result<MachineSigningPlan, CoordinationError> {
    if let SignableMachineRecord::Acceptance { body, invitation } = record {
        ensure_acceptance_invitation(domain, body, invitation, signer)?;
    }
    if hosted {
        ensure_machine_identity(projection, domain, record, signer)?;
        ensure_no_conflict(projection, pending, record)?;
    } else if !matches!(record, SignableMachineRecord::Acceptance { .. }) {
        return Err(CoordinationError::ChainNotHosted { domain });
    }
    fn material<T: RegisteredTransaction + Serialize>(body: &T) -> Result<(String, Vec<u8>), CoordinationError> {
        Ok((
            T::PURPOSE.to_owned(),
            serde_json::to_vec(body).map_err(|_| CoordinationError::Encoding)?,
        ))
    }
    let (purpose, body_json) = match record {
        SignableMachineRecord::ChangeRegistered(b) => material(b),
        SignableMachineRecord::ExecutionCreated(b) => material(b),
        SignableMachineRecord::ExecutionLanded(b) => material(b),
        SignableMachineRecord::ExecutionCancelled(b) => material(b),
        SignableMachineRecord::Acceptance { body, .. } => material(body),
        SignableMachineRecord::MachineRegistered(b) => material(b),
        SignableMachineRecord::MachineSelfRegistration(b) => material(b),
        SignableMachineRecord::StoryPublished(b) => material(b),
        SignableMachineRecord::EnvelopeAddition(b) => material(b),
        SignableMachineRecord::VerificationReport(b) => material(b),
        SignableMachineRecord::MemberValidatorSplitChanged(b) => material(b),
        SignableMachineRecord::SharingNotice(b) => material(b.as_ref()),
        SignableMachineRecord::MemberAuthorityUpdated(b) => material(b),
    }?;
    Ok(MachineSigningPlan {
        purpose,
        body_json,
        token: serde_json::to_value(record).map_err(|_| CoordinationError::Encoding)?,
    })
}

pub(super) fn assemble(
    _domain: DomainId,
    plan: &MachineSigningPlan,
    signer: PublicKey,
    signature: [u8; 64],
) -> Result<(Vec<u8>, CoordinationEventId), CoordinationError> {
    let record: SignableMachineRecord =
        serde_json::from_value(plan.token.clone()).map_err(|_| CoordinationError::Encoding)?;
    macro_rules! signed {
        ($body:expr, $variant:ident) => {{
            let signed = SignedBody {
                body: $body,
                signer,
                sig: signature,
            };
            let bytes = serde_json::to_vec(&signed).map_err(|_| CoordinationError::Encoding)?;
            let id = CoordinationTransaction::$variant(signed).event_id()?;
            Ok((bytes, id))
        }};
        ($body:expr, boxed $variant:ident) => {{
            let signed = SignedBody {
                body: $body,
                signer,
                sig: signature,
            };
            let bytes = serde_json::to_vec(&signed).map_err(|_| CoordinationError::Encoding)?;
            let id = CoordinationTransaction::$variant(Box::new(signed)).event_id()?;
            Ok((bytes, id))
        }};
    }
    match record {
        SignableMachineRecord::ChangeRegistered(b) => signed!(b, ChangeRegistered),
        SignableMachineRecord::ExecutionCreated(b) => signed!(b, ExecutionCreated),
        SignableMachineRecord::ExecutionLanded(b) => signed!(b, ExecutionLanded),
        SignableMachineRecord::ExecutionCancelled(b) => signed!(b, ExecutionCancelled),
        SignableMachineRecord::Acceptance { body, .. } => signed!(body, boxed Acceptance),
        SignableMachineRecord::MachineRegistered(b) => signed!(b, MachineRegistered),
        SignableMachineRecord::MachineSelfRegistration(body) => {
            let bytes = serde_json::to_vec(&SignedBody {
                body,
                signer,
                sig: signature,
            })
            .map_err(|_| CoordinationError::Encoding)?;
            let id = CoordinationEventId::from_bytes(Sha256::digest(&bytes).into());
            Ok((bytes, id))
        }
        SignableMachineRecord::StoryPublished(b) => signed!(b, StoryPublished),
        SignableMachineRecord::EnvelopeAddition(b) => signed!(b, EnvelopeAddition),
        SignableMachineRecord::VerificationReport(b) => signed!(b, VerificationReport),
        SignableMachineRecord::MemberValidatorSplitChanged(b) => signed!(b, MemberValidatorSplitChanged),
        SignableMachineRecord::SharingNotice(b) => signed!(*b, boxed SharingNotice),
        SignableMachineRecord::MemberAuthorityUpdated(b) => signed!(b, MemberAuthorityUpdated),
    }
}

fn ensure_acceptance_invitation(
    domain: DomainId,
    body: &Acceptance,
    invitation: &SignedBody<Invitation>,
    key: PublicKey,
) -> Result<(), CoordinationError> {
    if body.domain != domain
        || invitation.body.domain != domain
        || body.invitation != invitation.body.invitation
        || body.revision != invitation.body.revision
        || body.proof != invitation.body.proof
        || body.proof.certificate.body.machine_key != key
    {
        return Err(CoordinationError::SignatureInvalid);
    }
    verify_body(domain, invitation)
}

fn ensure_no_conflict(
    state: &CommittedProjection,
    pending: &[(CoordinationEventId, CoordinationTransaction)],
    record: &SignableMachineRecord,
) -> Result<(), CoordinationError> {
    macro_rules! pending_conflict {
        ($variant:ident, $body:expr, $same:expr) => {
            pending.iter().any(|(_, transaction)| match transaction {
                CoordinationTransaction::$variant(previous) => {
                    ($same)(&previous.body, $body) && &previous.body != $body
                }
                _ => false,
            })
        };
    }
    let conflict = match record {
        SignableMachineRecord::ChangeRegistered(body) => state.changes.get(&(body.domain, body.change_id)).is_some_and(|old| old.change != *body)
            || pending_conflict!(ChangeRegistered, body, |a: &ChangeRegistered, b: &ChangeRegistered| a.domain == b.domain && a.change_id == b.change_id),
        SignableMachineRecord::ExecutionCreated(body) => state.executions.get(body.execution_id.0.0.as_bytes()).is_some_and(|old| old.machine != body.machine || old.flow_id != body.flow_id)
            || pending_conflict!(ExecutionCreated, body, |a: &ExecutionCreated, b: &ExecutionCreated| a.execution_id == b.execution_id),
        SignableMachineRecord::ExecutionLanded(body) => state.executions.get(body.execution_id.0.0.as_bytes()).and_then(|old| old.landed.as_ref()).is_some_and(|old| old != body)
            || pending_conflict!(ExecutionLanded, body, |a: &ExecutionLanded, b: &ExecutionLanded| a.execution_id == b.execution_id),
        SignableMachineRecord::ExecutionCancelled(body) => state.executions.get(body.execution_id.0.0.as_bytes()).and_then(|old| old.cancelled.as_ref()).is_some_and(|old| old != body)
            || pending_conflict!(ExecutionCancelled, body, |a: &ExecutionCancelled, b: &ExecutionCancelled| a.execution_id == b.execution_id),
        SignableMachineRecord::Acceptance { body, .. } => state.invitations.get(&body.invitation).and_then(|old| old.acceptance.as_ref()).is_some_and(|old| old.revision == body.revision && old != body)
            || pending_conflict!(Acceptance, body, |a: &Acceptance, b: &Acceptance| a.invitation == b.invitation && a.revision == b.revision),
        SignableMachineRecord::MachineRegistered(body) => state.machines.get(&body.machine).is_some_and(|old| old.registrations.iter().any(|registration| registration.machine_key != body.machine_key || registration.sonya_key != body.sonya_key || registration.enc_key != body.enc_key))
            || pending.iter().any(|(_, tx)| matches!(tx, CoordinationTransaction::MachineRegistered(old) if old.body.machine == body.machine && old.body != *body)),
        SignableMachineRecord::MachineSelfRegistration(body) => state.member_machine_certs.get(&(body.member, body.machine)).is_some_and(|old| old.revision == body.revision && old.registration.body != *body)
            || state.owner_actions.iter().any(|old| matches!(old, OwnerAction::Certificate(old) if old.member == body.member && old.machine == body.machine && old.revision == body.revision && old.registration.body != *body))
            || pending.iter().any(|(_, tx)| matches!(tx, CoordinationTransaction::MemberMachineCertUpdate(old) if old.body.member == body.member && old.body.machine == body.machine && old.body.revision == body.revision && old.body.registration.body != *body)),
        SignableMachineRecord::StoryPublished(body) => state.publications.iter().any(|old| old.publication.key == body.key && old.publication != *body)
            || pending_conflict!(StoryPublished, body, |a: &StoryPublished, b: &StoryPublished| a.key == b.key),
        SignableMachineRecord::EnvelopeAddition(body) => state.envelope_additions.iter().any(|old| old.key == body.key && old.envelope.record_root == body.envelope.record_root && old.envelope.target_machine == body.envelope.target_machine && old != body)
            || state.publications.iter().any(|old| old.publication.key == body.key && old.publication.records.iter().any(|record| record.root == body.envelope.record_root && record.envelopes.iter().any(|envelope| envelope.target_machine == body.envelope.target_machine)))
            || pending.iter().any(|(_, transaction)| matches!(transaction, CoordinationTransaction::StoryPublished(old) if old.body.key == body.key && old.body.records.iter().any(|record| record.root == body.envelope.record_root && record.envelopes.iter().any(|envelope| envelope.target_machine == body.envelope.target_machine))))
            || pending_conflict!(EnvelopeAddition, body, |a: &EnvelopeAddition, b: &EnvelopeAddition| a.key == b.key && a.envelope.record_root == b.envelope.record_root && a.envelope.target_machine == b.envelope.target_machine),
        SignableMachineRecord::VerificationReport(body) => state.verification_reports.iter().any(|old| old.execution_id == body.execution_id && old.revision == body.revision && old != body)
            || pending_conflict!(VerificationReport, body, |a: &VerificationReport, b: &VerificationReport| a.execution_id == b.execution_id && a.revision == b.revision),
        SignableMachineRecord::MemberValidatorSplitChanged(body) => state.owner_actions.iter().any(|old| matches!(old, OwnerAction::Split(old) if old.member == body.member && old.revision == body.revision && old != body))
            || pending_conflict!(MemberValidatorSplitChanged, body, |a: &MemberValidatorSplitChanged, b: &MemberValidatorSplitChanged| a.member == b.member && a.revision == b.revision),
        SignableMachineRecord::SharingNotice(body) => state.sharing_notices.get(&body.key).is_some_and(|history| history.iter().any(|old| old.revision == body.revision && old != body.as_ref()))
            || pending_conflict!(SharingNotice, body.as_ref(), |a: &SharingNotice, b: &SharingNotice| a.key == b.key && a.revision == b.revision),
        SignableMachineRecord::MemberAuthorityUpdated(body) => state.member_authorities.get(&body.member).is_some_and(|authority| authority.history.iter().any(|old| old.body.new_revision == body.new_revision && old.body != *body))
            || pending_conflict!(MemberAuthorityUpdated, body, |a: &MemberAuthorityUpdated, b: &MemberAuthorityUpdated| a.member == b.member && a.new_revision == b.new_revision),
    };
    if conflict {
        Err(CoordinationError::SignatureInvalid)
    } else {
        Ok(())
    }
}

pub(super) fn machine_belongs_to(
    state: &CommittedProjection,
    user: UserId,
    machine: MachineId,
    key: PublicKey,
) -> bool {
    if state
        .current_member_authority(user)
        .is_some_and(|authority| {
            authority
                .certified_machines
                .iter()
                .any(|binding| binding.machine == machine && binding.machine_key == key)
        })
    {
        return true;
    }
    if !state.owner.as_ref().is_some_and(|owner| owner.user == user) {
        return false;
    }
    let Some(record) = state.machines.get(&machine) else {
        return false;
    };
    if !state
        .users
        .get(&user)
        .is_some_and(|record| record.revoked.is_none())
        || record
            .unbindings
            .iter()
            .any(|unbinding| unbinding.user == user)
    {
        return false;
    }
    record.bindings.iter().any(|binding| {
        binding.user == user
            && binding.machine_key == key
            && record.registrations.iter().any(|registration| {
                registration.machine_key == key
                    && registration.sonya_key == binding.sonya_key
                    && registration.enc_key == binding.enc_key
            })
    })
}

fn envelope_is_granted(
    state: &CommittedProjection,
    key: ScopedPublicationKey,
    envelope: &PublicationEnvelopeRef,
) -> bool {
    let certified = if let Some(authority) = state.current_member_authority(envelope.recipient) {
        authority.proof_revision == envelope.certificate_revision
            && authority
                .certified_machines
                .iter()
                .any(|machine| machine.machine == envelope.target_machine)
    } else {
        envelope.certificate_revision == 0
            && state
                .machines
                .get(&envelope.target_machine)
                .is_some_and(|machine| {
                    machine.bindings.iter().any(|binding| {
                        machine_belongs_to(state, envelope.recipient, envelope.target_machine, binding.machine_key)
                    })
                })
    };
    if !certified {
        return false;
    }
    state.share_grants.iter().any(|grant| {
        grant.domain == key.domain
            && grant.grantor == key.origin_owner_user
            && grant.recipient == envelope.recipient
            && grant.active
            && (grant.scope == ShareScope::Ticket(key.source_ticket_id)
                || grant.scope == ShareScope::Project(key.source_project_id))
            && !state.share_grants.iter().any(|later| {
                later.domain == grant.domain
                    && later.grantor == grant.grantor
                    && later.recipient == grant.recipient
                    && later.scope == grant.scope
                    && later.revision > grant.revision
            })
    })
}

fn ensure_machine_identity(
    state: &CommittedProjection,
    domain: DomainId,
    record: &SignableMachineRecord,
    key: PublicKey,
) -> Result<(), CoordinationError> {
    let valid = match record {
        SignableMachineRecord::ChangeRegistered(body) => {
            body.domain == domain
                && machine_belongs_to(state, body.owner, body.publisher, key)
                && body
                    .envelopes
                    .iter()
                    .all(|envelope| state.certified_recipient(envelope).is_some())
        }
        SignableMachineRecord::ExecutionCreated(body) => state.machines.get(&body.machine).is_some_and(|machine| {
            machine
                .bindings
                .iter()
                .any(|binding| machine_belongs_to(state, binding.user, body.machine, key))
        }),
        SignableMachineRecord::ExecutionLanded(body) => state
            .executions
            .get(body.execution_id.0.0.as_bytes())
            .is_some_and(|execution| {
                state
                    .machines
                    .get(&execution.machine)
                    .is_some_and(|machine| {
                        machine
                            .bindings
                            .iter()
                            .any(|binding| machine_belongs_to(state, binding.user, execution.machine, key))
                    })
            }),
        SignableMachineRecord::ExecutionCancelled(body) => state
            .executions
            .get(body.execution_id.0.0.as_bytes())
            .is_some_and(|execution| {
                state
                    .machines
                    .get(&execution.machine)
                    .is_some_and(|machine| {
                        machine
                            .bindings
                            .iter()
                            .any(|binding| machine_belongs_to(state, binding.user, execution.machine, key))
                    })
            }),
        SignableMachineRecord::Acceptance { body, .. } => {
            body.domain == domain
                && state
                    .invitations
                    .get(&body.invitation)
                    .is_some_and(|invitation| {
                        body.revision == invitation.invitation.revision
                            && body.proof == invitation.invitation.proof
                            && body.proof.certificate.body.machine_key == key
                    })
        }
        SignableMachineRecord::MachineRegistered(body) => body.machine_key == key,
        SignableMachineRecord::MachineSelfRegistration(body) => {
            body.domain == domain
                && body.machine_key == key
                && (state.current_member_authority(body.member).is_some()
                    || state
                        .owner
                        .as_ref()
                        .is_some_and(|owner| owner.user == body.member))
        }
        SignableMachineRecord::StoryPublished(body) => {
            body.key.domain == domain
                && machine_belongs_to(state, body.key.origin_owner_user, body.publisher, key)
                && CommittedProjection::records_digest(&body.records) == Some(body.digest)
                && body.records.iter().all(|record| {
                    CommittedProjection::valid_attestation(record)
                        && record
                            .envelopes
                            .iter()
                            .all(|envelope| state.covered_ref(body.key, body.publisher, envelope))
                })
        }
        SignableMachineRecord::EnvelopeAddition(body) => {
            body.key.domain == domain
                && machine_belongs_to(state, body.key.origin_owner_user, body.publisher, key)
                && state.publications.iter().any(|publication| {
                    publication.publication.key == body.key
                        && publication
                            .publication
                            .records
                            .iter()
                            .any(|record| record.root == body.envelope.record_root)
                })
                && envelope_is_granted(state, body.key, &body.envelope)
        }
        SignableMachineRecord::VerificationReport(body) => {
            body.domain == domain
                && state.kind == Some(ChainKind::Personal)
                && state
                    .owner
                    .as_ref()
                    .is_some_and(|owner| owner.user == body.user)
                && machine_belongs_to(state, body.user, body.reporting_machine, key)
        }
        SignableMachineRecord::MemberValidatorSplitChanged(body) => {
            body.domain == domain
                && state
                    .current_member_authority(body.member)
                    .is_some_and(|authority| {
                        authority
                            .certified_machines
                            .iter()
                            .any(|binding| binding.machine_key == key)
                    })
        }
        SignableMachineRecord::SharingNotice(body) => {
            body.domain == domain
                && state.kind == Some(ChainKind::Personal)
                && state
                    .owner
                    .as_ref()
                    .is_some_and(|owner| owner.user == body.key.target_user)
                && state
                    .machines
                    .values()
                    .any(|machine| machine_belongs_to(state, body.key.target_user, machine.machine, key))
                && state.clone().apply_sharing_notice(&SignedBody {
                    body: body.as_ref().clone(),
                    signer: key,
                    sig: [0; 64],
                }) == PayloadOutcome::Applied
        }
        SignableMachineRecord::MemberAuthorityUpdated(body) => {
            body.domain == domain
                && state
                    .current_member_authority(body.member)
                    .is_some_and(|authority| {
                        authority
                            .certified_machines
                            .iter()
                            .any(|binding| binding.machine_key == key)
                            && (authority.history.iter().any(|entry| entry.body == *body)
                                || state.clone().apply_authority_update(&SignedBody {
                                    body: body.clone(),
                                    signer: key,
                                    sig: [0; 64],
                                }) == PayloadOutcome::Applied)
                    })
        }
    };
    if valid {
        Ok(())
    } else {
        Err(CoordinationError::SignatureInvalid)
    }
}
