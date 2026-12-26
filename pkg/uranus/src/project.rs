//! The Project screen's work and project identity.

use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;

use aves::bus::RemoteOperationError;
use hades::project::ProjectTaskView;
use hades::ticket::{CurrentFactKind, SequenceDefinition};
use hades::workshop::LinkedStageSet;
use hermes::{
    BusError, Call, CallError, CallSuccess, ChatMark, ConnectionPhase, HostBinding, HostSelection, PipeClient,
    RemoteHost, Snapshot, Store, StoredTicket,
};
use slint::{ComponentHandle, ModelRc, VecModel, Weak};

use crate::MobileApp;
use crate::common::{HostReason, HostStatus, avatar_image, load_status};
use crate::shell::{Interaction, SCREENS, live, reshow, ticket_operations};

fn section(status: &HostStatus) -> crate::ProjectSectionState {
    crate::ProjectSectionState {
        status: load_status(status),
        ..Default::default()
    }
}

fn row(title: &str, detail: &str, opens: bool) -> crate::MobileRow {
    crate::MobileRow {
        title: title.into(),
        detail: detail.into(),
        opens,
        ..Default::default()
    }
}

/// The Project screen's open project, how creating a ticket in a project last went, and
/// its retained row models.
#[derive(Default)]
pub(crate) struct Project {
    pub(crate) open: Option<String>,
    pub(crate) created: (String, HostStatus),
    created_binding: Option<HostBinding>,
    message: CreateMessage,
    sets: Option<(String, HostBinding, Store, Vec<LinkedStageSet>)>,
    sets_reason: Option<HostReason>,
    sheet: Option<Sheet>,
    needs: Rc<VecModel<crate::ProjectTicketRow>>,
    flight: Rc<VecModel<crate::ProjectTicketRow>>,
    routine: Rc<VecModel<crate::MobileRow>>,
}

#[derive(Clone, Copy, Default)]
enum CreateMessage {
    #[default]
    None,
    Created,
    Unknown,
    LaunchFailed,
    LaunchUnknown,
    LaunchNotAttempted,
    Unavailable,
}

struct Sheet {
    id: uuid::Uuid,
    project: String,
    just_do_it: bool,
    binding: Option<HostBinding>,
}

struct LaunchSheet {
    project: String,
    id: uuid::Uuid,
    binding: HostBinding,
}

impl Project {
    fn busy(&self, project: &str, snapshot: &Snapshot) -> bool {
        self.created.0 == project
            && matches!(self.created.1, HostStatus::Loading)
            && self
                .created_binding
                .as_ref()
                .is_none_or(|binding| selected(snapshot, binding))
    }

    fn discard_unselected(&mut self, snapshot: &Snapshot) {
        if self
            .created_binding
            .as_ref()
            .is_some_and(|binding| !selected(snapshot, binding))
        {
            self.created = (String::new(), HostStatus::Idle);
            self.created_binding = None;
            self.message = CreateMessage::None;
            self.sheet = None;
        }
    }

    fn open_sheet(&mut self, project: String, just_do_it: bool, snapshot: &Snapshot) -> bool {
        self.discard_unselected(snapshot);
        if self.busy(&project, snapshot) {
            return false;
        }
        self.sheet = Some(Sheet {
            id: uuid::Uuid::new_v4(),
            project: project.clone(),
            just_do_it,
            binding: None,
        });
        self.created = (project, HostStatus::Idle);
        self.created_binding = None;
        self.message = CreateMessage::None;
        true
    }

