//! Editable build draft, independent of the retained Workshop listing.

use hades::workshop::{BuildPayload, BuildStep, ROOM_PAYLOAD_VERSION, RoomPayload, WorkItemRow};
use hermes::{BuildLinkSummary, Call, CallError, CallSuccess, HostBinding, PipeClient};
use uuid::Uuid;

use hades::project::Project;
use hades::user::WorkshopRoom;
use hades::workshop::{ListWorkshopWorkInput, workshop_operation_descriptors_with_root_error};
use hermes::{GlobalUnit, Store};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{cell::RefCell, rc::Rc};

use crate::common::{HostReason, HostStatus, status_reason};
use crate::shell::{Interaction, call_status, host_store};
use crate::workshop::Workshop;
use crate::{MobileApp, WorkshopBuildProject, WorkshopBuildRow, WorkshopBuildStep, WorkshopBuildsActions};

thread_local! {
    static STATE: RefCell<ViewState> = RefCell::new(ViewState::default());
}

#[derive(Default)]
struct ViewState {
    binding: Option<HostBinding>,
    generation: u64,
    active: bool,
    loading: bool,
    status: HostStatus,
    outcome: HostStatus,
    search: String,
    items: Vec<WorkItemRow>,
    links: Vec<BuildLinkSummary>,
    draft: Option<WorkshopBuilds>,
    assigning: bool,
    rows: Rc<VecModel<WorkshopBuildRow>>,
    steps: Rc<VecModel<WorkshopBuildStep>>,
    projects: Rc<VecModel<WorkshopBuildProject>>,
}

impl ViewState {
    fn editable_draft(&mut self) -> Option<&mut WorkshopBuilds> {
        if matches!(self.outcome, HostStatus::Loading | HostStatus::OutcomeUnknown) {
            None
        } else {
            self.draft.as_mut()
        }
    }

    fn close(&mut self) {
        self.active = false;
        self.loading = false;
        if self.outcome == HostStatus::Loading {
            self.outcome = HostStatus::Idle;
        }
        self.draft = None;
        self.assigning = false;
        self.generation = self.generation.wrapping_add(1);
    }

    fn settle_write(&mut self, generation: u64, deleting: bool, result: Result<Option<Uuid>, CallError>) -> bool {
        if self.generation != generation {
            if self.outcome == HostStatus::Loading {
                return false;
            }
            self.loading = false;
            self.generation = self.generation.wrapping_add(1);
            return true;
        }
        match result {
            Ok(id) => {
                self.outcome = HostStatus::Idle;
                if deleting {
                    self.draft = None;
                    self.assigning = false;
                } else if let (Some(id), Some(draft)) = (id, self.draft.as_mut()) {
                    draft.id = Some(id);
                    draft.revision = None;
                    draft.dirty = false;
                }
            }
            Err(error) => self.outcome = call_status(Err(error)),
        }
        true
    }
}

fn access() -> HostStatus {
    let user = host_store().and_then(|store| store.user_state());
    match user {
        Some(Ok(user)) => Workshop::destination(Some(user.as_ref()), true),
        Some(Err(())) => HostStatus::Unavailable(HostReason::HostError),
        None => HostStatus::Loading,
    }
}

