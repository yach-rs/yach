use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use tokio::task::JoinSet;

use crate::enclave::RootStatus;
use crate::publishing::{
    ConfigurationFacts, CredentialFact, ListProfilesInput, ProfilesListedOutput, UnavailableReason,
    dispatch_list_profiles,
};
use crate::ticket::{
    GetTicketDetailInput, ListTicketViewsInput, ProjectId, dispatch_get_ticket_detail, dispatch_list_ticket_views,
};
use crate::user::{GetUserStateInput, dispatch_get_user_state};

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
    ListProjectSlotValuesInput, ListProjectTasksInput, ProjectRequest, ProjectResponse,
    dispatch_list_project_slot_values, dispatch_list_project_tasks,
};
use super::types::{HandedOverProjectRoot, ProjectError};
use super::workspace::codeowners::{Owner, OwnershipRead, read_areas};
use super::workspace::{
    HandedOverProjectRoot as WorkspaceHandedOverProjectRoot, WorkspaceError, compare_ref, read_dirty_count,
    read_history,
};

impl Actor {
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
                let tickets = dispatch_list_ticket_views(
                    &context,
                    ListTicketViewsInput {
                        project_id: Some(id.clone()),
                    },
                )
                .await?
                .tickets;
                let tasks = dispatch_list_project_tasks(&context, ListProjectTasksInput { project_id: id.clone() })
                    .await?
                    .tasks;
                let fields =
                    dispatch_list_project_slot_values(&context, ListProjectSlotValuesInput { project_id: id.clone() })
                        .await?
                        .values;
                let root = project.local_root()?.to_path_buf();
                let mut history = read_history(root.clone(), base.clone(), provenance).await?;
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
                let mut stage_placements = Some(Vec::new());
                for ticket in &tickets {
                    let detail = dispatch_get_ticket_detail(
                        &context,
                        GetTicketDetailInput {
                            ticket_id: ticket.ticket.id.clone(),
                        },
                    )
                    .await
                    .ok()
                    .and_then(|output| output.detail.stages);
                    match (stage_placements.as_mut(), detail) {
                        (Some(placements), Some(stages)) => {
                            placements.extend(stages.into_iter().map(|stage| ProjectCanvasStagePlacement {
                                ticket_id: ticket.ticket.id.0.clone(),
                                stage_number: stage.stage_number,
                                machine_key: stage.placement_machine.map(|machine| machine.to_string()),
                                known_base_commit: stage.known_base_commit,
                            }))
                        }
                        _ => {
                            stage_placements = None;
                            break;
                        }
                    }
                }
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

fn pusher_facts(output: Option<ProfilesListedOutput>) -> ProjectCanvasPushers {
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
            UnavailableReason::ProjectChainUnavailable => ProjectCanvasPusherUnavailable::ProjectChainUnavailable,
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
                {"profile_id": "00000000-0000-0000-0000-000000000004", "provider": "yach_share", "credential": "NotRequired", "unavailable": "ProjectChainUnavailable"},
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
                {"name": "Share", "provider": "yach_share", "credential": "not_required", "granted": null, "origin_matches": null, "unavailable": "project_chain_unavailable"},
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
