//! Helpers for validating a committed collaborator change's recipient envelope.

use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::coordination::messages::{
    GetChangeInput, GetMemberAuthorityInput, ListChangesInput, ListMembersInput, ListShareGrantsInput,
    dispatch_get_change, dispatch_get_member_authority, dispatch_list_changes, dispatch_list_members,
    dispatch_list_share_grants,
};
use aves::coordination::{ChangeRecord, ChangeRegistered, DomainId, EnvelopeRef, MachineId, ShareScope};
use aves::machine::ContentHash;
use aves::machine::messages::{ReadContentInput, dispatch_read_content};
use aves::utils::database::connect_database;
use uuid::Uuid;

use super::share_coverage::covered_users;
use super::types::ProjectError;
use crate::utils::database::open_local_db;

const ASSOCIATION: &str = include_str!("queries/read_collaborator_change.sql");

#[derive(Clone, Copy, PartialEq, Eq)]
struct Authority {
    machine: MachineId,
    revision: u64,
}

async fn authorize(
    data_dir: &Path,
    context: &BusRpcContext,
    record: &ChangeRecord,
    requester: &MachineIssuerId,
) -> Result<Authority, ProjectError> {
    let change = &record.change;
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    let id = Uuid::from_bytes(change.change_id).to_string();
    let mut rows = connection.query(ASSOCIATION, (id.as_str(),)).await?;
    let row = rows
        .next()
        .await?
        .ok_or(ProjectError::SharedRecordNotAuthorized)?;
    let ticket = Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?;
    let project = Uuid::parse_str(&row.get::<String>(1)?).map_err(|_| ProjectError::TaskDataInvalid)?;
    let domain: DomainId = serde_json::from_str(&row.get::<String>(2)?)?;
    let descriptor: ChangeRegistered = serde_json::from_str(&row.get::<String>(3)?)?;
    if domain != change.domain || descriptor != *change {
        return Err(ProjectError::SharedRecordMismatch);
    }
    drop(rows);
    let scopes = [
        ShareScope::Ticket(*ticket.as_bytes()),
        ShareScope::Project(*project.as_bytes()),
    ];
    let members = dispatch_list_members(context, ListMembersInput { domain })
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .records;
    let grants = dispatch_list_share_grants(
        context,
        ListShareGrantsInput {
            domain,
            scope: None,
            recipient: None,
        },
    )
    .await
    .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
    .records;
    let machine = MachineId(*requester.public_key().as_bytes());
    for member in covered_users(domain, change.owner, &scopes, &grants, &members) {
        let authority = dispatch_get_member_authority(context, GetMemberAuthorityInput { domain, member })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .authority;
        if let Some(authority) = authority
            && authority.certified_machines.iter().any(|certificate| {
                certificate.machine == machine && certificate.machine_key.0 == *requester.public_key().as_bytes()
            })
        {
            return Ok(Authority {
                machine,
                revision: authority.proof_revision,
            });
        }
    }
    Err(ProjectError::SharedRecordNotAuthorized)
}

