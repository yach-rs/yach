use super::actor::Actor;
use super::messages::{ProjectBroadcast, ProjectRequest, ProjectRequestPayload, ProjectResponse};
use super::received_reviews::{
    self, ReceivedFileReview, ReceivedReviewAcceptance, ReceivedReviewBinding, ReceivedReviewWriteOutcome,
};
use super::sharing_work::SharingDecisionWork;
use super::sonya_session::{
    list_researcher_sessions, list_scope_sessions, replace_missing_researcher_session, scope_for_session,
};
use super::types::ProjectError;
use super::workspace::{JobRecordStore, WorkspaceError};
use super::{agent_project, removal, rotation_delivery};
use crate::enclave::AcceptRotationInput;
use crate::ticket::LOCAL_USER_KEY;
use aves::runtime::ServiceReader;
use std::path::Path;
use tokio::task::JoinSet;
use uuid::Uuid;

impl Actor {
    pub(super) fn spawn_received_review(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let data_dir = self.config_dir.clone();
        let context = self.context.clone();
        let peer = self.delegation_peer.clone();
        let hook = self.workspace_hook.clone();
        let broadcasts = self.broadcasts.clone();
        reads.spawn(async move {
            let result = async {
                let _guard = received_reviews::REVIEW_OPERATION_LOCK.lock().await;
                if let ProjectRequestPayload::RetryReceivedReviewRegistration { registration_id } = &request.payload {
                    let hook = hook
                        .as_ref()
                        .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                    let previous = received_reviews::read_registration(&data_dir, *registration_id).await?;
                    let id = hook.retry_received_registration(*registration_id).await?;
                    let registration = match received_reviews::read_registration(&data_dir, id).await {
                        Ok(registration) => registration,
                        Err(error) => {
                            tracing::warn!(%error, registration_id = %id, "received review retry read deferred");
                            received_reviews::ReceivedReviewRegistration {
                                registration_id: id,
                                review_id: previous.review_id,
                                state: if id == *registration_id {
                                    received_reviews::ReceivedReviewRegistrationState::PendingSigning
                                } else {
                                    received_reviews::ReceivedReviewRegistrationState::None
                                },
                                outcome: None,
                                signed_record: None,
                                pin: None,
                            }
                        }
                    };
                    return Ok(ProjectResponse::ReceivedReviewRegistrationRetried { registration });
                }
                let (domain, change_id, seen) = match &request.payload {
                    ProjectRequestPayload::ReadReceivedReview { domain, change_id } => (*domain, *change_id, None),
                    ProjectRequestPayload::AcceptReceivedReviewFiles {
                        domain,
                        change_id,
                        seen,
                        ..
                    }
                    | ProjectRequestPayload::AddReceivedReviewNote {
                        domain,
                        change_id,
                        seen,
                        ..
                    }
                    | ProjectRequestPayload::SubmitReceivedReview {
                        domain,
                        change_id,
                        seen,
                        ..
                    } => (*domain, *change_id, Some(seen)),
                    _ => unreachable!(),
                };
                let (current, project_id, artifact) =
                    received_reviews::read_review(&data_dir, &context, peer.as_ref(), domain, change_id).await?;
                if seen.is_none() {
                    return Ok(ProjectResponse::ReceivedReviewRead {
                        draft: current.draft,
                        coverage: current.coverage,
                        submitted: current.submitted,
                        registrations: current.registrations,
                        committed_height: current.committed_height,
                        artifact_digest: current.artifact_digest,
                        paths: received_reviews::received_change_paths(&artifact),
                        artifact,
                    });
                }
                let seen = seen.expect("write requests carry revision evidence");
                if seen.committed_height != current.committed_height || seen.artifact_digest != current.artifact_digest
                {
                    let outcome = ReceivedReviewWriteOutcome::Stale { current };
                    return Ok(match request.payload {
                        ProjectRequestPayload::AcceptReceivedReviewFiles { .. } => {
                            ProjectResponse::ReceivedReviewFilesAccepted { outcome }
                        }
                        ProjectRequestPayload::AddReceivedReviewNote { .. } => {
                            ProjectResponse::ReceivedReviewNoteAdded { outcome }
                        }
                        ProjectRequestPayload::SubmitReceivedReview { .. } => {
                            ProjectResponse::ReceivedReviewSubmitted { outcome }
                        }
                        _ => unreachable!(),
                    });
                }
                let binding = ReceivedReviewBinding {
                    domain,
                    change_id,
                    committed_height: current.committed_height,
                    artifact_digest: current.artifact_digest.clone(),
                };
                let at_ms = chrono::Utc::now().timestamp_millis();
                let result = match request.payload {
                    ProjectRequestPayload::AcceptReceivedReviewFiles { paths, note, .. } => {
                        let acceptances: Vec<_> = paths
                            .into_iter()
                            .map(|path| ReceivedReviewAcceptance {
                                path,
                                author: LOCAL_USER_KEY.to_owned(),
                                at_ms,
                            })
                            .collect();
                        received_reviews::accept(
                            &data_dir,
                            &context,
                            peer.as_ref(),
                            &binding,
                            &acceptances,
                            note.as_deref(),
                        )
                        .await?;
                        ProjectResponse::ReceivedReviewFilesAccepted {
                            outcome: ReceivedReviewWriteOutcome::Applied,
                        }
                    }
                    ProjectRequestPayload::AddReceivedReviewNote { note, .. } => {
                        received_reviews::add_note(&data_dir, &context, peer.as_ref(), &binding, &note).await?;
                        ProjectResponse::ReceivedReviewNoteAdded {
                            outcome: ReceivedReviewWriteOutcome::Applied,
                        }
                    }
                    ProjectRequestPayload::SubmitReceivedReview { verdict, summary, .. } => {
                        let hook = hook
                            .as_ref()
                            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                        let review = ReceivedFileReview {
                            chain: serde_json::to_string(&domain)?,
                            change_id,
                            committed_height: current.committed_height.to_string(),
                            artifact_digest: current.artifact_digest,
                            reviewer: LOCAL_USER_KEY.to_owned(),
                            at_ms,
                            verdict,
                            summary,
                            coverage: current.coverage,
                            notes: current.draft.notes,
                            acceptances: current.draft.acceptances,
                        };
                        received_reviews::submit_received_review(
                            received_reviews::ReceivedReviewSubmissionEnv {
                                hook,
                                data_dir: &data_dir,
                                context: &context,
                                peer: peer.as_ref(),
                                broadcasts: &broadcasts,
                            },
                            &project_id,
                            Uuid::new_v4(),
                            &review,
                        )
                        .await?;
                        ProjectResponse::ReceivedReviewSubmitted {
                            outcome: ReceivedReviewWriteOutcome::Applied,
                        }
                    }
                    _ => unreachable!(),
                };
                let _ = broadcasts
                    .send(ProjectBroadcast::ReceivedReviewChanged { project_id, change_id })
                    .await;
                Ok(result)
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(super) async fn route_remote_build(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        match &request.payload {
            ProjectRequestPayload::ListBuildTargets { .. } => self.spawn_list_build_targets(request, reads).await,
            ProjectRequestPayload::RecordBuildAdmission { .. } => {
                self.spawn_record_build_admission(request, reads).await
            }
            ProjectRequestPayload::DispatchRemoteBuild { .. } => self.spawn_dispatch_remote_build(request, reads).await,
            ProjectRequestPayload::RequestRemoteBuildCancel { .. } => {
                self.spawn_request_remote_build_cancel(request, reads).await
            }
            ProjectRequestPayload::AdmitRemoteBuild { .. } => self.spawn_admit_remote_build(request, reads).await,
            ProjectRequestPayload::ConfirmRemoteBuildAdmission { .. } => {
                self.spawn_confirm_remote_build_admission(request, reads)
                    .await
            }
            ProjectRequestPayload::BeginRemoteBuildStaging { .. } => {
                self.spawn_begin_remote_build_staging(request, reads).await
            }
            ProjectRequestPayload::StageRemoteBuildChunk { .. } => {
                self.spawn_stage_remote_build_chunk(request, reads).await
            }
            ProjectRequestPayload::CompleteRemoteBuildStaging { .. } => {
                self.spawn_complete_remote_build_staging(request, reads)
                    .await
            }
            ProjectRequestPayload::StartRemoteBuild { .. } => self.spawn_start_remote_build(request, reads).await,
            ProjectRequestPayload::AbandonRemoteBuild { .. } => self.spawn_abandon_remote_build(request, reads).await,
            ProjectRequestPayload::ReadRemoteBuild { .. } => self.spawn_read_remote_build(request, reads).await,
            ProjectRequestPayload::CancelRemoteBuild { .. } => self.spawn_cancel_remote_build(request, reads).await,
            ProjectRequestPayload::ReleaseRemoteBuild { .. } => self.spawn_release_remote_build(request, reads).await,
            ProjectRequestPayload::ReportRemoteBuild { .. } => self.spawn_report_remote_build(request, reads).await,
            ProjectRequestPayload::RunDelegatedWorkspaceBuild { .. } => {
                self.spawn_run_delegated_workspace_build(request, reads)
                    .await
            }
            _ => unreachable!(),
        }
    }

    pub(super) async fn handle_payload(
        &mut self,
        payload: ProjectRequestPayload,
    ) -> Result<ProjectResponse, ProjectError> {
        match payload {
            ProjectRequestPayload::ReadPortableSettings {} => {
                let sections = super::profile_settings_transfer::read_portable_settings(&self.context).await?;
                Ok(ProjectResponse::PortableSettingsRead { sections })
            }
            ProjectRequestPayload::ImportPairedProfile { .. } => unreachable!(),
            ProjectRequestPayload::ListPairedProjects { peer } => Ok(ProjectResponse::PairedProjectsListed {
                projects: self.known_projects(peer).await?,
            }),
            ProjectRequestPayload::PublishCollaboratorChange { artifact } => {
                let hook = self
                    .workspace_hook
                    .as_ref()
                    .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                let (change_id, state) = super::change_publish::publish_collaborator_change(
                    hook,
                    &self.config_dir,
                    &self.context,
                    &artifact,
                )
                .await?;
                Ok(ProjectResponse::CollaboratorChangePublished { change_id, state })
            }
            ProjectRequestPayload::PurgePreservedSource { ticket_id } => {
                super::workspace::preserved::purge::purge(&self.config_dir, &ticket_id.0).await?;
                let _ = self
                    .broadcasts
                    .send(ProjectBroadcast::TicketEvidenceChanged {
                        ticket_id: ticket_id.0.clone(),
                    })
                    .await;
                Ok(ProjectResponse::PreservedSourcePurged {})
            }
            ProjectRequestPayload::RegisterPrivateArchive {
                ticket_id,
                content_digest,
                change_id,
                format_version,
            } => {
                let hook = self
                    .workspace_hook
                    .as_ref()
                    .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                hook.register_private_change(&ticket_id.0, &content_digest, change_id, format_version)
                    .await?;
                if let Some(landing) = &self.landing {
                    let _ = landing.send(super::workspace::LandingWork::ReconcileChanges);
                }
                Ok(ProjectResponse::PrivateArchiveRegistered {})
            }
            ProjectRequestPayload::RegisterArchiveChange {
                ticket_id,
                kind,
                content_digest,
                record,
            } => {
                let hook = self
                    .workspace_hook
                    .as_ref()
                    .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                hook.register_change(&ticket_id.0, &kind, &content_digest, &record)
                    .await?;
                if let Some(landing) = &self.landing {
                    let _ = landing.send(super::workspace::LandingWork::ReconcileChanges);
                }
                Ok(ProjectResponse::ArchiveChangeRegistered {})
            }
            ProjectRequestPayload::ReadLandedFile { .. }
            | ProjectRequestPayload::ReadLandedAttribution { .. }
            | ProjectRequestPayload::ReadReviewBasis { .. }
            | ProjectRequestPayload::ReadReviewFileDiff { .. } => {
                unreachable!()
            }
            ProjectRequestPayload::EnsureSonyaScopeSession { .. } => unreachable!(),
            ProjectRequestPayload::PrepareHelloWorld {} => unreachable!(),
            ProjectRequestPayload::ListSonyaScopeSessions {} => {
                let sessions = list_scope_sessions(&self.config_dir).await?;
                Ok(ProjectResponse::SonyaScopeSessionsListed { sessions })
            }
            ProjectRequestPayload::ListResearcherSessions {} => {
                let sessions = list_researcher_sessions(&self.config_dir).await?;
                Ok(ProjectResponse::ResearcherSessionsListed { sessions })
            }
            ProjectRequestPayload::GetSonyaScopeForSession { session_id } => {
                let scope = scope_for_session(&self.config_dir, session_id).await?;
                Ok(ProjectResponse::SonyaScopeForSessionFound { scope })
            }
            ProjectRequestPayload::EnableProjectSharing { .. }
            | ProjectRequestPayload::ReadProjectSharing { .. }
            | ProjectRequestPayload::RegisterMemberMachine { .. }
            | ProjectRequestPayload::SetMyValidatorSplit { .. }
            | ProjectRequestPayload::ReadMyCollectiveParticipation { .. } => unreachable!(),
            ProjectRequestPayload::InviteSharingMember {
                project_id,
                expected_peer,
            } => self.invite_sharing_member(project_id, expected_peer).await,
            ProjectRequestPayload::ListSharingAcceptances { project_id } => {
                self.list_sharing_acceptances(project_id).await
            }
            ProjectRequestPayload::ListSharingReceipts {} => self.list_sharing_receipts().await,
            ProjectRequestPayload::DecideSharingMember {
                project_id,
                invitation_id,
                target_user,
                approve,
            } => {
                self.decide_sharing_member(project_id, invitation_id, target_user, approve)
                    .await
            }
            ProjectRequestPayload::RemoveSharingMember { project_id, member } => {
                self.remove_sharing_member(project_id, member).await
            }
            ProjectRequestPayload::SetMemberPower {
                project_id,
                member,
                total,
            } => self.set_member_power(project_id, member, total).await,
            ProjectRequestPayload::SetChainPolicy {
                project_id,
                rules_version,
            } => self.set_chain_policy(project_id, rules_version).await,
            ProjectRequestPayload::SetShareGrant { .. }
            | ProjectRequestPayload::ListSharedChanges { .. }
            | ProjectRequestPayload::OpenSharedChange { .. }
            | ProjectRequestPayload::ReadSharedChangeEnvelope { .. }
            | ProjectRequestPayload::ListSharedStories { .. }
            | ProjectRequestPayload::OpenSharedStory { .. }
            | ProjectRequestPayload::ReadSharedRecipientEnvelope { .. }
            | ProjectRequestPayload::ListReceivedStories { .. }
            | ProjectRequestPayload::ListReceivedStoryNotices
            | ProjectRequestPayload::DismissReceivedStoryNotice { .. }
            | ProjectRequestPayload::OpenReceivedStory { .. }
            | ProjectRequestPayload::DeleteReceivedStory { .. } => Err(ProjectError::SharedRecordPending),
            ProjectRequestPayload::ListReceivedChanges { .. }
            | ProjectRequestPayload::ReadReceivedReview { .. }
            | ProjectRequestPayload::AcceptReceivedReviewFiles { .. }
            | ProjectRequestPayload::AddReceivedReviewNote { .. }
            | ProjectRequestPayload::SubmitReceivedReview { .. }
            | ProjectRequestPayload::RetryReceivedReviewRegistration { .. }
            | ProjectRequestPayload::OpenReceivedChange { .. }
            | ProjectRequestPayload::ReadReceivedChange { .. }
            | ProjectRequestPayload::DismissReceivedChangeNotice { .. }
            | ProjectRequestPayload::DeleteReceivedChange { .. } => Err(ProjectError::SharedRecordPending),
            ProjectRequestPayload::ReadSharingIdentity => self.read_sharing_identity().await,
            ProjectRequestPayload::DeliverSharingInvitation { receipt } => {
                self.deliver_sharing_invitation(receipt).await
            }
            ProjectRequestPayload::DeliverSharingDecision { owner_peer, decision } => {
                Self::deliver_sharing_decision(SharingDecisionWork {
                    config_dir: self.config_dir.clone(),
                    context: self.context.clone(),
                    machine_signer: self.machine_signing.clone(),
                    auth: self.auth.as_ref().and_then(ServiceReader::get),
                    descriptors: self.sharing_bootstrap_descriptors.clone(),
                    broadcasts: self.broadcasts.clone(),
                    owner_peer,
                    evidence: decision,
                })
                .await
            }
            ProjectRequestPayload::RespondToSharingInvitation { .. }
            | ProjectRequestPayload::AttributedSharingResponse { .. }
            | ProjectRequestPayload::QueueSessionMessage { .. }
            | ProjectRequestPayload::AttributedQueueSessionMessage { .. } => {
                Err(ProjectError::SharingHandshakeUnauthorized)
            }
            ProjectRequestPayload::SubmitSharingAcceptance { requester, acceptance } => {
                self.submit_sharing_acceptance(requester, acceptance).await
            }
            ProjectRequestPayload::ReadAddressedSharingStatus {
                requester,
                domain,
                target_user,
                invitation_id,
            } => {
                self.read_addressed_sharing_status(requester, domain, target_user, invitation_id)
                    .await
            }
            ProjectRequestPayload::ConfirmConnection { peer, intent } => self.confirm_connection(peer, intent).await,
            ProjectRequestPayload::EnsureResearcherProject { room } => {
                let researcher = room.researcher();
                let project =
                    agent_project::ensure_agent_project(&self.roots, researcher.agent_id(), researcher.stable_name())
                        .await?;
                Ok(ProjectResponse::ResearcherProjectEnsured { project })
            }
            ProjectRequestPayload::ReplaceMissingResearcherSession { session_id } => {
                replace_missing_researcher_session(&self.config_dir, session_id).await?;
                Ok(ProjectResponse::MissingResearcherSessionHandled)
            }
            ProjectRequestPayload::StartMachineRemoval { machine } => self.start_machine_removal(machine).await,
            ProjectRequestPayload::ListMachineRemovals => Ok(ProjectResponse::MachineRemovalsListed {
                removals: removal::statuses(&self.config_dir).await?,
            }),
            // The request forwarder releases the startup work; the actor has nothing to start.
            ProjectRequestPayload::StartRuntime => Ok(ProjectResponse::RuntimeStarted),
            ProjectRequestPayload::StopRuntime => Ok(ProjectResponse::RuntimeStopped),
            ProjectRequestPayload::ListRotationDeliveries => Ok(ProjectResponse::RotationDeliveriesListed {
                pending_peers: rotation_delivery::pending(&self.config_dir)
                    .await?
                    .into_iter()
                    .map(|item| item.peer)
                    .collect(),
            }),
            ProjectRequestPayload::ReadPairingBundle {
                requester,
                machine_key,
                encryption_key,
                sonya_key,
            } => {
                self.read_pairing_bundle(requester, machine_key, encryption_key, sonya_key)
                    .await
            }
            ProjectRequestPayload::StagePairingAdoption { source_machine } => {
                self.stage_pairing_adoption(source_machine).await
            }
            ProjectRequestPayload::ApplyMachineUnbinding { unbinding } => self.apply_machine_unbinding(unbinding).await,
            ProjectRequestPayload::ApplyRotatedCertificates {
                link,
                anchor,
                bindings,
                unbindings,
            } => {
                let enclave = self
                    .enclave
                    .as_ref()
                    .and_then(ServiceReader::get)
                    .ok_or(ProjectError::PairingFailed)?;
                enclave
                    .accept_rotation(AcceptRotationInput {
                        link,
                        anchor,
                        bindings,
                        unbindings,
                    })
                    .await
                    .map_err(|_| ProjectError::PairingFailed)?;
                Ok(ProjectResponse::RotatedCertificatesApplied)
            }
            ProjectRequestPayload::CreateProject { root_path } => self.create_project(Path::new(&root_path)).await,
            ProjectRequestPayload::RegisterKnownProject {
                project_id,
                name,
                machine_kind,
                comparison_base,
            } => {
                self.register_known_project(project_id, name, machine_kind, comparison_base)
                    .await
            }
            ProjectRequestPayload::BindProjectRoot { project_id, root_path } => {
                self.bind_project_root(project_id, root_path.as_deref())
                    .await
            }
            ProjectRequestPayload::UnbindProject { project_id } => self.unbind_project(project_id).await,
            ProjectRequestPayload::SetProjectArchived { project_id, archived } => {
                self.set_project_archived(project_id, archived).await
            }
            ProjectRequestPayload::CheckOutBranch { project_id, branch } => {
                self.check_out_branch(project_id, branch).await
            }
            ProjectRequestPayload::CreateBranch {
                project_id,
                branch,
                from,
            } => self.create_branch(project_id, branch, from).await,
            ProjectRequestPayload::DeleteBranch { project_id, branch } => self.delete_branch(project_id, branch).await,
            ProjectRequestPayload::SetComparisonBase { project_id, branch } => {
                self.set_comparison_base(project_id, branch).await
            }
            ProjectRequestPayload::SetProjectLogo { project_id, logo_path } => {
                self.set_project_logo(project_id, logo_path).await
            }
            ProjectRequestPayload::SetBuildLogDir { project_id, log_dir } => {
                self.set_build_log_dir(project_id, log_dir).await
            }
            ProjectRequestPayload::RenameProject { project_id, name } => self.rename_project(project_id, name).await,
            ProjectRequestPayload::SetProjectTicketOrder { project_id, ticket_ids } => {
                self.set_project_ticket_order(project_id, ticket_ids).await
            }
            ProjectRequestPayload::ListProjectTicketOrder { project_id } => {
                self.list_project_ticket_order(project_id).await
            }
            ProjectRequestPayload::ListProjects => self.list_projects().await,
            ProjectRequestPayload::ListKnownProjects => self.list_known_transfer_projects().await,
            ProjectRequestPayload::GetProject { project_id } => self.get_project(project_id).await,
            ProjectRequestPayload::ReadLogo { project_id } => self.read_logo(&project_id).await,
            ProjectRequestPayload::GetCommitInstructions { project_id } => {
                self.get_commit_instructions(project_id).await
            }
            ProjectRequestPayload::SetCommitInstructions { project_id, text } => {
                self.set_commit_instructions(project_id, text).await
            }
            ProjectRequestPayload::GetProjectVault { project_id } => self.get_project_vault(&project_id).await,
            ProjectRequestPayload::PromoteVaultNote { .. } => Err(ProjectError::ContextUnavailable),
            ProjectRequestPayload::ListProjectInstructions { project_id, folder } => {
                Ok(ProjectResponse::ProjectInstructionsListed {
                    inventory: self.instruction_inventory(&project_id, folder).await?,
                })
            }
            ProjectRequestPayload::ReadProjectInstruction { project_id, path } => {
                Ok(ProjectResponse::ProjectInstructionRead {
                    document: self.instruction_text(&project_id, path).await?,
                })
            }
            ProjectRequestPayload::ListWorkbooks { level, project_id } => Ok(ProjectResponse::WorkbooksListed {
                workbooks: self.list_workbooks(level, project_id).await?,
            }),
            ProjectRequestPayload::SaveWorkbook {
                project_id,
                workbook_id,
                name,
                description,
                files,
            } => Ok(ProjectResponse::WorkbookSaved {
                workbook: self
                    .save_workbook(project_id, workbook_id, name, description, files)
                    .await?,
            }),
            ProjectRequestPayload::DeleteWorkbook { workbook_id } => {
                self.delete_workbook(workbook_id).await?;
                Ok(ProjectResponse::WorkbookDeleted)
            }
            ProjectRequestPayload::SetDocumentWorkbooks {
                project_id,
                vault,
                path,
                workbook_ids,
            } => {
                self.set_document_workbooks(project_id, vault, path, workbook_ids)
                    .await?;
                Ok(ProjectResponse::DocumentWorkbooksSet)
            }
            ProjectRequestPayload::ResolveWorkbooks {
                project_id,
                workbook_ids,
            } => Ok(ProjectResponse::WorkbooksResolved {
                resolved: self.resolve_workbooks(project_id, workbook_ids).await?,
            }),
            ProjectRequestPayload::LocateWorkbookFile { project_id, role, path } => {
                Ok(ProjectResponse::WorkbookFileLocated {
                    file: self.locate_workbook_file(project_id, role, path).await?,
                })
            }
            ProjectRequestPayload::InspectProjectDoc {
                project_id,
                vault,
                path,
            } => Ok(ProjectResponse::ProjectDocInspected {
                inspection: self.inspect_doc(&project_id, vault, path).await?,
            }),
            ProjectRequestPayload::SetProjectVaultRoot { project_id, root } => {
                self.set_project_vault_root(&project_id, root).await
            }
            ProjectRequestPayload::FetchRepositoryPack {
                delegation_id,
                transfer_id,
                requester,
                wants,
                haves,
            } => {
                self.fetch_repository_pack(delegation_id, transfer_id, requester, wants, haves)
                    .await
            }
            ProjectRequestPayload::ReadDelegationForFlow { .. }
            | ProjectRequestPayload::ListExecutorDelegations { .. }
            | ProjectRequestPayload::RequestBuildAuthorization { .. }
            | ProjectRequestPayload::AuthorizeBuildRun { .. }
            | ProjectRequestPayload::ListBuildTargets { .. }
            | ProjectRequestPayload::RecordBuildAdmission { .. }
            | ProjectRequestPayload::DispatchRemoteBuild { .. }
            | ProjectRequestPayload::RequestRemoteBuildCancel { .. }
            | ProjectRequestPayload::AdmitRemoteBuild { .. }
            | ProjectRequestPayload::ConfirmRemoteBuildAdmission { .. }
            | ProjectRequestPayload::BeginRemoteBuildStaging { .. }
            | ProjectRequestPayload::StageRemoteBuildChunk { .. }
            | ProjectRequestPayload::CompleteRemoteBuildStaging { .. }
            | ProjectRequestPayload::StartRemoteBuild { .. }
            | ProjectRequestPayload::AbandonRemoteBuild { .. }
            | ProjectRequestPayload::ReadRemoteBuild { .. }
            | ProjectRequestPayload::CancelRemoteBuild { .. }
            | ProjectRequestPayload::ReleaseRemoteBuild { .. }
            | ProjectRequestPayload::ReportRemoteBuild { .. }
            | ProjectRequestPayload::RunDelegatedWorkspaceBuild { .. }
            | ProjectRequestPayload::ReadDelegationReview { .. }
            | ProjectRequestPayload::LaunchDelegatedStage { .. }
            | ProjectRequestPayload::LaunchDelegatedTrial { .. }
            | ProjectRequestPayload::ReadDelegatedTrial { .. }
            | ProjectRequestPayload::AcknowledgeDelegatedTrial { .. }
            | ProjectRequestPayload::LandDelegatedStage { .. }
            | ProjectRequestPayload::InterruptDelegatedStage { .. }
            | ProjectRequestPayload::DelegateFlow { .. }
            | ProjectRequestPayload::ReadDelegation { .. }
            | ProjectRequestPayload::AcknowledgeDelegationResult { .. }
            | ProjectRequestPayload::InterruptDelegation { .. }
            | ProjectRequestPayload::LandDelegation { .. } => unreachable!(),
            ProjectRequestPayload::ListProjectTickets { project_id } => self.list_project_tickets(project_id).await,
            ProjectRequestPayload::ListWorkspaceSetup { project_id } => self.list_workspace_setup(project_id).await,
            ProjectRequestPayload::ApproveWorkspaceSetupCommand { project_id, command } => {
                self.approve_workspace_setup_command(project_id, command)
                    .await
            }
            ProjectRequestPayload::AttachProjectTask { .. }
            | ProjectRequestPayload::AnnounceProjectRoutineSource { .. }
            | ProjectRequestPayload::FireProjectRoutineSource { .. }
            | ProjectRequestPayload::DiscoverProjectRoutineSources { .. }
            | ProjectRequestPayload::ApplyTaskRevision { .. }
            | ProjectRequestPayload::RestoreTaskRevision { .. }
            | ProjectRequestPayload::HandOffProjectTask { .. }
            | ProjectRequestPayload::AdoptProjectTask { .. } => unreachable!(),
            ProjectRequestPayload::ListProjectTasks { project_id } => self.list_project_tasks(project_id).await,
            ProjectRequestPayload::ListExecutionRecords { project_id } => self.list_execution_records(project_id).await,
            ProjectRequestPayload::ListDelegatedExecutionRecords {
                project_id,
                requester,
                offset,
            } => {
                self.list_delegated_execution_records(project_id, requester, offset)
                    .await
            }
            ProjectRequestPayload::OpenDelegatedExecutionRecord {
                project_id,
                flow_id,
                execution_id,
                requester,
            } => {
                self.open_delegated_execution_record(project_id, flow_id, execution_id, requester)
                    .await
            }
            ProjectRequestPayload::OpenExecutionRecord {
                project_id,
                flow_id,
                execution_id,
            } => {
                self.open_execution_record(project_id, flow_id, execution_id)
                    .await
            }
            ProjectRequestPayload::ReadProjectGitHistory { project_id } => {
                let _ = project_id;
                unreachable!()
            }
            ProjectRequestPayload::GetProjectCanvasContext { .. } | ProjectRequestPayload::ReadProjectChecks { .. } => {
                unreachable!()
            }
            ProjectRequestPayload::CompareProjectTicketRef { project_id, name } => {
                self.compare_project_ticket_ref(project_id, name).await
            }
            ProjectRequestPayload::ReadProjectDirtyCount { project_id } => {
                self.read_project_dirty_count(project_id).await
            }
            ProjectRequestPayload::CompareProjectUserCopy { project_id } => {
                self.compare_project_user_copy(project_id).await
            }
            ProjectRequestPayload::UpsertProjectSlotDefinition {
                project_id,
                name,
                schema,
            } => self.upsert_slot_definition(project_id, name, schema).await,
            ProjectRequestPayload::ListProjectSlotDefinitions { project_id } => {
                self.list_slot_definitions(project_id).await
            }
            ProjectRequestPayload::UpsertProjectSlotValue {
                project_id,
                name,
                value,
            } => {
                self.upsert_project_slot_value(project_id, name, value)
                    .await
            }
            ProjectRequestPayload::ListProjectSlotValues { project_id } => {
                self.list_project_slot_values(project_id).await
            }
            ProjectRequestPayload::UploadGlobalCanvasScripts {
                scripts,
                project_context,
            } => {
                self.upload_canvas_scripts(None, scripts, None, project_context)
                    .await
            }
            ProjectRequestPayload::UploadProjectCanvasScripts { .. } => unreachable!(),
            ProjectRequestPayload::UploadTicketCanvasScripts { .. } => unreachable!(),
            ProjectRequestPayload::ResolveCanvasScript {
                project_id,
                tab,
                surface,
                width,
            } => {
                self.resolve_canvas_script(project_id, tab, surface, width)
                    .await
            }
            ProjectRequestPayload::ValidateProjectRoot { root_path } => {
                self.validate_project_root(Path::new(&root_path))
            }
            ProjectRequestPayload::SaveWorkspaceIntent { intent, if_absent } => {
                self.save_workspace_intent(intent, if_absent).await
            }
            ProjectRequestPayload::SetWorkspaceCancelMode { flow_id, cancel_mode } => {
                self.set_workspace_cancel_mode(flow_id, cancel_mode).await
            }
            ProjectRequestPayload::CommitBackStage {
                project_id,
                ticket_id,
                stage_number,
                flow_id,
                execution_id,
            } => {
                self.commit_back_stage(project_id, ticket_id, stage_number, flow_id, execution_id)
                    .await
            }
            ProjectRequestPayload::ReadMergeBackEligibility {
                ticket_id,
                stage_number,
            } => {
                self.read_merge_back_eligibility(ticket_id, stage_number)
                    .await
            }
            ProjectRequestPayload::ReleaseLandedExecution { .. } => {
                Err(WorkspaceError::LandingHandoffUnavailable.into())
            }
            ProjectRequestPayload::PrepareDirectMergeLocation { .. }
            | ProjectRequestPayload::ApplyDirectMerge { .. }
            | ProjectRequestPayload::RollbackUnpinnedMergeLocation { .. }
            | ProjectRequestPayload::CleanupDirectMerge { .. } => Err(WorkspaceError::LandingHandoffUnavailable.into()),
            ProjectRequestPayload::PrepareMergeBackWorktree { .. }
            | ProjectRequestPayload::WriteMergeBackResult { .. }
            | ProjectRequestPayload::VerifyMergeBackResult { .. }
            | ProjectRequestPayload::CleanupMergeBack { .. } => Err(WorkspaceError::LandingHandoffUnavailable.into()),
            // Routed through the landing worker in handle_message; reaching here means the route was bypassed.
            ProjectRequestPayload::LandExecution { .. } => Err(ProjectError::Workspace(Box::new(
                WorkspaceError::LandingHandoffUnavailable,
            ))),
            ProjectRequestPayload::PrepareStageReviewWorkspace { .. } => {
                Err(WorkspaceError::LandingHandoffUnavailable.into())
            }
            ProjectRequestPayload::ReadStageLanding { flow_id, execution_id } => {
                let state = JobRecordStore::new(&self.config_dir)
                    .read_landing(flow_id, execution_id)
                    .await?;
                Ok(ProjectResponse::StageLandingRead { state })
            }
            ProjectRequestPayload::ReadPublicationContext {
                flow_id,
                execution_id,
                execution_root,
                project_id,
            } => {
                let context = self
                    .read_publication_context(flow_id, execution_id, execution_root, project_id)
                    .await?;
                Ok(ProjectResponse::PublicationContextRead { context })
            }
            ProjectRequestPayload::ReadPublicationRecords { .. } => Err(ProjectError::PublicationSnapshotNotReady),
            ProjectRequestPayload::ReadWorkLocation {
                project_id,
                flow_id,
                execution_id,
            } => {
                self.read_work_location(project_id, flow_id, execution_id)
                    .await
            }
            ProjectRequestPayload::CaptureTask {
                ticket_id,
                stage_number,
                task_id,
                paths,
                subject,
                owners,
                completer,
            } => {
                self.admit_task_capture(super::messages::CaptureTaskInput {
                    ticket_id,
                    stage_number,
                    task_id,
                    paths,
                    subject,
                    owners,
                    completer,
                })
                .await?;
                Ok(ProjectResponse::TaskCaptureAdmitted)
            }
            ProjectRequestPayload::CaptureDelegatedTask {
                controller,
                delegation_id,
                execution_id,
                ticket_id,
                stage_number,
                task_id,
                paths,
                subject,
                owners,
                completer,
            } => {
                self.admit_remote_capture(super::messages::CaptureDelegatedTaskInput {
                    controller,
                    delegation_id,
                    execution_id,
                    ticket_id,
                    stage_number,
                    task_id,
                    paths,
                    subject,
                    owners,
                    completer,
                })
                .await?;
                Ok(ProjectResponse::TaskCaptureAdmitted)
            }
            ProjectRequestPayload::ResolveTicketCommit { .. }
            | ProjectRequestPayload::ReadLandingColumns { .. }
            | ProjectRequestPayload::ReadTicketFileEvidence { .. } => {
                unreachable!()
            }
            ProjectRequestPayload::ReadCurrentScripts { project_id } => self.read_current_scripts(project_id).await,
            ProjectRequestPayload::CheckRecordDependency {
                project_id,
                flow_id,
                execution_id,
                expected_parent,
                work_state,
            } => {
                self.check_record_dependency(project_id, flow_id, execution_id, expected_parent, work_state)
                    .await
            }
        }
    }
}