fn show(app: &MobileApp) {
    let actions = app.global::<WorkshopBuildsActions>();
    STATE.with(|state| {
        let state = state.borrow();
        let access = access();
        let status = if access != HostStatus::Populated {
            access
        } else if matches!(
            state.outcome,
            HostStatus::OutcomeUnknown | HostStatus::ErrorWithRetry(_) | HostStatus::Unavailable(_)
        ) {
            state.outcome
        } else {
            state.status
        };
        let (status, reason) = status_reason(&status);
        let mut model = actions.get_model();
        model.status = status;
        model.reason = reason;
        model.search = state.search.clone().into();
        model.editing = state.draft.is_some();
        model.assigning = state.assigning;
        model.busy =
            state.loading || state.outcome == HostStatus::Loading || state.outcome == HostStatus::OutcomeUnknown;
        let projects = host_store()
            .and_then(|store| store.projects())
            .and_then(Result::ok)
            .unwrap_or_default();
        state
            .rows
            .set_vec(listing(&state.items, &state.links, &projects, &state.search));
        model.rows = ModelRc::from(state.rows.clone());
        let id = state
            .draft
            .as_ref()
            .and_then(|draft| draft.id)
            .map(|id| id.to_string());
        let links = state
            .links
            .iter()
            .filter(|link| Some(&link.id) == id.as_ref())
            .collect::<Vec<_>>();
        model.project_count = i32::try_from(links.len()).unwrap_or(i32::MAX);
        model.can_assign = state.draft.as_ref().is_some_and(WorkshopBuilds::can_assign);
        model.existing = state.draft.as_ref().is_some_and(|draft| draft.id.is_some());
        model.name = state
            .draft
            .as_ref()
            .map(|draft| draft.name.clone())
            .unwrap_or_default()
            .into();
        state.steps.set_vec(
            state
                .draft
                .as_ref()
                .map(|draft| {
                    draft
                        .steps
                        .iter()
                        .map(|step| WorkshopBuildStep {
                            interpreter: step.interpreter.clone().into(),
                            command: step.command.clone().into(),
                            directory: step.directory.clone().into(),
                            timeout: step.timeout.clone().into(),
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        );
        model.steps = ModelRc::from(state.steps.clone());
        state.projects.set_vec(
            projects
                .into_iter()
                .filter(|project| {
                    !project.archived
                        && matches!(project.machine_kind, hades::project::ProjectMachineKind::UserRepository)
                })
                .map(|project| {
                    let link = links.iter().find(|link| link.project_id == project.id);
                    let detail = link
                        .and_then(|link| {
                            link.pending_revision.map(|revision| {
                                let mut text = revision.to_string();
                                if let Some(reason) = &link.pending_reason {
                                    text.push_str(" · ");
                                    text.push_str(reason);
                                }
                                text
                            })
                        })
                        .unwrap_or_default();
                    WorkshopBuildProject {
                        id: project.id.into(),
                        name: project.name.into(),
                        detail: detail.into(),
                        linked: link.is_some(),
                    }
                })
                .collect::<Vec<_>>(),
        );
        model.projects = ModelRc::from(state.projects.clone());
        actions.set_model(model);
    });
}

/// Open a fresh Build room and read its current host answers.
pub(crate) fn open(interaction: &Interaction, app: &MobileApp) {
    close();
    STATE.with(|state| state.borrow_mut().active = true);
    if let Some(store) = host_store() {
        store.invalidate_global(GlobalUnit::Workshop);
    }
    refresh(interaction, app);
}

/// Refresh the retained Workshop answers without polling.
pub(crate) fn refresh(interaction: &Interaction, app: &MobileApp) {
    let access = access();
    if access != HostStatus::Populated {
        STATE.with(|state| state.borrow_mut().status = access);
        show(app);
        return;
    }
    let Some(client) = interaction.client() else {
        STATE.with(|state| state.borrow_mut().status = HostStatus::Unavailable(HostReason::TransportUnavailable));
        show(app);
        return;
    };
    let (Some(binding), Some(store)) = (client.proven_binding(), client.store()) else {
        STATE.with(|state| state.borrow_mut().status = HostStatus::Unavailable(HostReason::TransportUnavailable));
        show(app);
        return;
    };
    let generation = STATE.with(|state| {
        let mut state = state.borrow_mut();
        if !state.active {
            return None;
        }
        if state.binding.as_ref() != Some(&binding) {
            state.binding = Some(binding.clone());
            state.loading = false;
            state.draft = None;
            state.items.clear();
            state.links.clear();
            state.outcome = HostStatus::Idle;
        }
        if state.loading || state.outcome == HostStatus::Loading {
            return None;
        }
        state.loading = true;
        state.status = HostStatus::Loading;
        state.generation = state.generation.wrapping_add(1);
        Some(state.generation)
    });
    let Some(generation) = generation else { return };
    show(app);
    let weak = app.as_weak();
    interaction.runtime.spawn(async move {
        let result = read_listing(&client, &store, &binding).await;
        let _ = weak.upgrade_in_event_loop(move |app| {
            if client.proven_binding().as_ref() != Some(&binding) {
                return;
            }
            STATE.with(|state| {
                let mut state = state.borrow_mut();
                if !state.active || state.generation != generation {
                    return;
                }
                state.loading = false;
                match result {
                    Ok((items, links)) => {
                        if let Some(draft) = state.draft.as_mut()
                            && !draft.dirty
                        {
                            draft.revision = draft.id.and_then(|id| {
                                items
                                    .iter()
                                    .find(|item| item.id == id.to_string())
                                    .and_then(|item| {
                                        item.revisions
                                            .iter()
                                            .find(|revision| {
                                                revision.revision == item.current_revision
                                                    && matches!(&revision.payload, RoomPayload::Build(payload) if draft.matches(payload))
                                            })
                                            .map(|_| item.current_revision)
                                    })
                            });
                        }
                        state.items = items;
                        state.links = links;
                        state.status = HostStatus::Populated;
                    }
                    Err(error) => state.status = call_status(Err(error)),
                }
            });
            show(&app);
        });
    });
}

/// Discard drafts and invalidate in-flight view updates.
pub(crate) fn close() {
    STATE.with(|state| state.borrow_mut().close());
}

fn edit(app: &MobileApp, id: Option<Uuid>) {
    if access() != HostStatus::Populated {
        return;
    }
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        if state.status != HostStatus::Populated
            || matches!(state.outcome, HostStatus::Loading | HostStatus::OutcomeUnknown)
        {
            return;
        }
        let draft = if let Some(id) = id {
            let Some(item) = state.items.iter().find(|item| item.id == id.to_string()) else {
                return;
            };
            let Some(payload) = item
                .revisions
                .iter()
                .find(|revision| revision.revision == item.current_revision)
                .and_then(|revision| match &revision.payload {
                    RoomPayload::Build(payload) => Some(payload),
                    _ => None,
                })
            else {
                return;
            };
            WorkshopBuilds {
                id: Some(id),
                revision: Some(item.current_revision),
                name: payload.name.clone(),
                dirty: false,
                steps: payload
                    .steps
                    .iter()
                    .map(|step| BuildStepDraft {
                        interpreter: step.interpreter.clone(),
                        command: step.command.clone(),
                        directory: step.cwd.clone().unwrap_or_default(),
                        timeout: step
                            .timeout_secs
                            .map(|value| value.to_string())
                            .unwrap_or_default(),
                    })
                    .collect(),
            }
        } else {
            WorkshopBuilds {
                id: None,
                revision: None,
                name: String::new(),
                steps: Vec::new(),
                dirty: true,
            }
        };
        state.draft = Some(draft);
        state.assigning = false;
        state.outcome = HostStatus::Idle;
    });
    show(app);
}

enum Write {
    Save(Option<Uuid>, BuildPayload),
    Delete(Uuid),
    Assign(Uuid, String, i64, bool),
}

fn write(interaction: &Interaction, app: &MobileApp, action: Write) {
    if access() != HostStatus::Populated {
        return;
    }
    let allowed = STATE.with(|state| {
        let mut state = state.borrow_mut();
        if !state.active || state.loading || matches!(state.outcome, HostStatus::Loading | HostStatus::OutcomeUnknown) {
            return false;
        }
        state.outcome = HostStatus::Loading;
        true
    });
    if !allowed {
        return;
    }
    let Some(client) = interaction.client() else {
        STATE.with(|state| state.borrow_mut().outcome = HostStatus::ErrorWithRetry(HostReason::TransportUnavailable));
        show(app);
        return;
    };
    let Some(binding) = client.proven_binding() else {
        STATE.with(|state| state.borrow_mut().outcome = HostStatus::ErrorWithRetry(HostReason::TransportUnavailable));
        show(app);
        return;
    };
    let generation = STATE.with(|state| state.borrow().generation);
    let weak = app.as_weak();
    let interaction = interaction.clone();
    show(app);
    interaction.runtime.clone().spawn(async move {
        let deleting = matches!(&action, Write::Delete(_));
        let result = match action {
            Write::Save(id, payload) => save(&client, &binding, id, payload).await.map(Some),
            Write::Delete(id) => delete(&client, &binding, id).await.map(|()| None),
            Write::Assign(id, project, revision, linked) => assign(&client, &binding, id, project, revision, linked)
                .await
                .map(|_| None),
        };
        if let Some(store) = client.store() {
            store.invalidate_global(GlobalUnit::Workshop);
        }
        let _ = weak.upgrade_in_event_loop(move |app| {
            if client.proven_binding().as_ref() != Some(&binding) {
                return;
            }
            let refresh_needed = STATE.with(|state| {
                let mut state = state.borrow_mut();
                if !state.active || state.binding.as_ref() != Some(&binding) {
                    return false;
                }
                state.settle_write(generation, deleting, result)
            });
            if refresh_needed {
                refresh(&interaction, &app);
            }
        });
    });
}

/// Install every action declared by the Build room view.
pub(crate) fn bind(app: &MobileApp, interaction: &Interaction) {
    let actions = app.global::<WorkshopBuildsActions>();
    let weak = app.as_weak();
    actions.on_search(move |search| {
        STATE.with(|state| state.borrow_mut().search = search.to_string());
        if let Some(app) = weak.upgrade() {
            show(&app);
        }
    });
    let weak = app.as_weak();
    actions.on_new_build(move || {
        if let Some(app) = weak.upgrade() {
            edit(&app, None);
        }
    });
    let weak = app.as_weak();
    actions.on_select(move |id| {
        if let (Some(app), Ok(id)) = (weak.upgrade(), id.parse()) {
            edit(&app, Some(id));
        }
    });
    let weak = app.as_weak();
    actions.on_edit_name(move |name| {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            if let Some(draft) = state.editable_draft() {
                draft.name = name.to_string();
                draft.dirty = true;
            }
        });
        if let Some(app) = weak.upgrade() {
            show(&app);
        }
    });
    let weak = app.as_weak();
    actions.on_edit_step(move |index, field, value| {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            let Some(draft) = state.editable_draft() else {
                return;
            };
            let Some(step) = usize::try_from(index)
                .ok()
                .and_then(|index| draft.steps.get_mut(index))
            else {
                return;
            };
            match field {
                0 => &mut step.interpreter,
                1 => &mut step.command,
                2 => &mut step.directory,
                3 => &mut step.timeout,
                _ => return,
            }
            .clone_from(&value.to_string());
            draft.dirty = true;
        });
        if let Some(app) = weak.upgrade() {
            show(&app);
        }
    });
    let weak = app.as_weak();
    actions.on_add_step(move || {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            if let Some(draft) = state.editable_draft() {
                draft.steps.push(BuildStepDraft {
                    interpreter: "sh".into(),
                    command: String::new(),
                    directory: String::new(),
                    timeout: String::new(),
                });
                draft.dirty = true;
            }
        });
        if let Some(app) = weak.upgrade() {
            show(&app);
        }
    });
    let weak = app.as_weak();
    actions.on_move_step(move |index, direction| {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            if let Some(draft) = state.editable_draft()
                && let (Ok(from), Some(to)) = (
                    usize::try_from(index),
                    index
                        .checked_add(direction)
                        .and_then(|value| usize::try_from(value).ok()),
                )
                && from < draft.steps.len()
                && to < draft.steps.len()
            {
                draft.steps.swap(from, to);
                draft.dirty = true;
            }
        });
        if let Some(app) = weak.upgrade() {
            show(&app);
        }
    });
    let weak = app.as_weak();
    actions.on_cancel(move || {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            if matches!(state.outcome, HostStatus::Loading | HostStatus::OutcomeUnknown) {
                return;
            }
            state.draft = None;
            state.assigning = false;
            state.outcome = HostStatus::Idle;
        });
        if let Some(app) = weak.upgrade() {
            show(&app);
        }
    });
    let weak = app.as_weak();
    let this = interaction.clone();
    actions.on_save(move || {
        let action = STATE.with(|state| {
            let state = state.borrow();
            if matches!(state.outcome, HostStatus::Loading | HostStatus::OutcomeUnknown) {
                return None;
            }
            state.draft.as_ref().map(|draft| {
                draft
                    .payload()
                    .map(|payload| Write::Save(draft.id, payload))
            })
        });
        if let Some(app) = weak.upgrade() {
            match action {
                Some(Ok(action)) => write(&this, &app, action),
                Some(Err(_)) => {
                    STATE.with(|state| {
                        state.borrow_mut().outcome = HostStatus::ErrorWithRetry(HostReason::NotAvailable)
                    });
                    show(&app);
                }
                None => {}
            }
        }
    });
    let weak = app.as_weak();
    let this = interaction.clone();
    actions.on_delete_build(move || {
        let id = STATE.with(|state| state.borrow().draft.as_ref().and_then(|draft| draft.id));
        if let (Some(app), Some(id)) = (weak.upgrade(), id) {
            write(&this, &app, Write::Delete(id));
        }
    });
    let weak = app.as_weak();
    actions.on_projects(move || {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            if state.assigning || state.draft.as_ref().is_some_and(WorkshopBuilds::can_assign) {
                state.assigning = !state.assigning;
            }
        });
        if let Some(app) = weak.upgrade() {
            show(&app);
        }
    });
    let weak = app.as_weak();
    let this = interaction.clone();
    actions.on_toggle_project(move |project, linked| {
        let target = STATE.with(|state| {
            let state = state.borrow();
            let draft = state.draft.as_ref()?;
            if !draft.can_assign() {
                return None;
            }
            Some((draft.id?, draft.revision?))
        });
        if let (Some(app), Some((id, revision))) = (weak.upgrade(), target) {
            write(&this, &app, Write::Assign(id, project.to_string(), revision, linked));
        }
    });
    let weak = app.as_weak();
    let this = interaction.clone();
    actions.on_retry(move || {
        if let Some(app) = weak.upgrade() {
            STATE.with(|state| {
                let mut state = state.borrow_mut();
                if !matches!(state.outcome, HostStatus::Loading | HostStatus::OutcomeUnknown) {
                    state.outcome = HostStatus::Idle;
                }
            });
            if let Some(store) = host_store() {
                store.invalidate_global(GlobalUnit::Workshop);
            }
            refresh(&this, &app);
        }
    });
}