    pub(crate) fn model(
        &self,
        app: &MobileApp,
        project_id: &str,
        store: Option<&Store>,
        _marks: &HashMap<String, ChatMark>,
        connected: bool,
        snapshot: &Snapshot,
    ) -> crate::ProjectViewModel {
        let projects = store.and_then(Store::projects);
        let project = projects.clone().and_then(Result::ok).and_then(|projects| {
            projects
                .into_iter()
                .find(|project| project.id == project_id)
        });
        let listed = store.and_then(|store| store.project_tickets(project_id));
        let tickets_state = section(&match &listed {
            None => HostStatus::Loading,
            Some(Err(())) => HostStatus::ErrorWithRetry(HostReason::HostError),
            Some(Ok(_)) => HostStatus::Populated,
        });
        let (needs, flight): (Vec<_>, Vec<_>) = listed
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter(|ticket| live(&ticket.view))
            .partition(|ticket| matches!(ticket.view.current_fact.kind, CurrentFactKind::DecisionDue));
        let ticket = |stored: StoredTicket| {
            let ticket = &stored.view.ticket;
            let stage = ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == ticket.current_stage)
                .map(|entry| entry.definition.step_name(entry.stage_number))
                .unwrap_or_default();
            crate::ProjectTicketRow {
                row: row(&ticket.title, &stage, true),
                id: ticket.id.0.clone().into(),
            }
        };
        self.needs
            .set_vec(needs.into_iter().map(ticket).collect::<Vec<_>>());
        self.flight
            .set_vec(flight.into_iter().map(ticket).collect::<Vec<_>>());

        let context = store.and_then(|store| store.canvas_context(project_id));
        let path = project
            .as_ref()
            .and_then(|project| project.local_binding.as_ref()?.root.as_ref())
            .map(|root| root.display().to_string())
            .unwrap_or_default();
        let branch = match &context {
            Some(Ok(context)) => context.history.checked_out.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let facts = store.and_then(|store| store.facts(project_id));
        let routines = match &facts {
            Some(Ok(facts)) => facts.routines.as_deref(),
            _ => None,
        };
        let routine_state = section(&match (&facts, routines) {
            (None, _) => HostStatus::Loading,
            (Some(_), Some(_)) => HostStatus::Populated,
            (Some(_), None) => HostStatus::ErrorWithRetry(HostReason::HostError),
        });
        self.routine.set_vec(
            routines
                .and_then(next_routine)
                .map(|task| row(&task.name, "", false))
                .into_iter()
                .collect::<Vec<_>>(),
        );
        let project_state = section(&match projects {
            None => HostStatus::Loading,
            Some(Err(())) => HostStatus::ErrorWithRetry(HostReason::HostError),
            Some(Ok(_)) => HostStatus::Populated,
        });
        let logo = store
            .and_then(|store| store.project_logo(project_id))
            .and_then(Result::ok)
            .and_then(|png| avatar_image(&png));
        let visible = self
            .created_binding
            .as_ref()
            .is_none_or(|binding| selected(snapshot, binding));
        let created = match &self.created {
            (id, status) if id == project_id && visible => *status,
            _ => HostStatus::Idle,
        };
        let name = project.map(|project| project.name).unwrap_or_default();
        let labels = app.global::<crate::MobileLabels>();
        let sets = self
            .sets
            .as_ref()
            .filter(|(id, _, held, _)| id == project_id && store.is_some_and(|current| current.same(held)));
        let enabled = connected && sets.is_some_and(|(_, _, _, sets)| sets.len() == 1);
        let reason = if enabled {
            Default::default()
        } else if sets.is_some() {
            labels.get_project_new_ticket_unavailable()
        } else if self.sets_reason == Some(HostReason::Unsupported) {
            labels.get_host_unsupported()
        } else {
            labels.get_host_support_unknown()
        };
        crate::ProjectViewModel {
            logo_initial: project_initial(&name).into(),
            name: name.into(),
            logo: logo.unwrap_or_default(),
            new_ticket_enabled: enabled,
            new_ticket_reason: reason,
            status: project_state,
            needs_you: tickets_state.clone(),
            needs_you_rows: ModelRc::from(self.needs.clone()),
            in_flight: tickets_state,
            in_flight_rows: ModelRc::from(self.flight.clone()),
            path: path.into(),
            branch: branch.into(),
            routine: routine_state,
            routine_rows: ModelRc::from(self.routine.clone()),
            create_status: load_status(&created),
            create_message: match if self.created.0 == project_id && visible {
                self.message
            } else {
                CreateMessage::None
            } {
                CreateMessage::None => Default::default(),
                CreateMessage::Created => labels.get_project_created(),
                CreateMessage::Unknown => labels.get_project_create_unknown(),
                CreateMessage::LaunchFailed => labels.get_project_created_launch_failed(),
                CreateMessage::LaunchUnknown => labels.get_project_created_launch_unknown(),
                CreateMessage::LaunchNotAttempted => labels.get_project_created_launch_not_attempted(),
                CreateMessage::Unavailable => labels.get_reason_transport_unavailable(),
            },
            sheet_open: self.sheet.as_ref().is_some_and(|sheet| {
                sheet.project == project_id
                    && sheet
                        .binding
                        .as_ref()
                        .is_none_or(|binding| selected(snapshot, binding))
            }),
            ..Default::default()
        }
    }
}

