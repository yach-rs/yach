//! Durable machine-removal intent and retryable peer delivery.

use std::future::Future;
use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::coordination::SignedBody;
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};

use super::delegation::client::DelegationPeer;
use super::messages::{ApplyMachineUnbindingInput, MachineUnbindingAppliedOutput, dispatch_apply_machine_unbinding};
use super::types::ProjectError;
use crate::coordination::{MachineUnbound, SourceProof, YachCoordinationSudoService};
use crate::enclave::{EnclaveManagementService, ReadCertificateAnchorInput, SignMachineUnbindingInput};
use crate::utils::database::open_local_db;

const INTENT: &str = include_str!("queries/removal_intent.sql");
const ADD_PEER: &str = include_str!("queries/removal_add_peer.sql");
const LIST: &str = include_str!("queries/removal_list.sql");
const PEERS: &str = include_str!("queries/removal_peers.sql");
const SIGNED: &str = include_str!("queries/removal_signed.sql");
const APPLIED: &str = include_str!("queries/removal_applied.sql");
const DELIVERED: &str = include_str!("queries/removal_delivered.sql");
const FINISH: &str = include_str!("queries/removal_finish.sql");

/// Durable removal state for the Settings view.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct RemovalStatus {
    pub machine_id: String,
    pub state: String,
    pub pending_peers: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct RemovalWorker {
    pub(crate) enclave: ServiceReader<dyn EnclaveManagementService>,
    pub(crate) machine_signing: ServiceReader<dyn YachCoordinationSudoService>,
    pub(crate) peer: Option<DelegationPeer>,
}