/// List committed collaborator changes covered by the requester's current authority.
pub(super) async fn list(
    data_dir: &Path,
    context: &BusRpcContext,
    domain: DomainId,
    requester: &MachineIssuerId,
) -> Result<Vec<ChangeRecord>, ProjectError> {
    let records = dispatch_list_changes(context, ListChangesInput { domain })
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .records;
    let mut result = Vec::new();
    for record in records {
        if record.change.domain != domain {
            return Err(ProjectError::SharedRecordMismatch);
        }
        match authorize(data_dir, context, &record, requester).await {
            Ok(_) => result.push(record),
            Err(ProjectError::SharedRecordNotAuthorized) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(result)
}

async fn committed(context: &BusRpcContext, domain: DomainId, change_id: Uuid) -> Result<ChangeRecord, ProjectError> {
    let record = dispatch_get_change(
        context,
        GetChangeInput {
            domain,
            change_id: *change_id.as_bytes(),
        },
    )
    .await
    .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
    .record
    .ok_or(ProjectError::SharedRecordPending)?;
    if record.change.domain != domain || record.change.change_id != *change_id.as_bytes() {
        return Err(ProjectError::SharedRecordMismatch);
    }
    Ok(record)
}

/// Open the committed ciphertext descriptor, after checking current grant and machine authority.
pub(super) async fn open(
    data_dir: &Path,
    context: &BusRpcContext,
    domain: DomainId,
    id: Uuid,
    requester: &MachineIssuerId,
) -> Result<ChangeRecord, ProjectError> {
    let record = committed(context, domain, id).await?;
    let authority = authorize(data_dir, context, &record, requester).await?;
    committed_envelope(&record.change, authority.machine, authority.revision)?;
    if authorize(data_dir, context, &record, requester).await? != authority {
        return Err(ProjectError::SharedRecordNotAuthorized);
    }
    Ok(record)
}

/// Read and verify the exact envelope committed for the current recipient machine.
pub(super) async fn read_envelope(
    data_dir: &Path,
    context: &BusRpcContext,
    domain: DomainId,
    id: Uuid,
    requester: &MachineIssuerId,
) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>), ProjectError> {
    let record = committed(context, domain, id).await?;
    let authority = authorize(data_dir, context, &record, requester).await?;
    let envelope = committed_envelope(&record.change, authority.machine, authority.revision)?;
    let bytes = dispatch_read_content(
        context,
        ReadContentInput {
            hash: ContentHash(envelope.envelope_digest.0.into()),
        },
    )
    .await
    .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
    .bytes;
    validate_envelope(envelope, &bytes)?;
    if authorize(data_dir, context, &record, requester).await? != authority {
        return Err(ProjectError::SharedRecordNotAuthorized);
    }
    Ok((
        envelope.envelope_reference.as_bytes().to_vec(),
        envelope.envelope_digest.0.to_vec(),
        bytes,
    ))
}

/// Select only the envelope committed for the machine's current proof revision.
fn committed_envelope(
    change: &ChangeRegistered,
    machine: MachineId,
    revision: u64,
) -> Result<&EnvelopeRef, ProjectError> {
    let mut matches = change
        .envelopes
        .iter()
        .filter(|envelope| envelope.target_machine == machine && envelope.certificate_revision == revision);
    let selected = matches.next().ok_or(ProjectError::SharedRecordPending)?;
    if matches.next().is_some() {
        return Err(ProjectError::SharedRecordMismatch);
    }
    Ok(selected)
}

/// Verify both the committed reference and the digest of the fetched bytes.
fn validate_envelope(envelope: &EnvelopeRef, bytes: &[u8]) -> Result<(), ProjectError> {
    let digest = blake3::hash(bytes);
    if digest.as_bytes() != &envelope.envelope_digest.0 || digest.to_hex().as_str() != envelope.envelope_reference {
        return Err(ProjectError::SharedRecordMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use aves::coordination::{BlobHash, ChangeRegistered, DomainId, EnvelopeRef, MachineId, RecordHash, UserId};

    use super::{committed_envelope, validate_envelope};

    #[test]
    fn revoked_grant_supersedes_old_active_grant() {
        use aves::coordination::{
            EncKey, MachineBound, MemberIdentityProof, MemberRecord, MemberStatus, PublicKey, ShareGrantChanged,
            ShareScope, SignedBody,
        };
        let domain = DomainId([1; 32]);
        let owner = UserId([2; 32]);
        let recipient = UserId([3; 32]);
        let scope = ShareScope::Ticket([4; 16]);
        let key = PublicKey([5; 32]);
        let binding = MachineBound {
            user: recipient,
            machine: MachineId([6; 32]),
            machine_key: key,
            sonya_key: key,
            enc_key: EncKey([7; 32]),
            enc_epoch: 1,
        };
        let member = MemberRecord {
            member: recipient,
            status: MemberStatus::Active,
            revision: 1,
            root: key,
            proof: MemberIdentityProof {
                source_domain: domain,
                certificate: SignedBody {
                    body: binding,
                    signer: key,
                    sig: [0; 64],
                },
            },
        };
        let grant = |revision, active| ShareGrantChanged {
            domain,
            grantor: owner,
            recipient,
            scope,
            revision,
            previous_revision: revision - 1,
            active,
        };
        assert!(
            super::covered_users(domain, owner, &[scope], &[grant(1, true), grant(2, false)], &[member]).is_empty()
        );
    }

    #[tokio::test]
    async fn private_association_is_never_resolved_for_serving() {
        use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
        use aves::utils::database::connect_database;

        let directory = tempfile::TempDir::new().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects(id, name, created_at) VALUES ('p', 'project', 1)",
                (),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO tickets(id, project_id, title, state, current_stage, shape_path) VALUES ('t', 'p', 'ticket', 'completed', 1, 'shape')", ()).await.unwrap();
        connection.execute("INSERT INTO project_collective_bindings(project_id, collective_domain_id, owner_user_id, genesis_fingerprint, enabled_state) VALUES ('p', 'domain', 'owner', 'fixture', 'enabled')", ()).await.unwrap();
        connection.execute("INSERT INTO ticket_archive_changes(change_id, ticket_id, kind, content_digest, domain, format_version) VALUES ('private', 't', 'private', 'digest', 'domain', 1)", ()).await.unwrap();
        let mut rows = connection
            .query(super::ASSOCIATION, ("private",))
            .await
            .unwrap();
        assert!(rows.next().await.unwrap().is_none());
    }

    #[test]
    fn only_current_machine_revision_and_matching_bytes_are_accepted() {
        let bytes = b"recipient envelope";
        let digest = blake3::hash(bytes);
        let machine = MachineId([3; 32]);
        let envelope = EnvelopeRef {
            target_machine: machine,
            certificate_revision: 7,
            envelope_reference: digest.to_hex().to_string(),
            envelope_digest: RecordHash(*digest.as_bytes()),
        };
        let change = ChangeRegistered {
            domain: DomainId([1; 32]),
            owner: UserId([2; 32]),
            publisher: MachineId([4; 32]),
            change_id: [5; 16],
            blob: BlobHash([6; 32]),
            format_version: 1,
            envelopes: vec![envelope],
        };
        let selected = committed_envelope(&change, machine, 7).unwrap();
        assert!(validate_envelope(selected, bytes).is_ok());
        assert!(validate_envelope(selected, b"tampered").is_err());
        assert!(committed_envelope(&change, machine, 8).is_err());
        assert!(committed_envelope(&change, MachineId([8; 32]), 7).is_err());
    }
}
