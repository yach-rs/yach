use std::collections::HashSet;
use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::coordination::MachineId;
use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use uuid::Uuid;

use super::{
    AuthorizedPackGrant, DelegationError, DelegationManifest, DelegationPhase, DelegationRecord, DelegationResult,
    DelegationTerminalEvidence, RecordReadGrant,
};
use crate::project::ProjectError;
use crate::utils::database::open_local_db;

const CREATE: &str = include_str!("queries/create.sql");
const READ: &str = include_str!("queries/read.sql");
const ADVANCE: &str = include_str!("queries/advance.sql");
const READ_GRANTS: &str = include_str!("queries/read_grants.sql");
const REVOKE_GRANT: &str = include_str!("queries/revoke_grant.sql");
const REMOVED_MACHINE: &str = include_str!("queries/removed_machine.sql");
const MARK_REMOVED: &str = include_str!("queries/mark_removed_machine.sql");
const LIST_DELEGATIONS: &str = include_str!("queries/list_delegation_ids.sql");
const READ_BY_FLOW: &str = include_str!("queries/read_by_flow.sql");
const ADOPT_TERMINAL: &str = include_str!("queries/adopt_terminal.sql");
const TERMINAL_PENDING: &str = include_str!("queries/terminal_pending.sql");
const FIND_BY_EXECUTION: &str = include_str!("queries/find_by_execution.sql");
const MATERIALIZATION_PREPARED: &str = include_str!("queries/materialization_prepared.sql");
const MATERIALIZATION_READY: &str = include_str!("queries/materialization_ready.sql");

/// Durable controller-side materialization facts for one delegation.
pub(in crate::project) struct MaterializationRecord {
    pub(in crate::project) id: Uuid,
    pub(in crate::project) result_effect: Option<String>,
    pub(in crate::project) result_commit: Option<String>,
    pub(in crate::project) local_materialization_phase: String,
    pub(in crate::project) local_ready_root_id: Option<String>,
}

/// Find exactly one delegation for an execution.
pub(in crate::project) async fn find_by_execution(
    config_dir: &Path,
    execution_id: FlowExecutionId,
) -> Result<Option<MaterializationRecord>, DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let execution = serde_json::to_string(&execution_id).map_err(ProjectError::from)?;
    let mut rows = connection
        .query(FIND_BY_EXECUTION, (execution,))
        .await
        .map_err(ProjectError::from)?;
    let Some(row) = rows.next().await.map_err(ProjectError::from)? else {
        return Ok(None);
    };
    let record = MaterializationRecord {
        id: Uuid::parse_str(&row.get::<String>(0).map_err(ProjectError::from)?)
            .map_err(|_| DelegationError::Invalid)?,
        result_effect: row.get(1).map_err(ProjectError::from)?,
        result_commit: row.get(2).map_err(ProjectError::from)?,
        local_materialization_phase: row.get(3).map_err(ProjectError::from)?,
        local_ready_root_id: row.get(4).map_err(ProjectError::from)?,
    };
    if rows.next().await.map_err(ProjectError::from)?.is_some() {
        return Err(DelegationError::Conflict);
    }
    Ok(Some(record))
}

/// Mark unexposed materialization prepared without overwriting a ready workspace.
pub(in crate::project) async fn set_materialization_prepared(
    config_dir: &Path,
    id: Uuid,
) -> Result<(), DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    if connection
        .execute(MATERIALIZATION_PREPARED, (id.to_string(),))
        .await
        .map_err(ProjectError::from)?
        != 1
    {
        return Err(DelegationError::Conflict);
    }
    Ok(())
}

/// Atomically expose a prepared root, preserving an already-ready identity.
pub(in crate::project) async fn set_materialization_ready(
    config_dir: &Path,
    id: Uuid,
    root_id: &str,
) -> Result<(), DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    if connection
        .execute(MATERIALIZATION_READY, (id.to_string(), root_id))
        .await
        .map_err(ProjectError::from)?
        != 1
    {
        return Err(DelegationError::Conflict);
    }
    Ok(())
}

/// Resolve a Flow only if exactly one journal owns it.
pub(crate) async fn read_by_flow(config_dir: &Path, flow_id: FlowId) -> Result<Option<Uuid>, DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let mut rows = connection
        .query(READ_BY_FLOW, (flow_id.to_string(),))
        .await
        .map_err(ProjectError::from)?;
    let Some(row) = rows.next().await.map_err(ProjectError::from)? else {
        return Ok(None);
    };
    let id =
        Uuid::parse_str(&row.get::<String>(0).map_err(ProjectError::from)?).map_err(|_| DelegationError::Invalid)?;
    if rows.next().await.map_err(ProjectError::from)?.is_some() {
        return Err(DelegationError::Conflict);
    }
    Ok(Some(id))
}

