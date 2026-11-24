//! Verification of durable evidence before a Workshop Bill is awarded.

use std::path::Path;

use async_trait::async_trait;
use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId, FlowInvocationKind};
use aves::utils::database::connect_database;
use corv::{DiscussSessionId, LoadSessionInput, dispatch_load_session};
use uuid::Uuid;

use super::bill_evidence::RoomBillEvidence;
use super::observer::{DispatchFlowCalls, FlowCalls};
use super::records::{BusFinishedWorkSource, FinishedWorkSource, is_own_record};
use super::types::{LaunchType, RoomPayload, WorkshopError};
use crate::project::workspace::{WorkspaceIntent, WorkspaceOwnerKind};
use crate::publishing::{ItemCategory, ListOutcomesInput, OperationRecord, OperationStatus, dispatch_list_outcomes};
use crate::ticket::{ChildSource, SequenceDefinition, TicketDetail, TicketId};
use crate::utils::database::open_local_db;

// --- bill evidence (subtask 14) ---
const REVISION: &str = include_str!("queries/bill_revision.sql");
const PUBLICATION_REVISION: &str = include_str!("queries/bill_publication_revision.sql");
const TASK_ANCHOR: &str = include_str!("queries/bill_task_anchor.sql");
const CONTEXT_USES: &str = include_str!("queries/bill_context_uses.sql");
const TERRAIN_USES: &str = include_str!("queries/bill_terrain_uses.sql");

pub(super) struct SessionEvidence {
    pub(super) first_turn_ms: i64,
    pub(super) completed_turns_ms: Vec<i64>,
}

#[async_trait]
pub(super) trait EvidenceReads: Sync {
    async fn ticket(&self, id: TicketId) -> Result<TicketDetail, WorkshopError>;
    async fn execution(&self, id: FlowExecutionId) -> Result<FlowExecutionSnapshot, WorkshopError>;
    async fn own_execution(&self, project: &str, id: FlowExecutionId) -> Result<bool, WorkshopError>;
    async fn owner(&self, flow: FlowId) -> Result<Option<WorkspaceOwnerKind>, WorkshopError>;
    async fn publication(&self, _ticket: TicketId, _id: Uuid) -> Result<Option<OperationRecord>, WorkshopError> {
        Err(WorkshopError::EvidenceUnavailable)
    }
    async fn session(&self, _id: &str) -> Result<SessionEvidence, WorkshopError> {
        Err(WorkshopError::EvidenceUnavailable)
    }
    async fn terrain_execution(
        &self,
        _project: &str,
        _ticket: &TicketId,
        _stage: u32,
        _flow: FlowId,
        _id: FlowExecutionId,
        _machine: &str,
    ) -> Result<bool, WorkshopError> {
        Err(WorkshopError::EvidenceUnavailable)
    }
}

pub(super) struct BusEvidenceReads<'a> {
    pub(super) config_dir: &'a Path,
    pub(super) bus: &'a BusRpcContext,
}

