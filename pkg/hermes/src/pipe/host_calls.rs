//! The host's end of the pipe's calls: runs each call a client sends against the host's
//! running services.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use aves::bus::BusRpcContext;
use aves::config::{GetConfigSectionInput, dispatch_get_config_section};
use corv::DiscussSessionId;
use hades::app::ProfileRoots;
use hades::gate::{CastUserVoteInput, GateSudoService, OverrideGateInput, VoteDecision};
use hades::project::{
    ApproveWorkspaceSetupCommandInput, ProjectError, ProjectSudoService, ReadLandedFileInput, ReadWorkLocationInput,
    read_repository_text,
};
use hades::reviews::{CreateReviewAsUserInput, ReviewSudoService};
use hades::ticket::{
    ApproveStageInput, ArchiveTicketInput, CancelBuildRunInput, CancelTicketInput, ListBuildRunsInput,
    ReadBuildRunInput, RunBuildAsUserInput, TicketId, TicketSudoService,
};

use super::types::{BlameSource, Call, CallReply, CallRequest, CallResult, CallSuccess};
use crate::{DiscussBridge, Store};

/// The host's end of the pipe: the running services its calls and feeds use.
#[derive(Clone)]
pub(crate) struct PipeHost {
    pub(crate) gate: Arc<dyn GateSudoService>,
    pub(crate) project: Arc<dyn ProjectSudoService>,
    pub(crate) ticket: Arc<dyn TicketSudoService>,
    pub(crate) reviews: Arc<dyn ReviewSudoService>,
    pub(crate) requests: BusRpcContext,
    pub(crate) bridge: DiscussBridge,
    pub(crate) store: Store,
    pub(crate) roots: ProfileRoots,
}

/// A failed call. Its cause is logged here on the host; the client learns only that it failed.
struct Failed;

impl<E: std::error::Error> From<E> for Failed {
    fn from(error: E) -> Self {
        tracing::warn!(%error, "Peer pipe call failed");
        Self
    }
}

