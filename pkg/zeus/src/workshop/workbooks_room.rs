//! Phases → Workbooks: workbook schemas (the entries a ticket workbook holds) and global workbooks (the docs and
//! exemplars for how agents work anywhere), shaped like Phases → Tasks.

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement as _, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _};
use hades::documents::{
    GetWorkbookSchemaInput, ListWorkbookSchemaTemplatesInput, ListWorkbookSchemasInput, SaveWorkbookSchemaInput,
    StageWorkbook, WorkbookEntry, WorkbookSchema, WorkbookSchemaId, WorkbookSchemaTemplate,
    dispatch_get_workbook_schema, dispatch_list_workbook_schema_templates, dispatch_list_workbook_schemas,
    dispatch_save_workbook_schema,
};
use hades::project::Workbook;
use uuid::Uuid;

use super::WorkbookSegment;
use super::WorkshopPage;
use super::context::{chips, empty_row, note, panel, row};
use super::stages_room::{choice_group, setting_body};
use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::components::layout::loading_line;
use crate::components::workbook_editor::WorkbookEditor;
use crate::components::{Button, Input, InputState, library};
use crate::labels::workshop as labels;

struct EntryForm {
    kind: Entity<InputState>,
    description: Entity<InputState>,
    enabled: bool,
    repeats: bool,
    _subscriptions: [Subscription; 2],
}

struct Form {
    id: Option<WorkbookSchemaId>,
    name: Entity<InputState>,
    entries: Vec<EntryForm>,
    _subscription: Subscription,
}

pub(super) struct WorkbooksRoom {
    domains: Option<DomainServices>,
    schemas: Option<Vec<WorkbookSchema>>,
    templates: Vec<WorkbookSchemaTemplate>,
    form: Option<Form>,
    loaded: Option<(WorkbookSchema, Vec<WorkbookEntry>)>,
    error: Option<String>,
    segment: WorkbookSegment,
    globals: Option<Entity<WorkbookEditor>>,
    _globals: Option<Subscription>,
}

impl WorkbooksRoom {
    pub(super) fn new(domains: Option<DomainServices>, cx: &mut Context<Self>) -> Self {
        let globals = domains
            .clone()
            .map(|domains| cx.new(|_| WorkbookEditor::new(None, domains).without_header()));
        let observed = globals
            .as_ref()
            .map(|globals| cx.observe(globals, |_, _, cx| cx.notify()));
        Self {
            domains,
            schemas: None,
            templates: Vec::new(),
            form: None,
            loaded: None,
            error: None,
            segment: WorkbookSegment::Global,
            globals,
            _globals: observed,
        }
    }

    /// Shows one workbook lens and reloads what it lists.
    pub(super) fn show(&mut self, segment: WorkbookSegment, cx: &mut Context<Self>) {
        if self.segment != segment {
            self.segment = segment;
            self.form = None;
        }
        self.refresh(cx);
        cx.notify();
    }

    /// The built-in starting points for a workbook schema.
    pub(super) fn templates(&self) -> &[WorkbookSchemaTemplate] {
        &self.templates
    }

    /// Opens an empty global workbook.
    pub(super) fn new_global(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(globals) = &self.globals {
            globals.update(cx, |editor, cx| editor.start_new(window, cx));
        }
    }

