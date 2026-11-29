use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, ParentElement as _, Styled as _, Subscription,
    Window, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    input::{Input, InputState, Textarea, TextareaState},
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use uuid::Uuid;

use super::stages_room::{choice_group, setting_body};
use super::{TaskSegment, WorkshopDestination, WorkshopPage, data::WorkshopData};
use crate::components::project_picker::ProjectChoice;
use hades::project::{Project, ProjectMachineKind};
use hades::tasks::{
    DeleteTaskListInput, DeleteTaskSchemaInput, SaveTaskListInput, SaveTaskSchemaInput, StageTaskSetup,
    TaskEntryDependency, TaskEntryId, TaskError, TaskField, TaskFieldKind, TaskList, TaskListEntry, TaskListId,
    TaskSchema, TaskSchemaId, dispatch_delete_task_list, dispatch_delete_task_schema,
};
use hades::ticket::ProjectId;
use hermes::GlobalUnit;
use {crate::components::Button, crate::components::library, crate::labels::workshop as labels};

/// A task list or schema the user chose to remove.
#[derive(Clone, Copy)]
enum RemovedTask {
    List(TaskListId),
    Schema(TaskSchemaId),
}

#[derive(Default)]
pub(super) struct TasksRoom {
    selected_schema: Option<TaskSchemaId>,
    schema_form: Option<SchemaForm>,
    selected_list: Option<TaskListId>,
    list_form: Option<ListForm>,
    saving: bool,
    error: Option<&'static str>,
    eligibility: Option<EligibilityCache>,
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

struct ListForm {
    name: Entity<InputState>,
    schema_id: Option<TaskSchemaId>,
    entries: Vec<EntryRow>,
    dependencies: Vec<TaskEntryDependency>,
    _subscription: Subscription,
}

enum FieldInput {
    Text(Entity<InputState>),
    Files(Entity<TextareaState>),
    /// The global workbook ids a list entry names; a list may name only global workbooks.
    Workbooks(Vec<String>),
}

struct EntryRow {
    id: TaskEntryId,
    title: Entity<InputState>,
    values: Vec<(String, FieldInput)>,
    _subscriptions: Vec<Subscription>,
}

struct SchemaForm {
    name: Entity<InputState>,
    fields: Vec<FieldRow>,
    attachments: Vec<ProjectId>,
    _subscription: Subscription,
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

fn entry_payload(fields: &[TaskField], values: &[(String, String)]) -> BTreeMap<String, Value> {
    fields
        .iter()
        .filter_map(|field| {
            let value = &values.iter().find(|(name, _)| name == &field.name)?.1;
            if value.trim().is_empty() {
                return None;
            }
            let value = match field.kind {
                TaskFieldKind::Text | TaskFieldKind::Agent => Value::String(value.clone()),
                TaskFieldKind::FileList | TaskFieldKind::Workbooks => Value::Array(
                    value
                        .lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty())
                        .map(|line| Value::String(line.to_owned()))
                        .collect(),
                ),
            };
            Some((field.name.clone(), value))
        })
        .collect()
}

fn toggle_dependency(deps: &mut Vec<TaskEntryDependency>, entry: TaskEntryId, target: TaskEntryId) {
    if entry == target {
        return;
    }
    if let Some(index) = deps
        .iter()
        .position(|dep| dep.entry_id == entry && dep.depends_on == target)
    {
        deps.remove(index);
    } else {
        deps.push(TaskEntryDependency {
            entry_id: entry,
            depends_on: target,
        });
    }
}

fn entry_row(
    entry: TaskListEntry,
    fields: &[TaskField],
    window: &mut Window,
    cx: &mut Context<WorkshopPage>,
) -> EntryRow {
    let title = cx.new(|cx| {
        let mut state = InputState::new(window, cx).placeholder(labels::TASK_ENTRY_TITLE_PLACEHOLDER);
        state.set_value(entry.title, window, cx);
        state
    });
    let mut subscriptions = vec![cx.observe(&title, |_, _, cx| cx.notify())];
    let values = fields
        .iter()
        .map(|field| {
            let value = entry.payload.get(&field.name);
            let text = match field.kind {
                TaskFieldKind::FileList | TaskFieldKind::Workbooks => value
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default(),
                _ => value.and_then(Value::as_str).unwrap_or_default().to_owned(),
            };
            let input = if field.kind == TaskFieldKind::Workbooks {
                FieldInput::Workbooks(text.lines().map(str::to_owned).collect())
            } else if field.kind == TaskFieldKind::FileList {
                let state = cx.new(|cx| {
                    let mut state = TextareaState::new(window, cx).rows(4);
                    state.set_value(text, window, cx);
                    state
                });
                subscriptions.push(cx.observe(&state, |_, _, cx| cx.notify()));
                FieldInput::Files(state)
            } else {
                let state = cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(text, window, cx);
                    state
                });
                subscriptions.push(cx.observe(&state, |_, _, cx| cx.notify()));
                FieldInput::Text(state)
            };
            (field.name.clone(), input)
        })
        .collect();
    EntryRow {
        id: entry.id,
        title,
        values,
        _subscriptions: subscriptions,
    }
}