/// Adopt an execution once and tolerate a matching already-published result.
pub(crate) async fn adopt_terminal(
    config_dir: &Path,
    id: Uuid,
    flow_id: FlowId,
    execution: FlowExecutionId,
) -> Result<(), DelegationError> {
    if read_by_flow(config_dir, flow_id).await? != Some(id) {
        return Err(DelegationError::Conflict);
    }
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let encoded = serde_json::to_string(&execution).map_err(ProjectError::from)?;
    if connection
        .execute(ADOPT_TERMINAL, (id.to_string(), encoded))
        .await
        .map_err(ProjectError::from)?
        != 1
    {
        let record = read(config_dir, id)
            .await?
            .ok_or(DelegationError::NotFound)?;
        if record.execution_id != Some(execution)
            || !matches!(record.phase, DelegationPhase::Finished | DelegationPhase::Landed)
        {
            return Err(DelegationError::Conflict);
        }
    }
    Ok(())
}

/// Recover adopted terminal executions, including a crash before the first freeze.
pub(crate) async fn terminal_pending(config_dir: &Path) -> Result<Vec<Uuid>, DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let mut rows = connection
        .query(TERMINAL_PENDING, ())
        .await
        .map_err(ProjectError::from)?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next().await.map_err(ProjectError::from)? {
        ids.push(
            Uuid::parse_str(&row.get::<String>(0).map_err(ProjectError::from)?)
                .map_err(|_| DelegationError::Invalid)?,
        );
    }
    Ok(ids)
}

fn validate(manifest: &DelegationManifest) -> Result<(), DelegationError> {
    let valid_commit = |value: &str| {
        value.len() == 40
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    let mut transfers = HashSet::new();
    if manifest.project_id.trim().is_empty()
        || manifest.definition.flow_id != manifest.flow_id
        || !valid_commit(&manifest.base_commit)
        || manifest.transfer_grants.iter().any(|grant| {
            !transfers.insert(grant.transfer_id)
                || grant.authorized_wants.is_empty()
                || grant
                    .authorized_wants
                    .iter()
                    .any(|want| !valid_commit(want))
        })
    {
        return Err(DelegationError::Invalid);
    }
    Ok(())
}

/// Persist before effects; a retry with the same manifest returns the existing record.
pub(crate) async fn create(
    config_dir: &Path,
    delegation_id: Uuid,
    manifest: &DelegationManifest,
) -> Result<DelegationRecord, DelegationError> {
    validate(manifest)?;
    ensure_machine_active(config_dir, &manifest.controller).await?;
    ensure_machine_active(config_dir, &manifest.executor).await?;
    let encoded = serde_json::to_string(manifest).map_err(ProjectError::from)?;
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let changed = connection
        .execute(
            CREATE,
            (
                delegation_id.to_string(),
                encoded,
                manifest.controller.to_string(),
                manifest.executor.to_string(),
            ),
        )
        .await
        .map_err(ProjectError::from)?;
    if changed == 0 {
        ensure_machine_active(config_dir, &manifest.controller).await?;
        ensure_machine_active(config_dir, &manifest.executor).await?;
    }
    let record = read(config_dir, delegation_id)
        .await?
        .ok_or(DelegationError::NotFound)?;
    if record.manifest != *manifest {
        return Err(DelegationError::Conflict);
    }
    Ok(record)
}

/// Refuse use of an issuer whose machine has been removed.
pub(crate) async fn ensure_machine_active(config_dir: &Path, issuer: &MachineIssuerId) -> Result<(), DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let mut rows = connection
        .query(REMOVED_MACHINE, (issuer.to_string(),))
        .await
        .map_err(ProjectError::from)?;
    if rows.next().await.map_err(ProjectError::from)?.is_some() {
        return Err(DelegationError::MachineRemoved);
    }
    Ok(())
}

/// Persist removal before revoking dependent authorizations.
pub(crate) async fn mark_machine_removed(
    config_dir: &Path,
    machine: MachineId,
    issuer: Option<&MachineIssuerId>,
) -> Result<(), DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let machine = serde_json::to_string(&machine).map_err(ProjectError::from)?;
    let changed = connection
        .execute(MARK_REMOVED, (machine, issuer.map(ToString::to_string)))
        .await
        .map_err(ProjectError::from)?;
    if changed != 1 {
        return Err(DelegationError::Conflict);
    }
    Ok(())
}

