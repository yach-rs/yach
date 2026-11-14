//! Receiver-side delegation controls; callers execute these outside the Project actor.

use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{
    AbortInput, CreateFlowInput, FlowError, FlowExecutionId, FlowExecutionSnapshot, FlowId, ListActiveExecutionsInput,
    ListTerminalExecutionsInput, StartInput, dispatch_abort, dispatch_create_flow, dispatch_list_active_executions,
    dispatch_list_terminal_executions, dispatch_start,
};
use aves::machine::ContentPeer;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::launch::{fetch_launch_parent, prepare_workspace_intent, validate_manifest};
use super::{
    DelegationError, DelegationManifest, DelegationPhase, DelegationRecord, adopt_terminal, advance, create,
    read as read_record,
};
use crate::project::messages::LandingOutcome;
use crate::project::transfer::PublishedRepositoryPack;
use crate::project::workspace::{ExecutionLandingRequest, WorkspaceIntent};
use crate::project::{ProjectError, actor::land_execution};
use crate::utils::database::open_local_db;

const ACKNOWLEDGE_RESULT: &str = include_str!("queries/result_acknowledge.sql");

static PREPARE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn journal_error(error: DelegationError) -> ProjectError {
    match error {
        DelegationError::Project(source) => source,
        DelegationError::NotFound => ProjectError::NotFound,
        error => ProjectError::DelegationJournal(Box::new(error)),
    }
}

