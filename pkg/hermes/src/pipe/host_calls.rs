//! The host's end of the pipe's calls: runs each call a client sends against the host's
//! running services.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::config::{GetConfigSectionInput, dispatch_get_config_section};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use corv::DiscussSessionId;
use hades::app::ProfileRoots;
use hades::gate::{CastUserVoteInput, GateSudoService, OverrideGateInput, VoteDecision};
use hades::project::{
    ApproveWorkspaceSetupCommandInput, ListBuildTargetsInput, ProjectError, ProjectSudoService, ReadLandedFileInput,
    ReadWorkLocationInput, SonyaScope, dispatch_list_build_targets, ensure_sonya_project, index_workspace_files,
    list_workspace_files, read_provider_image_bytes, read_repository_text,
};
use hades::reviews::{
    CreateReviewAsUserInput, DecideFindingAsUserInput, FinalizeReviewAsUserInput, ReviewFinalizationMessage, ReviewId,
    ReviewResult, ReviewSudoService, ReviewSummary, finalized_message,
};
use hades::ticket::{
    ApproveStageInput, ArchiveTicketInput, BuildChoice, BuildFailure, BuildRun, BuildRunState, CancelBuildRunInput,
    CancelTicketInput, FallbackBuildAsUserInput, GetRecordedSessionRootInput, ListBuildRunsInput, ReadBuildRunInput,
    RerunMergeBackInput, ResolveMergeBackSessionInput, RunBuildAsUserInput, TicketId, TicketSudoService,
};
use hades::utils::config::load_provider_image_dirs;
use hades::utils::response_template::{ResponseContext, expand};

use super::payloads::HostFeatures;
use super::terminal::ConnectionGuard;
use super::terminal_registry::TerminalRegistry;
use super::types::{BlameSource, Call, CallReply, CallRequest, CallResult, CallSuccess};
use super::workshop::{BuildLinkBridge, WorkshopCalls};
use super::{repository, terminal_calls};
use crate::{DiscussBridge, Store};

async fn voice_call(
    bridge: &DiscussBridge,
    session: DiscussSessionId,
    attachment: crate::VoiceAttachment,
    submission: Option<uuid::Uuid>,
) -> CallSuccess {
    match bridge.enqueue_voice(session, submission, attachment).await {
        Ok(enqueued) => CallSuccess::Voiced {
            enqueued,
            submission: submission.filter(|_| enqueued),
        },
        Err(refusal) => CallSuccess::VoiceRefused { refusal },
    }
}

/// Queue the same phase-chat notice for a user finalization from either interface.
pub async fn notify_review_finalized(store: &Store, bridge: &DiscussBridge, ticket: &TicketId, review: &ReviewSummary) {
    if !matches!(review.result, ReviewResult::Pass | ReviewResult::Fail) {
        return;
    }
    let Some(stage) = review.stage_number else { return };
    let Ok(detail) = store.ticket_detail(ticket).await else {
        return;
    };
    let Some(session) = detail.stages.as_ref().and_then(|stages| {
        stages
            .iter()
            .find(|entry| entry.stage_number == stage)?
            .session_id
    }) else {
        return;
    };
    let message = crate::shared::review(ticket, review.id)
        .ask(store)
        .await
        .ok()
        .and_then(|output| output.detail.schema.as_ref()?.finalization_message.clone());
    let addition = match message {
        Some(ReviewFinalizationMessage::Prompt(prompt)) => Some(prompt),
        Some(ReviewFinalizationMessage::Command(id)) => {
            store
                .saved_responses()
                .and_then(Result::ok)
                .and_then(|commands| {
                    let command = commands.iter().find(|command| command.id == id)?;
                    let ticket = &detail.view.ticket;
                    let projects = store.projects().and_then(Result::ok);
                    let project = projects.as_ref().and_then(|projects| {
                        projects
                            .iter()
                            .find(|project| project.id == ticket.project_id.0)
                    });
                    Some(expand(
                        &command.message,
                        &ResponseContext {
                            ticket: Some(ticket),
                            project,
                        },
                    ))
                })
        }
        None => None,
    };
    bridge.enqueue_turn(session, finalized_message(review.id, addition.as_deref()), Vec::new());
}

