use aves::flow::FlowExecutionId;
use aves::utils::database::connect_database;

use crate::gate::{ApprovalBasis, ApproveInput, GateSudoService, OverrideGateInput};
use crate::utils::database::open_local_db;

use super::completion::flow_completion;
use super::types::{
    ApprovalBehavior, ChildSource, EntryStatus, SequenceDefinition, Ticket, TicketError, TicketId, TicketState,
};

const IS_JUST_DO_IT: &str = include_str!("queries/is_just_do_it.sql");
const INTERACTIVE_APPROVABLE: &str = include_str!("queries/interactive_approvable.sql");

/// Check the recorded interactive session and its current ticket execution.
pub(crate) async fn interactive_approvable(
    config_dir: &std::path::Path,
    ticket: &Ticket,
    stage_number: u32,
    execution_id: FlowExecutionId,
) -> Result<bool, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(
            INTERACTIVE_APPROVABLE,
            (ticket.id.0.as_str(), i64::from(stage_number), execution_id.to_string()),
        )
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok(false);
    };
    let definition: SequenceDefinition = serde_json::from_str(&row.get::<String>(0)?)?;
    Ok(
        matches!(definition, SequenceDefinition::Stage { stage } if matches!(stage.child, ChildSource::Interactive { .. })),
    )
}

/// Returns false when the stage no longer exists.
pub(super) async fn is_just_do_it(
    config_dir: &std::path::Path,
    ticket_id: &TicketId,
    stage_number: u32,
) -> Result<bool, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(IS_JUST_DO_IT, (ticket_id.0.as_str(), i64::from(stage_number)))
        .await?;
    match rows.next().await? {
        Some(row) => Ok(row.get::<i64>(0)? != 0),
        None => Ok(false),
    }
}

/// Read the same durable policy marker used when recording a decision.
pub(super) async fn approval_behavior(
    config_dir: &std::path::Path,
    ticket_id: &TicketId,
    stage_number: u32,
) -> Result<ApprovalBehavior, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(IS_JUST_DO_IT, (ticket_id.0.as_str(), i64::from(stage_number)))
        .await?;
    let marked = rows
        .next()
        .await?
        .ok_or(TicketError::StageNumberInvalid)?
        .get::<i64>(0)?
        != 0;
    Ok(if marked {
        ApprovalBehavior::Override
    } else {
        ApprovalBehavior::NormalCompletion
    })
}

/// Verify the current durable child, not a caller-supplied completion claim.
pub(super) async fn approve(
    config_dir: &std::path::Path,
    gate: &dyn GateSudoService,
    ticket: &Ticket,
    stage_number: u32,
    execution_id: FlowExecutionId,
) -> Result<(), TicketError> {
    if ticket.state != TicketState::Active || ticket.current_stage != stage_number {
        return Err(TicketError::StageNumberInvalid);
    }
    let entry = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage_number)
        .ok_or(TicketError::StageNumberInvalid)?;
    if !matches!(entry.definition, SequenceDefinition::Stage { .. })
        || entry.status != EntryStatus::Running
        || entry.execution_id != Some(execution_id)
    {
        return Err(TicketError::WorkNotFinished);
    }
    if approval_behavior(config_dir, &ticket.id, stage_number).await? == ApprovalBehavior::Override {
        gate.override_gate(OverrideGateInput {
            ticket_id: ticket.id.0.clone(),
            stage_number,
        })
        .await?;
        return Ok(());
    }
    if matches!(&entry.definition, SequenceDefinition::Stage { stage } if matches!(&stage.child, ChildSource::Interactive { .. }))
    {
        if !interactive_approvable(config_dir, ticket, stage_number, execution_id).await? {
            return Err(TicketError::WorkNotFinished);
        }
    } else {
        let completion = flow_completion(config_dir, execution_id)
            .await?
            .ok_or(TicketError::WorkNotFinished)?;
        if entry.child_flow_id != Some(completion.flow_id)
            || !matches!(
                completion.status,
                aves::flow::FlowExecutionStatus::Succeeded
                    | aves::flow::FlowExecutionStatus::Failed
                    | aves::flow::FlowExecutionStatus::Aborted
            )
        {
            return Err(TicketError::WorkNotFinished);
        }
    }
    let ticket_id = ticket.id.0.clone();
    gate.approve(ApproveInput {
        ticket_id: ticket_id.clone(),
        stage_number,
        basis: ApprovalBasis {
            ticket_id,
            stage_number,
            execution_id,
        },
    })
    .await?;
    Ok(())
}
