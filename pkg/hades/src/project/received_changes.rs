//! Recipient-side discovery and verified opening of collaborator changes.

use std::path::Path;

use super::sharing_work::coordination_error;
use crate::coordination::{ChangeRecord, ListChangesInput, dispatch_list_changes};
use aves::bus::BusRpcContext;
use aves::coordination::DomainId;
use aves::machine::messages::{
    DecryptContentInput, ReadContentInput, ReadMachineStatusInput, UnpinContentInput, dispatch_decrypt_content,
    dispatch_read_content, dispatch_read_machine_status, dispatch_unpin_content,
};
use aves::machine::{ContentEnvelope, ContentHash, ContentPeer, ContentRoot, EncryptedContent};
use aves::utils::database::connect_database;
use uuid::Uuid;

use super::delegation::client::DelegationPeer;
use super::messages::{
    ListSharedChangesInput, OpenSharedChangeInput, ReadSharedChangeEnvelopeInput, SharedChangeEnvelopeReadOutput,
    SharedChangeOpenedOutput, SharedChangesListedOutput,
};
use super::shared_records::{fetch_ciphertext_pin, origin_machines, read_binding};
use super::types::ProjectError;
use super::workspace::WorkspaceError;
use crate::ticket::archive_artifact::collaborator::{CollaboratorArtifact, FORMAT_VERSION, decode};
use crate::utils::database::open_local_db;

const UPSERT: &str = include_str!("queries/received_change_upsert.sql");
const LIST: &str = include_str!("queries/received_change_list.sql");
const DELETE: &str = include_str!("queries/received_change_delete.sql");
const DISMISS: &str = include_str!("queries/received_change_dismiss.sql");

/// A locally cached collaborator change and its last observed chain height.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReceivedChange {
    pub change_id: Uuid,
    pub domain: DomainId,
    pub owner: aves::coordination::UserId,
    pub last_committed_height: u64,
    pub cache_state: super::shared_records::ReceivedCacheState,
    pub unseen: bool,
}

struct CachedChange {
    record: ChangeRecord,
    envelopes: Vec<ContentEnvelope>,
    pin: String,
    ready: bool,
    seen: bool,
}

async fn cached(data_dir: &Path, domain: DomainId) -> Result<Vec<CachedChange>, ProjectError> {
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    let domain = serde_json::to_string(&domain)?;
    let mut rows = connection.query(LIST, (domain.as_str(),)).await?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await? {
        let record: ChangeRecord = serde_json::from_slice(&row.get::<Vec<u8>>(1)?)?;
        let id: String = row.get(0)?;
        if Uuid::from_bytes(record.change.change_id).to_string() != id
            || serde_json::to_string(&record.change.domain)? != domain
            || i64::try_from(record.height.0).map_err(|_| ProjectError::TaskDataInvalid)? != row.get::<i64>(3)?
        {
            return Err(ProjectError::SharedRecordMismatch);
        }
        result.push(CachedChange {
            record,
            envelopes: serde_json::from_slice(&row.get::<Vec<u8>>(2)?)?,
            pin: row.get(4)?,
            ready: row.get::<String>(5)? == "ready",
            seen: row.get::<i64>(6)? != 0,
        });
    }
    Ok(result)
}

async fn store(data_dir: &Path, row: &CachedChange) -> Result<(), ProjectError> {
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    let domain = serde_json::to_string(&row.record.change.domain)?;
    let id = Uuid::from_bytes(row.record.change.change_id).to_string();
    let descriptor = serde_json::to_vec(&row.record)?;
    let envelopes = serde_json::to_vec(&row.envelopes)?;
    let height = i64::try_from(row.record.height.0).map_err(|_| ProjectError::TaskDataInvalid)?;
    connection
        .execute(
            UPSERT,
            (
                domain.as_str(),
                id.as_str(),
                descriptor.as_slice(),
                envelopes.as_slice(),
                height,
                row.pin.as_str(),
                if row.ready { "ready" } else { "pending" },
            ),
        )
        .await?;
    Ok(())
}

fn pin_name(domain: DomainId, id: Uuid) -> String {
    let mut pin = String::from("yach-change/");
    for byte in domain.0 {
        pin.push_str(&hex_byte(byte));
    }
    pin.push('/');
    pin.push_str(&id.to_string());
    pin
}

fn hex_byte(byte: u8) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    [
        char::from(HEX[(byte >> 4) as usize]),
        char::from(HEX[(byte & 15) as usize]),
    ]
    .into_iter()
    .collect()
}

