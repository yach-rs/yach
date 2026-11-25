use gpui::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Input, InputState, Textarea, TextareaState},
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

use super::stages_room::{choice_group, setting_body};
use super::{TaskSegment, WorkshopDestination, WorkshopPage, data::WorkshopData};
use hades::project::Project;
use hades::ticket::ProjectId;
use hades::tasks::{
    SaveTaskListInput, SaveTaskSchemaInput, StageTaskSetup, TaskEntryDependency, TaskEntryId, TaskField, TaskFieldKind,
    TaskList, TaskListEntry, TaskListId, TaskSchema, TaskSchemaId,
};
use {crate::components::Button, crate::labels::workshop as labels};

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
    selected_entry: Option<TaskEntryId>,
    _subscription: Subscription,
}

enum FieldInput {
    Text(Entity<InputState>),
    Files(Entity<TextareaState>),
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
                TaskFieldKind::FileList => Value::Array(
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
                TaskFieldKind::FileList => value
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
            let input = if field.kind == TaskFieldKind::FileList {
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
    let selected_entry = entries.first().map(|entry| entry.id);
    ListForm {
        name,
        schema_id,
        entries: entries
            .into_iter()
            .map(|entry| entry_row(entry, fields, window, cx))
            .collect(),
        dependencies,
        selected_entry,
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
            form.selected_entry = Some(row.id);
            form.entries.push(row);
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
            if form.selected_entry == Some(id) {
                form.selected_entry = form.entries.first().map(|entry| entry.id);
            }
        }
        cx.notify();
    }

    fn select_task_entry(&mut self, id: TaskEntryId, cx: &mut Context<Self>) {
        if self.tasks.saving {
            return;
        }
        if let Some(form) = &mut self.tasks.list_form {
            form.selected_entry = Some(id);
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

pub(super) fn render_tasks_room(segment: TaskSegment, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    let mut tabs = div().flex().gap_2();
    for (id, label, target) in [
        ("tasks-lists", labels::TASK_LISTS, TaskSegment::Lists),
        ("tasks-schemas", labels::TASK_SCHEMAS, TaskSegment::Schemas),
    ] {
        tabs = tabs.child(
            Button::new(id)
                .label(label)
                .outline()
                .selected(segment == target)
                .on_click(cx.listener(move |page, _, _, cx| page.select(WorkshopDestination::Tasks(target), cx))),
        );
    }
    let mut body = div().flex().flex_col().gap_2();
    match &page.data.data {
        None => body = body.child(labels::FLOOR_LOADING),
        Some(Err(())) => body = body.child(labels::TASK_LOAD_FAILED),
        Some(Ok(data)) => match segment {
            TaskSegment::Lists => body = body.child(render_lists(page, data, cx)),
            TaskSegment::Schemas => body = body.child(render_schemas(page, data, cx)),
        },
    }
    div()
        .flex_1()
        .flex()
        .flex_col()
        .gap_3()
        .child(tabs)
        .child(body)
}

fn render_lists(page: &WorkshopPage, data: &WorkshopData, cx: &mut Context<WorkshopPage>) -> Div {
    let state = &page.tasks;
    let mut rail = div()
        .w(rems(15.0))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_r_1()
        .border_color(cx.theme().border);
    match &data.todo_lists {
        Ok(lists) => {
            if lists.is_empty() {
                rail = rail.child(labels::TASK_NO_LISTS);
            }
            for (index, list) in lists.iter().enumerate() {
                let list = list.clone();
                let mut row = div()
                    .id(("task-list", index))
                    .p_2()
                    .child(list.name.clone());
                if state.selected_list == Some(list.id) {
                    row = row.bg(cx.theme().list_active);
                }
                rail =
                    rail.child(row.on_click(
                        cx.listener(move |page, _, window, cx| page.select_task_list(list.clone(), window, cx)),
                    ));
            }
        }
        Err(error) => rail = rail.child(*error),
    }
    rail = rail.child(
        Button::new("task-list-new")
            .label(labels::TASK_NEW_LIST)
            .outline()
            .disabled(state.saving)
            .on_click(cx.listener(|page, _, window, cx| page.new_task_list(window, cx))),
    );
    let mut editor = div().flex_1().min_w_0().flex().flex_col().p_3().gap_2();
    if let Some(error) = state.error {
        editor = editor.child(error);
    }
    if let Some(form) = &state.list_form {
        editor = editor.child(render_list_editor(page, data, form, cx));
    }
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .border_1()
        .border_color(cx.theme().border)
        .child(rail)
        .child(editor)
}

fn render_list_editor(
    page: &WorkshopPage,
    data: &WorkshopData,
    form: &ListForm,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    let saving = page.tasks.saving;
    let mut schemas = div().flex().gap_2();
    match &data.todo_schemas {
        Ok(choices) => {
            for (index, schema) in choices.iter().enumerate() {
                let id = schema.id;
                schemas = schemas.child(
                    Button::new(("task-list-schema", index))
                        .label(schema.name.clone())
                        .outline()
                        .selected(form.schema_id == Some(id))
                        .disabled(saving)
                        .on_click(cx.listener(move |page, _, window, cx| page.set_task_list_schema(id, window, cx))),
                );
            }
        }
        Err(error) => schemas = schemas.child(*error),
    }
    let mut entries = div()
        .w(rems(18.0))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(labels::TASK_ENTRIES);
    for (index, row) in form.entries.iter().enumerate() {
        let id = row.id;
        let mut item = div()
            .id(("task-entry", index))
            .p_2()
            .child(row.title.read(cx).value().to_string());
        if form.selected_entry == Some(id) {
            item = item.bg(cx.theme().list_active);
        }
        entries = entries.child(item.on_click(cx.listener(move |page, _, _, cx| page.select_task_entry(id, cx))));
    }
    entries = entries.child(
        Button::new("task-entry-add")
            .label(labels::TASK_ADD_ENTRY)
            .outline()
            .disabled(saving || form.schema_id.is_none())
            .on_click(cx.listener(|page, _, window, cx| page.add_task_entry(window, cx))),
    );
    let mut detail = div().flex_1().min_w_0().flex().flex_col().gap_2();
    if let Some(row) = form
        .entries
        .iter()
        .find(|row| Some(row.id) == form.selected_entry)
    {
        let id = row.id;
        detail = detail
            .child(labels::TASK_TITLE)
            .child(Input::new(&row.title).disabled(saving).w_full());
        for (name, input) in &row.values {
            detail = detail.child(name.clone());
            detail = match input {
                FieldInput::Text(state) => detail.child(Input::new(state).disabled(saving).w_full()),
                FieldInput::Files(state) => detail.child(Textarea::new(state).disabled(saving).w_full()),
            };
        }
        detail = detail.child(labels::TASK_DEPENDS_ON);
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
            detail = detail.child(
                Button::new(("task-entry-dependency", index))
                    .label(target.title.read(cx).value().to_string())
                    .outline()
                    .selected(selected)
                    .disabled(saving)
                    .on_click(cx.listener(move |page, _, _, cx| page.toggle_task_entry_dependency(id, target_id, cx))),
            );
        }
        detail = detail.child(
            Button::new("task-entry-remove")
                .label(labels::TASK_REMOVE_ENTRY)
                .outline()
                .disabled(saving)
                .on_click(cx.listener(move |page, _, _, cx| page.remove_task_entry(id, cx))),
        );
    }
    let cancel = Button::new("task-list-cancel")
        .label(labels::STAGES_CANCEL)
        .outline()
        .disabled(saving)
        .on_click(cx.listener(|page, _, _, cx| page.cancel_task_list(cx)));
    let save = Button::new("task-list-save")
        .label(labels::STAGES_SAVE)
        .primary()
        .disabled(saving)
        .on_click(cx.listener(|page, _, window, cx| page.save_task_list_form(window, cx)));
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2()
        .child(labels::TEAM_NAME)
        .child(Input::new(&form.name).disabled(saving).w_full())
        .child(labels::TASK_SCHEMA)
        .child(schemas)
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap_3()
                .child(entries)
                .child(detail),
        )
        .child(div().flex().justify_end().gap_2().child(cancel).child(save))
}

fn render_schemas(page: &WorkshopPage, data: &WorkshopData, cx: &mut Context<WorkshopPage>) -> Div {
    let state = &page.tasks;
    let mut rail = div()
        .w(rems(15.0))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_r_1()
        .border_color(cx.theme().border);
    match &data.todo_schemas {
        Ok(schemas) => {
            if schemas.is_empty() {
                rail = rail.child(labels::TASK_NO_SCHEMAS);
            }
            for (index, schema) in schemas.iter().enumerate() {
                let id = schema.id;
                let mut row = div()
                    .id(("task-schema", index))
                    .p_2()
                    .child(schema.name.clone());
                if state.selected_schema == Some(id) {
                    row = row.bg(cx.theme().list_active);
                }
                rail = rail.child(
                    row.on_click(cx.listener(move |page, _, window, cx| page.select_task_schema(id, window, cx))),
                );
            }
        }
        Err(error) => rail = rail.child(*error),
    }
    rail = rail.child(
        Button::new("task-schema-new")
            .label(labels::TASK_NEW_SCHEMA)
            .outline()
            .disabled(state.saving)
            .on_click(cx.listener(|page, _, window, cx| page.new_task_schema(window, cx))),
    );
    let mut editor = div().flex_1().min_w_0().flex().flex_col().p_3().gap_2();
    if let Some(error) = state.error {
        editor = editor.child(error);
    }
    if let Some(form) = &state.schema_form {
        editor = editor.child(render_schema_editor(page, data, form, cx));
    }
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .border_1()
        .border_color(cx.theme().border)
        .child(rail)
        .child(editor)
}

fn render_schema_editor(
    page: &WorkshopPage,
    data: &WorkshopData,
    form: &SchemaForm,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    let saving = page.tasks.saving;
    let mut fields = div().flex_1().min_w_0().flex().flex_col().gap_2();
    fields = fields.child(
        div()
            .flex()
            .gap_3()
            .child(div().flex_1().child(labels::TASK_FIELD))
            .child(div().flex_1().child(labels::TASK_TYPE))
            .child(labels::TASK_REQUIRED),
    );
    for (index, row) in form.fields.iter().enumerate() {
        let mut types = div().flex().gap_1();
        for (choice, kind, label) in [
            (0, TaskFieldKind::Text, labels::TASK_TYPE_TEXT),
            (1, TaskFieldKind::Agent, labels::TASK_TYPE_AGENT),
            (2, TaskFieldKind::FileList, labels::TASK_TYPE_FILE_LIST),
        ] {
            types = types.child(
                Button::new(("task-field-kind", index * 3 + choice))
                    .label(label)
                    .outline()
                    .small()
                    .selected(row.kind == kind)
                    .disabled(saving)
                    .on_click(cx.listener(move |page, _, _, cx| page.set_task_field_kind(index, kind, cx))),
            );
        }
        let required = Button::new(("task-field-required", index))
            .label(labels::TASK_REQUIRED)
            .outline()
            .small()
            .selected(row.required)
            .disabled(saving)
            .on_click(cx.listener(move |page, _, _, cx| page.toggle_task_field_required(index, cx)));
        let remove = Button::new(("task-field-remove", index))
            .label(labels::TASK_REMOVE_FIELD)
            .outline()
            .small()
            .disabled(saving)
            .on_click(cx.listener(move |page, _, _, cx| page.remove_task_field(index, cx)));
        fields = fields.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&row.name).disabled(saving).w_full()),
                )
                .child(types)
                .child(required)
                .child(remove),
        );
    }
    fields = fields.child(
        Button::new("task-field-add")
            .label(labels::TASK_ADD_FIELD)
            .outline()
            .disabled(saving)
            .on_click(cx.listener(|page, _, window, cx| page.add_task_field(window, cx))),
    );
    let projects = render_schema_projects(page, data, form, cx);
    let cancel = Button::new("task-schema-cancel")
        .label(labels::STAGES_CANCEL)
        .outline()
        .disabled(saving)
        .on_click(cx.listener(|page, _, _, cx| page.cancel_task_schema(cx)));
    let save = Button::new("task-schema-save")
        .label(labels::STAGES_SAVE)
        .primary()
        .disabled(saving)
        .on_click(cx.listener(|page, _, window, cx| page.save_task_schema_form(window, cx)));
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2()
        .child(labels::TEAM_NAME)
        .child(Input::new(&form.name).disabled(saving).w_full())
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap_3()
                .child(fields)
                .child(projects),
        )
        .child(div().flex().justify_end().gap_2().child(cancel).child(save))
}

fn render_schema_projects(
    page: &WorkshopPage,
    data: &WorkshopData,
    form: &SchemaForm,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    let mut projects = div()
        .w(rems(18.0))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_l_1()
        .border_color(cx.theme().border)
        .child(labels::TASK_ATTACH_TO_PROJECTS);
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
    for (index, project) in data.projects.iter().enumerate() {
        let id = ProjectId(project.id.clone());
        let selected = form.attachments.contains(&id);
        let button = Button::new(("task-schema-project", index))
            .label(project.name.clone())
            .outline()
            .selected(selected)
            .disabled(page.tasks.saving)
            .on_click(cx.listener(move |page, _, _, cx| page.toggle_task_attachment(id.clone(), cx)));
        projects = projects.child(button);
        if selected && !used_by.is_empty() {
            projects = projects.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::task_schema_used_by(&used_by)),
            );
        }
    }
    projects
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
