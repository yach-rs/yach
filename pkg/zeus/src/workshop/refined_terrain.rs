use aves::flow::{FlowExecutionSnapshot, ListActiveExecutionsInput, dispatch_list_active_executions};
use gpui::{Context, ParentElement as _, Render, Styled as _, Subscription, Task, Window, div};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName};

use crate::application::{shell::services::DomainServices, theme};
use crate::components::project_store::ProjectStore;
use crate::labels::workshop as labels;
use hades::enclave::RootStatus;
use hades::project::canvas::{ProjectCanvasContext, ProjectCanvasCredentialState};
use hades::project::ReadDelegationForFlowInput;
use hades::ticket::TicketDetail;
use hermes::{GlobalUnit, StoreChange};
use tokio::sync::broadcast::error::RecvError;

type TerrainData = (
    Vec<ProjectCanvasContext>,
    Vec<TicketDetail>,
    Vec<FlowExecutionSnapshot>,
    std::collections::BTreeMap<String, Option<String>>,
);

pub(crate) struct RefinedTerrain {
    data: Option<Result<TerrainData, ()>>,
    project_id: String,
    domains: DomainServices,
    generation: u64,
    visible: bool,
    loading: bool,
    dirty: bool,
    _watch: Task<()>,
    _project_watch: Option<Subscription>,
}

impl RefinedTerrain {
    pub(crate) fn new(project_id: String, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        // Projects, tickets, running executions and their placement all come from the store.
        let mut changes = domains.store.subscribe();
        let watch = cx.spawn(async move |weak, cx| {
            loop {
                let refresh = match changes.recv().await {
                    Ok(
                        StoreChange::Project(_)
                        | StoreChange::Ticket { .. }
                        | StoreChange::Tickets
                        | StoreChange::All
                        | StoreChange::Global(GlobalUnit::Executions | GlobalUnit::Machine | GlobalUnit::Enclave),
                    )
                    | Err(RecvError::Lagged(_)) => true,
                    Err(RecvError::Closed) => break,
                    Ok(_) => false,
                };
                match refresh {
                    true => {
                        if weak
                            .update(cx, |view: &mut Self, cx| view.refresh(cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    false => {}
                }
            }
        });
        let project_watch =
            ProjectStore::global(cx).map(|store| cx.observe(&store, |view: &mut Self, _, cx| view.refresh(cx)));
        Self {
            data: None,
            project_id,
            domains,
            generation: 0,
            visible: false,
            loading: false,
            dirty: false,
            _watch: watch,
            _project_watch: project_watch,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        if self.loading {
            self.dirty = true;
            return;
        }
        // Each project's context and every ticket's detail as the store holds them. Until the store holds them
        // all, nothing is shown: asking starts the reads, and their arrival is announced.
        let store = &self.domains.store;
        let held = match ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned()) {
            None => None,
            Some(Err(())) => Some(Err(())),
            Some(Ok(projects)) => {
                let contexts = projects
                    .iter()
                    .map(|project| store.canvas_context(&project.id))
                    .collect::<Option<Vec<_>>>();
                let details = store.tickets().map(|tickets| {
                    tickets.map(|tickets| {
                        tickets
                            .into_iter()
                            .filter_map(|ticket| ticket.detail.map(|detail| detail.as_ref().clone()))
                            .collect::<Vec<_>>()
                    })
                });
                contexts.zip(details).map(|(contexts, details)| {
                    let contexts = contexts
                        .into_iter()
                        .map(|context| context.map(|context| context.as_ref().clone()))
                        .collect::<Result<Vec<_>, ()>>()?;
                    Ok((contexts, details?))
                })
            }
        };
        let Some(held) = held else {
            return;
        };
        self.loading = true;
        self.dirty = false;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let project_service = self.domains.project.clone();
        let task = self.domains.runtime.spawn(async move {
            let (contexts, details) = held?;
            let active = store
                .query_global(GlobalUnit::Executions, "active", |requests| async move {
                    dispatch_list_active_executions(&requests, ListActiveExecutionsInput {}).await
                })
                .await
                .map_err(|_| ())?
                .executions
                .clone();
            let mut executors = std::collections::BTreeMap::new();
            for execution in &active {
                let flow_id = execution.flow_id;
                let service = project_service.clone();
                let key = ["delegation:", &flow_id.to_string()].concat();
                let output = store
                    .query_global(GlobalUnit::Executions, &key, |_| async move {
                        service
                            .read_delegation_for_flow(ReadDelegationForFlowInput { flow_id })
                            .await
                            .map_err(|_| ())
                    })
                    .await?;
                executors.insert(
                    execution.execution_id.to_string(),
                    output
                        .record
                        .as_ref()
                        .map(|record| record.manifest.executor.to_string()),
                );
            }
            Ok((contexts, details, active, executors))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |view, cx| {
                if view.generation == generation {
                    view.loading = false;
                    view.data = Some(result);
                    if view.visible {
                        cx.notify();
                        if view.dirty {
                            view.refresh(cx);
                        }
                    }
                }
            });
        })
        .detach();
    }
}

impl RefinedTerrain {
    pub(super) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.refresh(cx);
        } else {
            self.dirty = false;
        }
    }