#[derive(serde::Deserialize)]
struct WorkListedOutput {
    items: Vec<WorkItemRow>,
}

/// Project the current revision and its linked projects into searchable rows.
pub(crate) fn listing(
    items: &[WorkItemRow],
    links: &[BuildLinkSummary],
    projects: &[Project],
    search: &str,
) -> Vec<crate::WorkshopBuildRow> {
    let search = search.to_lowercase();
    items
        .iter()
        .filter_map(|item| {
            let payload = item
                .revisions
                .iter()
                .find(|revision| revision.revision == item.current_revision)
                .and_then(|revision| match &revision.payload {
                    RoomPayload::Build(payload) => Some(payload),
                    _ => None,
                })?;
            let names = links
                .iter()
                .filter(|link| link.id == item.id)
                .map(|link| {
                    projects
                        .iter()
                        .find(|project| project.id == link.project_id)
                        .map_or(link.project_id.as_str(), |project| project.name.as_str())
                })
                .collect::<Vec<_>>();
            let detail = [payload.steps.len().to_string(), names.join(", ")].join(" · ");
            if !payload.name.to_lowercase().contains(&search) && !detail.to_lowercase().contains(&search) {
                return None;
            }
            Some(crate::WorkshopBuildRow {
                id: item.id.clone().into(),
                name: payload.name.clone().into(),
                detail: detail.into(),
            })
        })
        .collect()
}

