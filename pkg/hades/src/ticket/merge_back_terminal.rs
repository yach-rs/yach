//! Merge-back attempt terminal handling.

use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowExecutionStatus, FlowId};
use aves::utils::database::connect_database;
use corv::{DiscussError, RemoveSessionInput, dispatch_remove_session};

use crate::project::{
    CleanupDirectMergeInput, CleanupMergeBackInput, ProjectError, ProjectSudoService, ReadMergeBackEligibilityInput,
    VerifyMergeBackResultInput, WorkspaceError,
};
use crate::utils::database::open_local_db;

use super::actor::Actor;
use super::completion::flow_completion;
use super::queries;
use super::types::{
    CloseReason, MergeBackRefusal, MergeBackState, SequenceDefinition, StageIdentity, Ticket, TicketError, TicketId,
    TicketState,
};

/// Process the exact recorded execution, or return false if it belongs to another flow.
pub(super) async fn handle_terminal(
    data_dir: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    flow: FlowId,
    execution: FlowExecutionId,
) -> Result<bool, TicketError> {
    let db = open_local_db(data_dir).await?;
    let mut conn = connect_database(&db).await?;
    let Some(mut record) = queries::merge_back_by_execution(&conn, flow, execution).await? else {
        return Ok(false);
    };
    if matches!(record.state, MergeBackState::FailedPreserved | MergeBackState::Returned) {
        cleanup_attempt(project, ticket, &record, None).await?;
        return Ok(true);
    }
    let Some(completion) = flow_completion(data_dir, execution).await? else {
        return Ok(true);
    };
    if completion.flow_id != flow {
        return Ok(true);
    }
    if record.state == MergeBackState::Running {
        let evidence = match completion.status {
            FlowExecutionStatus::Succeeded => "Succeeded",
            FlowExecutionStatus::Failed => "Failed",
            FlowExecutionStatus::Aborted => "Aborted",
            _ => return Ok(true),
        };
        if matches!(
            ticket.state,
            TicketState::Cancelling { .. }
                | TicketState::Closed {
                    reason: CloseReason::Cancelled
                }
        ) {
            cleanup_attempt(project, ticket, &record, None).await?;
            queries::transition_merge_back(
                &mut conn,
                &record.ticket_id,
                record.stage_number,
                record.attempt_id,
                MergeBackState::Running,
                MergeBackState::FailedPreserved,
                queries::TransitionEvidence {
                    evidence: Some(evidence),
                    refusal: Some(MergeBackRefusal::Cancelled),
                },
            )
            .await?;
            return Ok(true);
        }
        if evidence != "Succeeded" {
            cleanup_attempt(project, ticket, &record, None).await?;
            queries::transition_merge_back(
                &mut conn,
                &record.ticket_id,
                record.stage_number,
                record.attempt_id,
                MergeBackState::Running,
                MergeBackState::FailedPreserved,
                queries::TransitionEvidence {
                    evidence: Some(evidence),
                    refusal: Some(if record.session_failed {
                        MergeBackRefusal::SessionFailed
                    } else if evidence == "Aborted" {
                        MergeBackRefusal::FlowAborted
                    } else {
                        MergeBackRefusal::FlowFailed
                    }),
                },
            )
            .await?;
            return Ok(true);
        }
        let worktree_id = record.worktree_id.ok_or(TicketError::LaunchAmbiguous)?;
        let managed_parent = record
            .managed_parent
            .clone()
            .ok_or(TicketError::LaunchAmbiguous)?;
        let verified = project
            .verify_merge_back_result(VerifyMergeBackResultInput {
                project_id: ticket.project_id.0.clone(),
                ticket_id: record.ticket_id.0.clone(),
                stage_number: record.stage_number,
                attempt_id: record.attempt_id,
                worktree_id,
                managed_parent,
                manual_return: None,
            })
            .await;
        let commit = match verified {
            Ok(result) => result.commit,
            Err(
                error @ (ProjectError::Database(_)
                | ProjectError::Query(_)
                | ProjectError::DispatchContext(_)
                | ProjectError::Auth(_)
                | ProjectError::ChannelSend
                | ProjectError::ChannelReceive
                | ProjectError::UnexpectedResponse { .. }
                | ProjectError::TicketServiceUnavailable),
            ) => {
                return Err(TicketError::ProjectValidation(Box::new(error)));
            }
            Err(error) => {
                cleanup_attempt(project, ticket, &record, None).await?;
                let reason = match &error {
                    ProjectError::Workspace(source) => match source.as_ref() {
                        WorkspaceError::MergeBackResultMissing => MergeBackRefusal::ResultMissing,
                        WorkspaceError::MergeBackResultInvalid => MergeBackRefusal::ResultInvalid,
                        WorkspaceError::MergeBackStaleAttempt => MergeBackRefusal::StaleAttempt,
                        WorkspaceError::MergeBackObjectMissing => MergeBackRefusal::ObjectMissing,
                        WorkspaceError::MergeBackDestinationMoved => MergeBackRefusal::DestinationMoved,
                        WorkspaceError::MergeBackDestinationMissing => MergeBackRefusal::DestinationMissing,
                        WorkspaceError::MergeBackOverrideMissing => MergeBackRefusal::OverrideMissing,
                        _ => MergeBackRefusal::Unknown,
                    },
                    _ => MergeBackRefusal::Unknown,
                };
                queries::transition_merge_back(
                    &mut conn,
                    &record.ticket_id,
                    record.stage_number,
                    record.attempt_id,
                    MergeBackState::Running,
                    MergeBackState::FailedPreserved,
                    queries::TransitionEvidence {
                        evidence: Some(evidence),
                        refusal: Some(reason),
                    },
                )
                .await?;
                return Ok(true);
            }
        };
        queries::transition_merge_back(
            &mut conn,
            &record.ticket_id,
            record.stage_number,
            record.attempt_id,
            MergeBackState::Running,
            MergeBackState::Running,
            queries::TransitionEvidence {
                evidence: Some(evidence),
                refusal: None,
            },
        )
        .await?;
        if !queries::record_verified_result(
            &mut conn,
            &record.ticket_id,
            record.stage_number,
            record.attempt_id,
            MergeBackState::Running,
            &commit,
            None,
        )
        .await?
        {
            return Ok(true);
        }
        record = queries::get_merge_back(&conn, &record.ticket_id, record.stage_number)
            .await?
            .ok_or(TicketError::LaunchAmbiguous)?;
    }
    if record.state == MergeBackState::Verified {
        finish_verified(&mut conn, context, project, ticket, record).await?;
    }
    Ok(true)
}