/// Discover only peer-served changes that match the local committed chain.
pub(super) async fn discover(
    data_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    project_id: &str,
) -> Result<(), ProjectError> {
    let (domain, _) = read_binding(data_dir, project_id).await?;
    let Some(peer) = peer else {
        return Ok(());
    };
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
        .status;
    let committed = match dispatch_list_changes(context, ListChangesInput { domain }).await {
        Ok(output) => output.records,
        Err(_) => return Ok(()),
    };
    let origins: Vec<_> = committed.iter().map(|row| row.change.owner).collect();
    let targets = origin_machines(context, domain, &origins, &status.peers.admitted_remote_machines).await;
    let mut existing = cached(data_dir, domain).await?;
    for target in targets {
        let listing: Result<SharedChangesListedOutput, _> = peer
            .call(
                target,
                "listSharedChanges",
                ListSharedChangesInput {
                    collective_domain: domain,
                    requester: status.transport_identity.clone(),
                },
            )
            .await;
        let Ok(listing) = listing else {
            continue;
        };
        for record in listing.changes {
            if record.change.domain != domain
                || record.change.format_version != FORMAT_VERSION
                || !committed
                    .iter()
                    .any(|local| local.change == record.change && local.height == record.height)
            {
                continue;
            }
            if let Some(row) = existing
                .iter()
                .find(|row| row.record.change.change_id == record.change.change_id)
            {
                if row.record.change != record.change {
                    return Err(ProjectError::SharedRecordMismatch);
                }
                continue;
            }
            let id = Uuid::from_bytes(record.change.change_id);
            let row = CachedChange {
                record,
                envelopes: Vec::new(),
                pin: pin_name(domain, id),
                ready: false,
                seen: false,
            };
            store(data_dir, &row).await?;
            existing.push(row);
        }
    }
    Ok(())
}

/// Lists cached changes even when no producer is reachable.
pub(super) async fn list(
    data_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    project_id: &str,
) -> Result<Vec<ReceivedChange>, ProjectError> {
    let (domain, _) = read_binding(data_dir, project_id).await?;
    discover(data_dir, context, peer, project_id).await?;
    Ok(cached(data_dir, domain)
        .await?
        .into_iter()
        .map(|row| ReceivedChange {
            change_id: Uuid::from_bytes(row.record.change.change_id),
            domain,
            owner: row.record.change.owner,
            last_committed_height: row.record.height.0,
            cache_state: if row.ready {
                super::shared_records::ReceivedCacheState::Ready
            } else {
                super::shared_records::ReceivedCacheState::Pending
            },
            unseen: !row.seen,
        })
        .collect())
}

/// Dismiss the notice without removing its cached content.
pub(super) async fn dismiss(data_dir: &Path, project_id: &str, id: Uuid) -> Result<(), ProjectError> {
    let (domain, _) = read_binding(data_dir, project_id).await?;
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    let domain = serde_json::to_string(&domain)?;
    connection
        .execute(DISMISS, (domain.as_str(), id.to_string()))
        .await?;
    Ok(())
}

/// Release the named pin before removing the local row.
pub(super) async fn delete(
    data_dir: &Path,
    context: &BusRpcContext,
    project_id: &str,
    id: Uuid,
) -> Result<(), ProjectError> {
    let (domain, _) = read_binding(data_dir, project_id).await?;
    let Some(row) = cached(data_dir, domain)
        .await?
        .into_iter()
        .find(|row| row.record.change.change_id == *id.as_bytes())
    else {
        return Ok(());
    };
    if row.ready {
        dispatch_unpin_content(context, UnpinContentInput { tag: row.pin })
            .await
            .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?;
    }
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    let domain = serde_json::to_string(&domain)?;
    connection
        .execute(DELETE, (domain.as_str(), id.to_string()))
        .await?;
    Ok(())
}

/// Open a locally committed change without consulting the sender's ticket.
pub(super) async fn open(
    data_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    domain: DomainId,
    id: Uuid,
) -> Result<CollaboratorArtifact, ProjectError> {
    Ok(open_bound(data_dir, context, peer, domain, id).await?.0)
}