/// The editor retains an unsaved draft until the host confirms a save.
pub(crate) struct WorkshopBuilds {
    pub(crate) id: Option<Uuid>,
    pub(crate) revision: Option<i64>,
    pub(crate) name: String,
    pub(crate) steps: Vec<BuildStepDraft>,
    pub(crate) dirty: bool,
}

/// Send a build operation only to the host captured on opening the tab.
async fn request(client: &PipeClient, binding: &HostBinding, call: Call) -> Result<CallSuccess, CallError> {
    if client.proven_binding().as_ref() != Some(binding) {
        return Err(CallError::StaleGeneration);
    }
    let features = client.discover_features().await?;
    if client.proven_binding().as_ref() != Some(binding) {
        return Err(CallError::StaleGeneration);
    }
    if !features.builds {
        return Err(CallError::Unsupported);
    }
    let result = client.request_bound(binding, call).await?;
    if client.proven_binding().as_ref() != Some(binding) {
        return Err(CallError::StaleGeneration);
    }
    Ok(result)
}

pub(crate) async fn list_links(client: &PipeClient, binding: &HostBinding) -> Result<Vec<BuildLinkSummary>, CallError> {
    match request(client, binding, Call::ListBuildLinks {}).await? {
        CallSuccess::BuildLinks { links } => Ok(links),
        _ => Err(CallError::Host),
    }
}