/// Revoke every journal grant involving the removed issuer.
pub(crate) async fn revoke_machine_readers(config_dir: &Path, issuer: &MachineIssuerId) -> Result<(), DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let mut rows = connection
        .query(LIST_DELEGATIONS, ())
        .await
        .map_err(ProjectError::from)?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next().await.map_err(ProjectError::from)? {
        let manifest: DelegationManifest =
            serde_json::from_str(&row.get::<String>(1).map_err(ProjectError::from)?).map_err(ProjectError::from)?;
        validate(&manifest)?;
        if &manifest.controller == issuer || &manifest.executor == issuer {
            ids.push(
                Uuid::parse_str(&row.get::<String>(0).map_err(ProjectError::from)?)
                    .map_err(|_| DelegationError::Invalid)?,
            );
        }
    }
    drop(rows);
    for id in ids {
        revoke_record_reader(config_dir, id).await?;
    }
    Ok(())
}

/// Read the authoritative persisted launch identity and progress.
pub(crate) async fn read(config_dir: &Path, delegation_id: Uuid) -> Result<Option<DelegationRecord>, DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let mut rows = connection
        .query(READ, (delegation_id.to_string(),))
        .await
        .map_err(ProjectError::from)?;
    let Some(row) = rows.next().await.map_err(ProjectError::from)? else {
        return Ok(None);
    };
    let manifest: DelegationManifest =
        serde_json::from_str(&row.get::<String>(0).map_err(ProjectError::from)?).map_err(ProjectError::from)?;
    validate(&manifest)?;
    let phase = DelegationPhase::parse(&row.get::<String>(1).map_err(ProjectError::from)?)?;
    let execution_id = row
        .get::<Option<String>>(2)
        .map_err(ProjectError::from)?
        .map(|value| serde_json::from_str(&value))
        .transpose()
        .map_err(ProjectError::from)?;
    if matches!(
        phase,
        DelegationPhase::Running | DelegationPhase::Finished | DelegationPhase::Landed
    ) && execution_id.is_none()
    {
        return Err(DelegationError::Invalid);
    }
    let revoked = row.get::<i64>(3).map_err(ProjectError::from)?;
    if revoked != 0 && revoked != 1 {
        return Err(DelegationError::Invalid);
    }
    let commit: Option<String> = row.get(4).map_err(ProjectError::from)?;
    let transfer: Option<String> = row.get(5).map_err(ProjectError::from)?;
    let descriptor: Option<String> = row.get(6).map_err(ProjectError::from)?;
    let terminal: Option<DelegationTerminalEvidence> = row
        .get::<Option<String>>(7)
        .map_err(ProjectError::from)?
        .map(|value| serde_json::from_str(&value))
        .transpose()
        .map_err(ProjectError::from)?;
    if let Some(evidence) = &terminal {
        let execution = execution_id.ok_or(DelegationError::Invalid)?;
        if !evidence.matches(manifest.flow_id, execution) {
            return Err(DelegationError::Conflict);
        }
    }
    let trial_terminal = if matches!(manifest.purpose, super::DelegationPurpose::WorkshopTrial { .. }) {
        terminal.clone()
    } else {
        None
    };
    let result = match (commit, transfer, descriptor) {
        (None, None, None) => None,
        (Some(commit), Some(transfer), Some(descriptor)) => Some(DelegationResult {
            commit,
            transfer_id: Uuid::parse_str(&transfer).map_err(|_| DelegationError::Invalid)?,
            descriptor: serde_json::from_str(&descriptor).map_err(ProjectError::from)?,
            terminal,
            task_capture: row
                .get::<Option<String>>(8)
                .map_err(ProjectError::from)?
                .map(|value| serde_json::from_str(&value))
                .transpose()
                .map_err(ProjectError::from)?,
        }),
        (Some(commit), Some(transfer), None)
            if commit.len() == 40
                && commit
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                && Uuid::parse_str(&transfer).is_ok() =>
        {
            None
        }
        _ => return Err(DelegationError::Invalid),
    };
    Ok(Some(DelegationRecord {
        manifest,
        phase,
        execution_id,
        record_read_revoked: revoked == 1,
        result,
        trial_terminal,
    }))
}

/// Read frozen evidence without inventing an outcome for an incomplete legacy result.
pub(in crate::project) async fn read_terminal_evidence(
    config_dir: &Path,
    delegation_id: Uuid,
) -> Result<Option<DelegationTerminalEvidence>, DelegationError> {
    let record = read(config_dir, delegation_id)
        .await?
        .ok_or(DelegationError::NotFound)?;
    Ok(record.result.and_then(|result| result.terminal))
}

