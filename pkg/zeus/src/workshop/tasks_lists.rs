use super::tasks_room::RemovedTask;
use super::{TaskSegment, WorkshopDestination, WorkshopPage, data::WorkshopData};
use crate::components::{Button, library};
use crate::labels::workshop as labels;
use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, ParentElement as _, Styled as _, Subscription,
    Window, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    input::{Input, InputState, Textarea, TextareaState},
};
use hades::tasks::{
    SaveTaskListInput, TaskEntryDependency, TaskEntryId, TaskField, TaskFieldKind, TaskList, TaskListEntry,
    TaskSchemaId,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::rc::Rc;
use uuid::Uuid;

pub(super) struct ListForm {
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

    pub(super) fn new_task_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
}

pub(super) fn render_lists(page: &WorkshopPage, data: &WorkshopData, cx: &mut Context<WorkshopPage>) -> Div {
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

/// The task sidebar's creation action.
pub(super) fn task_picker(segment: TaskSegment, cx: &mut Context<WorkshopPage>) -> library::LibrarySwitch {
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

pub(super) fn new_task_asset(segment: TaskSegment, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Button {
    let button = match segment {
        TaskSegment::Lists => library::new_button("task-list-new", labels::TASK_NEW_LIST)
            .on_click(cx.listener(|page, _, window, cx| page.new_task_list(window, cx))),
        TaskSegment::Schemas => library::new_button("task-schema-new", labels::TASK_NEW_SCHEMA)
            .on_click(cx.listener(|page, _, window, cx| page.new_task_schema(window, cx))),
    };
    button.disabled(page.tasks.saving)
}

/// The Tasks views' footer, carrying the room's last error on its left.
pub(super) fn task_footer(
    footer: library::DetailFooter,
    error: Option<&'static str>,
    _cx: &App,
) -> library::DetailFooter {
    match error {
        Some(error) => footer.error(error),
        None => footer,
    }
}

#[cfg(test)]
mod tests {
    use super::{entry_payload, toggle_dependency};
    use hades::tasks::{TaskEntryId, TaskField, TaskFieldKind};
    use serde_json::json;
    use uuid::Uuid;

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
