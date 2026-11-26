use std::collections::HashMap;

use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionSnapshot, ListTerminalExecutionsInput, dispatch_list_terminal_executions};
use aves::machine::{
    MachineStatus,
    messages::{ReadMachineStatusInput, dispatch_read_machine_status},
};
use corv::{ListProvidersInput, dispatch_list_providers};
use gpui::{Context, Entity, Subscription, Task};
use serde::Deserialize;
use serde_json::{Value, from_value, json};

use crate::application::shell::services::DomainServices;
use crate::components::library::{OrderChanged, OrderState};
use crate::components::project_store::ProjectStore;
use crate::labels::workshop as labels;
use crate::settings::store::{read_workshop_order, save_workshop_order};
use hades::app::discuss_context_operation;
use hades::documents::{
    GetWorkbookSchemaInput, ListWorkbookSchemasInput, WorkbookEntry, WorkbookSchema, dispatch_get_workbook_schema,
    dispatch_list_workbook_schemas,
};
use hades::gate::{ListPoliciesInput, RoleScope, dispatch_list_policies};
use hades::project::{ListWorkbooksInput, Project, Workbook, WorkbookLevel, dispatch_list_workbooks};
use hades::publishing::{ConfigurationFacts, ListProfilesInput, dispatch_list_profiles};
use hades::tasks::{
    CheckTaskSetupEligibilityInput, ListTaskListsInput, ListTaskSchemasInput, SaveTaskListInput, SaveTaskSchemaInput,
    SetTaskSchemaAttachmentsInput, StageTaskSetup, TaskList, TaskSchema, TaskSchemaId, TaskSetupIssue,
    dispatch_check_task_setup_eligibility, dispatch_list_task_lists, dispatch_list_task_schemas,
    dispatch_save_task_list, dispatch_save_task_schema, dispatch_set_task_schema_attachments,
};
use hades::ticket::CapabilitySubject;
use hades::ticket::ProjectId;
use hades::user::WorkshopRoom;
use hades::utils::agents;
use hades::utils::events::YachBroadcast;
use hades::workshop::{
    DismissSuggestionInput, LinkRow, ListStageDraftsInput, ListWorkshopFinishedWorkInput, ListWorkshopLinksInput,
    ListWorkshopProjectPatchesInput, ListWorkshopResearchersInput, ListWorkshopTrialsInput, ListWorkshopWorkInput,
    ProjectPatchRow, StageDraftRow, TrialRow, WorkItemRow, dispatch_list_stage_drafts,
    dispatch_list_workshop_finished_work, dispatch_list_workshop_links, dispatch_list_workshop_project_patches,
    dispatch_list_workshop_researchers, dispatch_list_workshop_trials, dispatch_list_workshop_work,
};

use super::WorkshopPage;

impl WorkshopPage {
    pub(super) fn persist_library_order(
        order: &Entity<OrderState>,
        domains: &DomainServices,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let bus = domains.requests.clone();
        let (writes, mut pending) = tokio::sync::mpsc::unbounded_channel::<OrderChanged>();
        let (results, mut updates) = tokio::sync::mpsc::unbounded_channel();
        let load = domains.runtime.spawn({
            let bus = bus.clone();
            async move { read_workshop_order(&bus).await }
        });
        domains.runtime.spawn(async move {
            while let Some(change) = pending.recv().await {
                let result = save_workshop_order(&bus, change.tab, change.ids).await;
                if results.send(result).is_err() {
                    break;
                }
            }
        });
        let view = order.clone();
        cx.spawn(async move |_, cx| {
            let loaded = load.await;
            view.update(cx, |view, cx| match loaded {
                Ok(Ok(settings)) => view.loaded(settings.tabs, cx),
                _ => view.report_failure(true, cx),
            });
            while let Some(result) = updates.recv().await {
                view.update(cx, |view, cx| view.report_failure(result.is_err(), cx));
            }
        })
        .detach();
        cx.subscribe(order, move |_, _, change: &OrderChanged, _| {
            let _ = writes.send(change.clone());
        })
    }
}