/// Atomically claim the next phase. A failed claim never authorizes an effect or another start.
pub(crate) async fn advance(
    config_dir: &Path,
    delegation_id: Uuid,
    expected: DelegationPhase,
    next: DelegationPhase,
    execution_id: Option<FlowExecutionId>,
) -> Result<DelegationRecord, DelegationError> {
    if !expected.allows(next)
        || (next == DelegationPhase::Running && execution_id.is_none())
        || (next == DelegationPhase::StartAttempted && execution_id.is_some())
    {
        return Err(DelegationError::Invalid);
    }
    let encoded = execution_id
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(ProjectError::from)?;
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let changed = connection
        .execute(
            ADVANCE,
            (delegation_id.to_string(), expected.as_str(), next.as_str(), encoded),
        )
        .await
        .map_err(ProjectError::from)?;
    if changed != 1 {
        return Err(DelegationError::Conflict);
    }
    read(config_dir, delegation_id)
        .await?
        .ok_or(DelegationError::NotFound)
}

/// Resolve only a matching persisted grant; callers must authenticate the requester first.
pub(crate) async fn read_pack_grant(
    config_dir: &Path,
    delegation_id: Uuid,
    transfer_id: Uuid,
    requester: &MachineIssuerId,
) -> Result<AuthorizedPackGrant, DelegationError> {
    let record = read(config_dir, delegation_id)
        .await?
        .ok_or(DelegationError::Unauthorized)?;
    if let Some(grant) = record
        .manifest
        .transfer_grants
        .iter()
        .find(|grant| grant.transfer_id == transfer_id && &grant.requester == requester)
    {
        return Ok(AuthorizedPackGrant {
            project_id: record.manifest.project_id.clone(),
            authorized_wants: grant.authorized_wants.clone(),
            recipient: grant.requester.clone(),
        });
    }
    if requester != &record.manifest.controller {
        return Err(DelegationError::Unauthorized);
    }
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let mut rows = connection
        .query(READ, (delegation_id.to_string(),))
        .await
        .map_err(ProjectError::from)?;
    let row = rows
        .next()
        .await
        .map_err(ProjectError::from)?
        .ok_or(DelegationError::Unauthorized)?;
    let commit: Option<String> = row.get(4).map_err(ProjectError::from)?;
    let transfer: Option<String> = row.get(5).map_err(ProjectError::from)?;
    if transfer.as_deref() != Some(transfer_id.to_string().as_str()) {
        return Err(DelegationError::Unauthorized);
    }
    let commit = commit.ok_or(DelegationError::Unauthorized)?;
    Ok(AuthorizedPackGrant {
        project_id: record.manifest.project_id,
        authorized_wants: vec![commit],
        recipient: requester.clone(),
    })
}

/// Irreversibly withdraw this delegation's record-read grant.
pub(crate) async fn revoke_record_reader(config_dir: &Path, delegation_id: Uuid) -> Result<(), DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    connection
        .execute(REVOKE_GRANT, (delegation_id.to_string(),))
        .await
        .map_err(ProjectError::from)?;
    if read(config_dir, delegation_id).await?.is_none() {
        return Err(DelegationError::NotFound);
    }
    Ok(())
}

/// Authorize a controller for one exact project and adopted execution.
pub(crate) async fn authorize_record_reader(
    config_dir: &Path,
    project_id: &str,
    execution_id: FlowExecutionId,
    requester: &MachineIssuerId,
) -> Result<RecordReadGrant, DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let mut rows = connection
        .query(READ_GRANTS, ())
        .await
        .map_err(ProjectError::from)?;
    let mut found: Option<RecordReadGrant> = None;
    while let Some(row) = rows.next().await.map_err(ProjectError::from)? {
        let manifest: DelegationManifest =
            serde_json::from_str(&row.get::<String>(0).map_err(ProjectError::from)?).map_err(ProjectError::from)?;
        validate(&manifest)?;
        let phase = DelegationPhase::parse(&row.get::<String>(1).map_err(ProjectError::from)?)?;
        let stored = row
            .get::<Option<String>>(2)
            .map_err(ProjectError::from)?
            .map(|value| serde_json::from_str::<FlowExecutionId>(&value))
            .transpose()
            .map_err(ProjectError::from)?;
        let revoked = row.get::<i64>(3).map_err(ProjectError::from)?;
        if revoked != 0 && revoked != 1 {
            return Err(DelegationError::Invalid);
        }
        if revoked == 1
            || manifest.project_id != project_id
            || &manifest.controller != requester
            || stored != Some(execution_id)
            || !matches!(
                phase,
                DelegationPhase::Running | DelegationPhase::Finished | DelegationPhase::Landed
            )
        {
            continue;
        }
        let grant = RecordReadGrant {
            controller: manifest.controller,
            executor: manifest.executor,
        };
        if found.as_ref().is_some_and(|existing| *existing != grant) {
            return Err(DelegationError::Conflict);
        }
        found = Some(grant);
    }
    found.ok_or(DelegationError::Unauthorized)
}