#[async_trait]
impl EvidenceReads for BusEvidenceReads<'_> {
    async fn session(&self, id: &str) -> Result<SessionEvidence, WorkshopError> {
        let id: DiscussSessionId = id.parse().map_err(|_| WorkshopError::EvidenceUnavailable)?;
        let output = dispatch_load_session(self.bus, LoadSessionInput { discuss_session_id: id })
            .await
            .map_err(|_| WorkshopError::EvidenceUnavailable)?;
        let first_prompt_ms = output
            .session
            .first_prompt_at
            .ok_or(WorkshopError::EvidenceUnavailable)?;
        let first_turn_ms = output
            .turns
            .iter()
            .map(|turn| turn.created_at)
            .min()
            .unwrap_or(first_prompt_ms)
            .min(first_prompt_ms);
        let completed_turns_ms = output
            .turns
            .iter()
            .filter_map(|turn| {
                if turn.role != "assistant" {
                    return None;
                }
                let content: serde_json::Value = serde_json::from_str(&turn.content_json).ok()?;
                (content.get("stopReason")?.as_str()? == "end_turn").then_some(turn.created_at)
            })
            .collect();
        Ok(SessionEvidence {
            first_turn_ms,
            completed_turns_ms,
        })
    }
    async fn terrain_execution(
        &self,
        project: &str,
        ticket: &TicketId,
        stage: u32,
        flow: FlowId,
        id: FlowExecutionId,
        machine: &str,
    ) -> Result<bool, WorkshopError> {
        let source = BusFinishedWorkSource(self.bus);
        let registered = source.projects().await?.iter().any(|p| p == project);
        let machines = source.machines().await?;
        let records = source.executions(project).await?;
        let Some(record) = records.records.iter().find(|r| {
            r.execution_id == id
                && r.flow_id == flow
                && r.ticket_id.as_deref() == Some(ticket.0.as_str())
                && r.stage_number == Some(stage)
        }) else {
            return Ok(false);
        };
        let executor = record.executor.as_ref().unwrap_or(&machines.local);
        if !record.complete
            || executor.to_string() != machine
            || !is_own_record(registered, record.executor.as_ref(), &machines)
        {
            return Ok(false);
        }
        let opened = crate::project::dispatch_open_execution_record(
            self.bus,
            crate::project::OpenExecutionRecordInput {
                project_id: project.to_owned(),
                flow_id: flow,
                execution_id: id,
            },
        )
        .await
        .map_err(|_| WorkshopError::EvidenceUnavailable)?;
        let column = |name: &str| {
            if opened.columns.column_errors.contains_key(name) {
                return None;
            }
            let values = opened.columns.columns.get(name)?;
            if values.len() != 1 {
                return None;
            }
            values[0].as_deref()
        };
        Ok(column("flow_id") == Some(flow.to_string().as_str())
            && column("execution_id") == Some(id.to_string().as_str())
            && column("outcome") == Some("Succeeded"))
    }
    async fn publication(&self, ticket: TicketId, id: Uuid) -> Result<Option<OperationRecord>, WorkshopError> {
        let operations = dispatch_list_outcomes(self.bus, ListOutcomesInput { ticket_id: ticket })
            .await
            .map_err(|_| WorkshopError::EvidenceUnavailable)?
            .operations;
        Ok(operations.into_iter().find(|operation| operation.id == id))
    }
    async fn ticket(&self, id: TicketId) -> Result<TicketDetail, WorkshopError> {
        BusFinishedWorkSource(self.bus).ticket_detail(id).await
    }
    async fn execution(&self, id: FlowExecutionId) -> Result<FlowExecutionSnapshot, WorkshopError> {
        DispatchFlowCalls(self.bus).detail(id).await
    }
    async fn own_execution(&self, project: &str, id: FlowExecutionId) -> Result<bool, WorkshopError> {
        let source = BusFinishedWorkSource(self.bus);
        let registered = source.projects().await?.iter().any(|p| p == project);
        let machines = source.machines().await?;
        let records = source.executions(project).await?;
        Ok(records
            .records
            .iter()
            .any(|r| r.execution_id == id && is_own_record(registered, r.executor.as_ref(), &machines)))
    }
    async fn owner(&self, flow: FlowId) -> Result<Option<WorkspaceOwnerKind>, WorkshopError> {
        Ok(WorkspaceIntent::load(self.config_dir, flow)
            .await
            .map_err(|_| WorkshopError::EvidenceUnavailable)?
            .and_then(|intent| intent.owner.map(|owner| owner.kind)))
    }
}

pub(super) struct VerificationContext<'a> {
    pub(super) config_dir: &'a Path,
    pub(super) reads: &'a dyn EvidenceReads,
}

