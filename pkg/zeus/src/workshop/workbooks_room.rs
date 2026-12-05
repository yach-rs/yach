//! Context → Workbooks: global workbooks and ticket workbook schemas.

use std::rc::Rc;

use gpui::{
    Anchor, AppContext as _, Context, Div, Entity, IntoElement as _, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, WeakEntity, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _, popover::Popover, switch::Switch,
};
use hades::documents::{
    DeleteWorkbookSchemaInput, ListWorkbookSchemaTemplatesInput, SaveWorkbookSchemaInput, StageWorkbook, WorkbookEntry,
    WorkbookSchema, WorkbookSchemaId, WorkbookSchemaTemplate, dispatch_delete_workbook_schema,
    dispatch_list_workbook_schema_templates, dispatch_save_workbook_schema,
};
use hades::project::Workbook;
use hermes::GlobalUnit;
use uuid::Uuid;

use super::context::{empty_row, note};
use super::stages_room::{choice_group, setting_body};
use super::{WorkbookSegment, WorkshopDestination, WorkshopPage};
use crate::application::shell::services::DomainServices;
use crate::components::layout::loading_line;
use crate::components::project_store::ProjectStore;
use crate::components::workbook_editor::WorkbookEditor;
use crate::components::{Button, Input, InputEvent, InputState, library};
use crate::labels::workshop as labels;

struct EntryForm {
    kind: Entity<InputState>,
    description: Entity<InputState>,
    enabled: bool,
    repeats: bool,
    marked: bool,
    _subscriptions: [Subscription; 2],
}

struct Form {
    id: Option<WorkbookSchemaId>,
    name: Entity<InputState>,
    has_gallery: bool,
    entries: Vec<EntryForm>,
    _subscription: Subscription,
}

pub(super) struct WorkbooksRoom {
    domains: Option<DomainServices>,
    schemas: Option<Vec<(WorkbookSchema, Vec<WorkbookEntry>)>>,
    templates: Vec<WorkbookSchemaTemplate>,
    form: Option<Form>,
    error: Option<String>,
    segment: WorkbookSegment,
    globals: Option<Entity<WorkbookEditor>>,
    _globals: Option<Subscription>,
    order: Entity<library::OrderState>,
    _order_watch: Subscription,
    _catalog_watch: Option<Subscription>,
    search: Option<(Entity<InputState>, Subscription)>,
    new_menu_open: bool,
    ticket_switch: library::LibrarySwitch,
}

fn workbook_switch(segment: WorkbookSegment, workshop: WeakEntity<WorkshopPage>) -> library::LibrarySwitch {
    library::LibrarySwitch {
        id: "workshop-workbook-kind",
        segments: vec![labels::CONTEXT_GLOBAL_WORKBOOKS, labels::CONTEXT_TICKET_WORKBOOKS],
        current: usize::from(segment == WorkbookSegment::Ticket),
        on_select: Rc::new(move |index, _, cx| {
            let Some(&next) = [WorkbookSegment::Global, WorkbookSegment::Ticket].get(index) else {
                return;
            };
            if next != segment {
                let _ = workshop.update(cx, |page, cx| page.select(WorkshopDestination::Workbooks(next), cx));
            }
        }),
    }
}

impl WorkbooksRoom {
    pub(super) fn new(
        domains: Option<DomainServices>,
        order: Entity<library::OrderState>,
        workshop: WeakEntity<WorkshopPage>,
        cx: &mut Context<Self>,
    ) -> Self {
        let globals = domains.clone().map(|domains| {
            cx.new(|cx| {
                let mut editor = WorkbookEditor::new(None, domains, cx).for_workshop(order.clone(), cx);
                editor.set_switch(Some(workbook_switch(WorkbookSegment::Global, workshop.clone())));
                editor
            })
        });
        let observed = globals
            .as_ref()
            .map(|globals| cx.observe(globals, |_, _, cx| cx.notify()));
        let order_watch = cx.observe(&order, |_, _, cx| cx.notify());
        Self {
            domains,
            schemas: None,
            templates: Vec::new(),
            form: None,
            error: None,
            segment: WorkbookSegment::Global,
            globals,
            _globals: observed,
            order,
            _order_watch: order_watch,
            _catalog_watch: ProjectStore::watch_global(GlobalUnit::WorkbookCatalog, cx, |room: &mut Self, cx| {
                room.refresh(cx)
            }),
            search: None,
            new_menu_open: false,
            ticket_switch: workbook_switch(WorkbookSegment::Ticket, workshop),
        }
    }