#[derive(Clone)]
pub(super) struct WorkshopData {
    pub(super) trials: Vec<TrialRow>,
    pub(super) work: Vec<WorkItemRow>,
    pub(super) builds: Result<Vec<WorkItemRow>, ()>,
    pub(super) links: Vec<LinkRow>,
    pub(super) projects: Vec<Project>,
    pub(super) patches: Result<Vec<ProjectPatchRow>, ()>,
    pub(super) terminal_executions: Result<Vec<FlowExecutionSnapshot>, ()>,
    pub(super) machine_status: Result<MachineStatus, ()>,
    pub(super) publication_facts: HashMap<String, Result<Vec<(String, ConfigurationFacts)>, ()>>,
    pub(super) drafts: Result<Vec<StageDraftRow>, ()>,
    pub(super) todo_schemas: Result<Vec<TaskSchema>, &'static str>,
    pub(super) todo_lists: Result<Vec<TaskList>, &'static str>,
    /// Global reviewer quorum policy IDs a phase's gate may select.
    pub(super) quorum_policies: Result<Vec<String>, ()>,
    /// Who an interactive session may run as: each installed provider's default, then its installed agents.
    pub(super) session_agents: Result<Vec<SessionAgent>, ()>,
    /// Every workbook schema a phase may use for its ticket workbook, with the entries of its current revision.
    pub(super) workbook_schemas: Result<Vec<(WorkbookSchema, Vec<WorkbookEntry>)>, ()>,
    /// Every global workbook a phase may attach and a task list may name.
    pub(super) global_workbooks: Result<Vec<Workbook>, ()>,
}

/// Reads each workbook schema's current entries so a phase can choose what it writes and reads.
pub(super) async fn phase_workbook_schemas(
    requests: &BusRpcContext,
) -> Result<Vec<(WorkbookSchema, Vec<WorkbookEntry>)>, ()> {
    let schemas = dispatch_list_workbook_schemas(requests, ListWorkbookSchemasInput {})
        .await
        .map_err(|_| ())?
        .schemas;
    let mut loaded = Vec::with_capacity(schemas.len());
    for schema in schemas {
        let output = dispatch_get_workbook_schema(requests, GetWorkbookSchemaInput { schema_id: schema.id })
            .await
            .map_err(|_| ())?;
        let entries = output
            .revisions
            .into_iter()
            .find(|revision| revision.revision == output.schema.current_revision)
            .map(|revision| revision.entries)
            .unwrap_or_default();
        loaded.push((output.schema, entries));
    }
    Ok(loaded)
}

/// One choice for an interactive session: a provider, and the agent it launches (none for its default).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SessionAgent {
    pub(super) provider: String,
    pub(super) subject: Option<CapabilitySubject>,
    pub(super) label: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentClaim {
    provider_name: String,
    asset_id: String,
    basis: String,
    team_leader_id: Option<String>,
    provider_installed: bool,
    definition_present: bool,
}

#[derive(Deserialize)]
struct AgentClaims {
    agents: Vec<AgentClaim>,
}