    /// Opens an empty workbook schema.
    pub(super) fn new_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(None, String::new(), Vec::new(), window, cx);
    }

    /// Opens a new workbook schema from a built-in template.
    pub(super) fn start_from_template(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(template) = self
            .templates
            .iter()
            .find(|template| template.name == name)
            .cloned()
        {
            self.edit(None, template.name, template.entries, window, cx);
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(globals) = &self.globals {
            globals.update(cx, |editor, cx| editor.refresh(cx));
        }
        let Some(domains) = self.domains.clone() else {
            self.error = Some(labels::WORKBOOK_EDITOR_UNAVAILABLE.to_owned());
            return;
        };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            let (schemas, templates) = tokio::join!(
                dispatch_list_workbook_schemas(&requests, ListWorkbookSchemasInput {}),
                dispatch_list_workbook_schema_templates(&requests, ListWorkbookSchemaTemplatesInput {}),
            );
            match (schemas, templates) {
                (Ok(s), Ok(t)) => Some((s.schemas, t.templates)),
                _ => None,
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Some((schemas, templates))) => {
                        view.schemas = Some(schemas);
                        view.templates = templates;
                    }
                    _ => view.error = Some(labels::FLOOR_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn entry_form(entry: WorkbookEntry, window: &mut Window, cx: &mut Context<Self>) -> EntryForm {
        let kind = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(labels::WORKBOOK_KIND);
            state.set_value(entry.kind, window, cx);
            state
        });
        let description = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(labels::WORKBOOK_DESCRIPTION);
            state.set_value(entry.description, window, cx);
            state
        });
        let subscriptions = [
            cx.observe(&kind, |_, _, cx| cx.notify()),
            cx.observe(&description, |_, _, cx| cx.notify()),
        ];
        EntryForm {
            kind,
            description,
            enabled: entry.enabled,
            repeats: entry.repeats,
            _subscriptions: subscriptions,
        }
    }

    fn edit(
        &mut self,
        id: Option<WorkbookSchemaId>,
        name: String,
        entries: Vec<WorkbookEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(name, window, cx);
            state
        });
        let subscription = cx.observe(&name, |_, _, cx| cx.notify());
        self.form = Some(Form {
            id,
            name,
            entries: entries
                .into_iter()
                .map(|entry| Self::entry_form(entry, window, cx))
                .collect(),
            _subscription: subscription,
        });
        cx.notify();
    }

    fn load(&mut self, id: WorkbookSchemaId, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else { return };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_get_workbook_schema(&requests, GetWorkbookSchemaInput { schema_id: id }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(output)) => {
                        view.loaded = output
                            .revisions
                            .into_iter()
                            .find(|revision| revision.revision == output.schema.current_revision)
                            .map(|revision| (output.schema, revision.entries));
                    }
                    _ => view.error = Some(labels::FLOOR_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(domains), Some(form)) = (self.domains.clone(), self.form.as_ref()) else {
            return;
        };
        let input = SaveWorkbookSchemaInput {
            id: form.id,
            name: form.name.read(cx).value().to_string(),
            entries: form
                .entries
                .iter()
                .map(|entry| WorkbookEntry {
                    kind: entry.kind.read(cx).value().to_string(),
                    description: entry.description.read(cx).value().to_string(),
                    enabled: entry.enabled,
                    repeats: entry.repeats,
                })
                .collect(),
        };
        let requests = domains.requests.clone();
        let task = domains
            .runtime
            .spawn(async move { dispatch_save_workbook_schema(&requests, input).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(output)) => {
                        view.form = None;
                        view.error = None;
                        view.load(output.schema.id, cx);
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(labels::FLOOR_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// What one phase does with one workbook entry.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Access {
    Write,
    Read,
    Hidden,
}

fn access_of(setup: &StageWorkbook, kind: &str) -> Access {
    if setup.write.iter().any(|entry| entry == kind) {
        Access::Write
    } else if setup.read.iter().any(|entry| entry == kind) {
        Access::Read
    } else {
        Access::Hidden
    }
}

fn with_access(setup: &StageWorkbook, kind: &str, access: Access) -> StageWorkbook {
    let mut next = setup.clone();
    next.write.retain(|entry| entry != kind);
    next.read.retain(|entry| entry != kind);
    match access {
        Access::Write => next.write.push(kind.to_owned()),
        Access::Read => next.read.push(kind.to_owned()),
        Access::Hidden => {}
    }
    next
}

/// A phase's ticket-workbook summary for its closed setting row.
pub(super) fn phase_workbook_summary(
    setup: Option<&StageWorkbook>,
    schemas: &[(WorkbookSchema, Vec<WorkbookEntry>)],
) -> String {
    let Some(setup) = setup else {
        return labels::WORKBOOK_PHASE_NONE.to_owned();
    };
    let name = schemas
        .iter()
        .find(|(schema, _)| schema.id == setup.schema_id)
        .map_or(labels::WORKBOOK_PHASE, |(schema, _)| schema.name.as_str());
    labels::workbook_phase_summary(name, setup.write.len(), setup.read.len())
}

/// A phase's global-workbooks summary: the names of the ones it attaches.
pub(super) fn phase_globals_summary(attached: &[Uuid], globals: &[Workbook]) -> String {
    let names: Vec<&str> = globals
        .iter()
        .filter(|workbook| attached.contains(&workbook.id))
        .map(|workbook| workbook.name.as_str())
        .collect();
    if names.is_empty() {
        labels::WORKBOOK_PHASE_GLOBALS_NONE.to_owned()
    } else {
        names.join(labels::LIST_SEPARATOR)
    }
}

impl WorkshopPage {
    /// The phase's ticket workbook setting: which schema it uses, then each entry as written, read or not shown.
    pub(super) fn render_phase_workbook(
        &self,
        index: usize,
        setup: Option<&StageWorkbook>,
        cx: &mut Context<Self>,
    ) -> Div {
        let schemas = self
            .data
            .data
            .as_ref()
            .and_then(|data| data.as_ref().ok())
            .and_then(|data| data.workbook_schemas.as_ref().ok())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut choices = div().child(
            Button::new("phase-workbook-none")
                .label(labels::WORKBOOK_PHASE_NONE)
                .outline()
                .selected(setup.is_none())
                .on_click(
                    cx.listener(move |page, _, _, cx| page.edit_stage(index, cx, |edit| edit.step.workbook = None)),
                ),
        );
        for (number, (schema, _)) in schemas.iter().enumerate() {
            let id = schema.id;
            let chosen = setup.is_some_and(|setup| setup.schema_id == id);
            choices = choices.child(
                Button::new(("phase-workbook", number))
                    .label(schema.name.clone())
                    .outline()
                    .selected(chosen)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if !chosen {
                            page.edit_stage(index, cx, |edit| {
                                edit.step.workbook = Some(StageWorkbook {
                                    schema_id: id,
                                    write: Vec::new(),
                                    read: Vec::new(),
                                })
                            })
                        }
                    })),
            );
        }
        let empty = schemas.is_empty().then(|| labels::CONTEXT_NONE.to_owned());
        let mut groups = vec![choice_group(None, choices, empty, cx)];
        if let Some(setup) = setup
            && let Some((_, entries)) = schemas
                .iter()
                .find(|(schema, _)| schema.id == setup.schema_id)
        {
            let mut list = panel(cx);
            for (number, entry) in entries.iter().filter(|entry| entry.enabled).enumerate() {
                let current = access_of(setup, &entry.kind);
                let mut buttons = chips().flex_none();
                for (slot, access, label) in [
                    (0_usize, Access::Write, labels::WORKBOOK_WRITES),
                    (1, Access::Read, labels::WORKBOOK_READS),
                    (2, Access::Hidden, labels::WORKBOOK_HIDDEN),
                ] {
                    let next = with_access(setup, &entry.kind, access);
                    buttons = buttons.child(
                        Button::new(("phase-workbook-access", number * 3 + slot))
                            .label(label)
                            .outline()
                            .small()
                            .selected(current == access)
                            .on_click(cx.listener(move |page, _, _, cx| {
                                let next = next.clone();
                                page.edit_stage(index, cx, |edit| edit.step.workbook = Some(next))
                            })),
                    );
                }
                list = list.child(
                    row(cx)
                        .child(
                            div()
                                .w(rems(10.0))
                                .flex_none()
                                .truncate()
                                .child(mono_text(entry.kind.clone())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(note(entry.description.clone(), cx)),
                        )
                        .child(buttons),
                );
            }
            if entries.iter().all(|entry| !entry.enabled) {
                list = list.child(empty_row(labels::CONTEXT_NONE, cx));
            }
            groups.push(choice_group(
                Some(labels::WORKBOOK_ENTRIES.into()),
                div().child(list),
                None,
                cx,
            ));
        }
        setting_body(labels::WORKBOOK_NOTE, groups, cx)
    }

    /// The phase's global workbooks: any number, carried by every task of the phase.
    pub(super) fn render_phase_globals(
        &self,
        index: usize,
        attached: &[Uuid],
        taskless: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let globals = self
            .data
            .data
            .as_ref()
            .and_then(|data| data.as_ref().ok())
            .and_then(|data| data.global_workbooks.as_ref().ok())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut choices = div();
        for (number, workbook) in globals.iter().enumerate() {
            let id = workbook.id;
            let held = attached.contains(&id);
            choices = choices.child(
                Button::new(("phase-global-workbook", number))
                    .label(workbook.name.clone())
                    .outline()
                    .selected(held)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.edit_stage(index, cx, |edit| {
                            if held {
                                edit.step.global_workbooks.retain(|other| *other != id);
                            } else {
                                edit.step.global_workbooks.push(id);
                            }
                        })
                    })),
            );
        }
        let footnote = if globals.is_empty() {
            Some(labels::WORKBOOK_PHASE_GLOBALS_EMPTY.to_owned())
        } else {
            taskless.then(|| labels::WORKBOOK_TASKLESS.to_owned())
        };
        setting_body(
            labels::WORKBOOK_PHASE_GLOBALS_NOTE,
            [choice_group(None, choices, footnote, cx)],
            cx,
        )
    }
}

