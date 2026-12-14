use gpui::{AppContext as _, Context, Div, Entity, ParentElement as _, Styled as _, Subscription, Window, div};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    input::{Input, InputState},
    switch::Switch,
};
use std::collections::{HashMap, HashSet};

use super::stages_room::{choice_group, setting_body};
use super::tasks_lists::{ListForm, new_task_asset, render_lists, task_footer, task_picker};
use super::{TaskSegment, WorkshopPage, data::WorkshopData};
use crate::components::project_picker::ProjectChoice;
use crate::labels::tasks as task_labels;
use hades::project::{Project, ProjectMachineKind};
use hades::tasks::{
    DeleteTaskListInput, DeleteTaskSchemaInput, ListTaskSchemaCaptureFieldsInput, SaveTaskSchemaInput,
    SetTaskSchemaCaptureFieldInput, StageTaskSetup, TaskError, TaskField, TaskFieldKind, TaskListId, TaskSchema,
    TaskSchemaId, dispatch_delete_task_list, dispatch_delete_task_schema,
};
use hades::ticket::ProjectId;
use hermes::GlobalUnit;
use {crate::components::Button, crate::components::library, crate::labels::workshop as labels};

/// A task list or schema the user chose to remove.
#[derive(Clone, Copy)]
pub(super) enum RemovedTask {
    List(TaskListId),
    Schema(TaskSchemaId),
}

#[derive(Default)]
pub(super) struct TasksRoom {
    selected_schema: Option<TaskSchemaId>,
    schema_form: Option<SchemaForm>,
    pub(super) selected_list: Option<TaskListId>,
    pub(super) list_form: Option<ListForm>,
    pub(super) saving: bool,
    pub(super) error: Option<&'static str>,
    eligibility: Option<EligibilityCache>,
    capture_generation: u64,
}

struct EligibilityCache {
    key: (String, i64, usize),
    setups: Vec<StageTaskSetup>,
    candidates: Vec<ProjectId>,
    results: HashMap<ProjectId, bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    None,
    Dynamic,
    Affixed,
    Hybrid,
}

fn mode_of(setup: &StageTaskSetup) -> Mode {
    match setup {
        StageTaskSetup::Unconfigured => Mode::None,
        StageTaskSetup::Dynamic { .. } => Mode::Dynamic,
        StageTaskSetup::Affixed { .. } => Mode::Affixed,
        StageTaskSetup::Hybrid { .. } => Mode::Hybrid,
    }
}

pub(super) fn phase_tasks_mode_label(setup: &StageTaskSetup) -> &'static str {
    match mode_of(setup) {
        Mode::None => labels::PHASE_TASKS_NONE,
        Mode::Dynamic => labels::PHASE_TASKS_DYNAMIC,
        Mode::Affixed => labels::PHASE_TASKS_AFFIXED,
        Mode::Hybrid => labels::PHASE_TASKS_HYBRID,
    }
}

fn setup_for_mode(
    mode: Mode,
    current: &StageTaskSetup,
    first_schema: Option<TaskSchemaId>,
    first_list: Option<TaskListId>,
) -> StageTaskSetup {
    let schema = match current {
        StageTaskSetup::Dynamic { schema_id } | StageTaskSetup::Hybrid { schema_id, .. } => Some(*schema_id),
        _ => first_schema,
    };
    let list = match current {
        StageTaskSetup::Affixed { list_id } | StageTaskSetup::Hybrid { list_id, .. } => Some(*list_id),
        _ => first_list,
    };
    match (mode, schema, list) {
        (Mode::Dynamic, Some(schema_id), _) => StageTaskSetup::Dynamic { schema_id },
        (Mode::Affixed, _, Some(list_id)) => StageTaskSetup::Affixed { list_id },
        (Mode::Hybrid, Some(schema_id), Some(list_id)) => StageTaskSetup::Hybrid { schema_id, list_id },
        _ => StageTaskSetup::Unconfigured,
    }
}

struct SchemaForm {
    name: Entity<InputState>,
    fields: Vec<FieldRow>,
    attachments: Vec<ProjectId>,
    capture: CaptureState,
    capture_error: Option<&'static str>,
    _subscription: Subscription,
}