#[derive(Deserialize)]
struct CustomAgent {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct CustomAgents {
    entries: Vec<CustomAgent>,
}

async fn discuss_query(context: &BusRpcContext, name: &'static str) -> Result<Value, ()> {
    let operation = discuss_context_operation(name).ok_or(())?;
    (operation.dispatch)(context.clone(), json!({}))
        .await
        .map_err(|_| ())
}

/// Every installed provider's default, followed by the agents installed for it that can lead a session:
/// a team's leader (built-in or custom) or a standalone custom agent. Team followers cannot launch alone.
async fn session_agents(context: &BusRpcContext) -> Result<Vec<SessionAgent>, ()> {
    let providers = dispatch_list_providers(context, ListProvidersInput {})
        .await
        .map_err(|_| ())?
        .providers;
    let claims: AgentClaims =
        from_value(discuss_query(context, "listProviderInstalledAssets").await?).map_err(|_| ())?;
    let custom: CustomAgents = from_value(discuss_query(context, "listCustomAgents").await?).map_err(|_| ())?;
    let catalog = agents::library();
    let name = |id: &str| {
        catalog
            .agents_for()
            .find(|agent| agent.id.as_ref() == id)
            .map(|agent| agent.name.to_owned())
            .or_else(|| {
                custom
                    .entries
                    .iter()
                    .find(|agent| agent.id == id)
                    .map(|agent| agent.name.clone())
            })
            .unwrap_or_else(|| id.to_owned())
    };
    let mut choices = Vec::new();
    for provider in providers.into_iter().map(|provider| provider.provider_name) {
        choices.push(SessionAgent {
            label: labels::session_provider_default(&provider),
            provider: provider.clone(),
            subject: None,
        });
        for claim in claims
            .agents
            .iter()
            .filter(|claim| claim.provider_name == provider && claim.provider_installed && claim.definition_present)
        {
            let subject = match claim.basis.as_str() {
                "team" if claim.team_leader_id.as_deref() == Some(claim.asset_id.as_str()) => {
                    CapabilitySubject::Team(claim.asset_id.clone())
                }
                "standalone" => CapabilitySubject::Agent(claim.asset_id.clone()),
                _ => continue,
            };
            let choice = SessionAgent {
                label: labels::session_agent(&name(&claim.asset_id), &provider),
                provider: provider.clone(),
                subject: Some(subject),
            };
            if !choices.contains(&choice) {
                choices.push(choice);
            }
        }
    }
    Ok(choices)
}

pub(super) struct WorkshopState {
    pub(super) domains: Option<DomainServices>,
    pub(super) data: Option<Result<WorkshopData, ()>>,
    pub(super) readiness: HashMap<String, Result<hades::workshop::ReadinessReport, ()>>,
    pub(super) patch_confirmation: Option<uuid::Uuid>,
    pub(super) patch_errors: HashMap<uuid::Uuid, String>,
    pub(super) patch_busy: Option<uuid::Uuid>,
    generation: u64,
    loading: bool,
    pub(super) dirty: bool,
    pub(super) busy: bool,
    pub(super) failed: bool,
    pub(super) dismiss_failed: bool,
    _watch: Option<Task<()>>,
}

impl WorkshopState {
    pub(super) fn new(domains: Option<DomainServices>, cx: &mut Context<WorkshopPage>) -> Self {
        let watch = domains.as_ref().map(|domains| {
            let mut events = domains.subscribe();
            cx.spawn(async move |weak, cx| {
                loop {
                    match events.recv().await {
                        Ok(
                            YachBroadcast::Workshop(_)
                            | YachBroadcast::Flow(_)
                            | YachBroadcast::Publishing(_)
                            | YachBroadcast::Task(_)
                            | YachBroadcast::Machine(_),
                        )
                        | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if weak.update(cx, |page, cx| page.refresh_floor(cx)).is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        _ => {}
                    }
                }
            })
        });
        Self {
            domains,
            data: None,
            readiness: HashMap::new(),
            patch_confirmation: None,
            patch_errors: HashMap::new(),
            patch_busy: None,
            generation: 0,
            loading: false,
            dirty: false,
            busy: false,
            failed: false,
            dismiss_failed: false,
            _watch: watch,
        }
    }
}

impl WorkshopPage {
    pub(super) fn save_task_schema(
        &mut self,
        input: SaveTaskSchemaInput,
        cx: &mut Context<Self>,
    ) -> Task<Result<TaskSchema, &'static str>> {
        let spawned = self.data.domains.as_ref().map(|domains| {
            let requests = domains.requests.clone();
            domains.runtime.spawn(async move {
                dispatch_save_task_schema(&requests, input)
                    .await
                    .map(|output| output.schema)
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = match spawned {
                Some(spawned) => spawned
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .ok_or(labels::TASK_SCHEMA_SAVE_FAILED),
                None => Err(labels::TASK_SCHEMA_SAVE_FAILED),
            };
            if result.is_ok() {
                let _ = weak.update(cx, |page, cx| page.refresh_floor(cx));
            }
            result
        })
    }

    pub(super) fn save_task_list(
        &mut self,
        input: SaveTaskListInput,
        cx: &mut Context<Self>,
    ) -> Task<Result<TaskList, &'static str>> {
        let spawned = self.data.domains.as_ref().map(|domains| {
            let requests = domains.requests.clone();
            domains.runtime.spawn(async move {
                dispatch_save_task_list(&requests, input)
                    .await
                    .map(|output| output.list)
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = match spawned {
                Some(spawned) => spawned
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .ok_or(labels::TASK_LIST_SAVE_FAILED),
                None => Err(labels::TASK_LIST_SAVE_FAILED),
            };
            if result.is_ok() {
                let _ = weak.update(cx, |page, cx| page.refresh_floor(cx));
            }
            result
        })
    }

    pub(super) fn set_task_schema_attachments(
        &mut self,
        schema_id: TaskSchemaId,
        project_ids: Vec<ProjectId>,
        cx: &mut Context<Self>,
    ) -> Task<Result<TaskSchema, &'static str>> {
        let spawned = self.data.domains.as_ref().map(|domains| {
            let requests = domains.requests.clone();
            domains.runtime.spawn(async move {
                dispatch_set_task_schema_attachments(
                    &requests,
                    SetTaskSchemaAttachmentsInput { schema_id, project_ids },
                )
                .await
                .map(|output| output.schema)
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = match spawned {
                Some(spawned) => spawned
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .ok_or(labels::TASK_SCHEMA_SAVE_FAILED),
                None => Err(labels::TASK_SCHEMA_SAVE_FAILED),
            };
            if result.is_ok() {
                let _ = weak.update(cx, |page, cx| page.refresh_floor(cx));
            }
            result
        })
    }

    pub(super) fn check_task_setup_eligibility(
        &self,
        project_id: ProjectId,
        setups: Vec<StageTaskSetup>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<TaskSetupIssue>, ()>> {
        let spawned = self.data.domains.as_ref().map(|domains| {
            let requests = domains.requests.clone();
            domains.runtime.spawn(async move {
                dispatch_check_task_setup_eligibility(&requests, CheckTaskSetupEligibilityInput { project_id, setups })
                    .await
                    .map(|output| output.issues)
                    .map_err(|_| ())
            })
        });
        cx.spawn(async move |_, _| match spawned {
            Some(spawned) => spawned.await.unwrap_or(Err(())),
            None => Err(()),
        })
    }

    pub(super) fn refresh_floor(&mut self, cx: &mut Context<Self>) {
        use hades::workshop::AppliedTarget;

        if !self.active || !self.visible {
            return;
        }
        if self.data.loading {
            self.data.dirty = true;
            return;
        }
        let Some(domains) = self.data.domains.clone() else {
            self.data.data = Some(Err(()));
            return;
        };
        self.data.generation = self.data.generation.wrapping_add(1);
        self.data.loading = true;
        self.data.dirty = false;
        let generation = self.data.generation;
        let requests = domains.requests.clone();
        let projects = ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned());
        let spawned = domains.runtime.spawn(async move {
            let trials = dispatch_list_workshop_trials(&requests, ListWorkshopTrialsInput {})
                .await
                .map_err(|_| ())?
                .trials;
            let work = dispatch_list_workshop_work(&requests, ListWorkshopWorkInput { room: None })
                .await
                .map_err(|_| ())?
                .items;
            let builds = dispatch_list_workshop_work(
                &requests,
                ListWorkshopWorkInput {
                    room: Some(WorkshopRoom::Build),
                },
            )
            .await
            .map(|output| output.items)
            .map_err(|_| ());
            let links = dispatch_list_workshop_links(
                &requests,
                ListWorkshopLinksInput {
                    project_id: None,
                    room: None,
                },
            )
            .await
            .map_err(|_| ())?
            .links;
            let has_applied_task = links.iter().any(|link| {
                !link.detached
                    && matches!(&link.target, Some(AppliedTarget::Tasks(_)))
                    && work
                        .iter()
                        .any(|item| item.room == WorkshopRoom::Tasks && item.id == link.work_item_id)
            });
            let terminal_executions = if has_applied_task {
                dispatch_list_terminal_executions(&requests, ListTerminalExecutionsInput {})
                    .await
                    .map(|output| output.executions)
                    .map_err(|_| ())
            } else {
                Ok(Vec::new())
            };
            let projects = projects.unwrap_or(Err(()))?;
            let machine_status = dispatch_read_machine_status(&requests, ReadMachineStatusInput {})
                .await
                .map(|output| output.status)
                .map_err(|_| ());
            let mut publication_facts = HashMap::new();
            for link in links
                .iter()
                .filter(|link| !link.detached && matches!(&link.target, Some(AppliedTarget::Publication { .. })))
            {
                if publication_facts.contains_key(&link.project_id) {
                    continue;
                }
                let result = dispatch_list_profiles(
                    &requests,
                    ListProfilesInput {
                        project_id: Some(ProjectId(link.project_id.clone())),
                    },
                )
                .await
                .map_err(|_| ())
                .map(|output| {
                    output
                        .facts
                        .into_iter()
                        .filter_map(|fact| {
                            output
                                .profiles
                                .iter()
                                .find(|profile| profile.id == fact.profile_id && profile.provider == fact.provider)
                                .map(|profile| (profile.name.clone(), fact))
                        })
                        .collect()
                });
                publication_facts.insert(link.project_id.clone(), result);
            }
            let patches = dispatch_list_workshop_project_patches(
                &requests,
                ListWorkshopProjectPatchesInput {
                    project_id: None,
                    status: None,
                },
            )
            .await
            .map(|output| output.patches)
            .map_err(|_| ());
            dispatch_list_workshop_finished_work(&requests, ListWorkshopFinishedWorkInput { project_id: None })
                .await
                .map_err(|_| ())?;
            dispatch_list_workshop_researchers(&requests, ListWorkshopResearchersInput {})
                .await
                .map_err(|_| ())?;
            let drafts = dispatch_list_stage_drafts(&requests, ListStageDraftsInput {})
                .await
                .map(|output| output.drafts)
                .map_err(|_| ());
            let quorum_policies = dispatch_list_policies(
                &requests,
                ListPoliciesInput {
                    scope: RoleScope::Global,
                },
            )
            .await
            .map(|output| {
                output
                    .policies
                    .into_iter()
                    .map(|policy| policy.id)
                    .collect()
            })
            .map_err(|_| ());
            let session_agents = session_agents(&requests).await;
            let todo_schemas = dispatch_list_task_schemas(&requests, ListTaskSchemasInput {})
                .await
                .map(|output| output.schemas)
                .map_err(|_| labels::TASK_LOAD_FAILED);
            let todo_lists = dispatch_list_task_lists(&requests, ListTaskListsInput {})
                .await
                .map(|output| output.lists)
                .map_err(|_| labels::TASK_LOAD_FAILED);
            let workbook_schemas = phase_workbook_schemas(&requests).await;
            let global_workbooks = dispatch_list_workbooks(
                &requests,
                ListWorkbooksInput {
                    level: Some(WorkbookLevel::Global),
                    project_id: None,
                },
            )
            .await
            .map(|output| output.workbooks)
            .map_err(|_| ());
            Ok(WorkshopData {
                workbook_schemas,
                global_workbooks,
                trials,
                work,
                builds,
                links,
                projects,
                patches,
                terminal_executions,
                machine_status,
                publication_facts,
                drafts,
                todo_schemas,
                todo_lists,
                quorum_policies,
                session_agents,
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = spawned.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |page, cx| {
                if page.data.generation == generation {
                    page.data.loading = false;
                    page.data.data = Some(result);
                    page.clear_task_eligibility();
                    if page.active && page.visible {
                        cx.notify();
                        if page.data.dirty {
                            page.refresh_floor(cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// Dismisses a suggestion and refreshes the sidebar.
    pub(super) fn dismiss_floor_suggestion(&mut self, suggestion_id: String, cx: &mut Context<Self>) {
        let Some(domains) = self.data.domains.clone() else {
            self.data.dismiss_failed = true;
            cx.notify();
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.data.dismiss_failed = true;
            cx.notify();
            return;
        };
        self.data.busy = true;
        self.data.dismiss_failed = false;
        let spawned = domains.runtime.spawn(async move {
            service
                .dismiss_suggestion(DismissSuggestionInput { suggestion_id })
                .await
                .map(|_| ())
                .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let ok = matches!(spawned.await, Ok(Ok(())));
            let _ = weak.update(cx, |page, cx| {
                page.data.busy = false;
                page.data.dismiss_failed = !ok;
                page.refresh_floor(cx);
                page.refresh_suggestions(cx);
                cx.notify();
            });
        })
        .detach();
    }
}