/// A session's confined workspace files, or an empty list when authority cannot be established.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ChatWorkspaceFiles {
    pub paths: Vec<PathBuf>,
    pub truncated: bool,
}

fn hints_match(
    project: &str,
    ticket: Option<&TicketId>,
    stage: Option<u32>,
    project_hint: Option<&str>,
    ticket_hint: Option<&TicketId>,
    stage_hint: Option<u32>,
) -> bool {
    !project_hint.is_some_and(|hint| hint != project)
        && !ticket_hint.is_some_and(|hint| Some(hint) != ticket)
        && !stage_hint.is_some_and(|hint| Some(hint) != stage)
}

async fn walk_chat_root(root: PathBuf, bounded: bool) -> ChatWorkspaceFiles {
    tokio::task::spawn_blocking(move || {
        if bounded {
            list_workspace_files(&root, Path::new(""))
        } else {
            index_workspace_files(&root)
        }
    })
    .await
    .ok()
    .and_then(Result::ok)
    .map(|files| ChatWorkspaceFiles {
        paths: files.paths,
        truncated: files.truncated,
    })
    .unwrap_or_default()
}

/// Indexes the complete recorded local root for desktop; scope hints never grant access.
pub async fn list_chat_workspace_files(
    ticket: &dyn TicketSudoService,
    store: &Store,
    session: DiscussSessionId,
    project_hint: Option<&str>,
    ticket_hint: Option<&TicketId>,
    stage_hint: Option<u32>,
) -> ChatWorkspaceFiles {
    chat_workspace_files(ticket, store, session, project_hint, ticket_hint, stage_hint, false).await
}

async fn chat_workspace_files(
    ticket: &dyn TicketSudoService,
    store: &Store,
    session: DiscussSessionId,
    project_hint: Option<&str>,
    ticket_hint: Option<&TicketId>,
    stage_hint: Option<u32>,
    bounded: bool,
) -> ChatWorkspaceFiles {
    let Ok(record) = ticket
        .get_recorded_session_root(GetRecordedSessionRootInput { session_id: session })
        .await
    else {
        return ChatWorkspaceFiles::default();
    };
    let Some(root) = record.execution_root else {
        return ChatWorkspaceFiles::default();
    };
    if project_hint.is_some() || ticket_hint.is_some() || stage_hint.is_some() {
        let mut association = None;
        if let (Some(ticket_id), Some(stage_number)) = (record.ticket_id, record.stage_number) {
            let Ok(detail) = store.ticket_detail(&ticket_id).await else {
                return ChatWorkspaceFiles::default();
            };
            association = Some((
                Some(ticket_id),
                Some(stage_number),
                detail.view.ticket.project_id.0.clone(),
            ));
        }
        if association.is_none()
            && let Ok(scopes) = crate::shared::scopes().ask(store).await
            && let Some(scope) = scopes
                .sessions
                .iter()
                .find(|scope| scope.session_id == session)
            && let SonyaScope::Project { project_id } = &scope.scope
        {
            association = Some((None, None, project_id.0.clone()));
        }
        let Some((actual_ticket, actual_stage, actual_project)) = association else {
            return ChatWorkspaceFiles::default();
        };
        if !hints_match(
            &actual_project,
            actual_ticket.as_ref(),
            actual_stage,
            project_hint,
            ticket_hint,
            stage_hint,
        ) {
            return ChatWorkspaceFiles::default();
        }
    }
    walk_chat_root(root, bounded).await
}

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
    pub(crate) terminals: TerminalRegistry,
    pub(crate) build_links: BuildLinkBridge,
}

pub(super) const HOST_FEATURES: HostFeatures = HostFeatures {
    project: true,
    scope_sessions: true,
    builds: true,
    machine_names: true,
};

/// A failed call. Its cause is logged here on the host; the client learns only that it failed.
struct Failed;