/// Records the body and the complete recipient snapshot before signing.
pub(crate) async fn create_intent(config: &Path, body: &MachineUnbound, peers: &[String]) -> Result<(), ProjectError> {
    let db = open_local_db(config).await?;
    let mut connection = connect_database(&db).await?;
    let tx = connection.transaction().await?;
    let machine = serde_json::to_string(&body.machine)?;
    let encoded = serde_json::to_string(body)?;
    let changed = tx
        .execute(INTENT, (machine.as_str(), encoded.as_str()))
        .await?;
    if changed != 1 {
        return Err(ProjectError::MachineUnbindingFailed);
    }
    for peer in peers {
        tx.execute(ADD_PEER, (machine.as_str(), peer.as_str()))
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Reads persisted removal states and pending peers without treating a failure as an empty list.
pub(crate) async fn statuses(config: &Path) -> Result<Vec<RemovalStatus>, ProjectError> {
    let db = open_local_db(config).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection.query(LIST, ()).await?;
    let mut statuses = Vec::new();
    while let Some(row) = rows.next().await? {
        let machine_id: String = row.get(0)?;
        let state: String = row.get(4)?;
        let mut peers = connection.query(PEERS, (machine_id.as_str(),)).await?;
        let mut pending_peers = Vec::new();
        while let Some(peer) = peers.next().await? {
            pending_peers.push(peer.get(0)?);
        }
        statuses.push(RemovalStatus {
            machine_id,
            state,
            pending_peers,
        });
    }
    Ok(statuses)
}

/// Replays persisted intent, local application, and each undelivered peer independently.
pub(crate) async fn recover(
    config: &Path,
    bus: &BusRpcContext,
    enclave: &ServiceReader<dyn EnclaveManagementService>,
    machine_signing: &ServiceReader<dyn YachCoordinationSudoService>,
    peer: Option<&DelegationPeer>,
) -> Result<(), ProjectError> {
    let db = open_local_db(config).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection.query(LIST, ()).await?;
    let mut work = Vec::new();
    while let Some(row) = rows.next().await? {
        work.push((
            row.get::<String>(0)?,
            row.get::<String>(1)?,
            row.get::<Option<String>>(2)?,
            row.get::<i64>(3)?,
            row.get::<String>(4)?,
        ));
    }
    drop(rows);
    for (machine, body, encoded, applied, state) in work {
        if state == "removed" {
            continue;
        }
        let signed: SignedBody<MachineUnbound> = if let Some(encoded) = encoded {
            serde_json::from_str(&encoded)?
        } else {
            let service = enclave.get().ok_or(ProjectError::MachineUnbindingFailed)?;
            let anchor = service
                .read_certificate_anchor(ReadCertificateAnchorInput {})
                .await
                .map_err(|error| {
                    tracing::warn!(%error, "machine removal could not read the certificate anchor");
                    ProjectError::MachineUnbindingFailed
                })?;
            sign_pending(config, &machine, &body, |unbinding| async move {
                service
                    .sign_machine_unbinding(SignMachineUnbindingInput {
                        domain: anchor.domain,
                        unbinding,
                    })
                    .await
                    .map(|output| output.signed)
                    .map_err(|error| {
                        tracing::warn!(%error, "machine removal could not be signed");
                        ProjectError::MachineUnbindingFailed
                    })
            })
            .await?
        };
        let service = enclave.get().ok_or(ProjectError::MachineUnbindingFailed)?;
        let anchor = service
            .read_certificate_anchor(ReadCertificateAnchorInput {})
            .await
            .map_err(|error| {
                tracing::warn!(%error, "machine removal could not read the certificate anchor");
                ProjectError::MachineUnbindingFailed
            })?;
        if applied == 0 {
            dispatch_apply_machine_unbinding(
                bus,
                ApplyMachineUnbindingInput {
                    unbinding: signed.clone(),
                },
            )
            .await
            .map_err(|error| {
                tracing::warn!(?error, "machine removal could not be applied on this machine");
                ProjectError::MachineUnbindingFailed
            })?;
            connection.execute(APPLIED, (machine.as_str(),)).await?;
        }
        super::actor::submit_member_authority_proofs(
            config,
            bus,
            Some(machine_signing.clone()),
            anchor.domain,
            signed.body.user,
            vec![SourceProof::MachineUnbound(signed.clone())],
        )
        .await?;
        deliver_pending(config, &machine, |target| {
            let signed = signed.clone();
            async move {
                let Some(peer) = peer else { return false };
                let Ok(issuer) = target.parse::<MachineIssuerId>() else {
                    return false;
                };
                let result: Result<MachineUnbindingAppliedOutput, _> = peer
                    .call(
                        issuer,
                        "applyMachineUnbinding",
                        ApplyMachineUnbindingInput { unbinding: signed },
                    )
                    .await;
                result.is_ok()
            }
        })
        .await?;
    }
    Ok(())
}

async fn sign_pending<F, Fut>(
    config: &Path,
    machine: &str,
    body: &str,
    sign: F,
) -> Result<SignedBody<MachineUnbound>, ProjectError>
where
    F: FnOnce(MachineUnbound) -> Fut,
    Fut: Future<Output = Result<SignedBody<MachineUnbound>, ProjectError>>,
{
    let body: MachineUnbound = serde_json::from_str(body)?;
    let signed = sign(body.clone()).await?;
    if signed.body != body {
        return Err(ProjectError::MachineUnbindingFailed);
    }
    let db = open_local_db(config).await?;
    let connection = connect_database(&db).await?;
    connection
        .execute(SIGNED, (machine, serde_json::to_string(&signed)?))
        .await?;
    Ok(signed)
}

async fn deliver_pending<F, Fut>(config: &Path, machine: &str, mut deliver: F) -> Result<(), ProjectError>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = bool>,
{
    let db = open_local_db(config).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection.query(PEERS, (machine,)).await?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next().await? {
        pending.push(row.get::<String>(0)?);
    }
    drop(rows);
    for target in pending {
        if deliver(target.clone()).await {
            connection.execute(DELIVERED, (machine, target)).await?;
        }
    }
    connection.execute(FINISH, (machine,)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use aves::coordination::{MachineId, PublicKey, SignedBody, UserId};
    use aves::utils::database::connect_database;

    use super::{APPLIED, DELIVERED, FINISH, SIGNED, create_intent, deliver_pending, sign_pending, statuses};
    use crate::coordination::MachineUnbound;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    #[tokio::test]
    async fn intent_and_peer_snapshot_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let body = MachineUnbound {
            user: UserId([1; 32]),
            machine: MachineId([2; 32]),
            effective_at: 12,
            compromised_from: None,
        };
        create_intent(dir.path(), &body, &["peer-a".into(), "peer-b".into()])
            .await
            .unwrap();
        let saved = statuses(dir.path()).await.unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].state, "intent");
        assert_eq!(saved[0].pending_peers, ["peer-a", "peer-b"]);
        let db = open_local_db(dir.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        let machine = serde_json::to_string(&body.machine).unwrap();
        let mut rows = conn.query(super::LIST, ()).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<MachineUnbound>(&row.get::<String>(1).unwrap()).unwrap(),
            body
        );
        assert_eq!(row.get::<Option<String>>(2).unwrap(), None);
        drop(rows);
        conn.execute(SIGNED, (machine.as_str(), "signed"))
            .await
            .unwrap();
        conn.execute(APPLIED, (machine.as_str(),)).await.unwrap();
        conn.execute(DELIVERED, (machine.as_str(), "peer-a"))
            .await
            .unwrap();
        conn.execute(FINISH, (machine.as_str(),)).await.unwrap();
        let after_restart = statuses(dir.path()).await.unwrap();
        assert_eq!(after_restart[0].state, "removing");
        assert_eq!(after_restart[0].pending_peers, ["peer-b"]);
        conn.execute(DELIVERED, (machine.as_str(), "peer-b"))
            .await
            .unwrap();
        conn.execute(FINISH, (machine.as_str(),)).await.unwrap();
        assert_eq!(statuses(dir.path()).await.unwrap()[0].state, "removed");
    }

    #[tokio::test]
    async fn failed_delivery_is_retried_after_reopening() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let body = MachineUnbound {
            user: UserId([4; 32]),
            machine: MachineId([5; 32]),
            effective_at: 20,
            compromised_from: None,
        };
        create_intent(dir.path(), &body, &["peer-a".into(), "peer-b".into()])
            .await
            .unwrap();
        let machine = serde_json::to_string(&body.machine).unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute(SIGNED, (machine.as_str(), "signed"))
            .await
            .unwrap();
        connection
            .execute(APPLIED, (machine.as_str(),))
            .await
            .unwrap();
        deliver_pending(dir.path(), &machine, |target| async move { target == "peer-a" })
            .await
            .unwrap();
        assert_eq!(statuses(dir.path()).await.unwrap()[0].pending_peers, ["peer-b"]);
        deliver_pending(dir.path(), &machine, |_| async { true })
            .await
            .unwrap();
        deliver_pending(dir.path(), &machine, |_| async { true })
            .await
            .unwrap();
        let statuses = statuses(dir.path()).await.unwrap();
        assert_eq!(statuses[0].state, "removed");
        assert!(statuses[0].pending_peers.is_empty());
    }

    #[tokio::test]
    async fn delivery_skips_a_peer_removed_after_the_recipient_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let body = MachineUnbound {
            user: UserId([4; 32]),
            machine: MachineId([5; 32]),
            effective_at: 20,
            compromised_from: None,
        };
        create_intent(dir.path(), &body, &["removed-peer".into()])
            .await
            .unwrap();
        let machine = serde_json::to_string(&body.machine).unwrap();
        let removed = serde_json::to_string(&MachineId([6; 32])).unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute(SIGNED, (machine.as_str(), "signed"))
            .await
            .unwrap();
        connection
            .execute(APPLIED, (machine.as_str(),))
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO removed_machines (machine_id, issuer) VALUES (?1, ?2)",
                (removed, "removed-peer"),
            )
            .await
            .unwrap();

        deliver_pending(dir.path(), &machine, |_| async {
            panic!("removed peer must not be contacted")
        })
        .await
        .unwrap();
        assert_eq!(statuses(dir.path()).await.unwrap()[0].state, "removed");
    }

    #[tokio::test]
    async fn crash_after_intent_resumes_signing_the_original_body() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let body = MachineUnbound {
            user: UserId([7; 32]),
            machine: MachineId([8; 32]),
            effective_at: 33,
            compromised_from: Some(30),
        };
        create_intent(dir.path(), &body, &["peer".into()])
            .await
            .unwrap();
        let machine = serde_json::to_string(&body.machine).unwrap();
        let encoded = serde_json::to_string(&body).unwrap();
        let signed = sign_pending(dir.path(), &machine, &encoded, |body| async move {
            Ok(SignedBody {
                body,
                signer: PublicKey([9; 32]),
                sig: [0; 64],
            })
        })
        .await
        .unwrap();
        assert_eq!(signed.body, body);
        let restored = statuses(dir.path()).await.unwrap();
        assert_eq!(restored[0].state, "removing");
        assert_eq!(restored[0].pending_peers, ["peer"]);
    }
}