#[async_trait]
pub(super) trait RoomEvidenceVerifier: Sync {
    async fn verify(&self, ctx: &VerificationContext<'_>, evidence: &RoomBillEvidence) -> Result<(), WorkshopError>;
}

pub(super) struct BillVerifier;

#[async_trait]
impl RoomEvidenceVerifier for BillVerifier {
    async fn verify(&self, ctx: &VerificationContext<'_>, evidence: &RoomBillEvidence) -> Result<(), WorkshopError> {
        match evidence {
            RoomBillEvidence::Stages {
                project_id,
                ticket_id,
                stage,
            } => verify_stages(ctx, project_id, ticket_id.clone(), *stage).await,
            RoomBillEvidence::Tasks {
                project_id,
                task_flow_id,
                execution_id,
            } => verify_tasks(ctx, project_id, *task_flow_id, *execution_id).await,
            RoomBillEvidence::Publication { .. } => verify_publication(ctx, evidence).await,
            RoomBillEvidence::Context { .. } => verify_context(ctx, evidence).await,
            RoomBillEvidence::Terrain { .. } => verify_terrain(ctx, evidence).await,
        }
    }
}

pub(super) async fn verify_stages(
    ctx: &VerificationContext<'_>,
    project: &str,
    ticket: TicketId,
    stage: u32,
) -> Result<(), WorkshopError> {
    let detail = ctx.reads.ticket(ticket.clone()).await?;
    if detail.view.ticket.id != ticket || detail.view.ticket.project_id.0 != project {
        return Err(WorkshopError::EvidenceUnavailable);
    }
    let entry = detail
        .view
        .ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage)
        .ok_or(WorkshopError::EvidenceUnavailable)?;
    let SequenceDefinition::Stage { stage } = &entry.definition else {
        return Err(WorkshopError::EvidenceUnavailable);
    };
    let ChildSource::Pinned {
        definition,
        provenance: Some(provenance),
    } = &stage.child
    else {
        return Err(WorkshopError::EvidenceUnavailable);
    };
    let db = open_local_db(ctx.config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(REVISION, (provenance.work_item_id.to_string(), provenance.revision))
        .await?;
    let row = rows
        .next()
        .await?
        .ok_or(WorkshopError::EvidenceUnavailable)?;
    let RoomPayload::Stages(accepted) = RoomPayload::decode(&row.get::<String>(0)?)? else {
        return Err(WorkshopError::EvidenceUnavailable);
    };
    let launched = serde_json::to_value(definition)?;
    let mut matched = false;
    for step in &accepted.stages {
        matched |= serde_json::to_value(&step.child)? == launched;
    }
    if !matched {
        return Err(WorkshopError::EvidenceUnavailable);
    }
    let id = entry
        .execution_id
        .ok_or(WorkshopError::EvidenceUnavailable)?;
    let execution = ctx.reads.execution(id).await?;
    if entry.child_flow_id != Some(execution.flow_id)
        || execution.execution_id != id
        || !matches!(execution.status, FlowExecutionStatus::Succeeded)
        || ctx.reads.owner(execution.flow_id).await? != Some(WorkspaceOwnerKind::TicketStage)
        || !ctx.reads.own_execution(project, id).await?
    {
        return Err(WorkshopError::EvidenceUnavailable);
    }
    Ok(())
}

pub(super) async fn verify_tasks(
    ctx: &VerificationContext<'_>,
    project: &str,
    flow: FlowId,
    id: FlowExecutionId,
) -> Result<(), WorkshopError> {
    let execution = ctx.reads.execution(id).await?;
    if execution.execution_id != id
        || execution.flow_id != flow
        || !matches!(execution.status, FlowExecutionStatus::Succeeded)
        || !matches!(execution.invocation_kind, FlowInvocationKind::Schedule)
        || !ctx.reads.own_execution(project, id).await?
    {
        return Err(WorkshopError::EvidenceUnavailable);
    }
    let db = open_local_db(ctx.config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(TASK_ANCHOR, (project, LaunchType::TaskFiring.as_str()))
        .await?;
    while let Some(row) = rows.next().await? {
        if LaunchType::from_db(&row.get::<String>(1)?)? != LaunchType::TaskFiring {
            continue;
        }
        let target: serde_json::Value = serde_json::from_str(&row.get::<String>(0)?)?;
        if target
            .get("task_flow_id")
            .and_then(serde_json::Value::as_str)
            == Some(flow.to_string().as_str())
            && target
                .get("flow_revision")
                .and_then(serde_json::Value::as_i64)
                == Some(execution.revision)
        {
            return Ok(());
        }
    }
    Err(WorkshopError::EvidenceUnavailable)
}

pub(super) async fn verify_publication(
    ctx: &VerificationContext<'_>,
    evidence: &RoomBillEvidence,
) -> Result<(), WorkshopError> {
    let RoomBillEvidence::Publication {
        ticket_id,
        operation_id,
    } = evidence
    else {
        return Err(WorkshopError::EvidenceUnavailable);
    };
    let operation = ctx
        .reads
        .publication(ticket_id.clone(), *operation_id)
        .await?
        .ok_or(WorkshopError::EvidenceUnavailable)?;
    let pin = operation
        .workshop_pin_json
        .as_ref()
        .ok_or(WorkshopError::EvidenceUnavailable)?;
    // Every item belongs to the operation's destination; item results have no destination field.
    if operation.id != *operation_id
        || operation.ticket_id.as_ref() != Some(ticket_id)
        || operation.workshop_pin_matched != Some(true)
        || operation.status != OperationStatus::Succeeded
        || operation.destination != pin.destination
        || !operation.result.as_ref().is_some_and(|result| {
            result
                .items
                .iter()
                .any(|item| item.category == ItemCategory::Applied)
        })
    {
        return Err(WorkshopError::EvidenceUnavailable);
    }
    let db = open_local_db(ctx.config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(PUBLICATION_REVISION, (pin.work_item_id.to_string(), pin.revision))
        .await?;
    let row = rows
        .next()
        .await?
        .ok_or(WorkshopError::EvidenceUnavailable)?;
    let RoomPayload::Publication(payload) = RoomPayload::decode(&row.get::<String>(0)?)? else {
        return Err(WorkshopError::EvidenceUnavailable);
    };
    if payload.destination != pin.destination {
        return Err(WorkshopError::EvidenceUnavailable);
    }
    Ok(())
}
pub(super) async fn verify_context(
    ctx: &VerificationContext<'_>,
    evidence: &RoomBillEvidence,
) -> Result<(), WorkshopError> {
    let RoomBillEvidence::Context { session_id } = evidence else {
        return Err(WorkshopError::EvidenceUnavailable);
    };
    let history = ctx.reads.session(session_id).await?;
    let db = open_local_db(ctx.config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(CONTEXT_USES, (session_id.as_str(), LaunchType::Session.as_str()))
        .await?;
    while let Some(row) = rows.next().await? {
        if LaunchType::from_db(&row.get::<String>(3)?)? != LaunchType::Session {
            continue;
        }
        let owner: serde_json::Value = serde_json::from_str(&row.get::<String>(0)?)?;
        if !owner
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|kind| kind != "trial")
        {
            continue;
        }
        // The anchor is stored in seconds; only the next second proves ordering in milliseconds.
        let recorded_ms = row
            .get::<i64>(1)?
            .checked_add(1)
            .and_then(|value| value.checked_mul(1000))
            .ok_or(WorkshopError::EvidenceUnavailable)?;
        if !matches!(RoomPayload::decode(&row.get::<String>(2)?)?, RoomPayload::Context(_)) {
            continue;
        }
        if recorded_ms <= history.first_turn_ms
            && history
                .completed_turns_ms
                .iter()
                .any(|time| *time >= recorded_ms)
        {
            return Ok(());
        }
    }
    Err(WorkshopError::EvidenceUnavailable)
}

pub(super) async fn verify_terrain(
    ctx: &VerificationContext<'_>,
    evidence: &RoomBillEvidence,
) -> Result<(), WorkshopError> {
    let RoomBillEvidence::Terrain {
        project_id,
        ticket_id,
        stage,
    } = evidence
    else {
        return Err(WorkshopError::EvidenceUnavailable);
    };
    let detail = ctx.reads.ticket(ticket_id.clone()).await?;
    if detail.view.ticket.id != *ticket_id || detail.view.ticket.project_id.0 != *project_id {
        return Err(WorkshopError::EvidenceUnavailable);
    }
    let entry = detail
        .view
        .ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == *stage && matches!(&entry.definition, SequenceDefinition::Stage { .. }))
        .ok_or(WorkshopError::EvidenceUnavailable)?;
    let flow = entry
        .child_flow_id
        .ok_or(WorkshopError::EvidenceUnavailable)?;
    let id = entry
        .execution_id
        .ok_or(WorkshopError::EvidenceUnavailable)?;
    let db = open_local_db(ctx.config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(TERRAIN_USES, (project_id.as_str(), LaunchType::StageLaunch.as_str()))
        .await?;
    while let Some(row) = rows.next().await? {
        if LaunchType::from_db(&row.get::<String>(3)?)? != LaunchType::StageLaunch {
            continue;
        }
        let target: serde_json::Value = serde_json::from_str(&row.get::<String>(0)?)?;
        let owner: serde_json::Value = serde_json::from_str(&row.get::<String>(1)?)?;
        let RoomPayload::Terrain(payload) = RoomPayload::decode(&row.get::<String>(2)?)? else {
            continue;
        };
        let machine = payload.machine.to_string();
        if owner.get("kind").and_then(serde_json::Value::as_str) != Some("placement")
            || target.get("ticket_id").and_then(serde_json::Value::as_str) != Some(ticket_id.0.as_str())
            || target.get("stage").and_then(serde_json::Value::as_u64) != Some(u64::from(*stage))
            || target.get("machine").and_then(serde_json::Value::as_str) != Some(machine.as_str())
        {
            continue;
        }
        if ctx
            .reads
            .terrain_execution(project_id, ticket_id, *stage, flow, id, &machine)
            .await?
        {
            return Ok(());
        }
    }
    Err(WorkshopError::EvidenceUnavailable)
}
