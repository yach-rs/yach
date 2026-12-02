//! The host's end of the pipe's calls: runs each call a client sends against the host's
//! running services.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use aves::bus::BusRpcContext;
use aves::config::{GetConfigSectionInput, dispatch_get_config_section};
use hades::app::ProfileRoots;
use hades::project::{ApproveWorkspaceSetupCommandInput, ProjectError, ProjectSudoService};
use hades::reviews::{CreateReviewAsUserInput, ReviewSudoService};
use hades::ticket::{
    ApproveStageInput, ArchiveTicketInput, CancelBuildRunInput, CancelTicketInput, ListBuildRunsInput,
    ReadBuildRunInput, RunBuildAsUserInput, TicketSudoService,
};

use super::types::{BlameSource, Call, CallReply, CallRequest, CallResult, CallSuccess};
use crate::{DiscussBridge, Store};

/// The host's end of the pipe: the running services its calls and feeds use.
#[derive(Clone)]
pub(crate) struct PipeHost {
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
            } => {
                let attachments = attachments.into_iter().map(Into::into).collect();
                CallSuccess::Enqueued {
                    enqueued: bridge.enqueue_draft(session, text, attachments, restored_count),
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
