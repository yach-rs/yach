//! Controller-side reconciliation of immutable remote result packs.

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::coordination::{CoordinationExecutionId, RecordHash};
use aves::flow::{FlowExecutionId, FlowId};
use aves::machine::ContentPeer;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use gix::ObjectId;
use uuid::Uuid;

use super::client::{DelegationClientError, DelegationPeer};
use super::{DelegationPhase, DelegationRecord, DelegationResult, read, read_terminal_evidence};
use crate::coordination::{ExecutionCancelled, ExecutionLanded, SignableMachineRecord};
use crate::project::ProjectError;
use crate::project::messages::{
    AcknowledgeDelegationResultInput, DelegatedDisposition, DelegatedStageLandedOutput, LandDelegationInput,
    LandingOutcome, ReadDelegationInput,
};
use crate::project::transfer::{FetchPackRequest, fetch_from_peer};
use crate::project::workspace::{WorkspaceError, YachWorkspaceHook};
use crate::utils::database::open_local_db;

#[cfg(test)]
const PREPARE: &str = include_str!("queries/result_prepare.sql");
const PREPARE_TERMINAL: &str = include_str!("queries/result_prepare_terminal.sql");
const READ: &str = include_str!("queries/result_read.sql");
const PENDING: &str = include_str!("queries/result_pending.sql");
const DONE: &str = include_str!("queries/result_done.sql");
const UNPREPARED: &str = include_str!("queries/result_unprepared.sql");
const ACK_LOCAL: &str = include_str!("queries/result_acknowledge_local.sql");

/// Read-only review is unavailable until a remote checkpoint operation exists.
pub(crate) enum ReviewSnapshot {
    Unavailable,
}

pub(in crate::project) struct LandedDispositionWork<'a> {
    pub(in crate::project) peer: Option<&'a DelegationPeer>,
    pub(in crate::project) executor: MachineIssuerId,
    pub(in crate::project) controller: MachineIssuerId,
    pub(in crate::project) delegation_id: Uuid,
    pub(in crate::project) execution_id: FlowExecutionId,
    pub(in crate::project) decision: LandingOutcome,
    pub(in crate::project) disposition: DelegatedDisposition,
    pub(in crate::project) hook: Option<&'a YachWorkspaceHook>,
}

/// Forwards the controller's frozen disposition and persists the executor's returned signature.
pub(in crate::project) async fn forward_landed_disposition(
    work: LandedDispositionWork<'_>,
) -> Result<DelegatedStageLandedOutput, ProjectError> {
    let LandedDispositionWork {
        peer,
        executor,
        controller,
        delegation_id,
        execution_id,
        decision,
        disposition,
        hook,
    } = work;
    let hook = hook.ok_or(ProjectError::RemoteUnavailable)?;
    let decision_matches_disposition = matches!(
        (&disposition, decision),
        (DelegatedDisposition::Accepted { .. }, LandingOutcome::Accepted)
            | (DelegatedDisposition::Cancelled { .. }, LandingOutcome::Discarded)
    );
    if !decision_matches_disposition {
        return Err(ProjectError::TaskDataInvalid);
    }
    let record = delegated_machine_record(execution_id, disposition.clone())?;
    let Some(peer) = peer else {
        hook.record_executor_signing_pending(execution_id, decision)
            .await?;
        return Err(ProjectError::RemoteUnavailable);
    };
    let output = match peer
        .land_delegation(
            executor,
            LandDelegationInput {
                controller,
                delegation_id,
                decision,
                disposition,
            },
        )
        .await
    {
        Ok(output) if output.signed_effect.is_some() => output,
        Ok(_) => {
            hook.record_executor_signing_pending(execution_id, decision)
                .await?;
            return Err(ProjectError::RemoteUnavailable);
        }
        Err(DelegationClientError::RemoteUnavailable | DelegationClientError::Remote(_)) => {
            hook.record_executor_signing_pending(execution_id, decision)
                .await?;
            return Err(ProjectError::RemoteUnavailable);
        }
        Err(error) => return Err(ProjectError::DelegationResult(Box::new(error))),
    };
    hook.accept_executor_signed_effect(
        execution_id,
        record,
        output
            .signed_effect
            .clone()
            .ok_or(ProjectError::TaskDataInvalid)?,
    )
    .await?;
    Ok(output)
}