/// Select the earliest host scheduler cursor, excluding routines without one.
fn next_routine(tasks: &[ProjectTaskView]) -> Option<&ProjectTaskView> {
    tasks
        .iter()
        .filter_map(|task| task.next_fire_millis().map(|timestamp| (timestamp, task)))
        .min_by_key(|(timestamp, _)| *timestamp)
        .map(|(_, task)| task)
}

pub(crate) fn project_initial(name: &str) -> String {
    name.trim_start()
        .chars()
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect()
}

impl Interaction {
    pub(crate) fn bind_project(&self, app: &MobileApp) {
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_new_ticket(move |title, instruction| {
            this.project_action(&weak, title.to_string(), instruction.to_string());
        });
    }

    fn project_action(&self, weak: &Weak<MobileApp>, title: String, instruction: String) {
        let Some(app) = weak.upgrade() else { return };
        let project = app.get_current_project_id().to_string();
        let snapshot = self.state.snapshot();
        let busy = SCREENS.with(|screens| screens.borrow().project.busy(&project, &snapshot));
        if busy && title != "load" {
            return;
        }
        match title.as_str() {
            "load" => self.load_project_sets(&app, project),
            "open-new" | "open-just" => {
                SCREENS.with(|screens| {
                    let mut screens = screens.borrow_mut();
                    screens
                        .project
                        .open_sheet(project, title == "open-just", &snapshot);
                });
                reshow(&app);
            }
            "cancel" => {
                SCREENS.with(|screens| {
                    let mut screens = screens.borrow_mut();
                    screens.project.sheet = None;
                    screens.project.created = (project, HostStatus::Idle);
                    screens.project.created_binding = None;
                    screens.project.message = CreateMessage::None;
                });
                reshow(&app);
            }
            _ => {
                if let Some(title) = title.strip_prefix("submit:") {
                    self.submit_project_ticket(&app, project, title.to_owned(), instruction);
                }
            }
        }
    }

    pub(crate) fn load_project_sets(&self, app: &MobileApp, project: String) {
        let snapshot = self.state.snapshot();
        SCREENS.with(|screens| {
            let mut screens = screens.borrow_mut();
            screens.project.discard_unselected(&snapshot);
            screens.project.sets = None;
            screens.project.sets_reason = None;
        });
        reshow(app);
        let Some(client) = self.client() else { return };
        let Some(binding) = client.proven_binding() else { return };
        let Some(store) = client.store() else { return };
        let weak = app.as_weak();
        self.runtime.spawn(async move {
            let result = match client.discover_features().await {
                Ok(features) if features.project => {
                    client
                        .request_bound(
                            &binding,
                            Call::ListLinkedPhaseSets {
                                project_id: project.clone(),
                            },
                        )
                        .await
                }
                Ok(_) => Err(CallError::Unsupported),
                Err(error) => Err(error),
            };
            if client.proven_binding().as_ref() != Some(&binding) {
                return;
            }
            let _ = weak.upgrade_in_event_loop(move |app| {
                if client.proven_binding().as_ref() != Some(&binding)
                    || app.get_current_project_id().as_str() != project
                {
                    return;
                }
                SCREENS.with(|screens| {
                    let mut screens = screens.borrow_mut();
                    match result {
                        Ok(CallSuccess::LinkedPhaseSets { sets }) => {
                            let sets = sets
                                .into_iter()
                                .filter(|set| set.work_item_id != hades::workshop::JUST_DO_IT_SET.to_string())
                                .collect();
                            screens.project.sets = Some((project, binding, store, sets));
                        }
                        Err(CallError::Unsupported) => screens.project.sets_reason = Some(HostReason::Unsupported),
                        _ => screens.project.sets_reason = Some(HostReason::SupportUnknown),
                    }
                });
                reshow(&app);
            });
        });
    }