/// Removes the attempt's conversations before releasing the ticket's return fence.
pub(super) async fn finish_verified(
    conn: &mut turso::Connection,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    record: super::types::MergeBackRecord,
) -> Result<(), TicketError> {
    let phase_ref_oid = if record.terminal_evidence.as_deref() == Some("manual-return") {
        None
    } else {
        Some(
            record
                .phase_ref_oid
                .clone()
                .ok_or(TicketError::LaunchAmbiguous)?,
        )
    };
    cleanup_attempt(project, ticket, &record, phase_ref_oid).await?;
    for session_id in [record.automated_session_id, record.session_id]
        .into_iter()
        .flatten()
    {
        match dispatch_remove_session(
            context,
            RemoveSessionInput {
                discuss_session_id: session_id,
            },
        )
        .await
        {
            Ok(_) | Err(DiscussError::SessionNotFound { .. }) => {}
            Err(error) => return Err(super::actor::shape_error(error)),
        }
    }
    queries::mark_cleanup_done(conn, &record.ticket_id, record.stage_number, record.attempt_id).await?;
    tracing::debug!(ticket_id = %record.ticket_id.0, stage_number = record.stage_number, attempt_id = %record.attempt_id, "Merge-back cleanup committed; ticket can advance");
    Ok(())
}

/// Clears the attempt's context, optionally releasing a successfully returned phase ref.
pub(super) async fn cleanup_attempt(
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    record: &super::types::MergeBackRecord,
    phase_ref_oid: Option<String>,
) -> Result<(), TicketError> {
    let eligible = project
        .read_merge_back_eligibility(ReadMergeBackEligibilityInput {
            ticket_id: record.ticket_id.clone(),
            stage_number: record.stage_number,
        })
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .eligible;
    if eligible && record.worktree_path.is_none() {
        return Ok(());
    }
    let phase_ref_moved = if eligible {
        project
            .cleanup_direct_merge(CleanupDirectMergeInput {
                project_id: ticket.project_id.0.clone(),
                ticket_id: record.ticket_id.0.clone(),
                stage_number: record.stage_number,
                attempt_id: record.attempt_id,
                worktree_id: record.worktree_id.ok_or(TicketError::LaunchAmbiguous)?,
                managed_parent: record.managed_parent.clone(),
                recorded_phase_ref_oid: phase_ref_oid,
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .phase_ref_moved
    } else {
        project
            .cleanup_merge_back(CleanupMergeBackInput {
                project_id: ticket.project_id.0.clone(),
                ticket_id: record.ticket_id.0.clone(),
                stage_number: record.stage_number,
                attempt_id: record.attempt_id,
                worktree_id: record.worktree_id.ok_or(TicketError::LaunchAmbiguous)?,
                managed_parent: record.managed_parent.clone(),
                recorded_phase_ref_oid: phase_ref_oid,
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .phase_ref_moved
    };
    if phase_ref_moved {
        tracing::warn!(ticket_id = %record.ticket_id.0, stage_number = record.stage_number, "Merge-back phase ref moved before cleanup");
    }
    Ok(())
}

impl Actor {
    /// Retry a failed merge-back.
    pub(super) async fn rerun_merge_back(
        &self,
        ticket_id: TicketId,
        stage_number: u32,
        destination: Option<String>,
    ) -> Result<(), TicketError> {
        let ticket = self.get_ticket(&ticket_id).await?;
        let entry = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == stage_number)
            .ok_or(TicketError::StageNumberInvalid)?;
        let SequenceDefinition::Stage { stage } = &entry.definition else {
            return Err(TicketError::StageNumberInvalid);
        };
        let config = stage
            .merge_back
            .as_ref()
            .filter(|config| config.enabled)
            .ok_or(TicketError::StageFrozen)?;
        let project = self.project.get().ok_or(TicketError::NotFound)?;
        let identity = StageIdentity {
            ticket_id: ticket_id.clone(),
            stage_number,
        };
        super::merge_back_compose::restart_merge_back(
            &self.config_dir,
            &self.bus_context,
            project.as_ref(),
            &ticket,
            &identity,
            config,
            destination,
        )
        .await?;
        let _ = self
            .broadcasts
            .send(super::messages::TicketBroadcast::TicketChanged { ticket_id })
            .await;
        Ok(())
    }
}