/// Read both halves of the Build room under the host's Workshop invalidation unit.
pub(crate) async fn read_listing(
    client: &PipeClient,
    store: &Store,
    binding: &HostBinding,
) -> Result<(Vec<WorkItemRow>, Vec<BuildLinkSummary>), CallError> {
    if client.proven_binding().as_ref() != Some(binding) {
        return Err(CallError::StaleGeneration);
    }
    let features = client.discover_features().await?;
    if client.proven_binding().as_ref() != Some(binding) {
        return Err(CallError::StaleGeneration);
    }
    if !features.builds {
        return Err(CallError::Unsupported);
    }

    let read_client = client.clone();
    let expected = binding.clone();
    let work = store
        .query_global(GlobalUnit::Workshop, "build-work", move |_| async move {
            if read_client.proven_binding().as_ref() != Some(&expected) {
                return Err(CallError::StaleGeneration);
            }
            let host = read_client.host().ok_or(CallError::TransportUnavailable)?;
            let result = host
                .call::<_, WorkListedOutput>(
                    workshop_operation_descriptors_with_root_error(),
                    "listWorkshopWork",
                    ListWorkshopWorkInput {
                        room: Some(WorkshopRoom::Build),
                    },
                )
                .await
                .map_err(|_| CallError::Host)?;
            if read_client.proven_binding().as_ref() != Some(&expected) {
                return Err(CallError::StaleGeneration);
            }
            Ok(result.items)
        })
        .await?;

    let read_client = client.clone();
    let expected = binding.clone();
    let links = store
        .query_global(GlobalUnit::Workshop, "build-links", move |_| async move {
            list_links(&read_client, &expected).await
        })
        .await?;
    if client.proven_binding().as_ref() != Some(binding) {
        return Err(CallError::StaleGeneration);
    }
    Ok((work.as_ref().clone(), links.as_ref().clone()))
}