    fn submit_project_ticket(&self, app: &MobileApp, project: String, title: String, instruction: String) {
        let client = self.client();
        let captured = client.as_ref().and_then(|client| {
            let binding = client.proven_binding()?;
            let host = client.host()?;
            (host.id() == &binding.host && client.proven_binding().as_ref() == Some(&binding))
                .then_some((binding, host))
        });
        let Some((binding, host)) = captured else {
            SCREENS.with(|screens| {
                let mut screens = screens.borrow_mut();
                screens.project.created = (project, HostStatus::ErrorWithRetry(HostReason::TransportUnavailable));
                screens.project.message = CreateMessage::Unavailable;
            });
            reshow(app);
            return;
        };
        let client = client.expect("captured client");
        let submission = SCREENS.with(|screens| {
            let mut screens = screens.borrow_mut();
            let state = &mut screens.project;
            if state.busy(&project, &self.state.snapshot()) {
                return None;
            }
            let sheet = state.sheet.as_mut()?;
            if sheet.project != project {
                return None;
            }
            let set = if sheet.just_do_it {
                None
            } else {
                let (set_project, set_binding, _, sets) = state.sets.as_ref()?;
                if set_project != &project || set_binding != &binding || sets.len() != 1 {
                    return None;
                }
                Some(sets[0].clone())
            };
            sheet.binding = Some(binding.clone());
            let id = sheet.id;
            let just_do_it = sheet.just_do_it;
            state.created = (project.clone(), HostStatus::Loading);
            state.created_binding = Some(binding.clone());
            state.message = CreateMessage::None;
            Some((id, just_do_it, set))
        });
        let Some((id, just_do_it, set)) = submission else {
            return;
        };
        reshow(app);
        let key = uuid::Uuid::new_v4().to_string();
        let weak = app.as_weak();
        let interaction = self.clone();
        self.runtime.spawn(async move {
            if client.proven_binding().as_ref() != Some(&binding) {
                let _ = weak.upgrade_in_event_loop(move |app| {
                    if sheet_current(&project, id, &binding, &interaction.state.snapshot()) {
                        finish(
                            &app,
                            &project,
                            HostStatus::ErrorWithRetry(HostReason::TransportUnavailable),
                            CreateMessage::Unavailable,
                            false,
                        );
                    }
                });
                return;
            }
            let work_instruction = (!instruction.trim().is_empty()).then_some(instruction);
            let result = if just_do_it {
                mutation(
                    &interaction.state,
                    &binding,
                    host.call::<_, hades::ticket::JustDoItCreatedOutput>(
                        ticket_operations(),
                        "createJustDoIt",
                        hades::ticket::CreateJustDoItInput {
                            project_id: project.clone(),
                            title,
                            creation_key: Some(key),
                            work_instruction,
                            chat: None,
                        },
                    ),
                )
                .await
                .map(|output| output.ticket.id)
            } else {
                let Some(set) = set else { return };
                let entries = set
                    .stages
                    .into_iter()
                    .map(|stage| SequenceDefinition::Stage { stage: Box::new(stage) })
                    .chain(set.publication)
                    .collect();
                mutation(
                    &interaction.state,
                    &binding,
                    host.call::<_, hades::ticket::TicketCreatedOutput>(
                        ticket_operations(),
                        "createTicket",
                        hades::ticket::CreateTicketInput {
                            project_id: project.clone(),
                            title: title.trim().to_owned(),
                            entries,
                            creation_key: Some(key),
                            work_instruction,
                        },
                    ),
                )
                .await
                .map(|output| output.ticket.id)
            };
            let launch_client = client.clone();
            let _ = weak.upgrade_in_event_loop(move |app| {
                if !sheet_current(&project, id, &binding, &interaction.state.snapshot()) {
                    return;
                }
                match result {
                    Ok(ticket) => {
                        if launch_client.proven_binding().as_ref() != Some(&binding) {
                            finish(
                                &app,
                                &project,
                                HostStatus::ErrorWithRetry(HostReason::StaleGeneration),
                                CreateMessage::LaunchNotAttempted,
                                true,
                            );
                        } else {
                            interaction.launch_project_ticket(
                                &app,
                                LaunchSheet { project, id, binding },
                                launch_client,
                                host,
                                ticket,
                            );
                        }
                    }
                    Err(error) if unknown(&error) => {
                        finish(&app, &project, HostStatus::OutcomeUnknown, CreateMessage::Unknown, true)
                    }
                    Err(BusError::TransportUnavailable) => finish(
                        &app,
                        &project,
                        HostStatus::ErrorWithRetry(HostReason::TransportUnavailable),
                        CreateMessage::Unavailable,
                        false,
                    ),
                    Err(_) => finish(
                        &app,
                        &project,
                        HostStatus::ErrorWithRetry(HostReason::HostError),
                        CreateMessage::None,
                        false,
                    ),
                }
            });
        });
    }