    pub(super) fn select_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        if self.project_id != project_id {
            self.project_id = project_id;
            cx.notify();
        }
    }
}

impl Render for RefinedTerrain {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .child(theme::section_heading(labels::REFINED_TERRAIN));
        let (contexts, details, active, executors) = match &self.data {
            None => return body.child(labels::FLOOR_LOADING),
            Some(Err(())) => return body.child(labels::PROJECT_LOAD_FAILED),
            Some(Ok(data)) => data,
        };
        let Some(data) = contexts
            .iter()
            .find(|context| context.project_id == self.project_id)
        else {
            return body.child(labels::FLYOVER_UNAVAILABLE);
        };
        let Some(machine) = &data.machine_status else {
            return body.child(labels::FLYOVER_UNAVAILABLE);
        };
        let local = machine.transport_identity.to_string();
        body = body
            .child(theme::section_heading(labels::ROOM_TERRAIN_MAP))
            .child(labels::ROOM_TERRAIN_MAP_KNOWN);
        let mut attributed = std::collections::BTreeSet::new();
        let mut machines = vec![(local.clone(), machine.inventory.local.name.clone())];
        machines.extend(
            machine
                .peers
                .admitted_remote_machines
                .iter()
                .filter_map(|key| {
                    key.parse::<aves::auth::MachineIssuerId>()
                        .ok()
                        .map(|id| (id.to_string(), labels::ROOM_TERRAIN_ADMITTED.to_owned()))
                }),
        );
        let mut nodes = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_start()
            .gap_4()
            .p_3()
            .border_1()
            .border_color(cx.theme().border);
        for (key, name) in machines {
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .max_w(gpui::rems(24.0))
                .border_1()
                .border_color(cx.theme().border)
                .p_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(IconName::HardDrive))
                        .child(theme::ticket_heading(name)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(key.clone()),
                )
                .child(if key == local {
                    labels::ROOM_TERRAIN_LOCAL
                } else {
                    labels::ROOM_TERRAIN_ADMITTED
                })
                .child(labels::REFINED_REACHABILITY);
            if key == local {
                row = row.child(match &data.root_status {
                    Some(RootStatus::Rootless) => labels::REFINED_ROOT_REMOTE,
                    Some(RootStatus::Plaintext { .. }) => labels::REFINED_ROOT_PLAINTEXT,
                    Some(RootStatus::Locked { .. }) => labels::REFINED_ROOT_LOCKED,
                    Some(RootStatus::Unlocked { .. }) => labels::REFINED_ROOT_UNLOCKED,
                    None => labels::REFINED_ROOT_UNAVAILABLE,
                });
            } else {
                row = row.child(labels::REFINED_ROOT_UNAVAILABLE);
            }
            row = row.child(labels::REFINED_STAGES);
            for project in contexts {
                if let Some(placements) = &project.stage_placements {
                    for stage in placements
                        .iter()
                        .filter(|stage| stage.machine_key.as_deref().unwrap_or(&local) == key)
                    {
                        row = row
                            .child(project.project_name.clone())
                            .child(labels::refined_stage(&stage.ticket_id, stage.stage_number));
                    }
                } else {
                    row = row.child(labels::FLYOVER_UNAVAILABLE);
                }
            }
            row = row.child(labels::ROUTINES);
            for project in contexts {
                for task in &project.tasks {
                    if task.owner_machine.as_deref() == Some(key.as_str()) {
                        row = row
                            .child(project.project_name.clone())
                            .child(task.name.clone());
                    }
                    for execution in active
                        .iter()
                        .filter(|execution| execution.flow_id == task.flow_id)
                    {
                        let target = executors
                            .get(&execution.execution_id.to_string())
                            .and_then(Clone::clone)
                            .or_else(|| task.owner_machine.clone());
                        if target.as_deref() == Some(key.as_str()) {
                            attributed.insert(execution.execution_id.to_string());
                            row = row
                                .child(project.project_name.clone())
                                .child(task.name.clone())
                                .child(labels::REFINED_ACTIVE)
                                .child(execution.execution_id.to_string());
                        }
                    }
                }
                for detail in details
                    .iter()
                    .filter(|detail| detail.view.ticket.project_id.0 == project.project_id)
                {
                    for entry in &detail.view.ticket.entries {
                        let Some(execution_id) = entry.execution_id else {
                            continue;
                        };
                        if !active
                            .iter()
                            .any(|execution| execution.execution_id == execution_id)
                        {
                            continue;
                        }
                        let placement = detail.stages.as_ref().and_then(|stages| {
                            stages
                                .iter()
                                .find(|stage| stage.stage_number == entry.stage_number)
                        });
                        let Some(placement) = placement else { continue };
                        let target = executors
                            .get(&execution_id.to_string())
                            .and_then(Clone::clone)
                            .or_else(|| {
                                placement
                                    .placement_machine
                                    .as_ref()
                                    .map(ToString::to_string)
                            })
                            .unwrap_or_else(|| local.clone());
                        if target == key {
                            attributed.insert(execution_id.to_string());
                            row = row
                                .child(project.project_name.clone())
                                .child(detail.view.ticket.title.clone())
                                .child(labels::refined_stage(&detail.view.ticket.id.0, entry.stage_number))
                                .child(labels::REFINED_ACTIVE)
                                .child(execution_id.to_string());
                        }
                    }
                }
            }
            row = row.child(labels::REFINED_CREDENTIALS_UNAVAILABLE);
            nodes = nodes.child(row);
        }
        body = body.child(nodes);
        let unattributed: Vec<_> = active
            .iter()
            .filter(|execution| !attributed.contains(&execution.execution_id.to_string()))
            .collect();
        if !unattributed.is_empty() {
            body = body.child(labels::REFINED_ACTIVE_UNATTRIBUTED);
            for execution in unattributed {
                body = body.child(execution.execution_id.to_string());
            }
        }
        body = body
            .child(labels::ROOM_TERRAIN_DESTINATIONS_UNAVAILABLE)
            .child(labels::REFINED_PROJECT_CREDENTIALS);
        for profile in &data.readiness.pushers.profiles {
            let credential = match &profile.credential {
                ProjectCanvasCredentialState::Present => labels::REFINED_CREDENTIAL_PRESENT,
                ProjectCanvasCredentialState::Missing => labels::REFINED_CREDENTIAL_MISSING,
                ProjectCanvasCredentialState::NotRequired => labels::REFINED_CREDENTIAL_NOT_REQUIRED,
            };
            body = body
                .child(profile.name.clone())
                .child(profile.provider.clone())
                .child(credential);
        }
        body
    }
}