    /// Shows one workbook lens and reloads what it lists.
    pub(super) fn show(&mut self, segment: WorkbookSegment, cx: &mut Context<Self>) {
        if self.segment != segment {
            self.segment = segment;
            self.form = None;
            self.new_menu_open = false;
        }
        self.refresh(cx);
        cx.notify();
    }

    /// Opens an empty workbook schema.
    fn new_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(None, String::new(), (Vec::new(), false), window, cx);
    }

    /// Opens a new workbook schema from a built-in template.
    fn start_from_template(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(template) = self
            .templates
            .iter()
            .find(|template| template.name == name)
            .cloned()
        {
            self.edit(None, template.name, (template.entries, false), window, cx);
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
        let store = domains.store.clone();
        let task = domains.runtime.spawn(async move {
            let templates = store.query_global(GlobalUnit::WorkbookCatalog, "templates", |requests| async move {
                dispatch_list_workbook_schema_templates(&requests, ListWorkbookSchemaTemplatesInput {}).await
            });
            let (schemas, templates) = tokio::join!(super::data::phase_workbook_schemas(&store), templates);
            match (schemas, templates) {
                (Ok(s), Ok(t)) => Some((s, t.templates.clone())),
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
                    _ => view.error = Some(labels::WORKBOOKS_ROOM_FAILED.to_owned()),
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
            marked: entry.marked,
            _subscriptions: subscriptions,
        }
    }

    fn edit(
        &mut self,
        id: Option<WorkbookSchemaId>,
        name: String,
        (entries, has_gallery): (Vec<WorkbookEntry>, bool),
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
            has_gallery,
            entries: entries
                .into_iter()
                .map(|entry| Self::entry_form(entry, window, cx))
                .collect(),
            _subscription: subscription,
        });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(domains), Some(form)) = (self.domains.clone(), self.form.as_ref()) else {
            return;
        };
        let input = SaveWorkbookSchemaInput {
            id: form.id,
            name: form.name.read(cx).value().to_string(),
            has_gallery: Some(form.has_gallery),
            entries: form
                .entries
                .iter()
                .map(|entry| WorkbookEntry {
                    kind: entry.kind.read(cx).value().to_string(),
                    description: entry.description.read(cx).value().to_string(),
                    enabled: entry.enabled,
                    repeats: entry.repeats,
                    marked: entry.marked,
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
                        // The form stays open on what was just saved; a new schema takes its saved id.
                        if let Some(form) = &mut view.form {
                            form.id = Some(output.schema.id);
                        }
                        view.error = None;
                        // The catalog's broadcast may arrive after this; the saved schema must show now.
                        if let Some(domains) = &view.domains {
                            domains.store.invalidate_global(GlobalUnit::WorkbookCatalog);
                        }
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(labels::WORKBOOKS_ROOM_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Removes a ticket workbook schema; its open form closes. Tickets keep the entries they pinned.
    fn remove(&mut self, schema_id: WorkbookSchemaId, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else {
            return;
        };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_delete_workbook_schema(&requests, DeleteWorkbookSchemaInput { schema_id }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(_)) => {
                        if view.form.as_ref().and_then(|form| form.id) == Some(schema_id) {
                            view.form = None;
                        }
                        view.error = None;
                        if let Some(domains) = &view.domains {
                            domains.store.invalidate_global(GlobalUnit::WorkbookCatalog);
                        }
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(labels::WORKBOOKS_ROOM_FAILED.to_owned()),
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
        // The schema is one choice: none or one of the saved schemas, in one segmented control.
        let ids: Vec<Option<WorkbookSchemaId>> = std::iter::once(None)
            .chain(schemas.iter().map(|(schema, _)| Some(schema.id)))
            .collect();
        let names = std::iter::once(SharedString::from(labels::WORKBOOK_PHASE_NONE)).chain(
            schemas
                .iter()
                .map(|(schema, _)| SharedString::from(schema.name.clone())),
        );
        let current = ids
            .iter()
            .position(|id| *id == setup.map(|setup| setup.schema_id));
        let choices = div().child(library::segmented(
            "phase-workbook",
            names,
            current,
            false,
            cx.listener(move |page, chosen: &usize, _, cx| {
                let schema = ids.get(*chosen).copied().flatten();
                page.edit_stage(index, cx, |edit| {
                    edit.step.workbook = schema.map(|schema_id| StageWorkbook {
                        schema_id,
                        write: Vec::new(),
                        read: Vec::new(),
                    })
                })
            }),
        ));
        let empty = schemas.is_empty().then(|| labels::CONTEXT_NONE.to_owned());
        let mut groups = vec![choice_group(None, choices, empty, cx)];
        if let Some(setup) = setup
            && let Some((schema, entries)) = schemas
                .iter()
                .find(|(schema, _)| schema.id == setup.schema_id)
        {
            // Each entry is a standard list row: its name over its description, its access on the right.
            let mut list = library::list_box(cx);
            let accesses = [Access::Write, Access::Read, Access::Hidden];
            let rows = entries
                .iter()
                .filter(|entry| entry.enabled)
                .map(|entry| {
                    (
                        entry.kind.as_str(),
                        crate::labels::tasks::field_label(&entry.kind),
                        Some(entry.description.clone().into()),
                    )
                })
                .chain(schema.has_gallery.then(|| {
                    (
                        hades::documents::GALLERY_ACCESS,
                        labels::WORKBOOK_GALLERY.to_owned(),
                        None,
                    )
                }));
            for (number, (kind, title, description)) in rows.enumerate() {
                let current = access_of(setup, kind);
                let nexts = accesses.map(|access| with_access(setup, kind, access));
                let access = library::segmented(
                    ("phase-workbook-access", number),
                    [labels::WORKBOOK_WRITES, labels::WORKBOOK_READS, labels::WORKBOOK_HIDDEN].map(SharedString::from),
                    accesses.iter().position(|access| *access == current),
                    false,
                    cx.listener(move |page, chosen: &usize, _, cx| {
                        let next = nexts[*chosen].clone();
                        page.edit_stage(index, cx, |edit| edit.step.workbook = Some(next))
                    }),
                );
                list = list.child(library::list_row(
                    number == 0,
                    title,
                    description,
                    Some(access.into_any_element()),
                    cx,
                ));
            }
            if !schema.has_gallery && entries.iter().all(|entry| !entry.enabled) {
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

impl WorkbooksRoom {
    /// The schema cards, and the open schema's card actions for its header.
    fn render_rail(&self, query: &str, cx: &mut Context<Self>) -> (Div, Option<library::ItemActions>) {
        let Some(schemas) = &self.schemas else {
            return (div().px_3().child(loading_line(labels::FLOOR_LOADING, cx)), None);
        };
        let chosen = self.form.as_ref().and_then(|form| form.id);
        let mut cards = library::Cards::new("workshop-ticket-workbooks", &self.order);
        let mut matches = 0;
        cards.drafting(self.form.as_ref().is_some_and(|form| form.id.is_none()));
        for (schema, entries) in schemas {
            let id = schema.id;
            let has_gallery = schema.has_gallery;
            let key = id.0.to_string();
            let meta = labels::workbook_schema_revision(schema.current_revision);
            if !schema.name.to_lowercase().contains(query) && !meta.to_lowercase().contains(query) {
                cards.hidden(key);
                continue;
            }
            matches += 1;
            let (name, saved) = (schema.name.clone(), entries.clone());
            let (renamed, view, removed) = (
                (schema.name.clone(), entries.clone()),
                cx.weak_entity(),
                cx.weak_entity(),
            );
            let remove = library::ItemAction::offered(move |_, cx| {
                let _ = removed.update(cx, |view, cx| view.remove(id, cx));
            });
            let rename = library::ItemAction::offered(move |window, cx| {
                let _ = view.update(cx, |view, cx| {
                    if view.form.as_ref().and_then(|form| form.id) != Some(id) {
                        view.edit(
                            Some(id),
                            renamed.0.clone(),
                            (renamed.1.clone(), has_gallery),
                            window,
                            cx,
                        );
                    }
                    if let Some(form) = &view.form {
                        library::focus_name(&form.name, window, cx);
                    }
                });
            });
            cards.push(
                key.clone(),
                schema.name.clone(),
                library::workshop_card(
                    gpui::ElementId::Name(key.into()),
                    schema.name.clone(),
                    meta,
                    chosen == Some(id),
                    library::pill(
                        labels::workbook_document_count(entries.iter().filter(|entry| entry.enabled).count()),
                        library::PillTone::Green,
                        cx,
                    ),
                    (
                        library::CardIcon::Glyph(gpui_kit::component::IconName::BookOpen),
                        Some(schema.updated_at),
                    ),
                    cx,
                ),
                cx.listener(move |view, _, window, cx| {
                    view.edit(Some(id), name.clone(), (saved.clone(), has_gallery), window, cx);
                }),
                library::CardMenu::new(rename, remove),
            );
        }
        let mut rail = div().flex().flex_col();
        if matches == 0 {
            let note = if schemas.is_empty() {
                labels::CONTEXT_NONE
            } else {
                labels::LIBRARY_NO_MATCHES
            };
            rail = rail.child(library::list_note(note, cx));
        }
        let actions = chosen.and_then(|id| cards.actions(&id.0.to_string()));
        (cards.render(rail, cx), actions)
    }

    fn render_form(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let mut entries = library::list_box(cx);
        if form.entries.is_empty() {
            entries = entries.child(empty_row(labels::CONTEXT_NONE, cx));
        }
        for (index, entry) in form.entries.iter().enumerate() {
            let enabled = Switch::new(("workbook-enabled", index))
                .label(labels::WORKBOOK_ENABLED)
                .checked(entry.enabled)
                .on_change(cx.listener(move |view, on: &bool, _, cx| {
                    if let Some(entry) = view.form.as_mut().and_then(|f| f.entries.get_mut(index)) {
                        entry.enabled = *on;
                    }
                    cx.notify();
                }));
            let repeats = Switch::new(("workbook-repeats", index))
                .label(labels::WORKBOOK_REPEATS)
                .checked(entry.repeats)
                .on_change(cx.listener(move |view, on: &bool, _, cx| {
                    if let Some(entry) = view.form.as_mut().and_then(|f| f.entries.get_mut(index)) {
                        entry.repeats = *on;
                    }
                    cx.notify();
                }));
            let marked = Switch::new(("workbook-marked", index))
                .label(crate::labels::documents::MARKED_ENTRY)
                .checked(entry.marked)
                .on_change(cx.listener(move |view, on: &bool, _, cx| {
                    if let Some(form) = &mut view.form {
                        for (other_index, entry) in form.entries.iter_mut().enumerate() {
                            if other_index == index {
                                entry.marked = *on;
                            } else if *on {
                                entry.marked = false;
                            }
                        }
                    }
                    cx.notify();
                }));
            entries = entries.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .when(index > 0, |row| row.border_t_1().border_color(cx.theme().border))
                    .child(
                        div()
                            .w(rems(12.0))
                            .flex_none()
                            .child(Input::new(&entry.kind).aria_label(labels::WORKBOOK_KIND)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&entry.description).aria_label(labels::WORKBOOK_DESCRIPTION)),
                    )
                    .child(div().flex_none().child(enabled))
                    .child(div().flex_none().child(repeats))
                    .child(div().flex_none().child(marked)),
            );
        }
        let add = Button::new("workbook-add-entry")
            .label(labels::WORKBOOK_ADD_ENTRY)
            .outline()
            .small()
            .on_click(cx.listener(|view, _, window, cx| {
                let entry = Self::entry_form(
                    WorkbookEntry {
                        kind: String::new(),
                        description: String::new(),
                        enabled: true,
                        repeats: false,
                        marked: false,
                    },
                    window,
                    cx,
                );
                if let Some(form) = &mut view.form {
                    form.entries.push(entry);
                }
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                Switch::new("workbook-has-gallery")
                    .label(labels::WORKBOOK_HAS_GALLERY)
                    .checked(form.has_gallery)
                    .on_change(cx.listener(|view, on: &bool, _, cx| {
                        if let Some(form) = &mut view.form {
                            form.has_gallery = *on;
                        }
                        cx.notify();
                    })),
            )
            .child(library::section(labels::WORKBOOK_ENTRIES, Some(add), entries, cx))
    }

    fn render_schemas(&self, cx: &mut Context<Self>) -> Div {
        let mut detail = library::panel();
        let mut footer = match &self.form {
            Some(_) => library::DetailFooter::new(
                library::cancel_button("workbook-cancel").on_click(cx.listener(|view, _, window, cx| {
                    view.error = None;
                    // Cancel puts back what is saved; a new, unsaved schema is dropped.
                    let saved = view.form.as_ref().and_then(|form| form.id).and_then(|id| {
                        view.schemas
                            .as_ref()?
                            .iter()
                            .find(|(schema, _)| schema.id == id)
                            .cloned()
                    });
                    match saved {
                        Some((schema, entries)) => {
                            view.edit(Some(schema.id), schema.name, (entries, schema.has_gallery), window, cx)
                        }
                        None => view.form = None,
                    }
                    cx.notify();
                })),
                library::save_button("workbook-save").on_click(cx.listener(|view, _, _, cx| view.save(cx))),
            ),
            None => library::DetailFooter::disabled(),
        };
        if let Some(error) = &self.error {
            footer = footer.error(error.clone());
        }
        let Some((search, _)) = &self.search else { return div() };
        let (rail, actions) = self.render_rail(&search.read(cx).value().trim().to_lowercase(), cx);
        let sidebar = library::sidebar_with(
            "workbooks-rail",
            labels::WORKBOOKS_SIDEBAR,
            self.new_menu(cx),
            Input::new(search),
            Some(&self.ticket_switch),
            rail,
            cx,
        );
        let Some(form) = &self.form else {
            return library::frame(sidebar, library::empty_detail(labels::WORKBOOK_SELECT, cx), cx);
        };
        let icon = library::CardIcon::Glyph(gpui_kit::component::IconName::BookOpen);
        let saved = form.id.and_then(|id| {
            self.schemas
                .as_ref()?
                .iter()
                .find(|(schema, _)| schema.id == id)
        });
        let header = match (saved, actions) {
            (Some((schema, entries)), Some(actions)) => library::DetailHeader::new(
                icon,
                schema.name.clone(),
                labels::workbook_schema_revision(schema.current_revision),
            )
            .pill(library::pill(
                labels::workbook_document_count(entries.iter().filter(|entry| entry.enabled).count()),
                library::PillTone::Green,
                cx,
            ))
            .actions(actions),
            _ => library::DetailHeader::new(icon, labels::WORKBOOK_SCHEMA_NEW, labels::LIBRARY_NOT_SAVED)
                .pill(library::pill(labels::LIBRARY_DRAFT, library::PillTone::Yellow, cx)),
        }
        .name(&form.name);
        detail = detail.child(self.render_form(form, cx));
        library::frame(
            sidebar,
            library::detail("workbooks-detail", header, detail, footer, cx),
            cx,
        )
    }

    fn new_menu(&self, cx: &mut Context<Self>) -> Popover {
        let toggle = cx.weak_entity();
        let target = toggle.clone();
        let names = self
            .templates
            .iter()
            .map(|template| template.name.clone())
            .collect::<Vec<_>>();
        Popover::new("workbook-new-menu")
            .anchor(Anchor::TopRight)
            .open(self.new_menu_open)
            .on_open_change(move |open, _, cx| {
                let _ = toggle.update(cx, |room, cx| {
                    room.new_menu_open = *open;
                    cx.notify();
                });
            })
            .trigger(library::new_button("workbook-schema-new", labels::WORKBOOK_SCHEMA_NEW))
            .content(move |_, _, _| {
                let mut menu = div().flex().flex_col().gap_1();
                for (index, name) in names.iter().enumerate() {
                    let name = name.clone();
                    let target = target.clone();
                    menu = menu.child(
                        Button::new(("workbook-template", index))
                            .ghost()
                            .label(name.clone())
                            .on_click(move |_, window, cx| {
                                let _ = target.update(cx, |room, cx| {
                                    room.new_menu_open = false;
                                    room.start_from_template(&name, window, cx);
                                    cx.notify();
                                });
                            }),
                    );
                }
                let target = target.clone();
                menu.child(
                    Button::new("workbook-new-custom")
                        .ghost()
                        .label(labels::WORKBOOK_CUSTOM)
                        .on_click(move |_, window, cx| {
                            let _ = target.update(cx, |room, cx| {
                                room.new_menu_open = false;
                                room.new_schema(window, cx);
                                cx.notify();
                            });
                        }),
                )
            })
    }
}

impl Render for WorkbooksRoom {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        if self.segment == WorkbookSegment::Ticket && self.search.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::LIBRARY_SEARCH));
            let subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.search = Some((input, subscription));
        }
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