    fn launch_project_ticket(
        &self,
        app: &MobileApp,
        sheet: LaunchSheet,
        client: PipeClient,
        host: RemoteHost,
        ticket_id: hades::ticket::TicketId,
    ) {
        let LaunchSheet { project, id, binding } = sheet;
        let weak = app.as_weak();
        let state = self.state.clone();
        self.runtime.spawn(async move {
            if client.proven_binding().as_ref() != Some(&binding) {
                let _ = weak.upgrade_in_event_loop(move |app| {
                    if sheet_current(&project, id, &binding, &state.snapshot()) {
                        finish(
                            &app,
                            &project,
                            HostStatus::ErrorWithRetry(HostReason::StaleGeneration),
                            CreateMessage::LaunchNotAttempted,
                            true,
                        );
                    }
                });
                return;
            }
            let result = mutation(
                &state,
                &binding,
                host.call::<_, hades::ticket::StageLaunchedOutput>(
                    ticket_operations(),
                    "launchCurrentStage",
                    hades::ticket::LaunchCurrentStageInput { ticket_id },
                ),
            )
            .await;
            let _ = weak.upgrade_in_event_loop(move |app| {
                if !sheet_current(&project, id, &binding, &state.snapshot()) {
                    return;
                }
                let (status, message) =
                    launch_result(result.map(|_| ()), client.proven_binding().as_ref() == Some(&binding));
                finish(&app, &project, status, message, true);
            });
        });
    }
}

fn selected(snapshot: &Snapshot, binding: &HostBinding) -> bool {
    snapshot.generation == binding.generation
        && snapshot
            .selected_host
            .as_ref()
            .is_some_and(|host| host.id == binding.host)
}

async fn mutation<T>(
    state: &HostSelection,
    binding: &HostBinding,
    call: impl Future<Output = Result<T, BusError>>,
) -> Result<T, BusError> {
    let mut changes = state.subscribe();
    let snapshot = changes.borrow_and_update().clone();
    if !selected(&snapshot, binding) || snapshot.connection != ConnectionPhase::ConnectedProof {
        return Err(BusError::TransportUnavailable);
    }
    tokio::pin!(call);
    loop {
        tokio::select! {
            result = &mut call => return result,
            changed = changes.changed() => {
                if changed.is_err() {
                    return Err(BusError::OutcomeUnknown);
                }
                let snapshot = changes.borrow_and_update().clone();
                if !selected(&snapshot, binding) || snapshot.connection != ConnectionPhase::ConnectedProof {
                    return Err(BusError::OutcomeUnknown);
                }
            }
        }
    }
}

fn sheet_current(project: &str, id: uuid::Uuid, binding: &HostBinding, snapshot: &Snapshot) -> bool {
    selected(snapshot, binding)
        && SCREENS.with(|screens| {
            screens
                .borrow()
                .project
                .sheet
                .as_ref()
                .is_some_and(|sheet| {
                    sheet.id == id && sheet.project == project && sheet.binding.as_ref() == Some(binding)
                })
        })
}

fn finish(app: &MobileApp, project: &str, status: HostStatus, message: CreateMessage, close: bool) {
    SCREENS.with(|screens| {
        let mut screens = screens.borrow_mut();
        screens.project.created = (project.to_owned(), status);
        screens.project.message = message;
        if close {
            screens.project.sheet = None;
        }
    });
    reshow(app);
}

fn unknown(error: &BusError) -> bool {
    matches!(
        error,
        BusError::Transport(_) | BusError::Wire(_) | BusError::OutcomeUnknown
    )
}