enum CaptureState {
    Loading,
    Failed,
    Ready(Option<String>),
}

struct FieldRow {
    name: Entity<InputState>,
    kind: TaskFieldKind,
    required: bool,
    _subscription: Subscription,
}

fn field_row(field: TaskField, window: &mut Window, cx: &mut Context<WorkshopPage>) -> FieldRow {
    let name = cx.new(|cx| {
        let mut state = InputState::new(window, cx).placeholder(labels::TASK_FIELD_NAME_PLACEHOLDER);
        state.set_value(field.name, window, cx);
        state
    });
    let subscription = cx.observe(&name, |_, _, cx| cx.notify());
    FieldRow {
        name,
        kind: field.kind,
        required: field.required,
        _subscription: subscription,
    }
}

fn schema_form(schema: Option<TaskSchema>, window: &mut Window, cx: &mut Context<WorkshopPage>) -> SchemaForm {
    let capture = if schema.is_some() {
        CaptureState::Loading
    } else {
        CaptureState::Ready(None)
    };
    let (name, fields, attachments) = schema
        .map(|schema| (schema.name, schema.fields, schema.project_ids))
        .unwrap_or_default();
    let name = cx.new(|cx| {
        let mut state = InputState::new(window, cx).placeholder(labels::TASK_SCHEMA_NAME_PLACEHOLDER);
        state.set_value(name, window, cx);
        state
    });
    let subscription = cx.observe(&name, |_, _, cx| cx.notify());
    SchemaForm {
        name,
        fields: fields
            .into_iter()
            .map(|field| field_row(field, window, cx))
            .collect(),
        attachments,
        capture,
        capture_error: None,
        _subscription: subscription,
    }
}

fn schema_fields(rows: &[(String, TaskFieldKind, bool)]) -> Vec<TaskField> {
    rows.iter()
        .filter_map(|(name, kind, required)| {
            let name = name.trim();
            (!name.is_empty()).then(|| TaskField {
                name: name.to_owned(),
                kind: *kind,
                required: *required,
            })
        })
        .collect()
}

impl WorkshopPage {
    pub(super) fn clear_task_eligibility(&mut self) {
        self.tasks.eligibility = None;
    }

