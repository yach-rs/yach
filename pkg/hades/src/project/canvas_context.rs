use std::path::Path;

use aves::flow::{FlowExecutionId, FlowId};
use aves::machine::MachinePeerService;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use futures_util::future::try_join4;
use tokio::task::JoinSet;

use crate::enclave::RootStatus;
use crate::gate::{DecisionKind, GateSudoService, ListDecisionsInput};
use crate::publishing::{
    ConfigurationFacts, CredentialFact, ListProfilesInput, ProfilesListedOutput, UnavailableReason,
    dispatch_list_profiles,
};
use crate::ticket::{ListTicketViewsInput, ProjectId, ReopenReason, ReopenSource, dispatch_list_ticket_views};
use crate::user::{GetUserStateInput, dispatch_get_user_state};
use crate::utils::database::open_local_db;

use super::actor::Actor;
use super::canvas::{
    ProjectCanvasActors, ProjectCanvasAgent, ProjectCanvasAvailability, ProjectCanvasContext,
    ProjectCanvasCredentialState, ProjectCanvasDelivery, ProjectCanvasKnowledge, ProjectCanvasOwnershipArea,
    ProjectCanvasOwnershipStatus, ProjectCanvasPeer, ProjectCanvasPusher, ProjectCanvasPusherUnavailable,
    ProjectCanvasPushers, ProjectCanvasReadiness, ProjectCanvasStagePlacement, ProjectCanvasTicketRef,
    ProjectCanvasUser,
};
use super::knowledge_summary::read_knowledge_summary;
use super::messages::{
    ListProjectSlotValuesInput, ListProjectTasksInput, ProjectRequest, ProjectResponse, dispatch_list_project_routines,
    dispatch_list_project_slot_values,
};
use super::types::{
    HandedOverProjectRoot, Project, ProjectChecksRead, ProjectError, ProjectLandingState, ProjectTicketCommit,
};
use super::workspace::codeowners::{Owner, OwnershipRead, read_areas};
use super::workspace::{
    COMMIT_BACK_JOB_GET_SQL, HandedOverProjectRoot as WorkspaceHandedOverProjectRoot, JobRecordStore,
    ProjectGitHistory, ProjectHistoryEvidence, RootStore, WorkspaceError, checked_out_branch, compare_ref, git_head,
    read_dirty_count, read_history, supported_root,
};

const GET_COMPARISON_BASE_SQL: &str = include_str!("queries/get_comparison_base.sql");
const INSERT_COMPARISON_BASE_SQL: &str = include_str!("queries/insert_comparison_base.sql");