fn launch_result(result: Result<(), BusError>, proven: bool) -> (HostStatus, CreateMessage) {
    match result {
        Ok(()) if !proven => (HostStatus::OutcomeUnknown, CreateMessage::LaunchUnknown),
        Ok(()) => (HostStatus::Populated, CreateMessage::Created),
        Err(error) if setup_approval(&error) => (HostStatus::Populated, CreateMessage::Created),
        Err(error) if unknown(&error) => (HostStatus::OutcomeUnknown, CreateMessage::LaunchUnknown),
        Err(BusError::TransportUnavailable) => (
            HostStatus::ErrorWithRetry(HostReason::TransportUnavailable),
            CreateMessage::LaunchNotAttempted,
        ),
        Err(_) => (
            HostStatus::ErrorWithRetry(HostReason::HostError),
            CreateMessage::LaunchFailed,
        ),
    }
}

pub(crate) fn setup_approval(error: &BusError) -> bool {
    #[derive(serde::Deserialize)]
    struct RemoteDomainError {
        domain: String,
        code: String,
        message: String,
    }

    let BusError::Domain(RemoteOperationError::Domain(value)) = error else {
        return false;
    };
    serde_json::from_value::<RemoteDomainError>(value.clone())
        .is_ok_and(|error| error.domain == "ticket" && error.code == "setup_not_approved" && !error.message.is_empty())
}

#[cfg(test)]
mod tests {
    use aves::bus::RemoteOperationError;
    use hermes::{BusError, ConnectionPhase, HostBinding, HostSelection, SelectedHost};
    use serde_json::json;

    use super::{CreateMessage, Project, Sheet, launch_result, mutation, next_routine, setup_approval, unknown};
    use crate::common::{HostReason, HostStatus};

    fn selection() -> (HostSelection, HostBinding) {
        let state = HostSelection::default();
        let host = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
            .parse()
            .unwrap();
        let generation = state
            .select_host(SelectedHost {
                id: host,
                display_name: String::new(),
            })
            .unwrap();
        let host = state.snapshot().selected_host.unwrap().id;
        assert!(state.set_connection(generation, &host, ConnectionPhase::ConnectedProof));
        (state, HostBinding { generation, host })
    }

    #[tokio::test]
    async fn selection_change_during_mutation_is_unknown() {
        let (state, binding) = selection();
        let (started, received) = tokio::sync::oneshot::channel();
        let call = async {
            let _ = started.send(());
            std::future::pending::<Result<(), BusError>>().await
        };
        let change = async {
            received.await.unwrap();
            state
                .select_host(SelectedHost {
                    id: binding.host.clone(),
                    display_name: String::new(),
                })
                .unwrap();
        };
        let (result, ()) = tokio::join!(mutation(&state, &binding, call), change);
        assert!(matches!(result, Err(BusError::OutcomeUnknown)));
    }

    #[tokio::test]
    async fn unselected_binding_is_not_attempted() {
        let (state, binding) = selection();
        state
            .select_host(SelectedHost {
                id: binding.host.clone(),
                display_name: String::new(),
            })
            .unwrap();
        let call = std::future::poll_fn(|_| -> std::task::Poll<Result<(), BusError>> {
            panic!("unselected call must not be polled")
        });
        assert!(matches!(
            mutation(&state, &binding, call).await,
            Err(BusError::TransportUnavailable)
        ));
    }

    #[test]
    fn stale_submission_does_not_block_either_new_sheet() {
        for just_do_it in [false, true] {
            let (state, binding) = selection();
            let mut project = Project::default();
            project.created = ("project".into(), HostStatus::Loading);
            project.created_binding = Some(binding.clone());
            project.sheet = Some(Sheet {
                id: uuid::Uuid::new_v4(),
                project: "project".into(),
                just_do_it,
                binding: Some(binding.clone()),
            });
            state
                .select_host(SelectedHost {
                    id: binding.host,
                    display_name: String::new(),
                })
                .unwrap();
            assert!(project.open_sheet("project".into(), just_do_it, &state.snapshot()));
            assert_eq!(project.created.1, HostStatus::Idle);
            let sheet = project.sheet.as_ref().unwrap();
            assert_eq!(sheet.just_do_it, just_do_it);
            assert!(sheet.binding.is_none());
        }
    }