/// Open a change alongside the committed height and ciphertext digest that bind it.
pub(super) async fn open_bound(
    data_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    domain: DomainId,
    id: Uuid,
) -> Result<(CollaboratorArtifact, u64, String), ProjectError> {
    let mut row = cached(data_dir, domain)
        .await?
        .into_iter()
        .find(|row| row.record.change.change_id == *id.as_bytes())
        .ok_or(ProjectError::SharedRecordPending)?;
    if row.record.change.format_version != FORMAT_VERSION {
        return Err(ProjectError::SharedRecordMismatch);
    }
    let height = row.record.height.0;
    let digest = blake3::Hash::from_bytes(row.record.change.blob.0)
        .to_hex()
        .to_string();
    let committed = dispatch_list_changes(context, ListChangesInput { domain })
        .await
        .map_err(coordination_error)?
        .records;
    if !committed
        .iter()
        .any(|record| record.change == row.record.change && record.height == row.record.height)
    {
        return Err(ProjectError::SharedRecordMismatch);
    }
    if row.ready {
        match decrypt(context, &row).await {
            Ok(artifact) => return Ok((artifact, height, digest)),
            Err(ProjectError::SharingMachine(_)) => {}
            Err(error) => return Err(error),
        }
        row.ready = false;
        store(data_dir, &row).await?;
    }
    let peer = peer.ok_or(ProjectError::SharedRecordPending)?;
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
        .status;
    let targets = origin_machines(
        context,
        domain,
        &[row.record.change.owner],
        &status.peers.admitted_remote_machines,
    )
    .await;
    for target in targets {
        let opened: Result<SharedChangeOpenedOutput, _> = peer
            .call(
                target.clone(),
                "openSharedChange",
                OpenSharedChangeInput {
                    collective_domain: domain,
                    change_id: id,
                    requester: status.transport_identity.clone(),
                },
            )
            .await;
        let Ok(opened) = opened else {
            continue;
        };
        if opened.change.change != row.record.change || opened.change.height != row.record.height {
            return Err(ProjectError::SharedRecordMismatch);
        }
        let machine = *status.transport_identity.public_key().as_bytes();
        let mut matches = row
            .record
            .change
            .envelopes
            .iter()
            .filter(|item| item.target_machine.0 == machine);
        let Some(selected) = matches.next() else {
            continue;
        };
        if matches.next().is_some() {
            return Err(ProjectError::SharedRecordMismatch);
        }
        let output: Result<SharedChangeEnvelopeReadOutput, _> = peer
            .call(
                target.clone(),
                "readSharedChangeEnvelope",
                ReadSharedChangeEnvelopeInput {
                    collective_domain: domain,
                    change_id: id,
                    requester: status.transport_identity.clone(),
                },
            )
            .await;
        let Ok(output) = output else {
            continue;
        };
        if output.envelope_reference != selected.envelope_reference.as_bytes()
            || output.envelope_digest != selected.envelope_digest.0
            || blake3::hash(&output.envelope_bytes).as_bytes() != &selected.envelope_digest.0
            || blake3::hash(&output.envelope_bytes).to_hex().as_str() != selected.envelope_reference
        {
            return Err(ProjectError::SharedRecordMismatch);
        }
        let envelope: ContentEnvelope = serde_json::from_slice(&output.envelope_bytes)?;
        let root = ContentRoot::Raw(row.record.change.blob.0.into());
        if envelope.recipient != status.transport_identity
            || envelope.signer.public_key().as_bytes() != &row.record.change.publisher.0
            || envelope.ciphertext_hash != ContentHash(root.hash())
        {
            return Err(ProjectError::SharedRecordMismatch);
        }
        let address = target
            .to_string()
            .parse()
            .map_err(|_| ProjectError::PeerIdentityMismatch)?;
        if fetch_ciphertext_pin(context, ContentPeer(address), root, row.pin.clone())
            .await
            .is_err()
        {
            continue;
        }
        row.envelopes = vec![envelope];
        let artifact = decrypt(context, &row).await?;
        row.ready = true;
        store(data_dir, &row).await?;
        return Ok((artifact, height, digest));
    }
    Err(ProjectError::SharedRecordPending)
}

async fn decrypt(context: &BusRpcContext, row: &CachedChange) -> Result<CollaboratorArtifact, ProjectError> {
    let change = &row.record.change;
    if change.format_version != FORMAT_VERSION || row.envelopes.len() != 1 {
        return Err(ProjectError::SharedRecordMismatch);
    }
    let root = ContentRoot::Raw(change.blob.0.into());
    let envelope = &row.envelopes[0];
    let envelope_bytes = serde_json::to_vec(envelope)?;
    let digest = blake3::hash(&envelope_bytes);
    if envelope.signer.public_key().as_bytes() != &change.publisher.0
        || envelope.ciphertext_hash != ContentHash(root.hash())
        || !change.envelopes.iter().any(|item| {
            item.target_machine.0 == *envelope.recipient.public_key().as_bytes()
                && item.envelope_digest.0 == *digest.as_bytes()
                && item.envelope_reference == digest.to_hex().as_str()
        })
    {
        return Err(ProjectError::SharedRecordMismatch);
    }
    let ciphertext = dispatch_read_content(
        context,
        ReadContentInput {
            hash: ContentHash(root.hash()),
        },
    )
    .await
    .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
    .bytes;
    if blake3::hash(&ciphertext).as_bytes() != &change.blob.0 {
        return Err(ProjectError::SharedRecordMismatch);
    }
    let content = EncryptedContent {
        execution_id: Uuid::from_bytes(change.change_id).to_string(),
        format_version: change.format_version,
        ciphertext,
        envelopes: row.envelopes.clone(),
    };
    let plaintext = zeroize::Zeroizing::new(
        dispatch_decrypt_content(context, DecryptContentInput { content })
            .await
            .map_err(|error| WorkspaceError::RecordDecrypt(Box::new(error)))?
            .plaintext,
    );
    decode(&plaintext, change.format_version).map_err(|error| WorkspaceError::RootRecord(Box::new(error)).into())
}
