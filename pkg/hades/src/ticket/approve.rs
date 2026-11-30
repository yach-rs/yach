use aves::bus::BusRpcContext;
use aves::flow::FlowExecutionId;
use aves::utils::database::connect_database;

use crate::gate::{ApprovalBasis, ApproveInput, GateSudoService, OverrideGateInput, StageRunBasis};
use crate::project::{GetProjectInput, dispatch_get_project};
use crate::utils::database::open_local_db;

use super::completion::flow_completion;
use super::queries::{delete_approval, get_approval, upsert_approval};
use super::types::{
    ApprovalBehavior, EntryStatus, SequenceDefinition, StageApprovalRecord, Ticket, TicketError, TicketId, TicketState,
};

const IS_JUST_DO_IT: &str = include_str!("queries/is_just_do_it.sql");
const INTERACTIVE_APPROVABLE: &str = include_str!("queries/interactive_approvable.sql");

/// Check the recorded interactive session and its current ticket execution. Any flow that runs an
/// interactive session node qualifies — a typed interactive stage or a linked flow built around one —
/// since that session runs until the gate opens and its flow never completes on its own.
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
    Ok(matches!(definition, SequenceDefinition::Stage { .. }))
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
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    ticket: &Ticket,
    stage_number: u32,
    run: StageRunBasis,
    choices: (Option<String>, Option<String>),
) -> Result<(), TicketError> {
    let (destination_override, prepared_message_edit) = choices;
    if ticket.state != TicketState::Active || ticket.current_stage != stage_number {
        return Err(TicketError::StageNumberInvalid);
    }
    let entry = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage_number)
        .ok_or(TicketError::StageNumberInvalid)?;
    let SequenceDefinition::Stage { .. } = &entry.definition else {
        return Err(TicketError::ApprovalRunMismatch);
    };
    let StageRunBasis::Execution { flow_id, execution_id } = run;
    if entry.status != EntryStatus::Running
        || entry.child_flow_id != Some(flow_id)
        || entry.execution_id != Some(execution_id)
    {
        return Err(TicketError::ApprovalRunMismatch);
    }
    let behavior = approval_behavior(config_dir, &ticket.id, stage_number).await?;
    if behavior != ApprovalBehavior::Override
        && !interactive_approvable(config_dir, ticket, stage_number, execution_id).await?
    {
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
    if let Some(branch) = destination_override.as_deref() {
        let project = dispatch_get_project(
            context,
            GetProjectInput {
                project_id: ticket.project_id.0.clone(),
            },
        )
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .project;
        let root = project
            .local_root()
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .to_path_buf();
        super::placement::local_branch_commit(root, branch.to_owned())
            .await
            .map_err(|error| match error {
                TicketError::TakeoffBranchMissing => TicketError::DestinationBranchMissing,
                error => error,
            })?;
    }
    let mut saved = None;
    if destination_override.is_some() || prepared_message_edit.is_some() {
        let database = open_local_db(config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let previous = get_approval(&connection, &ticket.id, stage_number).await?;
        upsert_approval(
            &mut connection,
            &ticket.id,
            stage_number,
            &StageApprovalRecord {
                destination_override,
                edited_commit_message: prepared_message_edit,
            },
        )
        .await?;
        saved = Some((connection, previous));
    }
    let result = if behavior == ApprovalBehavior::Override {
        gate.override_gate(OverrideGateInput {
            ticket_id: ticket.id.0.clone(),
            stage_number,
        })
        .await
        .map(|_| ())
    } else {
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
        .await
        .map(|_| ())
    };
    if let Err(error) = result {
        // A concurrent quorum opening can consume tentative choices before this rollback.
        if let Some((mut connection, previous)) = saved {
            if let Some(previous) = previous {
                upsert_approval(&mut connection, &ticket.id, stage_number, &previous).await?;
            } else {
                delete_approval(&connection, &ticket.id, stage_number).await?;
            }
        }
        return Err(error.into());
    }
    Ok(())
}