    fn routine(name: &str, next_fire_at: Option<&str>) -> hades::project::ProjectTaskView {
        serde_json::from_value(json!({
            "flowId": "00000000-0000-4000-8000-000000000001",
            "name": name,
            "schedule": "",
            "nextFireAt": next_fire_at,
            "isActive": false,
            "lastResult": null
        }))
        .unwrap()
    }

    #[test]
    fn next_routine_uses_earliest_firing_not_name_order() {
        let tasks = [
            routine("Alpha", Some("2026-12-22T10:00:00Z")),
            routine("Zulu", Some("2026-12-21T10:00:00Z")),
        ];
        assert_eq!(next_routine(&tasks).unwrap().name, "Zulu");
    }

    #[test]
    fn next_routine_ignores_rows_without_a_firing() {
        let mut event = routine("Event", None);
        event.event_selector = Some(serde_json::from_value(json!({"domain": "ticket", "variant": "changed"})).unwrap());
        let tasks = [event, routine("Scheduled", Some("2026-12-21T10:00:00Z"))];
        assert_eq!(next_routine(&tasks).unwrap().name, "Scheduled");
        assert!(next_routine(&tasks[..1]).is_none());
    }

    #[test]
    fn next_routine_orders_fractional_seconds_after_the_whole_second() {
        let tasks = [
            routine("Fraction", Some("2026-12-21T10:00:00.1Z")),
            routine("Whole", Some("2026-12-21T10:00:00Z")),
        ];
        assert_eq!(next_routine(&tasks).unwrap().name, "Whole");
    }

    #[test]
    fn lost_create_result_is_unknown_but_unsent_is_not() {
        assert!(unknown(&BusError::OutcomeUnknown));
        assert!(!unknown(&BusError::TransportUnavailable));
    }

    #[test]
    fn lost_launch_proof_never_reports_success() {
        let (status, message) = launch_result(Ok(()), false);
        assert_eq!(status, HostStatus::OutcomeUnknown);
        assert!(matches!(message, CreateMessage::LaunchUnknown));
        let (status, message) = launch_result(Err(BusError::OutcomeUnknown), false);
        assert_eq!(status, HostStatus::OutcomeUnknown);
        assert!(matches!(message, CreateMessage::LaunchUnknown));
        let (status, message) = launch_result(Err(BusError::TransportUnavailable), false);
        assert_eq!(status, HostStatus::ErrorWithRetry(HostReason::TransportUnavailable));
        assert!(matches!(message, CreateMessage::LaunchNotAttempted));
    }

    #[test]
    fn ticket_setup_refusal_is_a_created_ticket() {
        let value = serde_json::to_value(hades::utils::error::YachError::Ticket(
            hades::ticket::TicketError::SetupNotApproved,
        ))
        .unwrap();
        let error = BusError::Domain(RemoteOperationError::Domain(value));
        assert!(setup_approval(&error));
        let (status, message) = launch_result(Err(error), true);
        assert_eq!(status, HostStatus::Populated);
        assert!(matches!(message, CreateMessage::Created));
    }

    #[test]
    fn nested_setup_code_in_another_error_is_a_launch_failure() {
        let error = BusError::Domain(RemoteOperationError::Domain(json!({
            "domain": "ticket", "code": "launch_start_failed", "message": "failed",
            "details": {"code": "setup_not_approved"}
        })));
        let (status, message) = launch_result(Err(error), true);
        assert_eq!(status, HostStatus::ErrorWithRetry(HostReason::HostError));
        assert!(matches!(message, CreateMessage::LaunchFailed));
    }

    #[test]
    fn malformed_and_unrelated_errors_are_not_setup_refusals() {
        for value in [
            json!(null),
            json!({"code": "setup_not_approved"}),
            json!({"domain": "project", "code": "setup_not_approved", "message": "failed"}),
            json!({"domain": "ticket", "code": 42, "message": "failed"}),
            json!({"domain": "ticket", "code": "setup_not_approved", "message": null}),
        ] {
            assert!(!setup_approval(&BusError::Domain(RemoteOperationError::Domain(value))));
        }
    }
}