pub(in crate::project) fn delegated_machine_record(
    execution_id: FlowExecutionId,
    disposition: DelegatedDisposition,
) -> Result<SignableMachineRecord, WorkspaceError> {
    match disposition {
        DelegatedDisposition::Accepted {
            blob_uri,
            blob_hash,
            schema_version,
        } => {
            if blob_uri != crate::project::workspace::canonical_execution_blob_uri(&blob_hash.0) {
                return Err(WorkspaceError::JobRecordDescriptorInvalid);
            }
            Ok(SignableMachineRecord::ExecutionLanded(ExecutionLanded {
                execution_id: CoordinationExecutionId(execution_id),
                blob_uri,
                blob_hash,
                decoding_schema_version: schema_version,
            }))
        }
        DelegatedDisposition::Cancelled {
            retained_hash,
            discard_after,
            expires_at,
        } => {
            if expires_at < discard_after {
                return Err(WorkspaceError::JobRecordDescriptorInvalid);
            }
            Ok(SignableMachineRecord::ExecutionCancelled(ExecutionCancelled {
                execution_id: CoordinationExecutionId(execution_id),
                record_hash: RecordHash(retained_hash.0),
                discarded_at: discard_after,
                expires_at,
            }))
        }
    }
}

/// Verify the controller can read the remote delegation without implying a snapshot exists.
pub(crate) async fn review_snapshot(
    peer: &DelegationPeer,
    executor: MachineIssuerId,
    controller: MachineIssuerId,
    id: Uuid,
) -> Result<ReviewSnapshot, super::client::DelegationClientError> {
    peer.read_delegation(
        executor,
        ReadDelegationInput {
            controller,
            delegation_id: id,
        },
    )
    .await?;
    Ok(ReviewSnapshot::Unavailable)
}

