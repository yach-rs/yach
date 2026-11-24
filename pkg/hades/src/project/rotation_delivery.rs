//! Durable public rotation deliveries, retained until each peer acknowledges them.

use std::future::Future;
use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::coordination::CoordinationSigningService;
use aves::coordination::{SignedBody, SourceProof, UserRootRotated};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use serde_json::Value;

use crate::enclave::certificates::RotationBundle;
use crate::utils::database::open_local_db;

use super::delegation::client::DelegationPeer;
use super::types::ProjectError;

const ENQUEUE: &str = include_str!("queries/rotation_enqueue.sql");
const PENDING: &str = include_str!("queries/rotation_pending.sql");
const DELIVERED: &str = include_str!("queries/rotation_delivered.sql");
const SNAPSHOT: &str = include_str!("queries/rotation_snapshot.sql");

/// Durable public rotation payload awaiting one peer's acknowledgment; failed delivery leaves it pending for retry.
pub(crate) struct PendingRotation {
    pub(crate) rotation_id: String,
    pub(crate) peer: String,
    pub(crate) payload_json: String,
}

/// Saves a complete recipient snapshot in a single transaction.
pub(crate) async fn enqueue(
    config: &Path,
    rotation_id: &str,
    payload_json: &str,
    peers: &[String],
) -> Result<(), ProjectError> {
    let db = open_local_db(config).await?;
    let mut connection = connect_database(&db).await?;
    let tx = connection.transaction().await?;
    for peer in peers {
        if tx
            .execute(ENQUEUE, (rotation_id, peer.as_str(), payload_json))
            .await?
            != 1
        {
            return Err(ProjectError::RotationPayloadConflict);
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Reuses the first durable payload so later certificate changes cannot rewrite a delivery.
pub(super) async fn enqueue_bundle(
    config: &Path,
    bundle: &RotationBundle,
    peers: &[String],
) -> Result<(), ProjectError> {
    let rotation_id = serde_json::to_string(&bundle.link).map_err(|_| ProjectError::PairingFailed)?;
    let db = open_local_db(config).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection.query(SNAPSHOT, (rotation_id.as_str(),)).await?;
    let payload = match rows.next().await? {
        Some(row) => row.get::<String>(0)?,
        None => serde_json::to_string(bundle).map_err(|_| ProjectError::PairingFailed)?,
    };
    drop(rows);
    drop(connection);
    enqueue(config, &rotation_id, &payload, peers).await
}

/// Reads undelivered payloads without treating storage failures as an empty outbox.
pub(crate) async fn pending(config: &Path) -> Result<Vec<PendingRotation>, ProjectError> {
    let db = open_local_db(config).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection.query(PENDING, ()).await?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next().await? {
        pending.push(PendingRotation {
            rotation_id: row.get(0)?,
            peer: row.get(1)?,
            payload_json: row.get(2)?,
        });
    }
    Ok(pending)
}

/// Marks a peer delivered only after its successful acknowledgment.
pub(crate) async fn mark_delivered(config: &Path, rotation_id: &str, peer: &str) -> Result<(), ProjectError> {
    let db = open_local_db(config).await?;
    let connection = connect_database(&db).await?;
    connection.execute(DELIVERED, (rotation_id, peer)).await?;
    Ok(())
}

/// Attempts each persisted delivery independently; failures remain pending.
pub(crate) async fn retry_pending(
    config: &Path,
    bus: &BusRpcContext,
    machine_signing: &ServiceReader<dyn CoordinationSigningService>,
    peer: Option<&DelegationPeer>,
) -> Result<(), ProjectError> {
    let machine_signing = machine_signing.clone();
    retry_with(config, |target, payload| {
        let bus = bus.clone();
        let machine_signing = machine_signing.clone();
        async move {
            let bundle: RotationBundle = match serde_json::from_str(&payload) {
                Ok(bundle) => bundle,
                Err(_) => return false,
            };
            let authority = match rotation_authority_proofs(&bundle) {
                Ok(authority) => authority,
                Err(_) => return false,
            };
            if let Some((user, proofs)) = authority
                && super::actor::submit_member_authority_proofs(
                    config,
                    &bus,
                    Some(machine_signing),
                    bundle.anchor.domain,
                    user,
                    proofs,
                )
                .await
                .is_err()
            {
                return false;
            }
            let Some(peer) = peer else { return false };
            let Ok(target) = target.parse::<MachineIssuerId>() else {
                return false;
            };
            let Ok(input) = serde_json::from_str::<Value>(&payload) else {
                return false;
            };
            let result: Result<Value, _> = peer.call(target, "applyRotatedCertificates", input).await;
            result.is_ok()
        }
    })
    .await
}

fn rotation_authority_proofs(
    bundle: &RotationBundle,
) -> Result<Option<(aves::coordination::UserId, Vec<SourceProof>)>, serde_json::Error> {
    let mut proofs = bundle
        .bindings
        .iter()
        .cloned()
        .map(SourceProof::MachineBound)
        .collect::<Vec<_>>();
    proofs.extend(
        bundle
            .unbindings
            .iter()
            .cloned()
            .map(SourceProof::MachineUnbound),
    );
    if let Some(root_bytes) = bundle.root_rotated_proof.as_deref() {
        proofs.push(SourceProof::UserRootRotated(serde_json::from_slice::<
            SignedBody<UserRootRotated>,
        >(root_bytes)?));
    }
    let user = bundle
        .bindings
        .first()
        .map(|proof| proof.body.user)
        .or_else(|| bundle.unbindings.first().map(|proof| proof.body.user))
        .or_else(|| {
            proofs.iter().find_map(|proof| match proof {
                SourceProof::UserRootRotated(root) => Some(root.body.user),
                _ => None,
            })
        });
    Ok(user
        .filter(|_| !proofs.is_empty())
        .map(|user| (user, proofs)))
}

#[cfg(test)]
pub(super) fn rotation_authority_proofs_for_test(
    bundle: &RotationBundle,
) -> Result<Option<(aves::coordination::UserId, Vec<SourceProof>)>, serde_json::Error> {
    rotation_authority_proofs(bundle)
}

async fn retry_with<F, Fut>(config: &Path, mut deliver: F) -> Result<(), ProjectError>
where
    F: FnMut(String, String) -> Fut,
    Fut: Future<Output = bool>,
{
    for item in pending(config).await? {
        if deliver(item.peer.clone(), item.payload_json).await {
            mark_delivered(config, &item.rotation_id, &item.peer).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{enqueue, enqueue_bundle, pending, retry_with, rotation_authority_proofs};
    use crate::enclave::certificates::{Anchor, RotationBundle, RotationLink};
    use crate::utils::migrations::apply_all_migrations;
    use aves::coordination::{DomainId, PublicKey, SignedBody, UserId, UserRootRotated};

    #[test]
    fn staged_root_rotation_proof_is_included_in_the_relay_batch() {
        let domain = DomainId([1; 32]);
        let old = PublicKey([2; 32]);
        let new = PublicKey([3; 32]);
        let user = UserId([4; 32]);
        let bundle = RotationBundle {
            link: SignedBody {
                body: RotationLink {
                    old_public_key: old,
                    new_public_key: new,
                    domain,
                },
                signer: old,
                sig: [5; 64],
            },
            anchor: Anchor {
                public_key: new,
                domain,
            },
            bindings: Vec::new(),
            unbindings: Vec::new(),
            root_rotated_proof: Some(
                serde_json::to_vec(&SignedBody {
                    body: UserRootRotated {
                        user,
                        previous_root: old,
                        new_root: new,
                        effective_at: 10,
                    },
                    signer: old,
                    sig: [6; 64],
                })
                .unwrap(),
            ),
        };
        let (resolved_user, proofs) = rotation_authority_proofs(&bundle).unwrap().unwrap();
        assert_eq!(resolved_user, user);
        assert!(matches!(
            proofs.as_slice(),
            [aves::coordination::SourceProof::UserRootRotated(_)]
        ));
    }

    #[tokio::test]
    async fn offline_delivery_is_retained_until_acknowledged() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        enqueue(dir.path(), "rotation", "{}", &["peer".into()])
            .await
            .unwrap();
        retry_with(dir.path(), |_, _| async { false })
            .await
            .unwrap();
        assert_eq!(pending(dir.path()).await.unwrap().len(), 1);
        retry_with(dir.path(), |_, _| async { true }).await.unwrap();
        assert!(pending(dir.path()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn rotation_snapshot_is_enqueued_once_per_peer() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let domain = DomainId([1; 32]);
        let old = PublicKey([2; 32]);
        let new = PublicKey([3; 32]);
        let bundle = RotationBundle {
            link: SignedBody {
                body: RotationLink {
                    old_public_key: old,
                    new_public_key: new,
                    domain,
                },
                signer: old,
                sig: [4; 64],
            },
            anchor: Anchor {
                public_key: new,
                domain,
            },
            bindings: Vec::new(),
            unbindings: Vec::new(),
            root_rotated_proof: None,
        };
        let peers = vec!["first".to_owned(), "second".to_owned()];
        enqueue_bundle(dir.path(), &bundle, &peers).await.unwrap();
        enqueue_bundle(dir.path(), &bundle, &peers).await.unwrap();
        let rows = pending(dir.path()).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|row| row.peer == "first"));
        assert!(rows.iter().any(|row| row.peer == "second"));
        retry_with(dir.path(), |_, _| async { true }).await.unwrap();
        enqueue_bundle(dir.path(), &bundle, &peers).await.unwrap();
        assert!(pending(dir.path()).await.unwrap().is_empty());
    }
}