pub(crate) async fn save(
    client: &PipeClient,
    binding: &HostBinding,
    id: Option<Uuid>,
    payload: BuildPayload,
) -> Result<Uuid, CallError> {
    match request(
        client,
        binding,
        Call::SaveBuild {
            work_item_id: id,
            payload,
        },
    )
    .await?
    {
        CallSuccess::BuildSaved { work_item_id } => Ok(work_item_id),
        _ => Err(CallError::Host),
    }
}

pub(crate) async fn delete(client: &PipeClient, binding: &HostBinding, id: Uuid) -> Result<(), CallError> {
    match request(client, binding, Call::DeleteBuild { work_item_id: id }).await? {
        CallSuccess::BuildDeleted => Ok(()),
        _ => Err(CallError::Host),
    }
}

pub(crate) async fn assign(
    client: &PipeClient,
    binding: &HostBinding,
    id: Uuid,
    project_id: String,
    revision: i64,
    linked: bool,
) -> Result<BuildLinkSummary, CallError> {
    let call = if linked {
        Call::LinkBuild {
            work_item_id: id,
            project_id,
            revision,
        }
    } else {
        Call::UnlinkBuild {
            work_item_id: id,
            project_id,
        }
    };
    match request(client, binding, call).await? {
        CallSuccess::BuildLinked { link } => Ok(link),
        _ => Err(CallError::Host),
    }
}

/// Text fields must retain an invalid timeout while the user edits it.
pub(crate) struct BuildStepDraft {
    pub(crate) interpreter: String,
    pub(crate) command: String,
    pub(crate) directory: String,
    pub(crate) timeout: String,
}

impl WorkshopBuilds {
    /// Only a revision with the displayed payload can be assigned.
    fn matches(&self, payload: &BuildPayload) -> bool {
        self.payload().is_ok_and(|draft| draft == *payload)
    }

    /// Assignment is never an implicit save of an editor's changes.
    pub(crate) fn can_assign(&self) -> bool {
        self.id.is_some() && self.revision.is_some() && !self.dirty
    }