/// List executor identities with an unrevoked adopted execution for this controller and project.
pub(crate) async fn authorized_executors(
    config_dir: &Path,
    project_id: &str,
    controller: &MachineIssuerId,
) -> Result<Vec<MachineIssuerId>, DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let mut rows = connection
        .query(READ_GRANTS, ())
        .await
        .map_err(ProjectError::from)?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await.map_err(ProjectError::from)? {
        let manifest: DelegationManifest =
            serde_json::from_str(&row.get::<String>(0).map_err(ProjectError::from)?).map_err(ProjectError::from)?;
        validate(&manifest)?;
        let phase = DelegationPhase::parse(&row.get::<String>(1).map_err(ProjectError::from)?)?;
        let execution = row
            .get::<Option<String>>(2)
            .map_err(ProjectError::from)?
            .map(|value| serde_json::from_str::<FlowExecutionId>(&value))
            .transpose()
            .map_err(ProjectError::from)?;
        let revoked = row.get::<i64>(3).map_err(ProjectError::from)?;
        if revoked != 0 && revoked != 1 {
            return Err(DelegationError::Invalid);
        }
        if revoked == 0
            && manifest.project_id == project_id
            && &manifest.controller == controller
            && execution.is_some()
            && matches!(
                phase,
                DelegationPhase::Running | DelegationPhase::Finished | DelegationPhase::Landed
            )
            && !result.contains(&manifest.executor)
        {
            result.push(manifest.executor);
        }
    }
    Ok(result)
}

/// List controllers with an unrevoked adopted execution in the local journal.
pub(crate) async fn authorized_controllers(config_dir: &Path) -> Result<Vec<MachineIssuerId>, DelegationError> {
    let database = open_local_db(config_dir)
        .await
        .map_err(ProjectError::from)?;
    let connection = connect_database(&database)
        .await
        .map_err(ProjectError::from)?;
    let mut rows = connection
        .query(READ_GRANTS, ())
        .await
        .map_err(ProjectError::from)?;
    let mut controllers = Vec::new();
    while let Some(row) = rows.next().await.map_err(ProjectError::from)? {
        let manifest: DelegationManifest =
            serde_json::from_str(&row.get::<String>(0).map_err(ProjectError::from)?).map_err(ProjectError::from)?;
        validate(&manifest)?;
        let phase = DelegationPhase::parse(&row.get::<String>(1).map_err(ProjectError::from)?)?;
        let execution = row
            .get::<Option<String>>(2)
            .map_err(ProjectError::from)?
            .map(|value| serde_json::from_str::<FlowExecutionId>(&value))
            .transpose()
            .map_err(ProjectError::from)?;
        let revoked = row.get::<i64>(3).map_err(ProjectError::from)?;
        if revoked != 0 && revoked != 1 {
            return Err(DelegationError::Invalid);
        }
        if revoked == 0
            && execution.is_some()
            && matches!(
                phase,
                DelegationPhase::Running | DelegationPhase::Finished | DelegationPhase::Landed
            )
            && !controllers.contains(&manifest.controller)
        {
            controllers.push(manifest.controller);
        }
    }
    Ok(controllers)
}

#[cfg(test)]
mod tests {
    use aves::auth::MachineIssuerId;
    use aves::flow::{FlowDefinition, FlowExecutionId, FlowId};
    use serde_json::json;
    use uuid::Uuid;

    use super::{
        adopt_terminal, advance, authorize_record_reader, authorized_executors, create, ensure_machine_active,
        mark_machine_removed, read, read_by_flow, read_pack_grant, revoke_machine_readers, revoke_record_reader,
        terminal_pending,
    };
    use crate::project::delegation::{DelegationError, DelegationManifest, DelegationPhase, TransferGrant};
    use crate::utils::migrations::apply_all_migrations;