    pub(super) fn task_eligible_projects(
        &mut self,
        set: (String, i64, usize),
        setups: Vec<StageTaskSetup>,
        projects: &[Project],
        cx: &mut Context<Self>,
    ) -> Option<HashSet<ProjectId>> {
        let ids: Vec<_> = projects
            .iter()
            .map(|project| ProjectId(project.id.clone()))
            .collect();
        if setups
            .iter()
            .all(|setup| matches!(setup, StageTaskSetup::Unconfigured))
        {
            return Some(ids.into_iter().collect());
        }
        let changed = self
            .tasks
            .eligibility
            .as_ref()
            .is_none_or(|cache| cache.key != set || cache.setups != setups || cache.candidates != ids);
        if changed {
            self.tasks.eligibility = Some(EligibilityCache {
                key: set.clone(),
                setups: setups.clone(),
                candidates: ids.clone(),
                results: HashMap::new(),
            });
            for id in ids.clone() {
                let spawned = self.check_task_setup_eligibility(id.clone(), setups.clone(), cx);
                let key = setups.clone();
                let set = set.clone();
                let projects = ids.clone();
                cx.spawn(async move |weak, cx| {
                    let eligible = spawned.await.is_ok_and(|issues| issues.is_empty());
                    let _ = weak.update(cx, |page, cx| {
                        if let Some(cache) = &mut page.tasks.eligibility
                            && cache.key == set
                            && cache.setups == key
                            && cache.candidates == projects
                        {
                            cache.results.insert(id, eligible);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        let cache = self.tasks.eligibility.as_ref()?;
        if cache.results.len() != cache.candidates.len() {
            return None;
        }
        Some(
            cache
                .results
                .iter()
                .filter(|(_, eligible)| **eligible)
                .map(|(id, _)| id.clone())
                .collect(),
        )
    }

    pub(super) fn render_phase_tasks(&self, index: usize, setup: &StageTaskSetup, cx: &mut Context<Self>) -> Div {
        let data = self.data.data.as_ref().and_then(|data| data.as_ref().ok());
        let schemas = data
            .and_then(|data| data.todo_schemas.as_ref().ok())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let lists = data
            .and_then(|data| data.todo_lists.as_ref().ok())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut modes = div();
        for (number, mode, label) in [
            (0_usize, Mode::None, labels::PHASE_TASKS_NONE),
            (1, Mode::Dynamic, labels::PHASE_TASKS_DYNAMIC),
            (2, Mode::Affixed, labels::PHASE_TASKS_AFFIXED),
            (3, Mode::Hybrid, labels::PHASE_TASKS_HYBRID),
        ] {
            let next = setup_for_mode(
                mode,
                setup,
                schemas.first().map(|schema| schema.id),
                lists.first().map(|list| list.id),
            );
            modes = modes.child(
                Button::new(("phase-task-mode", number))
                    .label(label)
                    .outline()
                    .selected(mode_of(setup) == mode)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.edit_stage(index, cx, |edit| edit.step.task = next.clone())
                    })),
            );
        }
        let mut groups = vec![choice_group(None, modes, None, cx)];
        if let StageTaskSetup::Dynamic { schema_id } | StageTaskSetup::Hybrid { schema_id, .. } = setup {
            let mut choices = div();
            for (number, schema) in schemas.iter().enumerate() {
                let id = schema.id;
                let mut next = setup.clone();
                match &mut next {
                    StageTaskSetup::Dynamic { schema_id } | StageTaskSetup::Hybrid { schema_id, .. } => *schema_id = id,
                    _ => {}
                }
                choices = choices.child(
                    Button::new(("phase-task-schema", number))
                        .label(schema.name.clone())
                        .outline()
                        .selected(*schema_id == id)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.edit_stage(index, cx, |edit| edit.step.task = next.clone())
                        })),
                );
            }
            let empty = schemas
                .is_empty()
                .then(|| labels::TASK_NO_SCHEMAS.to_owned());
            groups.push(choice_group(
                Some(labels::PHASE_TASKS_DYNAMIC_SCHEMA.into()),
                choices,
                empty,
                cx,
            ));
        }
        if let StageTaskSetup::Affixed { list_id } | StageTaskSetup::Hybrid { list_id, .. } = setup {
            let mut choices = div();
            for (number, list) in lists.iter().enumerate() {
                let id = list.id;
                let mut next = setup.clone();
                match &mut next {
                    StageTaskSetup::Affixed { list_id } | StageTaskSetup::Hybrid { list_id, .. } => *list_id = id,
                    _ => {}
                }
                choices = choices.child(
                    Button::new(("phase-task-list", number))
                        .label(list.name.clone())
                        .outline()
                        .selected(*list_id == id)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.edit_stage(index, cx, |edit| edit.step.task = next.clone())
                        })),
                );
            }
            let footnote = if lists.is_empty() {
                Some(labels::TASK_NO_LISTS.to_owned())
            } else {
                lists
                    .iter()
                    .find(|list| list.id == *list_id)
                    .and_then(|list| schemas.iter().find(|schema| schema.id == list.schema_id))
                    .map(|schema| labels::phase_tasks_uses_schema(&schema.name))
            };
            groups.push(choice_group(
                Some(labels::PHASE_TASKS_AFFIXED_LIST.into()),
                choices,
                footnote,
                cx,
            ));
        }
        setting_body(labels::PHASE_TASKS_NOTE, groups, cx)
    }

    /// Opens the schema, unless it is already open with its edits, and puts the cursor in its name.
    fn rename_task_schema(&mut self, id: TaskSchemaId, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.selected_schema != Some(id) {
            self.select_task_schema(id, window, cx);
        }
        if let Some(form) = &self.tasks.schema_form {
            library::focus_name(&form.name, window, cx);
        }
    }

    /// Removes a task list or schema. A schema a list still uses is refused, and the footer says why.
    pub(super) fn remove_task_item(&mut self, removed: RemovedTask, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        self.tasks.saving = true;
        self.tasks.error = None;
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            match removed {
                RemovedTask::List(list_id) => dispatch_delete_task_list(&requests, DeleteTaskListInput { list_id })
                    .await
                    .map(|_| ()),
                RemovedTask::Schema(schema_id) => {
                    dispatch_delete_task_schema(&requests, DeleteTaskSchemaInput { schema_id })
                        .await
                        .map(|_| ())
                }
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                page.tasks.saving = false;
                match result {
                    Ok(Ok(())) => {
                        match removed {
                            RemovedTask::List(id) if page.tasks.selected_list == Some(id) => {
                                page.tasks.selected_list = None;
                                page.tasks.list_form = None;
                            }
                            RemovedTask::Schema(id) if page.tasks.selected_schema == Some(id) => {
                                page.tasks.selected_schema = None;
                                page.tasks.schema_form = None;
                            }
                            _ => {}
                        }
                        if let Some(domains) = &page.data.domains {
                            domains.store.invalidate_global(GlobalUnit::TaskSchemas);
                        }
                        page.refresh_floor(cx);
                    }
                    Ok(Err(TaskError::SchemaInUse)) => page.tasks.error = Some(labels::TASK_SCHEMA_IN_USE),
                    _ => page.tasks.error = Some(labels::TASK_REMOVE_FAILED),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn new_task_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        self.tasks.selected_schema = None;
        self.tasks.capture_generation = self.tasks.capture_generation.wrapping_add(1);
        self.tasks.error = None;
        self.tasks.schema_form = Some(schema_form(None, window, cx));
        cx.notify();
    }

    fn select_task_schema(&mut self, id: TaskSchemaId, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        let Some(schema) = self
            .data
            .data
            .as_ref()
            .and_then(|data| data.as_ref().ok())
            .and_then(|data| data.todo_schemas.as_ref().ok())
            .and_then(|schemas| schemas.iter().find(|schema| schema.id == id))
            .cloned()
        else {
            return;
        };
        self.tasks.selected_schema = Some(id);
        self.tasks.error = None;
        let revision = schema.revision;
        self.tasks.schema_form = Some(schema_form(Some(schema), window, cx));
        self.load_capture_field(id, revision, cx);
        cx.notify();
    }

    fn load_capture_field(&mut self, id: TaskSchemaId, revision: i64, cx: &mut Context<Self>) {
        self.tasks.capture_generation = self.tasks.capture_generation.wrapping_add(1);
        let generation = self.tasks.capture_generation;
        let Some(domains) = self.data.domains.clone() else {
            if let Some(form) = &mut self.tasks.schema_form {
                form.capture = CaptureState::Failed;
            }
            return;
        };
        let task = domains.runtime.spawn(async move {
            domains
                .tasks
                .list_task_schema_capture_fields(ListTaskSchemaCaptureFieldsInput {})
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                if page.tasks.capture_generation != generation || page.tasks.selected_schema != Some(id) {
                    return;
                }
                if let Some(form) = &mut page.tasks.schema_form {
                    form.capture = match result {
                        Ok(Ok(output)) => CaptureState::Ready(
                            output
                                .fields
                                .into_iter()
                                .find(|field| field.schema_id == id && field.revision == revision)
                                .map(|field| field.field_name),
                        ),
                        _ => CaptureState::Failed,
                    };
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Picks the capture field in the form; Save applies it to the revision it writes.
    fn set_capture_field(&mut self, name: String, enabled: bool, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        let Some(form) = &mut self.tasks.schema_form else {
            return;
        };
        let CaptureState::Ready(current) = &form.capture else {
            return;
        };
        let choice = if enabled {
            Some(name)
        } else if current.as_ref() == Some(&name) {
            None
        } else {
            return;
        };
        form.capture = CaptureState::Ready(choice);
        form.capture_error = None;
        cx.notify();
    }

    fn add_task_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.saving || self.tasks.schema_form.is_none() {
            return;
        }
        let row = field_row(
            TaskField {
                name: String::new(),
                kind: TaskFieldKind::Text,
                required: false,
            },
            window,
            cx,
        );
        if let Some(form) = &mut self.tasks.schema_form {
            form.fields.push(row);
        }
        cx.notify();
    }

    fn remove_task_field(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        if let Some(form) = &mut self.tasks.schema_form
            && index < form.fields.len()
        {
            form.fields.remove(index);
        }
        cx.notify();
    }

    fn set_task_field_kind(&mut self, index: usize, kind: TaskFieldKind, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        if let Some(row) = self
            .tasks
            .schema_form
            .as_mut()
            .and_then(|form| form.fields.get_mut(index))
        {
            row.kind = kind;
        }
        cx.notify();
    }

    fn toggle_task_field_required(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        if let Some(row) = self
            .tasks
            .schema_form
            .as_mut()
            .and_then(|form| form.fields.get_mut(index))
        {
            row.required = !row.required;
        }
        cx.notify();
    }

    fn toggle_task_attachment(&mut self, project_id: ProjectId, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        if let Some(form) = &mut self.tasks.schema_form {
            if let Some(index) = form.attachments.iter().position(|id| *id == project_id) {
                form.attachments.remove(index);
            } else {
                form.attachments.push(project_id);
            }
        }
        cx.notify();
    }

    fn cancel_task_schema(&mut self, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        self.tasks.selected_schema = None;
        self.tasks.capture_generation = self.tasks.capture_generation.wrapping_add(1);
        self.tasks.schema_form = None;
        self.tasks.error = None;
        cx.notify();
    }

    fn save_task_schema_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        let Some(form) = &self.tasks.schema_form else {
            return;
        };
        let rows = form
            .fields
            .iter()
            .map(|row| (row.name.read(cx).value().to_string(), row.kind, row.required))
            .collect::<Vec<_>>();
        let input = SaveTaskSchemaInput {
            id: self.tasks.selected_schema,
            name: form.name.read(cx).value().to_string(),
            fields: schema_fields(&rows),
        };
        let attachments = form.attachments.clone();
        // A loading or failed designation is left as stored rather than cleared.
        let capture = match &form.capture {
            // A choice whose File list field was renamed, retyped or removed is cleared.
            CaptureState::Ready(choice) => Some(choice.clone().filter(|name| {
                rows.iter()
                    .any(|(row, kind, _)| row == name && *kind == TaskFieldKind::FileList)
            })),
            CaptureState::Loading | CaptureState::Failed => None,
        };
        let domains = self.data.domains.clone();
        let handle = window.window_handle();
        self.tasks.saving = true;
        self.tasks.error = None;
        let spawned = self.save_task_schema(input, cx);
        cx.spawn(async move |weak, cx| {
            let result = spawned.await;
            let result = match result {
                Ok(schema) => {
                    let id = schema.id;
                    let attachment_task = weak.update(cx, |page, cx| {
                        page.tasks.selected_schema = Some(id);
                        let changed = schema.project_ids.len() != attachments.len()
                            || attachments
                                .iter()
                                .any(|id| !schema.project_ids.contains(id));
                        changed.then(|| page.set_task_schema_attachments(id, attachments, cx))
                    });
                    match attachment_task {
                        Ok(Some(spawned)) => spawned.await,
                        Ok(None) => Ok(schema),
                        Err(_) => return,
                    }
                }
                Err(error) => Err(error),
            };
            // Saving writes a new revision, so the capture choice is designated on it.
            let capture_failed = match (&result, capture, domains) {
                (Ok(schema), Some(field_name), Some(domains)) => {
                    let schema_id = schema.id;
                    let runtime = domains.runtime.clone();
                    !matches!(
                        runtime
                            .spawn(async move {
                                domains
                                    .tasks
                                    .set_task_schema_capture_field(SetTaskSchemaCaptureFieldInput {
                                        schema_id,
                                        field_name,
                                    })
                                    .await
                            })
                            .await,
                        Ok(Ok(_))
                    )
                }
                _ => false,
            };
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.tasks.saving = false;
                    match result {
                        Ok(schema) => {
                            page.tasks.selected_schema = Some(schema.id);
                            let (id, revision) = (schema.id, schema.revision);
                            let mut form = schema_form(Some(schema), window, cx);
                            if capture_failed {
                                form.capture_error = Some(task_labels::CAPTURE_SAVE_FAILED);
                            }
                            page.tasks.schema_form = Some(form);
                            page.load_capture_field(id, revision, cx);
                        }
                        Err(error) => page.tasks.error = Some(error),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }
}

pub(super) fn render_tasks_room(segment: TaskSegment, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    let mut body = div().flex_1().min_h_0().flex().flex_col().gap_2();
    match &page.data.data {
        None => body = body.child(labels::FLOOR_LOADING),
        Some(Err(())) => body = body.child(labels::TASK_LOAD_FAILED),
        Some(Ok(data)) => match segment {
            TaskSegment::Lists => body = body.child(render_lists(page, data, cx)),
            TaskSegment::Schemas => body = body.child(render_schemas(page, data, cx)),
        },
    }
    div().flex_1().min_h_0().flex().flex_col().child(body)
}

fn render_schemas(page: &WorkshopPage, data: &WorkshopData, cx: &mut Context<WorkshopPage>) -> Div {
    let Some(search) = page.library_search() else {
        return div();
    };
    let query = search.read(cx).value().trim().to_lowercase();
    let state = &page.tasks;
    let mut rail = div().flex().flex_col();
    let mut cards = page.library_cards();
    cards.drafting(state.schema_form.is_some() && state.selected_schema.is_none());
    match &data.todo_schemas {
        Ok(schemas) => {
            if schemas.is_empty() {
                rail = rail.child(library::list_note(labels::TASK_NO_SCHEMAS, cx));
            }
            let mut matches = 0;
            for schema in schemas {
                let id = schema.id;
                let key = id.0.to_string();
                let meta = labels::task_schema_meta(schema.fields.len());
                if !schema.name.to_lowercase().contains(&query) && !meta.to_lowercase().contains(&query) {
                    cards.hidden(key);
                    continue;
                }
                matches += 1;
                let (page, removed) = (cx.weak_entity(), cx.weak_entity());
                let menu = library::CardMenu::new(
                    library::ItemAction::offered(move |window, cx| {
                        let _ = page.update(cx, |page, cx| page.rename_task_schema(id, window, cx));
                    }),
                    library::ItemAction::offered(move |_, cx| {
                        let _ = removed.update(cx, |page, cx| page.remove_task_item(RemovedTask::Schema(id), cx));
                    }),
                );
                cards.push(
                    key.clone(),
                    schema.name.clone(),
                    library::workshop_card(
                        gpui::ElementId::Name(key.into()),
                        schema.name.clone(),
                        labels::TASK_SCHEMAS,
                        state.selected_schema == Some(id),
                        library::pill(meta, library::PillTone::Green, cx),
                        (
                            library::CardIcon::Glyph(gpui_kit::component::IconName::FileText),
                            Some(schema.updated_at),
                        ),
                        cx,
                    ),
                    cx.listener(move |page, _, window, cx| page.select_task_schema(id, window, cx)),
                    menu,
                );
            }
            if matches == 0 && !schemas.is_empty() {
                rail = rail.child(library::list_note(labels::LIBRARY_NO_MATCHES, cx));
            }
        }
        Err(error) => rail = rail.child(library::list_note(*error, cx)),
    }
    let actions = state
        .selected_schema
        .and_then(|id| cards.actions(&id.0.to_string()));
    let rail = cards.render(rail, cx);
    let editor = match &state.schema_form {
        Some(form) => render_schema_editor(page, data, form, actions, cx),
        None => library::empty_detail(state.error.unwrap_or(labels::TASK_SELECT_SCHEMA), cx),
    };
    library::frame(
        library::sidebar_with(
            "task-schemas-rail",
            labels::TASKS,
            new_task_asset(TaskSegment::Schemas, page, cx),
            Input::new(search),
            Some(&task_picker(TaskSegment::Schemas, cx)),
            rail,
            cx,
        ),
        editor,
        cx,
    )
}

fn render_schema_editor(
    page: &WorkshopPage,
    data: &WorkshopData,
    form: &SchemaForm,
    actions: Option<library::ItemActions>,
    cx: &mut Context<WorkshopPage>,
) -> library::Detail {
    let saving = page.tasks.saving;
    let mut fields = div()
        .flex()
        .flex_col()
        .border_1()
        .border_color(cx.theme().border);
    if form.fields.is_empty() {
        fields = fields.child(library::list_note(labels::TASK_NO_FIELDS, cx));
    }
    for (index, row) in form.fields.iter().enumerate() {
        let kinds = [
            TaskFieldKind::Text,
            TaskFieldKind::Agent,
            TaskFieldKind::FileList,
            TaskFieldKind::Workbooks,
        ];
        let kind = library::segmented(
            ("task-field-kind", index),
            [
                labels::TASK_TYPE_TEXT,
                labels::TASK_TYPE_AGENT,
                labels::TASK_TYPE_FILE_LIST,
                labels::TASK_TYPE_WORKBOOKS,
            ]
            .map(gpui::SharedString::from),
            kinds.iter().position(|kind| *kind == row.kind),
            saving,
            cx.listener(move |page, chosen: &usize, _, cx| page.set_task_field_kind(index, kinds[*chosen], cx)),
        );
        let required = Switch::new(("task-field-required", index))
            .label(labels::TASK_REQUIRED)
            .checked(row.required)
            .disabled(saving)
            .on_change(cx.listener(move |page, _: &bool, _, cx| page.toggle_task_field_required(index, cx)));
        let remove = library::remove_button(("task-field-remove", index))
            .disabled(saving)
            .on_click(cx.listener(move |page, _, _, cx| page.remove_task_field(index, cx)));
        // A file list's capture toggle sits in its row, between the kind and Required.
        let capture = (row.kind == TaskFieldKind::FileList).then(|| {
            let name = row.name.read(cx).value().to_string();
            let checked = matches!(&form.capture, CaptureState::Ready(Some(field)) if field == &name);
            let disabled = saving || name.trim().is_empty() || !matches!(form.capture, CaptureState::Ready(_));
            Switch::new(("task-field-capture", index))
                .label(task_labels::CAPTURE_FIELD)
                .checked(checked)
                .disabled(disabled)
                .on_change(
                    cx.listener(move |page, enabled: &bool, _, cx| page.set_capture_field(name.clone(), *enabled, cx)),
                )
        });
        fields = fields.child(library::field_row(
            Input::new(&row.name).disabled(saving).w_full(),
            kind,
            div()
                .flex()
                .items_center()
                .gap_3()
                .children(capture)
                .child(required),
            remove,
            cx,
        ));
    }
    let add_field = div().child(
        Button::new("task-field-add")
            .label(labels::TASK_ADD_FIELD)
            .outline()
            .small()
            .disabled(saving)
            .on_click(cx.listener(|page, _, window, cx| page.add_task_field(window, cx))),
    );
    let cancel = library::cancel_button("task-schema-cancel")
        .label(labels::STAGES_CANCEL)
        .disabled(saving)
        .on_click(cx.listener(|page, _, _, cx| page.cancel_task_schema(cx)));
    let save = library::save_button("task-schema-save")
        .label(labels::STAGES_SAVE)
        .disabled(saving)
        .on_click(cx.listener(|page, _, window, cx| page.save_task_schema_form(window, cx)));
    let saved = page.tasks.selected_schema.and_then(|id| {
        data.todo_schemas
            .as_ref()
            .ok()?
            .iter()
            .find(|schema| schema.id == id)
            .cloned()
    });
    let icon = library::CardIcon::Glyph(gpui_kit::component::IconName::FileText);
    let header = match (saved, actions) {
        (Some(schema), Some(actions)) => library::DetailHeader::new(icon, schema.name.clone(), labels::TASK_SCHEMAS)
            .pill(library::pill(
                labels::task_schema_meta(schema.fields.len()),
                library::PillTone::Green,
                cx,
            ))
            .actions(actions),
        _ => library::DetailHeader::new(icon, labels::TASK_NEW_SCHEMA, labels::LIBRARY_NOT_SAVED).pill(library::pill(
            labels::LIBRARY_DRAFT,
            library::PillTone::Yellow,
            cx,
        )),
    }
    .name(&form.name);
    let form_fields =
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(library::section(labels::TASK_FIELDS, Some(add_field), fields, cx));
    let capture_error = form
        .capture_error
        .or_else(|| matches!(form.capture, CaptureState::Failed).then_some(task_labels::CAPTURE_LOAD_FAILED));
    let footer = task_footer(
        library::DetailFooter::new(cancel, save),
        page.tasks.error.or(capture_error),
        cx,
    );
    let footer = page.projects_footer(footer, schema_project_choices(page, data, form), saving, cx);
    library::detail(
        "task-schema-fields",
        header,
        library::panel().child(form_fields),
        footer,
        cx,
    )
}

impl WorkshopPage {
    /// Attaches or detaches a project and saves the schema at once, a new one included.
    pub(super) fn toggle_schema_project(&mut self, project: String, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_task_attachment(ProjectId(project), cx);
        self.save_task_schema_form(window, cx);
    }
}

/// One flyup row per project repository: attached or not, and which task lists the schema serves there.
fn schema_project_choices(page: &WorkshopPage, data: &WorkshopData, form: &SchemaForm) -> Vec<ProjectChoice> {
    let used_by = data
        .todo_lists
        .as_ref()
        .ok()
        .map(|lists| {
            lists
                .iter()
                .filter(|list| Some(list.schema_id) == page.tasks.selected_schema)
                .map(|list| list.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    data.projects
        .iter()
        .filter(|project| !project.archived && project.machine_kind == ProjectMachineKind::UserRepository)
        .map(|project| {
            let on = form.attachments.contains(&ProjectId(project.id.clone()));
            let detail = match (on, used_by.is_empty()) {
                (true, false) => labels::task_schema_used_by(&used_by),
                (true, true) => labels::PROJECT_ATTACHED.to_owned(),
                (false, _) => labels::PROJECT_NOT_ATTACHED.to_owned(),
            };
            ProjectChoice {
                id: project.id.clone(),
                name: project.name.clone().into(),
                on,
                detail: detail.into(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Mode, mode_of, schema_fields, setup_for_mode};
    use hades::tasks::{StageTaskSetup, TaskField, TaskFieldKind, TaskListId, TaskSchemaId};
    use uuid::Uuid;

    #[test]
    fn phase_modes_preserve_slots_and_require_available_defaults() {
        let schema = TaskSchemaId(Uuid::new_v4());
        let other = TaskSchemaId(Uuid::new_v4());
        let list = TaskListId(Uuid::new_v4());
        let dynamic = StageTaskSetup::Dynamic { schema_id: schema };
        let hybrid = setup_for_mode(Mode::Hybrid, &dynamic, Some(other), Some(list));
        assert_eq!(
            hybrid,
            StageTaskSetup::Hybrid {
                schema_id: schema,
                list_id: list
            }
        );
        assert_eq!(mode_of(&hybrid), Mode::Hybrid);
        assert_eq!(
            setup_for_mode(Mode::Affixed, &hybrid, None, None),
            StageTaskSetup::Affixed { list_id: list }
        );
        assert_eq!(
            setup_for_mode(Mode::Hybrid, &dynamic, None, None),
            StageTaskSetup::Unconfigured
        );
        assert_eq!(
            setup_for_mode(Mode::None, &hybrid, Some(other), Some(list)),
            StageTaskSetup::Unconfigured
        );
    }

    #[test]
    fn schema_fields_trim_names_and_drop_empty_rows() {
        let rows = [
            ("  first  ".to_owned(), TaskFieldKind::Agent, true),
            ("  ".to_owned(), TaskFieldKind::Text, false),
            ("files".to_owned(), TaskFieldKind::FileList, false),
        ];
        assert_eq!(
            schema_fields(&rows),
            vec![
                TaskField {
                    name: "first".to_owned(),
                    kind: TaskFieldKind::Agent,
                    required: true
                },
                TaskField {
                    name: "files".to_owned(),
                    kind: TaskFieldKind::FileList,
                    required: false
                }
            ]
        );
    }
}