async fn reconcile_with<F, Fut>(
    config_dir: &Path,
    context: &BusRpcContext,
    controller: &MachineIssuerId,
    id: Uuid,
    read_remote: F,
) -> Result<(), ProjectError>
where
    F: Fn(MachineIssuerId, ReadDelegationInput) -> Fut,
    Fut: Future<Output = Result<DelegationRecord, DelegationClientError>>,
{
    let local = read(config_dir, id)
        .await
        .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
        .ok_or(ProjectError::NotFound)?;
    if &local.manifest.controller != controller {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    let remote = read_remote(
        local.manifest.executor.clone(),
        ReadDelegationInput {
            controller: controller.clone(),
            delegation_id: id,
        },
    )
    .await
    .map_err(|error| ProjectError::DelegationResult(Box::new(error)))?;
    if remote.manifest != local.manifest
        || remote.execution_id != local.execution_id
        || local.execution_id.is_none()
        || !matches!(remote.phase, DelegationPhase::Finished | DelegationPhase::Landed)
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let result = remote.result.ok_or(ProjectError::TaskDataInvalid)?;
    prepare(
        config_dir,
        id,
        &local.manifest.project_id,
        local.manifest.flow_id,
        local.execution_id.ok_or(ProjectError::TaskDataInvalid)?,
        &result,
    )
    .await?;
    retry(config_dir, context, controller, id).await
}

async fn prepare(
    config_dir: &Path,
    id: Uuid,
    project: &str,
    flow: FlowId,
    execution: FlowExecutionId,
    result: &DelegationResult,
) -> Result<(), ProjectError> {
    let terminal = result
        .terminal
        .as_ref()
        .ok_or(ProjectError::StartOutcomeUnknown)?;
    if result.descriptor.delegation_id != id
        || !terminal.matches(flow, execution)
        || result.descriptor.transfer_id != result.transfer_id
        || project.is_empty()
        || !project
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        || project.starts_with('.')
        || project.ends_with('.')
        || project.ends_with(".lock")
        || project.contains("..")
        || ObjectId::from_hex(result.commit.as_bytes()).is_err()
        || !capture_matches_commit(result)
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let reference = ["yach/", project, "/delegation/", &id.to_string()].concat();
    let descriptor = serde_json::to_string(&result.descriptor)?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    if connection
        .execute(
            PREPARE_TERMINAL,
            (
                id.to_string(),
                result.commit.as_str(),
                result.transfer_id.to_string(),
                descriptor.as_str(),
                reference.as_str(),
                serde_json::to_string(&execution)?,
                serde_json::to_string(terminal)?,
                result
                    .task_capture
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
            ),
        )
        .await?
        != 1
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let mut rows = connection.query(READ, (id.to_string(),)).await?;
    let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
    if row.get::<Option<String>>(0)?.as_deref() != Some(result.commit.as_str())
        || row.get::<Option<String>>(1)?.as_deref() != Some(result.transfer_id.to_string().as_str())
        || row.get::<Option<String>>(2)?.as_deref() != Some(descriptor.as_str())
        || row.get::<Option<String>>(3)?.as_deref() != Some(reference.as_str())
        || !matches!(row.get::<Option<String>>(4)?.as_deref(), Some("pending" | "done"))
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    if read_terminal_evidence(config_dir, id)
        .await
        .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
        .as_ref()
        != Some(terminal)
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    Ok(())
}

fn capture_matches_commit(result: &DelegationResult) -> bool {
    result
        .task_capture
        .as_ref()
        .is_none_or(|capture| capture.head == result.commit)
}

async fn retry(
    config_dir: &Path,
    context: &BusRpcContext,
    controller: &MachineIssuerId,
    id: Uuid,
) -> Result<(), ProjectError> {
    let record = read(config_dir, id)
        .await
        .map_err(|_| ProjectError::TaskDataInvalid)?
        .ok_or(ProjectError::NotFound)?;
    if &record.manifest.controller != controller {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    let result = record.result.ok_or(ProjectError::TaskDataInvalid)?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(READ, (id.to_string(),)).await?;
    let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
    let reference: String = row
        .get::<Option<String>>(3)?
        .ok_or(ProjectError::TaskDataInvalid)?;
    let effect: String = row
        .get::<Option<String>>(4)?
        .ok_or(ProjectError::TaskDataInvalid)?;
    if effect == "done" {
        return Ok(());
    }
    if effect != "pending" {
        return Err(ProjectError::TaskDataInvalid);
    }
    let expected = ["yach/", &record.manifest.project_id, "/delegation/", &id.to_string()].concat();
    if reference != expected
        || result.descriptor.delegation_id != id
        || result.descriptor.transfer_id != result.transfer_id
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let commit = ObjectId::from_hex(result.commit.as_bytes()).map_err(|_| ProjectError::TaskDataInvalid)?;
    let peer = record
        .manifest
        .executor
        .to_string()
        .parse()
        .map_err(|_| ProjectError::PeerIdentityMismatch)?;
    let descriptor = serde_json::to_string(&result.descriptor)?;
    fetch_from_peer(
        config_dir,
        context,
        FetchPackRequest {
            peer: ContentPeer(peer),
            delegation_id: id,
            transfer_id: result.transfer_id,
            descriptor: result.descriptor,
            wanted: vec![commit],
            target: commit,
            ref_name: reference.clone(),
        },
    )
    .await
    .map_err(|_| ProjectError::TaskDataInvalid)?;
    connection
        .execute(
            DONE,
            (
                id.to_string(),
                result.commit,
                result.transfer_id.to_string(),
                descriptor,
                reference,
            ),
        )
        .await?;
    let mut rows = connection.query(READ, (id.to_string(),)).await?;
    let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
    if row.get::<Option<String>>(4)?.as_deref() != Some("done") {
        return Err(ProjectError::TaskDataInvalid);
    }
    Ok(())
}

async fn acknowledge(
    config_dir: &Path,
    peer: &DelegationPeer,
    controller: &MachineIssuerId,
    id: Uuid,
) -> Result<(), ProjectError> {
    let local = read(config_dir, id)
        .await
        .map_err(|_| ProjectError::TaskDataInvalid)?
        .ok_or(ProjectError::NotFound)?;
    if &local.manifest.controller != controller {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    let result = local.result.as_ref().ok_or(ProjectError::TaskDataInvalid)?;
    let remote = peer
        .acknowledge_result(
            local.manifest.executor.clone(),
            AcknowledgeDelegationResultInput {
                controller: controller.clone(),
                delegation_id: id,
            },
        )
        .await
        .map_err(|_| ProjectError::TaskDataInvalid)?
        .record;
    if remote.manifest != local.manifest
        || remote.execution_id != local.execution_id
        || remote.result.as_ref() != Some(result)
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let database = open_local_db(config_dir).await?;
    let descriptor = serde_json::to_string(&result.descriptor)?;
    if connect_database(&database)
        .await?
        .execute(
            ACK_LOCAL,
            (
                id.to_string(),
                result.commit.as_str(),
                result.transfer_id.to_string(),
                descriptor,
            ),
        )
        .await?
        != 1
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    Ok(())
}

/// Reconcile persisted effects after startup and retry unavailable peers without discarding work.
pub(crate) async fn recover(config_dir: std::path::PathBuf, context: BusRpcContext, peer: Option<DelegationPeer>) {
    loop {
        if let Err(error) = recover_once(&config_dir, &context, peer.as_ref()).await {
            tracing::warn!(%error, "Delegated result recovery failed");
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

async fn recover_once(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
) -> Result<(), ProjectError> {
    let controller = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::TaskDataInvalid)?
        .status
        .transport_identity;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(PENDING, ()).await?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next().await? {
        ids.push(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?);
    }
    for id in ids {
        if let Err(error) = retry(config_dir, context, &controller, id).await {
            tracing::warn!(%id, %error, "Delegated result remains pending");
        } else if let Some(peer) = peer
            && let Err(error) = acknowledge(config_dir, peer, &controller, id).await
        {
            tracing::warn!(%id, %error, "Delegated result acknowledgement remains pending");
        }
    }
    if let Some(peer) = peer {
        recover_unprepared(config_dir, context, &controller, |target, input| async move {
            peer.read_delegation(target, input)
                .await
                .map(|output| output.record)
        })
        .await?;
    }
    Ok(())
}

async fn recover_unprepared<F, Fut>(
    config_dir: &Path,
    context: &BusRpcContext,
    controller: &MachineIssuerId,
    read_remote: F,
) -> Result<(), ProjectError>
where
    F: Fn(MachineIssuerId, ReadDelegationInput) -> Fut,
    Fut: Future<Output = Result<DelegationRecord, DelegationClientError>>,
{
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(UNPREPARED, ()).await?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next().await? {
        ids.push(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?);
    }
    for id in ids {
        let record = read(config_dir, id)
            .await
            .map_err(|_| ProjectError::TaskDataInvalid)?
            .ok_or(ProjectError::NotFound)?;
        if &record.manifest.controller != controller || &record.manifest.executor == controller {
            continue;
        }
        if let Err(error) = reconcile_with(config_dir, context, controller, id, &read_remote).await {
            tracing::warn!(%id, %error, "Delegated result is not yet available");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{DONE, PENDING, PREPARE, READ};
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;
    use aves::utils::database::connect_database;

    #[test]
    fn capture_head_must_equal_published_commit() {
        use crate::project::delegation::{DelegationResult, DelegationTaskCapture};
        use crate::project::transfer::PublishedRepositoryPack;
        use aves::machine::ContentRoot;
        use uuid::Uuid;
        let id = Uuid::new_v4();
        let transfer = Uuid::new_v4();
        let hash = serde_json::from_value(serde_json::json!(blake3::hash(b"result").to_hex().to_string())).unwrap();
        let mut result = DelegationResult {
            commit: "a".repeat(40),
            transfer_id: transfer,
            descriptor: PublishedRepositoryPack {
                delegation_id: id,
                transfer_id: transfer,
                root: ContentRoot::Raw(hash),
                format_version: 1,
                envelopes: Vec::new(),
            },
            terminal: None,
            task_capture: None,
        };
        assert!(super::capture_matches_commit(&result));
        result.task_capture = Some(DelegationTaskCapture {
            ticket_id: "ticket".into(),
            stage_number: 1,
            head: "b".repeat(40),
        });
        assert!(!super::capture_matches_commit(&result));
        result.task_capture.as_mut().unwrap().head = result.commit.clone();
        assert!(super::capture_matches_commit(&result));
    }

    #[tokio::test]
    async fn effect_is_frozen_and_recovered_until_exact_result_is_done() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("INSERT INTO project_delegations (id, manifest, phase, execution_id) VALUES ('d', '{}', 'running', 'execution')", ()).await.unwrap();
        let values = ("d", "abc", "transfer", "descriptor", "yach/p/delegation/d", "execution");
        assert_eq!(connection.execute(PREPARE, values).await.unwrap(), 1);
        let mut phases = connection
            .query("SELECT phase FROM project_delegations WHERE id = 'd'", ())
            .await
            .unwrap();
        assert_eq!(
            phases
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "finished"
        );
        assert_eq!(
            connection
                .execute(
                    PREPARE,
                    (
                        "d",
                        "other",
                        "transfer",
                        "descriptor",
                        "yach/p/delegation/d",
                        "execution"
                    )
                )
                .await
                .unwrap(),
            0
        );
        let mut pending = connection.query(PENDING, ()).await.unwrap();
        assert_eq!(
            pending
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "d"
        );
        assert_eq!(
            connection
                .execute(DONE, ("d", "other", "transfer", "descriptor", "yach/p/delegation/d"))
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            connection
                .execute(DONE, ("d", "abc", "transfer", "descriptor", "yach/p/delegation/d"))
                .await
                .unwrap(),
            1
        );
        let mut row = connection.query(READ, ("d",)).await.unwrap();
        assert_eq!(row.next().await.unwrap().unwrap().get::<String>(4).unwrap(), "done");
        let mut pending = connection.query(PENDING, ()).await.unwrap();
        assert_eq!(
            pending
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "d"
        );
        drop(pending);
        assert_eq!(
            connection
                .execute(super::ACK_LOCAL, ("d", "abc", "transfer", "descriptor"))
                .await
                .unwrap(),
            1
        );
        let mut pending = connection.query(PENDING, ()).await.unwrap();
        assert!(pending.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn failed_remote_read_leaves_running_delegation_unmodified() {
        use super::super::client::DelegationClientError;
        use super::super::{DelegationManifest, DelegationPhase, advance, create, read};
        use aves::auth::{Jwt, MachineIssuerId};
        use aves::bus::BusRpcContext;
        use aves::flow::{FlowDefinition, FlowExecutionId, FlowId};
        use aves::utils::test_support::MockBus;
        use serde_json::json;
        use uuid::Uuid;

        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
        let executor = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
        let flow_id = FlowId(Uuid::from_u128(1));
        let id = Uuid::from_u128(3);
        let graph = json!({"version": 1, "root": {"type": "Leaf", "node": {
            "node_kind": "EchoNode", "id": Uuid::from_u128(2), "label": "echo",
            "constraints": {"runtime": {}, "capabilities": []},
            "data_space": {"code_paths": [], "state_paths": []},
            "configuration": {}, "inputs": [], "outputs": []
        }}});
        let manifest = DelegationManifest {
            purpose: Default::default(),
            project_id: "project".into(),
            controller: controller.clone(),
            executor,
            flow_id,
            base_commit: "a".repeat(40),
            interactive_launch: None,
            interactive_subject: None,
            interactive_initial_prompt: None,
            session_name: None,
            transfer_grants: vec![],
            definition: FlowDefinition {
                flow_id,
                name: "child".into(),
                revision: 1,
                graph: serde_json::from_value(graph).unwrap(),
                blackboard_defaults: json!({}),
                editor_metadata: json!({}),
                automatic_enabled: true,
                workspace_mappings: vec![],
            },
        };
        create(dir.path(), id, &manifest).await.unwrap();
        advance(
            dir.path(),
            id,
            DelegationPhase::Prepared,
            DelegationPhase::StartAttempted,
            None,
        )
        .await
        .unwrap();
        advance(
            dir.path(),
            id,
            DelegationPhase::StartAttempted,
            DelegationPhase::Running,
            Some(FlowExecutionId(Uuid::from_u128(4))),
        )
        .await
        .unwrap();
        let (sender, _bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
        let calls = std::sync::atomic::AtomicUsize::new(0);
        super::recover_unprepared(dir.path(), &context, &controller, |_, _| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async { Err(DelegationClientError::RemoteUnavailable) }
        })
        .await
        .unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            read(dir.path(), id).await.unwrap().unwrap().phase,
            DelegationPhase::Running
        );
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection.query(READ, (id.to_string(),)).await.unwrap();
        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<Option<String>>(4)
                .unwrap(),
            None
        );
    }
}