    fn fixture() -> DelegationManifest {
        let flow_id = FlowId(Uuid::from_u128(1));
        let graph = json!({"version": 1, "root": {"type": "Leaf", "node": {
            "node_kind": "EchoNode", "id": Uuid::from_u128(2), "label": "echo",
            "constraints": {"runtime": {}, "capabilities": []},
            "data_space": {"code_paths": [], "state_paths": []},
            "configuration": {}, "inputs": [], "outputs": []
        }}});
        DelegationManifest {
            purpose: Default::default(),
            project_id: "project".into(),
            controller: MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()),
            executor: MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public()),
            flow_id,
            base_commit: "a".repeat(40),
            definition: FlowDefinition {
                flow_id,
                name: "child".into(),
                revision: 1,
                graph: serde_json::from_value(graph).unwrap(),
                blackboard_defaults: json!({}),
                editor_metadata: json!({}),
                automatic_enabled: true,
                workspace_mappings: Vec::new(),
            },
            interactive_launch: None,
            interactive_subject: None,
            interactive_initial_prompt: None,
            session_name: None,
            transfer_grants: vec![TransferGrant {
                transfer_id: Uuid::from_u128(3),
                requester: MachineIssuerId::from(iroh::SecretKey::from_bytes(&[3; 32]).public()),
                authorized_wants: vec!["b".repeat(40)],
            }],
        }
    }

    #[tokio::test]
    async fn terminal_adopts_before_start_reply_and_is_retryable() {
        use crate::utils::database::open_local_db;
        use aves::utils::database::connect_database;
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::new_v4();
        let manifest = fixture();
        let execution = FlowExecutionId(Uuid::new_v4());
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
        assert_eq!(read_by_flow(dir.path(), manifest.flow_id).await.unwrap(), Some(id));
        adopt_terminal(dir.path(), id, manifest.flow_id, execution)
            .await
            .unwrap();
        adopt_terminal(dir.path(), id, manifest.flow_id, execution)
            .await
            .unwrap();
        assert!(
            adopt_terminal(dir.path(), id, manifest.flow_id, FlowExecutionId(Uuid::new_v4()))
                .await
                .is_err()
        );
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("INSERT INTO workspace_finished_evidence (execution_id, flow_id, status_json, correlations_json) VALUES (?1, ?2, ?3, ?4)",
            (execution.to_string(), manifest.flow_id.to_string(), "\"succeeded\"", "[]")).await.unwrap();
        assert_eq!(terminal_pending(dir.path()).await.unwrap(), vec![id]);
        assert_eq!(terminal_pending(dir.path()).await.unwrap(), vec![id]);
    }

    #[tokio::test]
    async fn removal_rejects_new_grants_and_revokes_both_parties() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let manifest = fixture();
        let controller_grant = Uuid::new_v4();
        let executor_grant = Uuid::new_v4();
        let unrelated_grant = Uuid::new_v4();
        let mut swapped = manifest.clone();
        swapped.controller = manifest.executor.clone();
        swapped.executor = manifest.controller.clone();
        let mut unrelated = manifest.clone();
        unrelated.controller = manifest.transfer_grants[0].requester.clone();
        unrelated.executor = unrelated.controller.clone();
        create(dir.path(), controller_grant, &manifest)
            .await
            .unwrap();
        create(dir.path(), executor_grant, &swapped).await.unwrap();
        create(dir.path(), unrelated_grant, &unrelated)
            .await
            .unwrap();
        mark_machine_removed(
            dir.path(),
            aves::coordination::MachineId([1; 32]),
            Some(&manifest.controller),
        )
        .await
        .unwrap();
        assert!(matches!(
            ensure_machine_active(dir.path(), &manifest.controller).await,
            Err(DelegationError::MachineRemoved)
        ));
        assert!(matches!(
            create(dir.path(), Uuid::new_v4(), &manifest).await,
            Err(DelegationError::MachineRemoved)
        ));
        assert!(matches!(
            create(dir.path(), Uuid::new_v4(), &swapped).await,
            Err(DelegationError::MachineRemoved)
        ));
        revoke_machine_readers(dir.path(), &manifest.controller)
            .await
            .unwrap();
        assert!(
            read(dir.path(), controller_grant)
                .await
                .unwrap()
                .unwrap()
                .record_read_revoked
        );
        assert!(
            read(dir.path(), executor_grant)
                .await
                .unwrap()
                .unwrap()
                .record_read_revoked
        );
        assert!(
            !read(dir.path(), unrelated_grant)
                .await
                .unwrap()
                .unwrap()
                .record_read_revoked
        );
    }

    #[tokio::test]
    async fn removal_between_check_and_insert_blocks_creation() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let manifest = fixture();
        ensure_machine_active(dir.path(), &manifest.controller)
            .await
            .unwrap();
        mark_machine_removed(
            dir.path(),
            aves::coordination::MachineId([9; 32]),
            Some(&manifest.controller),
        )
        .await
        .unwrap();
        let db = crate::utils::database::open_local_db(dir.path())
            .await
            .unwrap();
        let connection = aves::utils::database::connect_database(&db).await.unwrap();
        let changed = connection
            .execute(
                super::CREATE,
                (
                    Uuid::new_v4().to_string(),
                    serde_json::to_string(&manifest).unwrap(),
                    manifest.controller.to_string(),
                    manifest.executor.to_string(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(changed, 0);
    }

    #[tokio::test]
    async fn journal_replays_identity_and_rejects_changed_manifest() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::new_v4();
        let manifest = fixture();
        let first = create(dir.path(), id, &manifest).await.unwrap();
        assert_eq!(create(dir.path(), id, &manifest).await.unwrap(), first);
        let mut changed = manifest.clone();
        changed.base_commit = "c".repeat(40);
        assert!(matches!(
            create(dir.path(), id, &changed).await,
            Err(DelegationError::Conflict)
        ));
        assert_eq!(read(dir.path(), id).await.unwrap().unwrap(), first);
    }

    #[tokio::test]
    async fn interactive_configuration_is_frozen_in_the_manifest() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::new_v4();
        let mut manifest = fixture();
        manifest.interactive_launch = Some(corv::SessionLaunchConfig::default());
        manifest.interactive_subject = Some(crate::ticket::CapabilitySubject::Team("leader".into()));
        create(dir.path(), id, &manifest).await.unwrap();
        let stored = read(dir.path(), id).await.unwrap().unwrap();
        assert!(stored.manifest.interactive_launch.is_some());
        assert_eq!(stored.manifest.interactive_subject, manifest.interactive_subject);
        assert_eq!(stored.manifest, manifest);
    }

    #[tokio::test]
    async fn rejected_manifest_is_durable_and_never_adopts_execution() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::new_v4();
        let manifest = fixture();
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
            DelegationPhase::Failed,
            None,
        )
        .await
        .unwrap();
        let record = read(dir.path(), id).await.unwrap().unwrap();
        assert_eq!(record.phase, DelegationPhase::Failed);
        assert!(record.execution_id.is_none());
        assert!(
            adopt_terminal(dir.path(), id, manifest.flow_id, FlowExecutionId(Uuid::new_v4()))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn start_claim_is_single_use_and_execution_is_immutable() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::new_v4();
        create(dir.path(), id, &fixture()).await.unwrap();
        advance(
            dir.path(),
            id,
            DelegationPhase::Prepared,
            DelegationPhase::StartAttempted,
            None,
        )
        .await
        .unwrap();
        assert!(matches!(
            advance(
                dir.path(),
                id,
                DelegationPhase::Prepared,
                DelegationPhase::StartAttempted,
                None
            )
            .await,
            Err(DelegationError::Conflict)
        ));
        let execution = FlowExecutionId(Uuid::new_v4());
        advance(
            dir.path(),
            id,
            DelegationPhase::StartAttempted,
            DelegationPhase::Running,
            Some(execution),
        )
        .await
        .unwrap();
        assert!(matches!(
            advance(
                dir.path(),
                id,
                DelegationPhase::Running,
                DelegationPhase::Finished,
                Some(FlowExecutionId(Uuid::new_v4()))
            )
            .await,
            Err(DelegationError::Conflict)
        ));
        assert_eq!(
            read(dir.path(), id).await.unwrap().unwrap().execution_id,
            Some(execution)
        );
    }

    #[tokio::test]
    async fn attempted_start_survives_reload_without_authorizing_a_second_start() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::from_u128(100);
        let flow_id = FlowId(Uuid::from_u128(101));
        let execution_id = FlowExecutionId(Uuid::from_u128(102));
        let mut manifest = fixture();
        manifest.flow_id = flow_id;
        manifest.definition.flow_id = flow_id;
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
        let persisted = read(dir.path(), id).await.unwrap().unwrap();
        assert_eq!(persisted.phase, DelegationPhase::StartAttempted);
        assert_eq!(persisted.execution_id, None);
        assert!(matches!(
            advance(
                dir.path(),
                id,
                DelegationPhase::Prepared,
                DelegationPhase::StartAttempted,
                None
            )
            .await,
            Err(DelegationError::Conflict)
        ));

        advance(
            dir.path(),
            id,
            DelegationPhase::StartAttempted,
            DelegationPhase::Running,
            Some(execution_id),
        )
        .await
        .unwrap();
        let adopted = read(dir.path(), id).await.unwrap().unwrap();
        assert_eq!(adopted.manifest.flow_id, flow_id);
        assert_eq!(adopted.execution_id, Some(execution_id));
    }

    #[tokio::test]
    async fn pack_grants_are_bound_to_delegation_transfer_and_requester() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::new_v4();
        let manifest = fixture();
        create(dir.path(), id, &manifest).await.unwrap();
        let grant = &manifest.transfer_grants[0];
        let authorized = read_pack_grant(dir.path(), id, grant.transfer_id, &grant.requester)
            .await
            .unwrap();
        assert_eq!(authorized.project_id, "project");
        assert_eq!(authorized.authorized_wants, vec!["b".repeat(40)]);
        assert_eq!(authorized.recipient, grant.requester);
        assert!(matches!(
            read_pack_grant(dir.path(), id, Uuid::new_v4(), &grant.requester).await,
            Err(DelegationError::Unauthorized)
        ));
        assert!(matches!(
            read_pack_grant(dir.path(), id, grant.transfer_id, &manifest.controller).await,
            Err(DelegationError::Unauthorized)
        ));
    }

    #[tokio::test]
    async fn derived_result_grant_is_bound_to_controller_and_frozen_commit() {
        use crate::utils::database::open_local_db;
        use aves::utils::database::connect_database;

        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::new_v4();
        let manifest = fixture();
        create(dir.path(), id, &manifest).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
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
            Some(execution),
        )
        .await
        .unwrap();
        let transfer = Uuid::new_v4();
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let query = include_str!("queries/result_freeze.sql");
        let execution_json = serde_json::to_string(&execution).unwrap();
        let commit = "c".repeat(40);
        assert_eq!(
            connection
                .execute(
                    query,
                    (
                        id.to_string(),
                        commit.as_str(),
                        transfer.to_string(),
                        execution_json.as_str()
                    )
                )
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            connection
                .execute(
                    query,
                    (
                        id.to_string(),
                        commit.as_str(),
                        Uuid::new_v4().to_string(),
                        execution_json.as_str()
                    )
                )
                .await
                .unwrap(),
            0
        );
        let grant = read_pack_grant(dir.path(), id, transfer, &manifest.controller)
            .await
            .unwrap();
        assert_eq!(grant.authorized_wants, vec![commit]);
        assert!(
            read_pack_grant(dir.path(), id, transfer, &manifest.executor)
                .await
                .is_err()
        );
        assert!(
            read_pack_grant(dir.path(), id, Uuid::new_v4(), &manifest.controller)
                .await
                .is_err()
        );
        assert!(
            read(dir.path(), id)
                .await
                .unwrap()
                .unwrap()
                .result
                .is_none()
        );
        let hash = serde_json::from_value(serde_json::json!(blake3::hash(b"ciphertext").to_hex().to_string())).unwrap();
        let descriptor = crate::project::transfer::PublishedRepositoryPack {
            delegation_id: id,
            transfer_id: transfer,
            root: aves::machine::ContentRoot::Raw(hash),
            format_version: 1,
            envelopes: Vec::new(),
        };
        let encoded = serde_json::to_string(&descriptor).unwrap();
        let publish = include_str!("queries/result_publish.sql");
        assert_eq!(
            connection
                .execute(
                    publish,
                    (id.to_string(), "c".repeat(40), transfer.to_string(), encoded.as_str())
                )
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            connection
                .execute(
                    publish,
                    (id.to_string(), "c".repeat(40), transfer.to_string(), encoded.as_str())
                )
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            read(dir.path(), id)
                .await
                .unwrap()
                .unwrap()
                .result
                .unwrap()
                .transfer_id,
            transfer
        );
        advance(
            dir.path(),
            id,
            DelegationPhase::Running,
            DelegationPhase::Finished,
            Some(execution),
        )
        .await
        .unwrap();
        assert_eq!(
            read(dir.path(), id).await.unwrap().unwrap().phase,
            DelegationPhase::Finished
        );
    }

    #[tokio::test]
    async fn record_read_grants_require_exact_identity_and_respect_revocation() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::new_v4();
        let manifest = fixture();
        let execution = FlowExecutionId(Uuid::new_v4());
        create(dir.path(), id, &manifest).await.unwrap();
        assert!(
            authorized_executors(dir.path(), "project", &manifest.controller)
                .await
                .unwrap()
                .is_empty()
        );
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
            Some(execution),
        )
        .await
        .unwrap();
        let grant = authorize_record_reader(dir.path(), "project", execution, &manifest.controller)
            .await
            .unwrap();
        assert_eq!(grant.executor, manifest.executor);
        assert_eq!(
            authorized_executors(dir.path(), "project", &manifest.controller)
                .await
                .unwrap(),
            vec![manifest.executor.clone()]
        );
        assert!(matches!(
            authorize_record_reader(dir.path(), "other", execution, &manifest.controller).await,
            Err(DelegationError::Unauthorized)
        ));
        assert!(matches!(
            authorize_record_reader(dir.path(), "project", execution, &manifest.executor).await,
            Err(DelegationError::Unauthorized)
        ));
        assert!(matches!(
            authorize_record_reader(
                dir.path(),
                "project",
                FlowExecutionId(Uuid::new_v4()),
                &manifest.controller
            )
            .await,
            Err(DelegationError::Unauthorized)
        ));
        revoke_record_reader(dir.path(), id).await.unwrap();
        assert!(matches!(
            authorize_record_reader(dir.path(), "project", execution, &manifest.controller).await,
            Err(DelegationError::Unauthorized)
        ));
        assert!(
            authorized_executors(dir.path(), "project", &manifest.controller)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