/// Remove remote-only facts and failure categories for older clients.
fn legacy_run(run: &mut BuildRun) {
    run.source_machine_id = None;
    run.dispatch_role = None;
    run.remote_phase = None;
    run.log_destination = None;
    run.output_complete = None;
    run.omissions.clear();
    if matches!(
        run.failure_category,
        Some(
            BuildFailure::TargetUnavailable
                | BuildFailure::TargetNotAuthorized
                | BuildFailure::TransferFailed
                | BuildFailure::PreparationFailed
                | BuildFailure::OutcomeUnknown
        )
    ) {
        run.state = BuildRunState::Failed;
        run.failure_category = None;
    }
}

impl<E: std::error::Error> From<E> for Failed {
    fn from(error: E) -> Self {
        tracing::warn!(%error, "Peer pipe call failed");
        Self
    }
}

impl PipeHost {
    async fn chat_image(&self, session: DiscussSessionId, path: String) -> Result<String, Failed> {
        let sessions = crate::shared::sessions()
            .ask(&self.store)
            .await
            .map_err(|_| Failed)?;
        let provider = &sessions
            .sessions
            .iter()
            .find(|info| info.discuss_session_id == session)
            .ok_or(Failed)?
            .agent_name;
        let root = load_provider_image_dirs(&self.requests)
            .await?
            .remove(provider)
            .ok_or(Failed)?;
        // Base64 encoding four MiB leaves room for the envelope within the six MiB pipe frame.
        tokio::task::spawn_blocking(move || {
            let bytes = read_provider_image_bytes(&root, Path::new(&path), 4 * 1024 * 1024)?;
            Ok(STANDARD.encode(bytes))
        })
        .await?
    }