    /// Build the whole payload, rejecting non-integral timeouts.
    pub(crate) fn payload(&self) -> Result<BuildPayload, std::num::ParseIntError> {
        let steps = self
            .steps
            .iter()
            .map(|step| {
                let timeout = step.timeout.trim();
                Ok(BuildStep {
                    interpreter: step.interpreter.clone(),
                    command: step.command.clone(),
                    cwd: (!step.directory.is_empty()).then(|| step.directory.clone()),
                    timeout_secs: if timeout.is_empty() {
                        None
                    } else {
                        Some(timeout.parse::<u64>()?)
                    },
                })
            })
            .collect::<Result<Vec<_>, std::num::ParseIntError>>()?;
        Ok(BuildPayload {
            payload_version: ROOM_PAYLOAD_VERSION,
            name: self.name.clone(),
            steps,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{BuildPayload, BuildStep, BuildStepDraft, HostStatus, ROOM_PAYLOAD_VERSION, ViewState, WorkshopBuilds};
    use uuid::Uuid;

    fn draft() -> WorkshopBuilds {
        WorkshopBuilds {
            id: Some(Uuid::from_u128(1)),
            revision: Some(2),
            name: "Build".into(),
            steps: vec![BuildStepDraft {
                interpreter: "sh".into(),
                command: "run".into(),
                directory: "src".into(),
                timeout: " 30 ".into(),
            }],
            dirty: false,
        }
    }

    fn payload() -> BuildPayload {
        BuildPayload {
            payload_version: ROOM_PAYLOAD_VERSION,
            name: "Build".into(),
            steps: vec![BuildStep {
                interpreter: "sh".into(),
                command: "run".into(),
                cwd: Some("src".into()),
                timeout_secs: Some(30),
            }],
        }
    }

    #[test]
    fn payload_parses_optional_fields_and_rejects_invalid_timeout() {
        let mut draft = draft();
        assert_eq!(draft.payload().unwrap(), payload());
        draft.steps[0].directory.clear();
        draft.steps[0].timeout = "  ".into();
        let step = &draft.payload().unwrap().steps[0];
        assert_eq!(step.cwd, None);
        assert_eq!(step.timeout_secs, None);
        draft.steps[0].timeout = "1.5".into();
        assert!(draft.payload().is_err());
        assert!(!draft.matches(&payload()));
    }

    #[test]
    fn matches_compares_the_complete_payload() {
        let draft = draft();
        let mut other = payload();
        assert!(draft.matches(&other));
        other.steps[0].command = "different".into();
        assert!(!draft.matches(&other));
        other = payload();
        other.payload_version += 1;
        assert!(!draft.matches(&other));
        other = payload();
        other.steps.clear();
        assert!(!draft.matches(&other));
    }

    #[test]
    fn assignment_requires_saved_clean_revision() {
        let mut draft = draft();
        assert!(draft.can_assign());
        draft.dirty = true;
        assert!(!draft.can_assign());
        draft.dirty = false;
        draft.revision = None;
        assert!(!draft.can_assign());
        draft.revision = Some(2);
        draft.id = None;
        assert!(!draft.can_assign());
    }

    #[test]
    fn pending_or_unknown_write_refuses_draft_edits() {
        let mut state = ViewState {
            draft: Some(draft()),
            ..ViewState::default()
        };
        for outcome in [HostStatus::Loading, HostStatus::OutcomeUnknown] {
            state.outcome = outcome;
            assert!(state.editable_draft().is_none());
        }
        assert_eq!(state.draft.as_ref().unwrap().name, "Build");
        state.outcome = HostStatus::Idle;
        state.editable_draft().unwrap().name = "Changed".into();
        assert_eq!(state.draft.as_ref().unwrap().name, "Changed");
    }

    #[test]
    fn close_clears_pending_busy_state_on_reentry() {
        let mut state = ViewState {
            active: true,
            loading: true,
            outcome: HostStatus::Loading,
            draft: Some(draft()),
            assigning: true,
            generation: 4,
            ..ViewState::default()
        };
        state.close();
        state.active = true;
        assert!(!state.loading);
        assert_eq!(state.outcome, HostStatus::Idle);
        assert!(state.draft.is_none());
        assert!(!state.assigning);
        assert_eq!(state.generation, 5);
    }

    #[test]
    fn late_completion_refreshes_without_changing_new_draft() {
        let mut state = ViewState {
            active: true,
            loading: true,
            outcome: HostStatus::Idle,
            draft: Some(draft()),
            generation: 8,
            ..ViewState::default()
        };
        assert!(state.settle_write(7, false, Ok(Some(Uuid::from_u128(9)))));
        assert!(!state.loading);
        assert_eq!(state.generation, 9);
        let draft = state.draft.as_ref().unwrap();
        assert_eq!(draft.id, Some(Uuid::from_u128(1)));
        assert_eq!(draft.revision, Some(2));
        assert!(!draft.dirty);
        state.outcome = HostStatus::Loading;
        assert!(!state.settle_write(7, false, Ok(Some(Uuid::from_u128(9)))));
        assert_eq!(state.generation, 9);
    }
}