/// Read only a record owned by the authenticated controller.
pub(in crate::project) async fn read(
    config_dir: &Path,
    controller: &MachineIssuerId,
    id: Uuid,
) -> Result<DelegationRecord, ProjectError> {
    let record = read_record(config_dir, id)
        .await
        .map_err(journal_error)?
        .ok_or(ProjectError::NotFound)?;
    if &record.manifest.controller != controller {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    Ok(record)
}

/// Accept an idempotent acknowledgement only for the controller's published result.
pub(in crate::project) async fn acknowledge_result(
    config_dir: &Path,
    controller: &MachineIssuerId,
    id: Uuid,
) -> Result<DelegationRecord, ProjectError> {
    let record = read(config_dir, controller, id).await?;
    if record.result.is_none() || !matches!(record.phase, DelegationPhase::Finished | DelegationPhase::Landed) {
        return Err(ProjectError::TaskDataInvalid);
    }
    let database = open_local_db(config_dir).await?;
    if connect_database(&database)
        .await?
        .execute(ACKNOWLEDGE_RESULT, (id.to_string(),))
        .await?
        != 1
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    Ok(record)
}

/// Adopt only one distinct execution; an absent or ambiguous result remains unknown.
fn unique_execution(
    flow_id: FlowId,
    snapshots: impl IntoIterator<Item = FlowExecutionSnapshot>,
) -> Result<FlowExecutionId, ProjectError> {
    let mut executions = snapshots
        .into_iter()
        .filter(|snapshot| snapshot.flow_id == flow_id)
        .map(|snapshot| snapshot.execution_id)
        .collect::<Vec<_>>();
    executions.sort_by_key(|execution| execution.to_string());
    executions.dedup();
    if executions.len() != 1 {
        return Err(ProjectError::StartOutcomeUnknown);
    }
    Ok(executions[0])
}

async fn reconcile_start(
    config_dir: &Path,
    context: &BusRpcContext,
    id: Uuid,
    flow_id: FlowId,
) -> Result<DelegationRecord, ProjectError> {
    let active = dispatch_list_active_executions(context, ListActiveExecutionsInput {})
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    let terminal = dispatch_list_terminal_executions(context, ListTerminalExecutionsInput {})
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    let execution = unique_execution(flow_id, active.executions.into_iter().chain(terminal.executions))?;
    adopt_terminal(config_dir, id, flow_id, execution)
        .await
        .map_err(journal_error)?;
    read_record(config_dir, id)
        .await
        .map_err(journal_error)?
        .ok_or(ProjectError::NotFound)
}

/// Persist the launch and prepare its parent and workspace before the single start attempt.
pub(in crate::project) async fn delegate(
    config_dir: &Path,
    context: &BusRpcContext,
    controller: &MachineIssuerId,
    id: Uuid,
    manifest: DelegationManifest,
    transfer_id: Uuid,
    descriptor: PublishedRepositoryPack,
) -> Result<DelegationRecord, ProjectError> {
    validate_manifest(context, &manifest, true)
        .await
        .map_err(|error| ProjectError::DelegationPreparation(Box::new(error)))?;
    if &manifest.controller != controller {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    if descriptor.delegation_id != id
        || descriptor.transfer_id != transfer_id
        || !manifest
            .transfer_grants
            .iter()
            .any(|grant| grant.transfer_id == transfer_id && grant.requester == manifest.executor)
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let record = create(config_dir, id, &manifest)
        .await
        .map_err(journal_error)?;
    if record.phase == DelegationPhase::Failed {
        return Err(ProjectError::ManifestRejected);
    }
    if record.phase == DelegationPhase::StartAttempted {
        return reconcile_start(config_dir, context, id, record.manifest.flow_id).await;
    }
    if record.phase != DelegationPhase::Prepared {
        return Ok(record);
    }
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::DelegationMachine(Box::new(error)))?;
    let peer = controller
        .to_string()
        .parse()
        .map_err(|_| ProjectError::PeerIdentityMismatch)?;
    fetch_launch_parent(
        config_dir,
        context,
        &status.status.transport_identity,
        ContentPeer(peer),
        id,
        transfer_id,
        descriptor,
    )
    .await
    .map_err(|error| ProjectError::DelegationPreparation(Box::new(error)))?;
    let intent = prepare_workspace_intent(config_dir, &status.status.transport_identity, id, transfer_id)
        .await
        .map_err(|error| ProjectError::DelegationPreparation(Box::new(error)))?;
    let guard = PREPARE_LOCK.lock().await;
    if let Some(existing) = WorkspaceIntent::load(config_dir, manifest.flow_id).await? {
        if existing != intent {
            return Err(ProjectError::TaskDataInvalid);
        }
    } else {
        WorkspaceIntent::save(config_dir, intent).await?;
    }
    advance(
        config_dir,
        id,
        DelegationPhase::Prepared,
        DelegationPhase::StartAttempted,
        None,
    )
    .await
    .map_err(journal_error)?;
    drop(guard);
    if let Err(error) = dispatch_create_flow(
        context,
        CreateFlowInput {
            flow: manifest.definition,
        },
    )
    .await
    {
        if matches!(
            error,
            FlowError::Graph(_) | FlowError::UnregisteredNodeKind(_) | FlowError::Workspace(_)
        ) {
            advance(
                config_dir,
                id,
                DelegationPhase::StartAttempted,
                DelegationPhase::Failed,
                None,
            )
            .await
            .map_err(journal_error)?;
            return Err(ProjectError::ManifestRejected);
        }
        return reconcile_start(config_dir, context, id, manifest.flow_id).await;
    }
    match dispatch_start(
        context,
        StartInput {
            flow_id: manifest.flow_id,
            pulse: serde_json::Value::Null,
            automatic: false,
            invocation_kind: Default::default(),
        },
    )
    .await
    {
        Ok(started) => {
            adopt_terminal(config_dir, id, manifest.flow_id, started.execution_id)
                .await
                .map_err(journal_error)?;
            read_record(config_dir, id)
                .await
                .map_err(journal_error)?
                .ok_or(ProjectError::NotFound)
        }
        Err(FlowError::Graph(_) | FlowError::UnregisteredNodeKind(_)) => {
            advance(
                config_dir,
                id,
                DelegationPhase::StartAttempted,
                DelegationPhase::Failed,
                None,
            )
            .await
            .map_err(journal_error)?;
            Err(ProjectError::ManifestRejected)
        }
        Err(_) => reconcile_start(config_dir, context, id, manifest.flow_id).await,
    }
}

/// Abort only the execution adopted by this controller's journal.
pub(in crate::project) async fn interrupt(
    config_dir: &Path,
    context: &BusRpcContext,
    controller: &MachineIssuerId,
    id: Uuid,
) -> Result<DelegationRecord, ProjectError> {
    let record = read(config_dir, controller, id).await?;
    let execution_id = record
        .execution_id
        .ok_or(ProjectError::StartOutcomeUnknown)?;
    if record.phase == DelegationPhase::Running {
        dispatch_abort(context, AbortInput { execution_id })
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    }
    Ok(record)
}

/// Land only after Flow's durable terminal listing confirms the adopted execution.
pub(in crate::project) async fn land(
    config_dir: &Path,
    context: &BusRpcContext,
    sender: Option<mpsc::Sender<ExecutionLandingRequest>>,
    controller: &MachineIssuerId,
    id: Uuid,
    decision: LandingOutcome,
) -> Result<DelegationRecord, ProjectError> {
    let mut record = read(config_dir, controller, id).await?;
    let execution_id = record
        .execution_id
        .ok_or(ProjectError::StartOutcomeUnknown)?;
    if record.phase == DelegationPhase::Running {
        let terminal = dispatch_list_terminal_executions(context, ListTerminalExecutionsInput {})
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?;
        if !terminal
            .executions
            .iter()
            .any(|snapshot| snapshot.flow_id == record.manifest.flow_id && snapshot.execution_id == execution_id)
        {
            return Err(ProjectError::TaskDataInvalid);
        }
        return Err(ProjectError::StartOutcomeUnknown);
    }
    if matches!(record.phase, DelegationPhase::Finished | DelegationPhase::Landed) {
        land_execution(sender, execution_id, decision).await?;
        if record.phase == DelegationPhase::Finished {
            record = advance(
                config_dir,
                id,
                DelegationPhase::Finished,
                DelegationPhase::Landed,
                Some(execution_id),
            )
            .await
            .map_err(journal_error)?;
        }
    }
    Ok(record)
}

#[cfg(test)]
mod tests {
    use aves::flow::{FlowExecutionId, FlowExecutionSnapshot, FlowId};
    use serde_json::json;
    use uuid::Uuid;

    use super::unique_execution;
    use crate::project::ProjectError;

    #[test]
    fn reconciliation_requires_one_distinct_matching_execution() {
        let flow = FlowId(Uuid::from_u128(12));
        let execution = FlowExecutionId(Uuid::from_u128(13));
        let snapshot: FlowExecutionSnapshot = serde_json::from_value(json!({
            "execution_id": execution, "flow_id": flow, "revision": 1,
            "status": "active", "started_at": "2026-01-01T00:00:00Z",
            "completed_at": null, "error": null
        }))
        .unwrap();
        assert_eq!(unique_execution(flow, [snapshot.clone(), snapshot]).unwrap(), execution);
        assert!(matches!(
            unique_execution(flow, []),
            Err(ProjectError::StartOutcomeUnknown)
        ));
    }

    #[tokio::test]
    async fn acknowledgement_is_retryable_only_after_result_publication() {
        use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
        use aves::utils::database::connect_database;
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute(
            "INSERT INTO project_delegations (id, manifest, phase) VALUES ('d', '{}', 'running')",
            (),
        )
        .await
        .unwrap();
        assert_eq!(
            conn.execute(super::ACKNOWLEDGE_RESULT, ("d",))
                .await
                .unwrap(),
            0
        );
        conn.execute(
            "UPDATE project_delegations SET phase = 'finished', result_descriptor_json = 'descriptor' WHERE id = 'd'",
            (),
        )
        .await
        .unwrap();
        assert_eq!(
            conn.execute(super::ACKNOWLEDGE_RESULT, ("d",))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            conn.execute(super::ACKNOWLEDGE_RESULT, ("d",))
                .await
                .unwrap(),
            1
        );
    }
}