    async fn chat_file(
        &self,
        project_id: &str,
        ticket_id: Option<TicketId>,
        stage: Option<u32>,
        session: Option<DiscussSessionId>,
        path: String,
    ) -> Result<String, Failed> {
        if session.is_none() && (ticket_id.is_none() || stage.is_none()) {
            return Err(Failed);
        }
        if let Some(session) = session
            && ticket_id.is_none()
            && stage.is_none()
        {
            let scopes = crate::shared::scopes()
                .ask(&self.store)
                .await
                .map_err(|_| Failed)?;
            if scopes
                .sessions
                .iter()
                .any(|scope| scope.session_id == session && matches!(&scope.scope, SonyaScope::Application))
            {
                let project = ensure_sonya_project(&self.roots)
                    .await
                    .map_err(|_| Failed)?;
                let root = project
                    .local_binding
                    .and_then(|binding| binding.root)
                    .ok_or(Failed)?;
                return Self::chat_file_text(root, path).await;
            }
        }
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
                None => entry.session_id == session,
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
    pub(crate) async fn handle(
        &self,
        request: CallRequest,
        remote_builds: bool,
        peer: &MachineIssuerId,
        guard: Arc<dyn ConnectionGuard>,
    ) -> CallReply {
        let (correlation_id, generation) = (request.correlation_id, request.generation);
        let result = match self.call(request.call, remote_builds, peer, guard).await {
            Ok(mut success) => {
                if !remote_builds {
                    match &mut success {
                        CallSuccess::BuildStarted { run } | CallSuccess::BuildRun { run } => legacy_run(run),
                        CallSuccess::BuildRuns { runs, .. } => runs.iter_mut().for_each(legacy_run),
                        _ => {}
                    }
                }
                CallResult::Success(Box::new(success))
            }
            Err(Failed) => CallResult::HostError,
        };
        CallReply {
            correlation_id,
            generation,
            result,
            features: Some(HOST_FEATURES),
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

    async fn finalize_review(&self, ticket: &TicketId, review_id: ReviewId) -> Result<(), Failed> {
        let detail = crate::shared::review(ticket, review_id)
            .ask(&self.store)
            .await
            .map_err(|_| Failed)?;
        if &detail.detail.ticket_id != ticket {
            return Err(Failed);
        }
        let review = self
            .reviews
            .finalize_review_as_user(FinalizeReviewAsUserInput { review_id })
            .await?
            .review;
        notify_review_finalized(&self.store, &self.bridge, ticket, &review).await;
        Ok(())
    }

    async fn call(
        &self,
        call: Call,
        remote_builds: bool,
        peer: &MachineIssuerId,
        guard: Arc<dyn ConnectionGuard>,
    ) -> Result<CallSuccess, Failed> {
        let (ticket, bridge) = (&self.ticket, &self.bridge);
        Ok(match call {
            Call::ReadNamedMachines {} => {
                let status = dispatch_read_machine_status(&self.requests, ReadMachineStatusInput {})
                    .await?
                    .status;
                let section = dispatch_get_config_section(
                    &self.requests,
                    GetConfigSectionInput {
                        section: "machine_names".to_owned(),
                    },
                )
                .await?;
                let names: std::collections::BTreeMap<String, String> = serde_json::from_value(
                    section
                        .value
                        .get("names")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({})),
                )?;
                let names = admitted_names(&status.peers.admitted_remote_machines, &names);
                CallSuccess::NamedMachines { status, names }
            }
            Call::ListChatFiles {
                session,
                project_id,
                ticket_id,
                stage,
            } => {
                let files = chat_workspace_files(
                    ticket.as_ref(),
                    &self.store,
                    session,
                    project_id.as_deref(),
                    ticket_id.as_ref(),
                    stage,
                    true,
                )
                .await;
                CallSuccess::ChatFiles { files }
            }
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
            Call::ReadChatImage { session, path } => CallSuccess::ChatImage {
                data: self.chat_image(session, path).await?,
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
            Call::RerunMergeBack {
                ticket_id,
                stage_number,
                destination,
            } => {
                ticket
                    .rerun_merge_back(RerunMergeBackInput {
                        ticket_id,
                        stage_number,
                        destination,
                    })
                    .await?;
                CallSuccess::MergeBackAccepted
            }
            Call::ConfirmMergeBack {
                ticket_id,
                stage_number,
                attempt_id,
            } => {
                ticket
                    .resolve_merge_back_session(ResolveMergeBackSessionInput {
                        ticket_id,
                        stage_number,
                        attempt_id,
                        returned_commit: String::new(),
                    })
                    .await?;
                CallSuccess::MergeBackAccepted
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
            Call::RunBuildAsUser {
                ticket_id,
                build_id,
                answers,
                target,
                fallback_of,
            } => {
                if !remote_builds && (target.is_some() || fallback_of.is_some()) {
                    return Err(Failed);
                }
                let run = if let Some(run_id) = fallback_of {
                    if !matches!(target, None | Some(BuildChoice::Local)) || !answers.is_empty() {
                        return Err(Failed);
                    }
                    let origin = ticket
                        .read_build_run(ReadBuildRunInput { run_id })
                        .await?
                        .run;
                    if origin.build_work_item_id != build_id || origin.ticket_id.as_ref() != Some(&ticket_id) {
                        return Err(Failed);
                    }
                    ticket
                        .fallback_build_as_user(FallbackBuildAsUserInput { run_id })
                        .await?
                        .run
                } else {
                    ticket
                        .run_build_as_user(RunBuildAsUserInput {
                            ticket_id,
                            build_id,
                            answers,
                            target: Some(target.unwrap_or(BuildChoice::Legacy)),
                        })
                        .await?
                        .run
                };
                CallSuccess::BuildStarted { run }
            }
            Call::ListBuildRuns { ticket_id, .. } => CallSuccess::BuildRuns {
                runs: ticket
                    .list_build_runs(ListBuildRunsInput {
                        ticket_id: ticket_id.clone(),
                    })
                    .await?
                    .runs,
                targets: if remote_builds {
                    let detail = self
                        .store
                        .ticket_detail(&ticket_id)
                        .await
                        .map_err(|_| Failed)?;
                    let mut machines = dispatch_list_build_targets(&self.requests, ListBuildTargetsInput {})
                        .await?
                        .machines;
                    let current = detail.view.ticket.current_stage;
                    if let Some(source) = detail
                        .view
                        .placements
                        .iter()
                        .find(|placement| placement.stage_number == current)
                        .and_then(|placement| placement.machine.as_ref())
                    {
                        let source = source.to_string();
                        machines.retain(|machine| !machine.machine_id.eq_ignore_ascii_case(&source));
                        let local = dispatch_read_machine_status(&self.requests, ReadMachineStatusInput {})
                            .await?
                            .status
                            .transport_identity
                            .to_string();
                        machines.push(hades::project::BuildTargetMachine {
                            name: local.to_uppercase(),
                            machine_id: local,
                        });
                    }
                    Some(machines)
                } else {
                    None
                },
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
            Call::DecideFindingAsUser {
                finding_id,
                decision,
                reason,
            } => {
                self.reviews
                    .decide_finding_as_user(DecideFindingAsUserInput {
                        finding_id,
                        decision,
                        reason,
                    })
                    .await?;
                CallSuccess::ReviewActionRecorded
            }
            Call::FinalizeReviewAsUser { ticket_id, review_id } => {
                self.finalize_review(&ticket_id, review_id).await?;
                CallSuccess::ReviewActionRecorded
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
                bridge.restart_conversation(session).await?;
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
                let enqueued = bridge.enqueue_submission(session, submission, text, attachments, restored_count);
                CallSuccess::Enqueued {
                    enqueued,
                    submission: submission.filter(|_| enqueued),
                }
            }
            Call::Voice {
                session,
                attachment,
                submission,
            } => voice_call(bridge, session, attachment, submission).await,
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
            Call::OpenTerminal {
                app_run,
                project_id,
                size,
            } => terminal_calls::open(self, &self.terminals, peer, guard.clone(), &app_run, &project_id, size).await,
            Call::TerminalInput {
                app_run,
                session,
                items,
            } => terminal_calls::input(&self.terminals, peer, guard.as_ref(), &app_run, &session, &items),
            Call::ResizeTerminal { app_run, session, size } => {
                terminal_calls::resize(&self.terminals, peer, guard.as_ref(), &app_run, &session, size)
            }
            Call::CloseTerminal { app_run } => terminal_calls::close(&self.terminals, peer, guard.as_ref(), &app_run),
            Call::ListRepositoryFolder { project_id, folder } => {
                repository::list_repository_folder(self, project_id, folder).await?
            }
            Call::ReadRepositoryFile { project_id, path } => {
                repository::read_repository_file(self, project_id, path).await?
            }
            Call::ListLinkedPhaseSets { project_id } => repository::list_linked_phase_sets(self, project_id).await?,
            call @ (Call::EnsureScopeSession { .. }
            | Call::OpenResearcherSession { .. }
            | Call::ListBuildLinks { .. }
            | Call::SaveBuild { .. }
            | Call::DeleteBuild { .. }
            | Call::LinkBuild { .. }
            | Call::UnlinkBuild { .. }) => {
                WorkshopCalls::new(&self.requests, &self.roots, &self.store, &self.build_links)
                    .handle(call)
                    .await
                    .map_err(|()| Failed)?
            }
        })
    }
}

fn admitted_names(
    admitted: &[String],
    names: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
    admitted
        .iter()
        .filter_map(|key| {
            let key = key.to_ascii_lowercase();
            names.get(&key).map(|name| (key.clone(), name.clone()))
        })
        .collect()
}

#[cfg(test)]
mod machine_name_tests {
    use std::collections::BTreeMap;

    use super::admitted_names;

    #[test]
    fn only_admitted_machine_names_are_returned_case_insensitively() {
        let names = BTreeMap::from([
            ("abc".to_owned(), "Laptop".to_owned()),
            ("other".to_owned(), "Private".to_owned()),
        ]);
        assert_eq!(
            admitted_names(&["ABC".to_owned(), "unnamed".to_owned()], &names),
            BTreeMap::from([("abc".to_owned(), "Laptop".to_owned())])
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{hints_match, legacy_run, walk_chat_root};
    use hades::ticket::{BuildFailure, BuildRun, BuildRunState, TicketId};
    use std::fmt::Write as _;

    #[tokio::test]
    async fn voice_refusals_leave_queue_empty() {
        use crate::{DiscussBridge, VOICE_MAX_BYTES, VOICE_MIME_TYPE, VoiceAdmissionRefusal, VoiceAttachment};
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let bridge = DiscussBridge::new(None, None);
        let session = corv::DiscussSessionId::new();
        for (mime_type, data, expected) in [
            (
                "text/plain".to_owned(),
                STANDARD.encode([1]),
                VoiceAdmissionRefusal::UnsupportedType,
            ),
            (
                VOICE_MIME_TYPE.to_owned(),
                STANDARD.encode(vec![0; VOICE_MAX_BYTES + 1]),
                VoiceAdmissionRefusal::Oversized,
            ),
            (
                VOICE_MIME_TYPE.to_owned(),
                String::new(),
                VoiceAdmissionRefusal::Malformed,
            ),
        ] {
            let result = super::voice_call(&bridge, session, VoiceAttachment { mime_type, data }, None).await;
            assert!(matches!(result, crate::CallSuccess::VoiceRefused { refusal } if refusal == expected));
            assert!(bridge.read_turn_queue(session, |queue| queue.pending_rows().is_empty()));
        }
    }

    #[test]
    fn remote_failures_are_safe_for_legacy_clients() {
        let mut run: BuildRun = serde_json::from_value(serde_json::json!({
            "runId": "00000000-0000-0000-0000-000000000000",
            "ticketId": "ticket", "stageNumber": 1, "machineId": "machine",
            "workspaceIdentity": "workspace", "buildWorkItemId": "00000000-0000-0000-0000-000000000000",
            "buildName": "build", "state": "failed", "exitCode": null,
            "failureCategory": "outcomeUnknown", "startedAt": 0, "finishedAt": null,
            "sourceMachineId": "source", "outputComplete": false,
            "omissions": [{"path": "file", "reason": "ignored"}]
        }))
        .unwrap();
        assert_eq!(run.failure_category, Some(BuildFailure::OutcomeUnknown));
        legacy_run(&mut run);
        assert_eq!(run.state, BuildRunState::Failed);
        assert_eq!(run.failure_category, None);
        assert!(run.source_machine_id.is_none());
        assert!(run.output_complete.is_none());
        assert!(run.omissions.is_empty());
    }

    #[test]
    fn mismatched_hints_never_authorize_another_association() {
        let ticket = TicketId("ticket".into());
        let other = TicketId("other".into());
        assert!(hints_match(
            "project",
            Some(&ticket),
            Some(2),
            Some("project"),
            Some(&ticket),
            Some(2)
        ));
        assert!(hints_match(
            "project",
            Some(&ticket),
            Some(2),
            Some("project"),
            None,
            None
        ));
        assert!(hints_match("project", Some(&ticket), Some(2), None, None, Some(2)));
        assert!(hints_match(
            "project",
            Some(&ticket),
            Some(2),
            None,
            Some(&ticket),
            None
        ));
        assert!(!hints_match(
            "project",
            Some(&ticket),
            Some(2),
            Some("other"),
            None,
            None
        ));
        assert!(!hints_match(
            "project",
            Some(&ticket),
            Some(2),
            None,
            Some(&other),
            None
        ));
        assert!(!hints_match("project", Some(&ticket), Some(2), None, None, Some(3)));
        assert!(!hints_match("project", None, None, None, Some(&ticket), None));
    }

    #[tokio::test]
    async fn absent_root_is_empty_and_truncation_is_preserved() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let missing = walk_chat_root(dir.join("missing"), true).await;
        assert!(missing.paths.is_empty());
        assert!(!missing.truncated);
        for index in 0..1001 {
            let mut name = String::new();
            write!(&mut name, "{index:04}").unwrap();
            std::fs::write(dir.join(name), b"").unwrap();
        }
        let files = walk_chat_root(dir.clone(), true).await;
        assert_eq!(files.paths.len(), 1000);
        assert!(files.truncated);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