fn list_form(
    list: Option<TaskList>,
    fields: &[TaskField],
    window: &mut Window,
    cx: &mut Context<WorkshopPage>,
) -> ListForm {
    let (name, schema_id, entries, dependencies) = list
        .map(|list| (list.name, Some(list.schema_id), list.entries, list.dependencies))
        .unwrap_or_default();
    let name = cx.new(|cx| {
        let mut state = InputState::new(window, cx);
        state.set_value(name, window, cx);
        state
    });
    let subscription = cx.observe(&name, |_, _, cx| cx.notify());
    ListForm {
        name,
        schema_id,
        entries: entries
            .into_iter()
            .map(|entry| entry_row(entry, fields, window, cx))
            .collect(),
        dependencies,
        _subscription: subscription,
    }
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

    fn task_list_fields(&self, id: TaskSchemaId) -> Option<Vec<TaskField>> {
        self.data
            .data
            .as_ref()?
            .as_ref()
            .ok()?
            .todo_schemas
            .as_ref()
            .ok()?
            .iter()
            .find(|schema| schema.id == id)
            .map(|schema| schema.fields.clone())
    }

    fn new_task_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        self.tasks.selected_list = None;
        self.tasks.error = None;
        self.tasks.list_form = Some(list_form(None, &[], window, cx));
        cx.notify();
    }

    fn select_task_list(&mut self, list: TaskList, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        let fields = self.task_list_fields(list.schema_id).unwrap_or_default();
        self.tasks.selected_list = Some(list.id);
        self.tasks.list_form = Some(list_form(Some(list), &fields, window, cx));
        self.tasks.error = None;
        cx.notify();
    }

    /// Opens the list, unless it is already open with its edits, and puts the cursor in its name.
    fn rename_task_list(&mut self, list: TaskList, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.selected_list != Some(list.id) {
            self.select_task_list(list, window, cx);
        }
        if let Some(form) = &self.tasks.list_form {
            library::focus_name(&form.name, window, cx);
        }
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

    fn set_task_list_schema(&mut self, id: TaskSchemaId, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        let Some(fields) = self.task_list_fields(id) else {
            return;
        };
        let Some(form) = &mut self.tasks.list_form else {
            return;
        };
        if form.schema_id == Some(id) {
            return;
        }
        form.schema_id = Some(id);
        form.entries = form
            .entries
            .iter()
            .map(|row| {
                let entry = TaskListEntry {
                    id: row.id,
                    title: row.title.read(cx).value().to_string(),
                    payload: BTreeMap::new(),
                };
                entry_row(entry, &fields, window, cx)
            })
            .collect();
        cx.notify();
    }

    fn add_task_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        let Some(id) = self
            .tasks
            .list_form
            .as_ref()
            .and_then(|form| form.schema_id)
        else {
            return;
        };
        let Some(fields) = self.task_list_fields(id) else {
            return;
        };
        let entry = TaskListEntry {
            id: TaskEntryId(Uuid::new_v4()),
            title: String::new(),
            payload: BTreeMap::new(),
        };
        let row = entry_row(entry, &fields, window, cx);
        if let Some(form) = &mut self.tasks.list_form {
            form.entries.push(row);
        }
        cx.notify();
    }

    /// Adds or removes one global workbook on a list entry's Workbooks field.
    fn toggle_entry_workbook(&mut self, entry: TaskEntryId, field_index: usize, id: String, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        if let Some(row) = self
            .tasks
            .list_form
            .as_mut()
            .and_then(|form| form.entries.iter_mut().find(|row| row.id == entry))
            && let Some((_, FieldInput::Workbooks(ids))) = row.values.get_mut(field_index)
        {
            if let Some(position) = ids.iter().position(|other| *other == id) {
                ids.remove(position);
            } else {
                ids.push(id);
            }
        }
        cx.notify();
    }

    fn remove_task_entry(&mut self, id: TaskEntryId, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        if let Some(form) = &mut self.tasks.list_form {
            form.entries.retain(|entry| entry.id != id);
            form.dependencies
                .retain(|dep| dep.entry_id != id && dep.depends_on != id);
        }
        cx.notify();
    }

    fn toggle_task_entry_dependency(&mut self, entry: TaskEntryId, target: TaskEntryId, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        if let Some(form) = &mut self.tasks.list_form {
            toggle_dependency(&mut form.dependencies, entry, target);
        }
        cx.notify();
    }

    /// Removes a task list or schema. A schema a list still uses is refused, and the footer says why.
    fn remove_task_item(&mut self, removed: RemovedTask, cx: &mut Context<Self>) {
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

    fn cancel_task_list(&mut self, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        self.tasks.selected_list = None;
        self.tasks.list_form = None;
        self.tasks.error = None;
        cx.notify();
    }

    fn save_task_list_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        let Some(form) = &self.tasks.list_form else {
            return;
        };
        let Some(schema_id) = form.schema_id else {
            self.tasks.error = Some(labels::TASK_LIST_SAVE_FAILED);
            cx.notify();
            return;
        };
        let Some(fields) = self.task_list_fields(schema_id) else {
            self.tasks.error = Some(labels::TASK_LIST_SAVE_FAILED);
            cx.notify();
            return;
        };
        let entries = form
            .entries
            .iter()
            .map(|row| {
                let values = row
                    .values
                    .iter()
                    .map(|(name, input)| {
                        (
                            name.clone(),
                            match input {
                                FieldInput::Text(state) => state.read(cx).value().to_string(),
                                FieldInput::Files(state) => state.read(cx).value().to_string(),
                                FieldInput::Workbooks(ids) => ids.join("\n"),
                            },
                        )
                    })
                    .collect::<Vec<_>>();
                TaskListEntry {
                    id: row.id,
                    title: row.title.read(cx).value().to_string(),
                    payload: entry_payload(&fields, &values),
                }
            })
            .collect();
        let input = SaveTaskListInput {
            id: self.tasks.selected_list,
            name: form.name.read(cx).value().to_string(),
            schema_id,
            entries,
            dependencies: form.dependencies.clone(),
        };
        let handle = window.window_handle();
        self.tasks.saving = true;
        self.tasks.error = None;
        let spawned = self.save_task_list(input, cx);
        cx.spawn(async move |weak, cx| {
            let result = spawned.await;
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.tasks.saving = false;
                    match result {
                        Ok(list) => {
                            page.tasks.selected_list = Some(list.id);
                            page.tasks.list_form = Some(list_form(Some(list), &fields, window, cx));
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

    fn new_task_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        self.tasks.selected_schema = None;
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
        self.tasks.schema_form = Some(schema_form(Some(schema), window, cx));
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
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.tasks.saving = false;
                    match result {
                        Ok(schema) => {
                            page.tasks.selected_schema = Some(schema.id);
                            page.tasks.schema_form = Some(schema_form(Some(schema), window, cx));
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

/// The task sidebar's creation action.
fn task_picker(segment: TaskSegment, cx: &mut Context<WorkshopPage>) -> library::LibrarySwitch {
    let target = cx.weak_entity();
    library::LibrarySwitch {
        id: "workshop-task-kind",
        segments: vec![labels::TASK_LISTS_SEGMENT, labels::TASK_SCHEMAS_SEGMENT],
        current: usize::from(segment == TaskSegment::Schemas),
        on_select: Rc::new(move |index, _, cx| {
            let Some(&next) = [TaskSegment::Lists, TaskSegment::Schemas].get(index) else {
                return;
            };
            if next != segment {
                let _ = target.update(cx, |page, cx| page.select(WorkshopDestination::Tasks(next), cx));
            }
        }),
    }
}

fn new_task_asset(segment: TaskSegment, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Button {
    let button = match segment {
        TaskSegment::Lists => library::new_button("task-list-new", labels::TASK_NEW_LIST)
            .on_click(cx.listener(|page, _, window, cx| page.new_task_list(window, cx))),
        TaskSegment::Schemas => library::new_button("task-schema-new", labels::TASK_NEW_SCHEMA)
            .on_click(cx.listener(|page, _, window, cx| page.new_task_schema(window, cx))),
    };
    button.disabled(page.tasks.saving)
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

fn render_lists(page: &WorkshopPage, data: &WorkshopData, cx: &mut Context<WorkshopPage>) -> Div {
    let Some(search) = page.library_search() else {
        return div();
    };
    let query = search.read(cx).value().trim().to_lowercase();
    let state = &page.tasks;
    let mut rail = div().flex().flex_col();
    let mut cards = page.library_cards();
    cards.drafting(state.list_form.is_some() && state.selected_list.is_none());
    match &data.todo_lists {
        Ok(lists) => {
            if lists.is_empty() {
                rail = rail.child(library::list_note(labels::TASK_NO_LISTS, cx));
            }
            let mut matches = 0;
            for list in lists {
                let list = list.clone();
                let schema = data
                    .todo_schemas
                    .as_ref()
                    .ok()
                    .and_then(|schemas| schemas.iter().find(|schema| schema.id == list.schema_id))
                    .map(|schema| schema.name.as_str());
                let meta = labels::task_list_meta(list.entries.len(), schema);
                let key = list.id.0.to_string();
                if !list.name.to_lowercase().contains(&query) && !meta.to_lowercase().contains(&query) {
                    cards.hidden(key);
                    continue;
                }
                matches += 1;
                let chosen = state.selected_list == Some(list.id);
                let (renamed, page) = (list.clone(), cx.weak_entity());
                let (removed, list_id) = (page.clone(), list.id);
                let menu = library::CardMenu::new(
                    library::ItemAction::offered(move |window, cx| {
                        let _ = page.update(cx, |page, cx| page.rename_task_list(renamed.clone(), window, cx));
                    }),
                    library::ItemAction::offered(move |_, cx| {
                        let _ = removed.update(cx, |page, cx| page.remove_task_item(RemovedTask::List(list_id), cx));
                    }),
                );
                cards.push(
                    key.clone(),
                    list.name.clone(),
                    library::workshop_card(
                        gpui::ElementId::Name(key.into()),
                        list.name.clone(),
                        schema.unwrap_or(labels::CARD_LOCAL),
                        chosen,
                        library::pill(
                            labels::task_list_meta(list.entries.len(), None),
                            library::PillTone::Green,
                            cx,
                        ),
                        (
                            library::CardIcon::Glyph(gpui_kit::component::IconName::Check),
                            Some(list.updated_at),
                        ),
                        cx,
                    ),
                    cx.listener(move |page, _, window, cx| page.select_task_list(list.clone(), window, cx)),
                    menu,
                );
            }
            if matches == 0 && !lists.is_empty() {
                rail = rail.child(library::list_note(labels::LIBRARY_NO_MATCHES, cx));
            }
        }
        Err(error) => rail = rail.child(library::list_note(*error, cx)),
    }
    let actions = state
        .selected_list
        .and_then(|id| cards.actions(&id.0.to_string()));
    let rail = cards.render(rail, cx);
    let editor = match &state.list_form {
        Some(form) => render_list_editor(page, data, form, actions, cx),
        None => library::empty_detail(state.error.unwrap_or(labels::TASK_SELECT_LIST), cx),
    };
    library::frame(
        library::sidebar_with(
            "task-lists-rail",
            labels::TASKS,
            new_task_asset(TaskSegment::Lists, page, cx),
            Input::new(search),
            Some(&task_picker(TaskSegment::Lists, cx)),
            rail,
            cx,
        ),
        editor,
        cx,
    )
}

/// A list entry's Workbooks field: one toggle per global workbook.
fn entry_workbooks(
    data: &WorkshopData,
    entry: TaskEntryId,
    field_index: usize,
    ids: &[String],
    saving: bool,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    let mut choices = div().flex().flex_wrap().gap_1();
    let globals = data.global_workbooks.as_deref().unwrap_or_default();
    for (index, workbook) in globals.iter().enumerate() {
        let id = workbook.id.to_string();
        let held = ids.contains(&id);
        choices = choices.child(
            Button::new(("task-entry-workbook", field_index * 1_000 + index))
                .label(workbook.name.clone())
                .outline()
                .small()
                .selected(held)
                .disabled(saving)
                .on_click(
                    cx.listener(move |page, _, _, cx| page.toggle_entry_workbook(entry, field_index, id.clone(), cx)),
                ),
        );
    }
    if globals.is_empty() {
        choices = choices.child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(labels::WORKBOOK_PHASE_GLOBALS_EMPTY),
        );
    }
    choices
}

fn render_list_editor(
    page: &WorkshopPage,
    data: &WorkshopData,
    form: &ListForm,
    actions: Option<library::ItemActions>,
    cx: &mut Context<WorkshopPage>,
) -> library::Detail {
    let saving = page.tasks.saving;
    // The list's schema is a setting of the list itself, so it is a header control.
    let target = cx.weak_entity();
    let (current, choices) = match &data.todo_schemas {
        Ok(schemas) => (
            schemas
                .iter()
                .find(|schema| form.schema_id == Some(schema.id))
                .map_or_else(|| labels::TASK_SCHEMA.to_owned(), |schema| schema.name.clone()),
            schemas
                .iter()
                .filter(|schema| form.schema_id != Some(schema.id))
                .map(|schema| {
                    let (id, target) = (schema.id, target.clone());
                    let run: library::MenuRun = std::rc::Rc::new(move |window, cx| {
                        let _ = target.update(cx, |page, cx| page.set_task_list_schema(id, window, cx));
                    });
                    (gpui::SharedString::from(schema.name.clone()), run)
                })
                .collect(),
        ),
        Err(error) => ((*error).to_owned(), Vec::new()),
    };
    let schema_picker = library::header_picker("task-list-schema", current, choices, saving);
    let mut entries = div().flex().flex_col().gap(px(28.0));
    if form.entries.is_empty() {
        entries = entries.child(library::muted(labels::TASK_NO_ENTRIES, cx));
    }
    for row in &form.entries {
        entries = entries.child(render_list_entry(data, form, row, saving, cx));
    }
    let add_entry = div().child(
        Button::new("task-entry-add")
            .label(labels::TASK_ADD_ENTRY)
            .outline()
            .small()
            .disabled(saving || form.schema_id.is_none())
            .on_click(cx.listener(|page, _, window, cx| page.add_task_entry(window, cx))),
    );
    let cancel = library::cancel_button("task-list-cancel")
        .label(labels::STAGES_CANCEL)
        .disabled(saving)
        .on_click(cx.listener(|page, _, _, cx| page.cancel_task_list(cx)));
    let save = library::save_button("task-list-save")
        .label(labels::STAGES_SAVE)
        .disabled(saving)
        .on_click(cx.listener(|page, _, window, cx| page.save_task_list_form(window, cx)));
    let saved = page.tasks.selected_list.and_then(|id| {
        data.todo_lists
            .as_ref()
            .ok()?
            .iter()
            .find(|list| list.id == id)
            .cloned()
    });
    let icon = library::CardIcon::Glyph(gpui_kit::component::IconName::Check);
    let header =
        match (saved, actions) {
            (Some(list), Some(actions)) => {
                let schema = data
                    .todo_schemas
                    .as_ref()
                    .ok()
                    .and_then(|schemas| schemas.iter().find(|schema| schema.id == list.schema_id))
                    .map(|schema| schema.name.clone());
                library::DetailHeader::new(
                    icon,
                    list.name.clone(),
                    schema.unwrap_or_else(|| labels::CARD_LOCAL.to_owned()),
                )
                .pill(library::pill(
                    labels::task_list_meta(list.entries.len(), None),
                    library::PillTone::Green,
                    cx,
                ))
                .actions(actions)
            }
            _ => library::DetailHeader::new(icon, labels::TASK_NEW_LIST, labels::LIBRARY_NOT_SAVED)
                .pill(library::pill(labels::LIBRARY_DRAFT, library::PillTone::Yellow, cx)),
        }
        .name(&form.name)
        .control(schema_picker);
    let fields = library::section(labels::TASK_ENTRIES, Some(add_entry), entries, cx);
    library::detail(
        "task-list-fields",
        header,
        library::panel().child(fields),
        task_footer(library::DetailFooter::new(cancel, save), page.tasks.error, cx),
        cx,
    )
}

fn render_list_entry(
    data: &WorkshopData,
    form: &ListForm,
    row: &EntryRow,
    saving: bool,
    cx: &mut Context<WorkshopPage>,
) -> impl gpui::IntoElement + use<> {
    let id = row.id;
    let mut fields = div().flex().flex_col().gap_3().child(library::field(
        labels::TASK_TITLE,
        Input::new(&row.title).disabled(saving).w_full(),
        cx,
    ));
    for (field_index, (name, input)) in row.values.iter().enumerate() {
        let label = crate::labels::tasks::field_label(name);
        fields = fields.child(match input {
            FieldInput::Text(state) => library::field(label, Input::new(state).disabled(saving).w_full(), cx),
            FieldInput::Files(state) => library::field(label, Textarea::new(state).disabled(saving).w_full(), cx),
            FieldInput::Workbooks(ids) => {
                library::field(label, entry_workbooks(data, id, field_index, ids, saving, cx), cx)
            }
        });
    }
    let mut depends = div().flex().flex_wrap().gap_1();
    for (index, target) in form
        .entries
        .iter()
        .enumerate()
        .filter(|(_, target)| target.id != id)
    {
        let target_id = target.id;
        let selected = form
            .dependencies
            .iter()
            .any(|dep| dep.entry_id == id && dep.depends_on == target_id);
        depends = depends.child(
            Button::new(("task-entry-dependency", index))
                .label(target.title.read(cx).value().to_string())
                .outline()
                .small()
                .selected(selected)
                .disabled(saving)
                .on_click(cx.listener(move |page, _, _, cx| page.toggle_task_entry_dependency(id, target_id, cx))),
        );
    }
    let remove = Button::new("task-entry-remove")
        .label(labels::TASK_REMOVE_ENTRY)
        .outline()
        .small()
        .disabled(saving)
        .on_click(cx.listener(move |page, _, _, cx| page.remove_task_entry(id, cx)));
    let title = row.title.read(cx).value().to_string();
    let title = if title.trim().is_empty() {
        labels::TASK_TITLE.to_owned()
    } else {
        title
    };
    div()
        .id(gpui::SharedString::from(id.0.to_string()))
        .child(library::section(
            title,
            Some(remove),
            fields.child(library::field(labels::TASK_DEPENDS_ON, depends, cx)),
            cx,
        ))
}

/// The Tasks views' footer, carrying the room's last error on its left.
fn task_footer(footer: library::DetailFooter, error: Option<&'static str>, _cx: &App) -> library::DetailFooter {
    match error {
        Some(error) => footer.error(error),
        None => footer,
    }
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
        let required = gpui_kit::component::switch::Switch::new(("task-field-required", index))
            .label(labels::TASK_REQUIRED)
            .checked(row.required)
            .disabled(saving)
            .on_change(cx.listener(move |page, _: &bool, _, cx| page.toggle_task_field_required(index, cx)));
        let remove = library::remove_button(("task-field-remove", index))
            .disabled(saving)
            .on_click(cx.listener(move |page, _, _, cx| page.remove_task_field(index, cx)));
        fields = fields.child(library::field_row(
            Input::new(&row.name).disabled(saving).w_full(),
            kind,
            required,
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
    let footer = task_footer(library::DetailFooter::new(cancel, save), page.tasks.error, cx);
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
        .filter(|project| project.machine_kind == ProjectMachineKind::UserRepository)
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
    use super::{Mode, entry_payload, mode_of, schema_fields, setup_for_mode, toggle_dependency};
    use hades::tasks::{StageTaskSetup, TaskEntryId, TaskField, TaskFieldKind, TaskListId, TaskSchemaId};
    use serde_json::json;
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

    #[test]
    fn payload_converts_fields_and_omits_empty_values() {
        let fields = [
            TaskField {
                name: "text".into(),
                kind: TaskFieldKind::Text,
                required: false,
            },
            TaskField {
                name: "agent".into(),
                kind: TaskFieldKind::Agent,
                required: false,
            },
            TaskField {
                name: "files".into(),
                kind: TaskFieldKind::FileList,
                required: false,
            },
            TaskField {
                name: "empty".into(),
                kind: TaskFieldKind::Text,
                required: false,
            },
        ];
        let values = [
            ("text".into(), "hello".into()),
            ("agent".into(), "worker".into()),
            ("files".into(), " a \n\n b  ".into()),
            ("empty".into(), "  ".into()),
        ];
        let payload = entry_payload(&fields, &values);
        assert_eq!(payload.get("text"), Some(&json!("hello")));
        assert_eq!(payload.get("agent"), Some(&json!("worker")));
        assert_eq!(payload.get("files"), Some(&json!(["a", "b"])));
        assert!(!payload.contains_key("empty"));
    }

    #[test]
    fn dependencies_toggle_without_self_links() {
        let a = TaskEntryId(Uuid::new_v4());
        let b = TaskEntryId(Uuid::new_v4());
        let mut deps = Vec::new();
        toggle_dependency(&mut deps, a, a);
        assert!(deps.is_empty());
        toggle_dependency(&mut deps, a, b);
        assert_eq!(deps.len(), 1);
        toggle_dependency(&mut deps, a, b);
        assert!(deps.is_empty());
    }
}