impl PipeHost {
    async fn chat_file(
        &self,
        project_id: &str,
        ticket_id: Option<TicketId>,
        stage: Option<u32>,
        session: DiscussSessionId,
        path: String,
    ) -> Result<String, Failed> {
        if let Some(ticket_id) = ticket_id {
            let detail = self
                .store
                .ticket_detail(&ticket_id)
                .await
                .map_err(|_| Failed)?;
            let ticket = &detail.view.ticket;
            if ticket.project_id.0 != project_id {
                return Err(Failed);
            }
            let entry = ticket.entries.iter().find(|entry| match stage {
                Some(stage) => entry.stage_number == stage,
                None => entry.session_id == Some(session),
            });
            if stage.is_some() && entry.is_none() {
                return Err(Failed);
            }
            if let Some(entry) = entry.filter(|entry| !entry.definition.user_workspace()) {
                let location = self
                    .project
                    .read_work_location(ReadWorkLocationInput {
                        project_id: project_id.to_owned(),
                        flow_id: entry.child_flow_id.ok_or(Failed)?,
                        execution_id: entry.execution_id.ok_or(Failed)?,
                    })
                    .await?;
                if let Some(root) = location.workspace_path {
                    let root = PathBuf::from(root);
                    match tokio::fs::metadata(&root).await {
                        Ok(_) => return Self::chat_file_text(root, path).await,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error.into()),
                    }
                }
                return Ok(self
                    .project
                    .read_landed_file(ReadLandedFileInput {
                        ticket_id,
                        stage_number: entry.stage_number,
                        path: PathBuf::from(path),
                    })
                    .await?
                    .content);
            }
        }
        let root = self
            .store
            .project(project_id)
            .await
            .map_err(|_| Failed)?
            .local_binding
            .and_then(|binding| binding.root)
            .ok_or(Failed)?;
        Self::chat_file_text(root, path).await
    }

    async fn chat_file_text(root: PathBuf, path: String) -> Result<String, Failed> {
        let bytes = tokio::task::spawn_blocking(move || read_repository_text(&root, Path::new(&path))).await??;
        Ok(String::from_utf8(bytes)?)
    }

    /// Runs one call for a peer the pipe has already authorized.
    pub(crate) async fn handle(&self, request: CallRequest) -> CallReply {
        let (correlation_id, generation) = (request.correlation_id, request.generation);
        let result = match self.call(request.call).await {
            Ok(success) => CallResult::Success(Box::new(success)),
            Err(Failed) => CallResult::HostError,
        };
        CallReply {
            correlation_id,
            generation,
            result,
        }
    }

    async fn blame(&self, source: BlameSource, relative_path: String) -> Result<CallSuccess, Failed> {
        let root = match source {
            BlameSource::Project { project_id } => self
                .store
                .project(&project_id)
                .await
                .map_err(|_| ProjectError::ContextUnavailable)?
                .local_binding
                .as_ref()
                .and_then(|binding| binding.root.clone())
                .ok_or(ProjectError::ContextUnavailable)?,
            BlameSource::Personal => {
                let section = GetConfigSectionInput {
                    section: "knowledge".to_owned(),
                };
                dispatch_get_config_section(&self.requests, section)
                    .await
                    .map_err(|_| ProjectError::ContextUnavailable)?
                    .value
                    .get("root")
                    .and_then(|root| root.as_str())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| self.roots.data_dir().join("knowledge"))
            }
        };
        let cache = self.roots.cache_dir().to_path_buf();
        let result =
            tokio::task::spawn_blocking(move || hades::project::blame(&root, Path::new(&relative_path), &cache))
                .await
                .map_err(|_| ProjectError::ContextUnavailable)??;
        Ok(CallSuccess::Blame { result })
    }

    async fn call(&self, call: Call) -> Result<CallSuccess, Failed> {
        let (ticket, bridge) = (&self.ticket, &self.bridge);
        Ok(match call {
            Call::ReadChatFile {
                project_id,
                ticket_id,
                stage,
                session,
                path,
            } => CallSuccess::ChatFile {
                content: self
                    .chat_file(&project_id, ticket_id, stage, session, path)
                    .await?,
            },
            Call::VoteNo {
                ticket_id,
                stage_number,
                execution_id,
            } => {
                self.gate
                    .cast_user_vote(CastUserVoteInput {
                        ticket_id: ticket_id.0,
                        stage_number,
                        execution_id,
                        decision: VoteDecision::No,
                        reason: None,
                    })
                    .await?;
                CallSuccess::GateDecisionRecorded
            }
            Call::OverrideGate {
                ticket_id,
                stage_number,
            } => {
                self.gate
                    .override_gate(OverrideGateInput {
                        ticket_id: ticket_id.0,
                        stage_number,
                    })
                    .await?;
                CallSuccess::GateDecisionRecorded
            }
            Call::ApproveStage {
                ticket_id,
                stage_number,
                run,
                destination_override,
                prepared_message_edit,
            } => {
                let input = ApproveStageInput {
                    ticket_id,
                    stage_number,
                    run,
                    destination_override,
                    prepared_message_edit,
                };
                ticket.approve_stage(input).await?;
                CallSuccess::Approved
            }
            Call::CancelTicket { ticket_id } => CallSuccess::TicketCancelled {
                ticket: ticket
                    .cancel_ticket(CancelTicketInput { ticket_id })
                    .await?
                    .ticket,
            },
            Call::ArchiveTicket { ticket_id } => {
                let output = ticket
                    .archive_ticket(ArchiveTicketInput { ticket_id })
                    .await?;
                CallSuccess::TicketArchived {
                    ticket_id: output.ticket_id,
                    pending: output.pending,
                }
            }
            Call::ApproveSetupCommand { project_id, command } => {
                let input = ApproveWorkspaceSetupCommandInput { project_id, command };
                self.project.approve_workspace_setup_command(input).await?;
                CallSuccess::SetupCommandApproved
            }
            Call::RunBuildAsUser { ticket_id, build_id } => CallSuccess::BuildStarted {
                run: ticket
                    .run_build_as_user(RunBuildAsUserInput { ticket_id, build_id })
                    .await?
                    .run,
            },
            Call::ListBuildRuns { ticket_id } => CallSuccess::BuildRuns {
                runs: ticket
                    .list_build_runs(ListBuildRunsInput { ticket_id })
                    .await?
                    .runs,
            },
            Call::ReadBuildRun { run_id } => CallSuccess::BuildRun {
                run: ticket
                    .read_build_run(ReadBuildRunInput { run_id })
                    .await?
                    .run,
            },
            Call::CancelBuildRun { run_id } => CallSuccess::BuildCancelled {
                run_id: ticket
                    .cancel_build_run(CancelBuildRunInput { run_id })
                    .await?
                    .run_id,
            },
            Call::CreateReviewAsUser {
                ticket_id,
                stage_number,
                request,
                schema_id,
            } => {
                let input = CreateReviewAsUserInput {
                    ticket_id,
                    stage_number,
                    request,
                    schema_id,
                };
                CallSuccess::ReviewCreated {
                    review: self.reviews.create_review_as_user(input).await?.review,
                }
            }
            Call::SendUserTurn { session, text, images } => {
                bridge
                    .send_user_turn_with_images(session, text, images)
                    .await?;
                CallSuccess::TurnSent
            }
            Call::AnswerPermission(input) => {
                bridge.answer_permission(input.into()).await?;
                CallSuccess::PermissionAnswered
            }
            Call::AnswerElicitation(input) => {
                bridge.answer_elicitation(input.into()).await?;
                CallSuccess::ElicitationAnswered
            }
            Call::CancelElicitation(input) => {
                bridge.cancel_elicitation(input.into()).await?;
                CallSuccess::ElicitationCancelled
            }
            Call::CancelTurn { session } => {
                bridge.cancel_turn(session).await?;
                CallSuccess::TurnCancelled
            }
            Call::CancelSession { session } => {
                bridge.cancel_session(session).await?;
                CallSuccess::SessionCancelled
            }
            Call::ResetSession { session } => {
                bridge.reset_session(session).await?;
                CallSuccess::SessionReset
            }
            Call::Enqueue {
                session,
                text,
                attachments,
                restored_count,
                submission,
            } => {
                let attachments = attachments.into_iter().map(Into::into).collect();
                CallSuccess::Enqueued {
                    enqueued: bridge.enqueue_submission(session, submission, text, attachments, restored_count),
                }
            }
            Call::EditQueuedTurn { session, id, text } => CallSuccess::QueuedTurnEdited {
                edited: bridge.edit_queued_turn(session, id, text),
            },
            Call::DeleteQueuedTurn { session, id } => CallSuccess::QueuedTurnDeleted {
                deleted: bridge.delete_queued_turn(session, id),
            },
            Call::SteerQueue { session, entry } => {
                bridge.steer_queue(session, entry);
                CallSuccess::QueueSteered
            }
            Call::RetryQueue { session } => {
                bridge.retry_queue(session);
                CallSuccess::QueueRetried
            }
            Call::Blame { source, relative_path } => self.blame(source, relative_path).await?,
        })
    }
}