impl Actor {
    /// Loads the project on the mailbox, then checks the commit in the off-actor read set, so ticket reads never
    /// queue behind other Project work while git opens the repository.
    pub(super) async fn handle_resolve_ticket_commit(
        &self,
        request: ProjectRequest,
        project_id: String,
        expected_commit: Option<String>,
        reads: &mut JoinSet<()>,
    ) {
        let project = self.load_project(&project_id).await;
        reads.spawn(async move {
            let result = async {
                let project = project?.ok_or(ProjectError::NotFound)?;
                Self::resolve_ticket_commit(project, expected_commit).await
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    async fn resolve_ticket_commit(
        project: Project,
        expected_commit: Option<String>,
    ) -> Result<ProjectResponse, ProjectError> {
        let root_path = project
            .local_root()?
            .to_str()
            .ok_or(ProjectError::InvalidRootEncoding)?
            .to_owned();
        let commit = tokio::task::spawn_blocking(move || -> Result<_, ProjectError> {
            let (root, _) = HandedOverProjectRoot::validate(Path::new(&root_path))?;
            let repo = gix::open(root.path()).map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            let (commit_id, reason) = match expected_commit {
                Some(commit_id) => (commit_id, ReopenSource::LandedCommit),
                None => (
                    git_head(root.path()).ok_or(WorkspaceError::ProjectNotGit)?,
                    ReopenSource::ProjectHead,
                ),
            };
            let id =
                gix::ObjectId::from_hex(commit_id.as_bytes()).map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            repo.find_commit(id)
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            Ok(ProjectTicketCommit {
                root_path,
                commit_id,
                reason: ReopenReason {
                    source: reason,
                    dependency: None,
                },
            })
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)??;
        Ok(ProjectResponse::TicketCommitResolved { commit })
    }

    pub(super) async fn comparison_base(&self, project: &Project) -> Result<(Option<String>, String), ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(GET_COMPARISON_BASE_SQL, (project.id.as_str(),))
            .await?;
        if let Some(row) = rows.next().await? {
            return Ok((row.get(0)?, row.get(1)?));
        }
        let branch = checked_out_branch(project.local_root()?.to_path_buf()).await?;
        connection
            .execute(
                INSERT_COMPARISON_BASE_SQL,
                (project.id.as_str(), branch.as_deref(), "adopted_on_read"),
            )
            .await?;
        let mut rows = connection
            .query(GET_COMPARISON_BASE_SQL, (project.id.as_str(),))
            .await?;
        let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
        Ok((row.get(0)?, row.get(1)?))
    }

    /// Associate execution-specific gate evidence with matching Project landing records.
    pub(super) async fn join_history_evidence(
        config_dir: &Path,
        gate: Option<std::sync::Arc<dyn GateSudoService>>,
        project: &Project,
        history: &mut ProjectGitHistory,
    ) {
        let Some(gate) = gate else { return };
        for landing in &mut history.landings {
            let Ok(output) = gate
                .list_decisions(ListDecisionsInput {
                    ticket_id: landing.ticket_id.clone(),
                    stage_number: landing.stage_number,
                })
                .await
            else {
                continue;
            };
            if let Some(opening) = output.opening
                && let Some(execution_id) = opening.execution_id
                && opening.ticket_id == landing.ticket_id
                && opening.stage_number == landing.stage_number
                && Self::landing_matches(config_dir, project, execution_id, &landing.commit_id).await
            {
                landing.evidence = ProjectHistoryEvidence::MatchedOpening {
                    opening,
                    counted_votes: output.counted_votes,
                };
                continue;
            }
            if output.decisions.is_empty() {
                landing.evidence = ProjectHistoryEvidence::NoDecision;
                continue;
            }
            for decision in output.decisions.into_iter().rev().take(256) {
                let Some(basis) = decision.basis.as_ref() else { continue };
                if decision.kind != DecisionKind::Approval
                    || basis.ticket_id != landing.ticket_id
                    || basis.stage_number != landing.stage_number
                {
                    continue;
                }
                if Self::landing_matches(config_dir, project, basis.execution_id, &landing.commit_id).await {
                    landing.evidence = ProjectHistoryEvidence::MatchedApproval { decision };
                    break;
                }
            }
        }
    }

    async fn landing_matches(config_dir: &Path, project: &Project, execution: FlowExecutionId, commit: &str) -> bool {
        let result = async {
            let database = open_local_db(config_dir).await?;
            let connection = connect_database(&database).await?;
            let mut rows = connection.query(COMMIT_BACK_JOB_GET_SQL, (execution.to_string(),)).await?;
            let Some(row) = rows.next().await? else { return Ok::<_, ProjectError>(false) };
            let flow = FlowId(uuid::Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::NotFound)?);
            drop(rows);
            let Some(root) = RootStore::new(config_dir).load_execution(flow, execution).await? else { return Ok(false) };
            if project.local_root().ok() != Some(root.project_root.as_path()) { return Ok(false); }
            let state = JobRecordStore::new(config_dir).read_landing(flow, execution).await?;
            Ok(matches!(state, ProjectLandingState::Landed { landing } if landing.work.as_ref().is_some_and(|work| work.state == commit)))
        }.await;
        result.unwrap_or(false)
    }

    pub(super) async fn compare_project_ticket_ref(
        &self,
        project_id: String,
        name: String,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let (base, _) = self.comparison_base(&project).await?;
        let comparison = compare_ref(project.local_root()?.to_path_buf(), base, Some(name)).await?;
        Ok(ProjectResponse::ProjectTicketRefCompared { comparison })
    }

    pub(super) async fn read_project_dirty_count(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let count = read_dirty_count(project.local_root()?.to_path_buf()).await?;
        Ok(ProjectResponse::ProjectDirtyCountRead { count })
    }

    pub(super) async fn compare_project_user_copy(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let (base, _) = self.comparison_base(&project).await?;
        let comparison = compare_ref(project.local_root()?.to_path_buf(), base, None).await?;
        Ok(ProjectResponse::ProjectUserCopyCompared { comparison })
    }

    /// Read only the local facts needed by the dashboard, outside the actor mailbox.
    pub(super) async fn handle_project_checks(
        &self,
        request: ProjectRequest,
        project_id: String,
        reads: &mut JoinSet<()>,
    ) {
        let prepared = match self.load_project(&project_id).await {
            Ok(Some(project)) => {
                let base = self.comparison_base(&project).await;
                Ok((project, base))
            }
            Ok(None) => Err(ProjectError::NotFound),
            Err(error) => Err(error),
        };
        let context = self.context.clone();
        let machine_peer = self.machine_peer.clone();
        reads.spawn(async move {
            let result = async {
                let (project, base) = prepared?;
                let comparison_base = base.as_ref().ok().and_then(|(name, _)| name.clone());
                let root = project.local_root().ok().map(Path::to_path_buf);
                let root_for_checks = root.clone();
                let git_checks = tokio::task::spawn_blocking(move || {
                    let Some(root) = root_for_checks else {
                        return (
                            ProjectCanvasAvailability::NotChosen,
                            ProjectCanvasAvailability::Unavailable,
                        );
                    };
                    if HandedOverProjectRoot::validate(&root).is_err() {
                        return (
                            ProjectCanvasAvailability::Invalid,
                            ProjectCanvasAvailability::Unavailable,
                        );
                    }
                    let base = match base {
                        Ok((None, _)) => ProjectCanvasAvailability::NotChosen,
                        Ok((Some(base), _)) => {
                            let present = supported_root(&root)
                                && gix::open::Options::isolated()
                                    .open(root)
                                    .ok()
                                    .and_then(|repo| {
                                        repo.to_thread_local()
                                            .try_find_reference(base.as_str())
                                            .ok()
                                            .flatten()
                                            .and_then(|reference| reference.try_id().map(|id| id.detach()))
                                    })
                                    .is_some();
                            if present {
                                ProjectCanvasAvailability::Available
                            } else {
                                ProjectCanvasAvailability::Unavailable
                            }
                        }
                        Err(_) => ProjectCanvasAvailability::Unavailable,
                    };
                    (ProjectCanvasAvailability::Available, base)
                })
                .await
                .unwrap_or((
                    ProjectCanvasAvailability::Unavailable,
                    ProjectCanvasAvailability::Unavailable,
                ));
                let branch = match (root, &git_checks.0) {
                    (Some(root), ProjectCanvasAvailability::Available) => checked_out_branch(root).await.ok().flatten(),
                    _ => None,
                };
                let machine = if dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                    .await
                    .is_ok()
                {
                    ProjectCanvasAvailability::Available
                } else {
                    ProjectCanvasAvailability::Unavailable
                };
                let network = if let Some(peer) = machine_peer {
                    if peer.connectivity.is_enabled()
                        && peer.transport().await.1.is_some()
                        && peer.connectivity.is_enabled()
                    {
                        ProjectCanvasAvailability::Available
                    } else {
                        ProjectCanvasAvailability::Unavailable
                    }
                } else {
                    ProjectCanvasAvailability::Unavailable
                };
                let pushers = pusher_facts(
                    dispatch_list_profiles(
                        &context,
                        ListProfilesInput {
                            project_id: Some(ProjectId(project_id)),
                        },
                    )
                    .await
                    .ok(),
                );
                let pusher = if !matches!(&pushers.status, ProjectCanvasAvailability::Available)
                    || pushers
                        .profiles
                        .iter()
                        .any(|profile| profile.unavailable.is_some())
                {
                    ProjectCanvasAvailability::Unavailable
                } else if pushers.profiles.is_empty() {
                    ProjectCanvasAvailability::NotChosen
                } else {
                    ProjectCanvasAvailability::Available
                };
                let readiness = ProjectCanvasReadiness {
                    project_root: git_checks.0,
                    comparison_base: git_checks.1,
                    machine,
                    network,
                    pusher,
                    pushers: pushers.clone(),
                };
                Ok(ProjectResponse::ProjectChecksRead {
                    checks: ProjectChecksRead {
                        readiness,
                        pushers,
                        branch,
                        comparison_base,
                    },
                })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    /// Assemble canvas facts in the existing off-actor read task.
    pub(super) async fn handle_project_canvas_context(
        &self,
        request: ProjectRequest,
        project_id: String,
        reads: &mut JoinSet<()>,
    ) {
        let prepared = match self.load_project(&project_id).await {
            Ok(Some(project)) => self
                .comparison_base(&project)
                .await
                .map(|base| (project, base)),
            Ok(None) => Err(ProjectError::NotFound),
            Err(error) => Err(error),
        };
        let context = self.context.clone();
        let config_dir = self.config_dir.clone();
        let gate = self.gate.as_ref().and_then(ServiceReader::get);
        let enclave = self.enclave.clone();
        reads.spawn(async move {
            let result = async {
                let (project, (base, provenance)) = prepared?;
                let id = project.id.clone();
                let root = project.local_root()?.to_path_buf();
                // Independent reads run together; the ticket list dominates and no longer waits on the rest.
                let (tickets, tasks, fields, mut history) = try_join4(
                    async {
                        Ok::<_, ProjectError>(
                            dispatch_list_ticket_views(
                                &context,
                                ListTicketViewsInput {
                                    project_id: Some(id.clone()),
                                },
                            )
                            .await?
                            .tickets,
                        )
                    },
                    async {
                        Ok(
                            dispatch_list_project_routines(&context, ListProjectTasksInput { project_id: id.clone() })
                                .await?
                                .tasks,
                        )
                    },
                    async {
                        Ok(dispatch_list_project_slot_values(
                            &context,
                            ListProjectSlotValuesInput { project_id: id.clone() },
                        )
                        .await?
                        .values)
                    },
                    async { Ok(read_history(root.clone(), base.clone(), provenance).await?) },
                )
                .await?;
                Self::join_history_evidence(&config_dir, gate, &project, &mut history).await;
                let user_copy = compare_ref(root.clone(), base.clone(), None).await?;
                let dirty_count = read_dirty_count(root.clone()).await?;
                let root_for_validation = root.clone();
                let project_root = match tokio::task::spawn_blocking(move || {
                    HandedOverProjectRoot::validate(&root_for_validation).is_ok()
                })
                .await
                {
                    Ok(true) => ProjectCanvasAvailability::Available,
                    Ok(false) => ProjectCanvasAvailability::Invalid,
                    Err(_) => ProjectCanvasAvailability::Unavailable,
                };
                let machine_status = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                    .await
                    .ok()
                    .map(|output| output.status);
                let root_status = Self::read_root_status(enclave).await;
                let pushers = pusher_facts(
                    dispatch_list_profiles(
                        &context,
                        ListProfilesInput {
                            project_id: Some(ProjectId(id.clone())),
                        },
                    )
                    .await
                    .ok(),
                );
                let readiness = ProjectCanvasReadiness {
                    project_root,
                    comparison_base: if history.branch_ref.is_none() {
                        ProjectCanvasAvailability::NotChosen
                    } else if history.available {
                        ProjectCanvasAvailability::Available
                    } else {
                        ProjectCanvasAvailability::Unavailable
                    },
                    machine: if machine_status.is_some() {
                        ProjectCanvasAvailability::Available
                    } else {
                        ProjectCanvasAvailability::Unavailable
                    },
                    network: ProjectCanvasAvailability::Unavailable,
                    pusher: ProjectCanvasAvailability::NotChosen,
                    pushers: pushers.clone(),
                };
                let peers = machine_status.as_ref().map(|status| {
                    status
                        .peers
                        .admitted_remote_machines
                        .iter()
                        .map(|key| ProjectCanvasPeer {
                            machine_key: key.clone(),
                            liveness: ProjectCanvasAvailability::Unavailable,
                        })
                        .collect()
                });
                let known_user_key = match root_status {
                    Some(
                        RootStatus::Plaintext { public_key }
                        | RootStatus::Locked { public_key }
                        | RootStatus::Unlocked { public_key },
                    ) => Some(public_key),
                    Some(RootStatus::Rootless) | None => None,
                };
                let delivery = Some(ProjectCanvasDelivery {
                    network: readiness.network.clone(),
                    pusher: readiness.pusher.clone(),
                });
                // Placements come with the ticket views already read; no detail read per ticket.
                let stage_placements = Some(
                    tickets
                        .iter()
                        .flat_map(|ticket| {
                            ticket
                                .placements
                                .iter()
                                .map(|placement| ProjectCanvasStagePlacement {
                                    ticket_id: ticket.ticket.id.0.clone(),
                                    stage_number: placement.stage_number,
                                    machine_key: placement.machine.as_ref().map(ToString::to_string),
                                    known_base_commit: placement.known_base_commit.clone(),
                                })
                        })
                        .collect(),
                );
                let user = dispatch_get_user_state(&context, GetUserStateInput {})
                    .await
                    .ok()
                    .map(|output| ProjectCanvasUser {
                        display_name: output.state.display_name,
                        avatar_letter: output.state.avatar_letter,
                        identity_collected: output.state.identity_collected,
                    });
                let library = crate::utils::agents::library();
                let sonya = library
                    .agents_for()
                    .find(|agent| agent.id.as_ref() == "chief-of-staff")
                    .map(|agent| ProjectCanvasAgent {
                        id: agent.id.as_ref().to_owned(),
                        name: agent.name.to_owned(),
                    });
                let actors = ProjectCanvasActors {
                    user,
                    sonya,
                    pushers: ProjectCanvasAvailability::Unavailable,
                    pusher_profiles: pushers,
                };
                let mut ticket_refs = Vec::new();
                let mut ticket_refs_truncated = false;
                for ticket in &tickets {
                    for entry in &ticket.ticket.entries {
                        if entry.landed_commit().is_none() {
                            continue;
                        }
                        if ticket_refs.len() == 64 {
                            ticket_refs_truncated = true;
                            break;
                        }
                        let ref_name = ["yach/", &ticket.ticket.id.0, "/", &entry.stage_number.to_string()].concat();
                        let comparison = compare_ref(root.clone(), base.clone(), Some(ref_name.clone()))
                            .await
                            .ok();
                        ticket_refs.push(ProjectCanvasTicketRef {
                            ticket_id: ticket.ticket.id.0.clone(),
                            stage_number: entry.stage_number,
                            ref_name,
                            comparison,
                        });
                    }
                    if ticket_refs_truncated {
                        break;
                    }
                }
                let (ownership_status, ownership) = tokio::task::spawn_blocking(move || {
                    let root = WorkspaceHandedOverProjectRoot::new(&root)?;
                    let (status, areas) = match read_areas(&root) {
                        OwnershipRead::Missing => (ProjectCanvasOwnershipStatus::Missing, Vec::new()),
                        OwnershipRead::Failed => (ProjectCanvasOwnershipStatus::ReadFailed, Vec::new()),
                        OwnershipRead::Present(areas) => (ProjectCanvasOwnershipStatus::Present, areas),
                    };
                    let areas = areas
                        .into_iter()
                        .map(|area| ProjectCanvasOwnershipArea {
                            pattern: area.pattern,
                            owners: area
                                .owners
                                .into_iter()
                                .map(|owner| match owner {
                                    Owner::User(value) | Owner::Team(value) | Owner::Email(value) => value,
                                })
                                .collect(),
                            user_matches: None,
                        })
                        .collect();
                    Ok::<_, WorkspaceError>((status, areas))
                })
                .await
                .map_err(WorkspaceError::JobRecordWorker)??;
                let knowledge = ProjectCanvasKnowledge::from(read_knowledge_summary(&context).await);
                Ok(ProjectResponse::ProjectCanvasContextFound {
                    context: ProjectCanvasContext {
                        project_id: id,
                        project_name: project.name,
                        tickets,
                        tasks,
                        history,
                        user_copy,
                        dirty_count,
                        fields,
                        ownership,
                        ownership_status,
                        readiness,
                        machine_status,
                        root_status,
                        peers,
                        stage_placements,
                        delivery,
                        known_user_key,
                        actors,
                        ticket_refs,
                        ticket_refs_truncated,
                        knowledge,
                    },
                })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }
}

pub(super) fn pusher_facts(output: Option<ProfilesListedOutput>) -> ProjectCanvasPushers {
    let unavailable = || ProjectCanvasPushers {
        status: ProjectCanvasAvailability::Unavailable,
        profiles: Vec::new(),
    };
    let Some(output) = output else { return unavailable() };
    if output.profiles.len() != output.facts.len() {
        return unavailable();
    }
    let mut profiles = Vec::with_capacity(output.profiles.len());
    let mut facts = output.facts;
    for profile in output.profiles {
        let Some(index) = facts.iter().position(|fact| fact.profile_id == profile.id) else {
            return unavailable();
        };
        let fact = facts.swap_remove(index);
        if fact.provider != profile.provider {
            return unavailable();
        }
        profiles.push(pusher_fact(profile.name, fact));
    }
    ProjectCanvasPushers {
        status: ProjectCanvasAvailability::Available,
        profiles,
    }
}

fn pusher_fact(name: String, fact: ConfigurationFacts) -> ProjectCanvasPusher {
    let (credential, granted, origin_matches) = match fact.credential {
        CredentialFact::NotRequired => (ProjectCanvasCredentialState::NotRequired, None, None),
        CredentialFact::Missing => (ProjectCanvasCredentialState::Missing, None, None),
        CredentialFact::Present {
            granted,
            origin_matches,
        } => (
            ProjectCanvasCredentialState::Present,
            Some(granted),
            Some(origin_matches),
        ),
    };
    ProjectCanvasPusher {
        name,
        provider: fact.provider,
        credential,
        granted,
        origin_matches,
        unavailable: fact.unavailable.map(|reason| match reason {
            UnavailableReason::SharingNotEnabled => ProjectCanvasPusherUnavailable::SharingNotEnabled,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::pusher_facts;
    use crate::publishing::ProfilesListedOutput;

    #[test]
    fn projects_publishing_facts_without_inference() {
        let output: ProfilesListedOutput = serde_json::from_value(serde_json::json!({
            "profiles": [
                {"id": "00000000-0000-0000-0000-000000000001", "name": "Ready", "provider": "git", "settings": {}, "project_ids": []},
                {"id": "00000000-0000-0000-0000-000000000002", "name": "Ungranted", "provider": "git", "settings": {}, "project_ids": []},
                {"id": "00000000-0000-0000-0000-000000000003", "name": "Mismatch", "provider": "git", "settings": {}, "project_ids": []},
                {"id": "00000000-0000-0000-0000-000000000004", "name": "Share", "provider": "yach_share", "settings": {}, "project_ids": []},
                {"id": "00000000-0000-0000-0000-000000000005", "name": "Missing", "provider": "git", "settings": {}, "project_ids": []}
            ],
            "facts": [
                {"profile_id": "00000000-0000-0000-0000-000000000003", "provider": "git", "credential": {"Present": {"granted": true, "origin_matches": false}}, "unavailable": null},
                {"profile_id": "00000000-0000-0000-0000-000000000001", "provider": "git", "credential": {"Present": {"granted": true, "origin_matches": true}}, "unavailable": null},
                {"profile_id": "00000000-0000-0000-0000-000000000002", "provider": "git", "credential": {"Present": {"granted": false, "origin_matches": true}}, "unavailable": null},
                {"profile_id": "00000000-0000-0000-0000-000000000004", "provider": "yach_share", "credential": "NotRequired", "unavailable": "SharingNotEnabled"},
                {"profile_id": "00000000-0000-0000-0000-000000000005", "provider": "git", "credential": "Missing", "unavailable": null}
            ]
        })).unwrap();
        let actual = serde_json::to_value(pusher_facts(Some(output))).unwrap();
        assert_eq!(
            actual,
            serde_json::json!({"status": "available", "profiles": [
                {"name": "Ready", "provider": "git", "credential": "present", "granted": true, "origin_matches": true, "unavailable": null},
                {"name": "Ungranted", "provider": "git", "credential": "present", "granted": false, "origin_matches": true, "unavailable": null},
                {"name": "Mismatch", "provider": "git", "credential": "present", "granted": true, "origin_matches": false, "unavailable": null},
                {"name": "Share", "provider": "yach_share", "credential": "not_required", "granted": null, "origin_matches": null, "unavailable": "sharing_not_enabled"},
                {"name": "Missing", "provider": "git", "credential": "missing", "granted": null, "origin_matches": null, "unavailable": null}
            ]})
        );
    }

    #[test]
    fn failed_publishing_read_is_unavailable() {
        assert_eq!(
            serde_json::to_value(pusher_facts(None)).unwrap(),
            serde_json::json!({"status": "unavailable", "profiles": []})
        );
    }
}