/// A rail's rows, or one quiet line when there are none.
fn rail_list(rows: Vec<AnyElement>, cx: &App) -> Div {
    let mut list = div().flex().flex_col();
    if rows.is_empty() {
        list = list.child(library::list_note(labels::CONTEXT_NONE, cx));
    }
    list.children(rows)
}

impl WorkbooksRoom {
    fn render_rail(&self, cx: &mut Context<Self>) -> Div {
        let Some(schemas) = &self.schemas else {
            return div().px_3().child(loading_line(labels::FLOOR_LOADING, cx));
        };
        let chosen = self.loaded.as_ref().map(|(schema, _)| schema.id);
        let mut rows = Vec::new();
        for (index, schema) in schemas.iter().enumerate() {
            let id = schema.id;
            rows.push(
                library::row(
                    ("workbook-schema", index),
                    div()
                        .truncate()
                        .child(schema.name.clone())
                        .into_any_element(),
                    labels::workbook_schema_revision(schema.current_revision),
                    self.form.is_none() && chosen == Some(id),
                    None,
                    cx,
                )
                .cursor_pointer()
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.form = None;
                    view.load(id, cx);
                }))
                .into_any_element(),
            );
        }
        rail_list(rows, cx)
    }

    fn render_loaded(&self, cx: &mut Context<Self>) -> Div {
        let Some((schema, entries)) = &self.loaded else {
            return library::muted(labels::WORKBOOK_SELECT, cx);
        };
        let edit_schema = schema.clone();
        let edit_entries = entries.clone();
        let mut list = panel(cx);
        if entries.is_empty() {
            list = list.child(empty_row(labels::CONTEXT_NONE, cx));
        }
        for entry in entries {
            let flags = [
                (!entry.enabled).then_some(labels::WORKBOOK_ENTRY_OFF),
                entry.repeats.then_some(labels::WORKBOOK_REPEATS),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
            list = list.child(
                row(cx)
                    .child(
                        div()
                            .w(rems(10.0))
                            .flex_none()
                            .truncate()
                            .child(mono_text(entry.kind.clone())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(entry.description.clone()),
                    )
                    .child(note(flags, cx)),
            );
        }
        let actions = div().child(
            Button::new("workbook-schema-edit")
                .label(labels::WORKBOOK_EDIT)
                .outline()
                .small()
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.edit(
                        Some(edit_schema.id),
                        edit_schema.name.clone(),
                        edit_entries.clone(),
                        window,
                        cx,
                    )
                })),
        );
        library::section(schema.name.clone(), Some(actions), list)
    }

    fn render_form(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let mut entries = panel(cx);
        if form.entries.is_empty() {
            entries = entries.child(empty_row(labels::CONTEXT_NONE, cx));
        }
        for (index, entry) in form.entries.iter().enumerate() {
            let enabled = Button::new(("workbook-enabled", index))
                .label(labels::WORKBOOK_ENABLED)
                .outline()
                .small()
                .selected(entry.enabled)
                .on_click(cx.listener(move |view, _, _, cx| {
                    if let Some(entry) = view.form.as_mut().and_then(|f| f.entries.get_mut(index)) {
                        entry.enabled = !entry.enabled;
                    }
                    cx.notify();
                }));
            let repeats = Button::new(("workbook-repeats", index))
                .label(labels::WORKBOOK_REPEATS)
                .outline()
                .small()
                .selected(entry.repeats)
                .on_click(cx.listener(move |view, _, _, cx| {
                    if let Some(entry) = view.form.as_mut().and_then(|f| f.entries.get_mut(index)) {
                        entry.repeats = !entry.repeats;
                    }
                    cx.notify();
                }));
            entries = entries.child(
                row(cx)
                    .child(
                        div()
                            .w(rems(12.0))
                            .flex_none()
                            .child(Input::new(&entry.kind)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&entry.description)),
                    )
                    .child(chips().flex_none().child(enabled).child(repeats)),
            );
        }
        let mut preview = div().flex().flex_wrap().gap_2();
        for entry in form.entries.iter().filter(|entry| entry.enabled) {
            preview = preview.child(
                panel(cx)
                    .w(rems(14.0))
                    .gap_1()
                    .p_3()
                    .border_dashed()
                    .child(
                        div()
                            .truncate()
                            .child(mono_text(entry.kind.read(cx).value().to_string())),
                    )
                    .child(note(entry.description.read(cx).value().to_string(), cx))
                    .when(entry.repeats, |tile| tile.child(note(labels::WORKBOOK_REPEATS, cx))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(library::field(
                labels::WORKBOOK_NAME,
                div().max_w(rems(28.0)).child(Input::new(&form.name)),
                cx,
            ))
            .child(library::field(labels::WORKBOOK_ENTRIES, entries, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("workbook-add-entry")
                            .label(labels::WORKBOOK_ADD_ENTRY)
                            .ghost()
                            .small()
                            .on_click(cx.listener(|view, _, window, cx| {
                                let entry = Self::entry_form(
                                    WorkbookEntry {
                                        kind: String::new(),
                                        description: String::new(),
                                        enabled: true,
                                        repeats: false,
                                    },
                                    window,
                                    cx,
                                );
                                if let Some(form) = &mut view.form {
                                    form.entries.push(entry);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("workbook-save")
                            .label(labels::TEAM_SAVE)
                            .outline()
                            .small()
                            .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
                    ),
            )
            .child(library::section(labels::WORKBOOK_PREVIEW, None, preview))
    }

    fn render_schemas(&self, cx: &mut Context<Self>) -> Div {
        let mut detail = library::panel().child(library::muted(labels::WORKBOOK_NOTE, cx));
        if let Some(error) = &self.error {
            detail = detail.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        detail = match &self.form {
            Some(form) => detail.child(self.render_form(form, cx)),
            None => detail.child(self.render_loaded(cx)),
        };
        let rail = self.render_rail(cx);
        library::frame(
            library::list("workbooks-rail", rail, cx),
            library::detail("workbooks-detail", detail),
            cx,
        )
    }
}

impl Render for WorkbooksRoom {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let body = match (self.segment, &self.globals) {
            (WorkbookSegment::Ticket, _) => self.render_schemas(cx).into_any_element(),
            (WorkbookSegment::Global, Some(globals)) => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(globals.clone())
                .into_any_element(),
            (WorkbookSegment::Global, None) => note(labels::WORKBOOK_EDITOR_UNAVAILABLE, cx).into_any_element(),
        };
        div().flex().flex_col().flex_1().min_h_0().child(body)
    }
}
