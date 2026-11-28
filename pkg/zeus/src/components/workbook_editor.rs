//! The workbook editor shared by Workshop → Phases → Workbooks (global workbooks) and Project → Context →
//! Workbooks (one project's workbooks): a list, then each workbook's name, description, docs and exemplars.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, rems,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};
use hades::project::{
    DeleteWorkbookInput, LocateWorkbookFileInput, SaveWorkbookInput, Workbook, WorkbookFileRef, WorkbookFileRole,
    WorkbookLocation, dispatch_delete_workbook, dispatch_locate_workbook_file, dispatch_save_workbook,
};
use hades::tasks::{CountWorkbookReferencesInput, dispatch_count_workbook_references};
use hermes::{GlobalUnit, Scope};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::chat::FileSource;
use crate::components::project_store::ProjectStore;
use crate::components::task_workbooks::{stored_global_workbooks, stored_project_workbooks};
use crate::components::{Button, Input, InputEvent, InputState, library};
use crate::labels::context as labels;
use crate::labels::workshop as workshop_labels;

/// A listed file's byte size, estimated tokens and whether it is broken.
type FileFacts = (u64, usize, bool);

struct Form {
    id: Option<Uuid>,
    name: Entity<InputState>,
    description: Entity<InputState>,
    files: Vec<WorkbookFileRef>,
    _subscriptions: [Subscription; 2],
}

pub(crate) struct WorkbookEditor {
    /// The project whose workbooks this edits; none edits global workbooks.
    project_id: Option<String>,
    domains: DomainServices,
    workbooks: Option<Result<Vec<Workbook>, ()>>,
    selected: Option<Uuid>,
    form: Option<Form>,
    error: Option<String>,
    deleting: Option<(Uuid, Option<u64>)>,
    generation: u64,
    workshop: Option<(Entity<library::OrderState>, Subscription)>,
    search: Option<(Entity<InputState>, Subscription)>,
    /// The host page's view switch, drawn under the search field.
    switch: Option<library::LibrarySwitch>,
    /// Opens a listed file in the host page's file viewer.
    open_file: Option<OpenFile>,
    _global_watch: Option<Subscription>,
}

/// The host page's way to show a workbook file in its file viewer.
pub(crate) type OpenFile = Rc<dyn Fn(FileSource, &mut Window, &mut App)>;

impl WorkbookEditor {
    pub(crate) fn new(project_id: Option<String>, domains: DomainServices) -> Self {
        Self {
            project_id,
            domains,
            workbooks: None,
            selected: None,
            form: None,
            error: None,
            deleting: None,
            generation: 0,
            workshop: None,
            search: None,
            switch: None,
            open_file: None,
            _global_watch: None,
        }
    }

    /// Opens clicked files in the host page's file viewer.
    pub(crate) fn with_file_viewer(mut self, open_file: OpenFile) -> Self {
        self.open_file = Some(open_file);
        self
    }

    /// The host page's view switch, drawn under the search field.
    pub(crate) fn set_switch(&mut self, switch: Option<library::LibrarySwitch>) {
        self.switch = switch;
    }

    /// Use the Workshop sidebar rather than the project editor's chrome.
    pub(crate) fn for_workshop(mut self, order: Entity<library::OrderState>, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(&order, |_, _, cx| cx.notify());
        self.workshop = Some((order, watch));
        // The Workshop edits the global workbooks, which the store announces when they change.
        self._global_watch =
            ProjectStore::watch_global(GlobalUnit::Workbooks, cx, |editor: &mut Self, cx| editor.refresh(cx));
        self
    }

    /// Reads the workbooks again after this editor changed them: the store's held list is asked for anew.
    fn reload(&mut self, cx: &mut Context<Self>) {
        match &self.project_id {
            Some(project_id) => self.domains.store.invalidate(Scope::Project, project_id),
            None => self.domains.store.invalidate_global(GlobalUnit::Workbooks),
        }
        self.refresh(cx);
    }

    /// A project's workbooks and the global ones both come from the store.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let project_id = self.project_id.clone();
        let task = self.domains.runtime.spawn(async move {
            match project_id {
                Some(id) => stored_project_workbooks(&store, &id).await,
                None => stored_global_workbooks(&store).await,
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.workbooks = Some(match result {
                    Ok(Ok(workbooks)) => Ok(workbooks),
                    _ => Err(()),
                });
                if view.selected.is_none() {
                    view.selected = view
                        .workbooks
                        .as_ref()
                        .and_then(|workbooks| workbooks.as_ref().ok())
                        .and_then(|workbooks| workbooks.first())
                        .map(|workbook| workbook.id);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn edit(&mut self, workbook: Option<&Workbook>, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(labels::WORKBOOK_NAME);
            if let Some(workbook) = workbook {
                state.set_value(workbook.name.clone(), window, cx);
            }
            state
        });
        let description = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(labels::WORKBOOK_DESCRIPTION);
            if let Some(workbook) = workbook {
                state.set_value(workbook.description.clone(), window, cx);
            }
            state
        });
        let subscriptions = [
            cx.observe(&name, |_, _, cx| cx.notify()),
            cx.observe(&description, |_, _, cx| cx.notify()),
        ];
        self.form = Some(Form {
            id: workbook.map(|workbook| workbook.id),
            name,
            description,
            files: workbook
                .map(|workbook| {
                    workbook
                        .files
                        .iter()
                        .map(|file| file.file.clone())
                        .collect()
                })
                .unwrap_or_default(),
            _subscriptions: subscriptions,
        });
        self.error = None;
        self.deleting = None;
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let input = SaveWorkbookInput {
            project_id: self.project_id.clone(),
            workbook_id: form.id,
            name: form.name.read(cx).value().to_string(),
            description: form.description.read(cx).value().to_string(),
            files: form.files.clone(),
        };
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_save_workbook(&requests, input).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(output)) => {
                        view.form = None;
                        view.error = None;
                        view.selected = Some(output.workbook.id);
                        view.reload(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(labels::WORKBOOK_SAVE_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the native picker and adds every chosen file the backend can place in a vault or the repository.
    fn add_files(&mut self, role: WorkbookFileRole, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(
                match role {
                    WorkbookFileRole::Doc => labels::WORKBOOK_PICK_DOC,
                    WorkbookFileRole::Exemplar => labels::WORKBOOK_PICK_EXEMPLAR,
                }
                .into(),
            ),
        });
        let requests = self.domains.requests.clone();
        let runtime = self.domains.runtime.clone();
        let project_id = self.project_id.clone();
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(paths))) = picker.await else { return };
            let located = runtime
                .spawn(async move {
                    let mut files = Vec::new();
                    let mut refused = None;
                    for path in paths {
                        match dispatch_locate_workbook_file(
                            &requests,
                            LocateWorkbookFileInput {
                                project_id: project_id.clone(),
                                role,
                                path,
                            },
                        )
                        .await
                        {
                            Ok(output) => files.push(output.file),
                            Err(error) => refused = Some(error.to_string()),
                        }
                    }
                    (files, refused)
                })
                .await;
            let _ = weak.update(cx, |view, cx| {
                let Ok((files, refused)) = located else { return };
                if let Some(form) = &mut view.form {
                    for file in files {
                        if !form.files.contains(&file) {
                            form.files.push(file);
                        }
                    }
                }
                view.error = refused;
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_delete(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.deleting = Some((id, None));
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_count_workbook_references(
                &requests,
                CountWorkbookReferencesInput {
                    workbook_id: id.to_string(),
                },
            )
            .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if let (Some((pending, count)), Ok(Ok(output))) = (&mut view.deleting, result)
                    && *pending == id
                {
                    *count = Some(output.count);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn delete(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_delete_workbook(&requests, DeleteWorkbookInput { workbook_id: id }).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(_)) => {
                        view.deleting = None;
                        view.selected = None;
                        view.error = None;
                        view.reload(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(labels::WORKBOOK_SAVE_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Where a file lives: its vault for a doc; for an exemplar in a global workbook, the project it comes from.
    fn note_text(&self) -> &'static str {
        if self.project_id.is_some() {
            labels::WORKBOOKS_NOTE
        } else {
            labels::WORKBOOKS_GLOBAL_NOTE
        }
    }

    fn file_place(&self, file: &WorkbookFileRef, cx: &App) -> String {
        let project_name = |id: &str| {
            ProjectStore::global(cx).and_then(|store| {
                store
                    .read(cx)
                    .project(id)
                    .map(|project| project.name.clone())
            })
        };
        match &file.location {
            WorkbookLocation::Vault { vault } => {
                let name = vault.as_deref().and_then(project_name);
                labels::workbook_doc_vault(vault.as_deref(), name.as_deref())
            }
            WorkbookLocation::Project { project_id } if self.project_id.is_none() => {
                project_name(project_id).unwrap_or_else(|| project_id.clone())
            }
            WorkbookLocation::Project { .. } => String::new(),
        }
    }
}

fn note(text: impl Into<gpui::SharedString>, cx: &Context<WorkbookEditor>) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn panel(cx: &Context<WorkbookEditor>) -> Div {
    div()
        .flex()
        .flex_col()
        .border_1()
        .border_color(cx.theme().border)
}

fn row(cx: &Context<WorkbookEditor>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
}

impl WorkbookEditor {
    fn render_rail(&self, cx: &mut Context<Self>) -> Div {
        let query = self
            .search
            .as_ref()
            .map(|(input, _)| input.read(cx).value().trim().to_lowercase());
        let mut rail = div().flex().flex_col();
        let mut cards = library::Cards::default();
        match &self.workbooks {
            None => rail = rail.child(library::list_note(labels::WORKBOOKS_LOADING, cx)),
            Some(Err(())) => rail = rail.child(library::list_note(labels::WORKBOOKS_FAILED, cx)),
            // With no workbooks yet, a project says what a workbook is; New sits in the sidebar's header.
            Some(Ok(workbooks)) if workbooks.is_empty() => {
                rail = rail.child(library::list_note(
                    if self.project_id.is_some() {
                        labels::WORKBOOKS_NOTE
                    } else {
                        labels::WORKBOOKS_EMPTY
                    },
                    cx,
                ));
            }
            Some(Ok(workbooks)) => {
                let mut matches = 0;
                for workbook in workbooks {
                    let id = workbook.id;
                    if query.as_ref().is_some_and(|query| {
                        !workbook.name.to_lowercase().contains(query.as_str())
                            && !workbook.description.to_lowercase().contains(query.as_str())
                    }) {
                        cards.hidden(id.to_string());
                        continue;
                    }
                    matches += 1;
                    let chosen = self.form.is_none() && self.selected == Some(id);
                    let name = div()
                        .truncate()
                        .child(workbook.name.clone())
                        .into_any_element();
                    let meta = workshop_labels::workbook_tokens(workbook.estimated_tokens_total);
                    // The Workshop library's standard card, on the project page too.
                    let row = library::card(
                        gpui::ElementId::Name(id.to_string().into()),
                        name,
                        meta,
                        chosen,
                        None,
                        (gpui_kit::component::IconName::BookOpen, None),
                        cx,
                    );
                    let row = row
                        .cursor_pointer()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.selected = Some(id);
                            view.form = None;
                            view.deleting = None;
                            view.error = None;
                            cx.notify();
                        }));
                    if self.workshop.is_some() {
                        cards.push(id.to_string(), workbook.name.clone(), row);
                    } else {
                        rail = rail.child(row);
                    }
                }
                if matches == 0 {
                    rail = rail.child(library::list_note(workshop_labels::LIBRARY_NO_MATCHES, cx));
                }
            }
        }
        if let Some((order, _)) = &self.workshop {
            cards.render(rail, "workshop-global-workbooks", order, cx)
        } else {
            rail
        }
    }

    fn render_files(
        &self,
        role: WorkbookFileRole,
        workbook: Option<&Workbook>,
        editing: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (title, hint, add, add_id) = match role {
            WorkbookFileRole::Doc => (
                labels::WORKBOOK_DOCS,
                labels::WORKBOOK_DOCS_NOTE,
                labels::WORKBOOK_ADD_DOC,
                "project-workbook-add-doc",
            ),
            WorkbookFileRole::Exemplar => (
                labels::WORKBOOK_EXEMPLARS,
                if self.project_id.is_some() {
                    labels::WORKBOOK_EXEMPLARS_NOTE
                } else {
                    labels::WORKBOOK_EXEMPLARS_GLOBAL_NOTE
                },
                labels::WORKBOOK_ADD_EXEMPLAR,
                "project-workbook-add-exemplar",
            ),
        };
        let heading = library::heading(
            title,
            editing.then(|| {
                div().child(
                    Button::new(add_id)
                        .label(add)
                        .outline()
                        .small()
                        .on_click(cx.listener(move |view, _, _, cx| view.add_files(role, cx))),
                )
            }),
        );
        let mut list = panel(cx);
        let files: Vec<(WorkbookFileRef, Option<FileFacts>)> = match (&self.form, workbook) {
            (Some(form), _) if editing => form
                .files
                .iter()
                .filter(|file| file.role == role)
                .map(|file| {
                    let known = workbook
                        .and_then(|workbook| workbook.files.iter().find(|known| known.file == *file))
                        .map(|known| (known.byte_size, known.estimated_tokens, known.broken));
                    (file.clone(), known)
                })
                .collect(),
            (_, Some(workbook)) => workbook
                .files
                .iter()
                .filter(|file| file.file.role == role)
                .map(|file| {
                    (
                        file.file.clone(),
                        Some((file.byte_size, file.estimated_tokens, file.broken)),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        if files.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_2()
                    .child(note(labels::WORKBOOK_NO_FILES, cx)),
            );
        }
        for (index, (file, facts)) in files.into_iter().enumerate() {
            let place = self.file_place(&file, cx);
            let size = match facts {
                Some((_, _, true)) => div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(labels::WORKBOOK_BROKEN),
                Some((_, tokens, false)) => note(workshop_labels::workbook_tokens(tokens), cx),
                None => div(),
            };
            // The vault chip sits beside its path; the size on the right.
            let chip = (!place.is_empty()).then(|| {
                div()
                    .flex_none()
                    .px(gpui::px(6.0))
                    .rounded(cx.theme().semantic_tokens().radius.sm)
                    .bg(cx.theme().secondary)
                    .text_size(gpui::px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(place)
            });
            let opens = (!editing)
                .then(|| {
                    let open = self.open_file.clone()?;
                    let source = FileSource::Workbook {
                        project: self.project_id.clone()?,
                        workbook: workbook?.id,
                        path: file.path.clone(),
                    };
                    Some((open, source))
                })
                .flatten();
            let mut line = row(cx)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(mono_text(file.path.clone())),
                        )
                        .children(chip)
                        .child(div().flex_1()),
                )
                .child(size);
            let line_id = (
                "project-workbook-file",
                index + usize::from(role == WorkbookFileRole::Exemplar) * 10_000,
            );
            if editing {
                let removed = file.clone();
                line = line.child(
                    Button::new((
                        "project-workbook-remove",
                        index + usize::from(role == WorkbookFileRole::Exemplar) * 10_000,
                    ))
                    .label(labels::WORKBOOK_REMOVE)
                    .ghost()
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(form) = &mut view.form {
                            form.files.retain(|file| *file != removed);
                        }
                        cx.notify();
                    })),
                );
            }
            list = list.child(if let Some((open, source)) = opens {
                let hover = cx.theme().secondary;
                line.id(line_id)
                    .cursor_pointer()
                    .hover(move |line| line.bg(hover))
                    .on_click(move |_, window, cx| open(source.clone(), window, cx))
                    .into_any_element()
            } else {
                line.into_any_element()
            });
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading)
            .child(note(hint, cx))
            .child(list)
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> Div {
        let workbooks = self
            .workbooks
            .as_ref()
            .and_then(|workbooks| workbooks.as_ref().ok());
        let editing_id = self.form.as_ref().and_then(|form| form.id);
        let selected = match &self.form {
            Some(_) => editing_id.and_then(|id| workbooks.and_then(|all| all.iter().find(|w| w.id == id))),
            None => self
                .selected
                .and_then(|id| workbooks.and_then(|all| all.iter().find(|w| w.id == id))),
        };
        let mut detail = library::panel();
        if self.workshop.is_some() {
            detail = detail.child(note(self.note_text(), cx));
        }
        if let Some(error) = &self.error {
            detail = detail.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        if let Some(form) = &self.form {
            detail = detail
                .child(library::field(
                    labels::WORKBOOK_NAME,
                    div().max_w(rems(28.0)).child(Input::new(&form.name)),
                    cx,
                ))
                .child(library::field(
                    labels::WORKBOOK_DESCRIPTION,
                    Input::new(&form.description),
                    cx,
                ))
                .child(self.render_files(WorkbookFileRole::Doc, selected, true, cx))
                .child(self.render_files(WorkbookFileRole::Exemplar, selected, true, cx))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("project-workbook-save")
                                .label(labels::WORKBOOK_SAVE)
                                .primary()
                                .small()
                                .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
                        )
                        .child(
                            Button::new("project-workbook-cancel")
                                .label(labels::WORKBOOK_CANCEL)
                                .ghost()
                                .small()
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.form = None;
                                    view.error = None;
                                    cx.notify();
                                })),
                        ),
                );
            return detail;
        }
        let Some(workbook) = selected else {
            return detail.child(note(labels::WORKBOOK_SELECT, cx));
        };
        let id = workbook.id;
        let edited = workbook.clone();
        let docs = workbook
            .files
            .iter()
            .filter(|file| file.file.role == WorkbookFileRole::Doc)
            .count();
        let actions = div()
            .child(
                Button::new("project-workbook-edit")
                    .label(labels::WORKBOOK_EDIT)
                    .outline()
                    .small()
                    .on_click(cx.listener(move |view, _, window, cx| view.edit(Some(&edited), window, cx))),
            )
            .child(
                Button::new("project-workbook-delete")
                    .label(labels::WORKBOOK_DELETE)
                    .ghost()
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| view.ask_delete(id, cx))),
            );
        detail = detail
            .child(library::heading(workbook.name.clone(), Some(actions)))
            .child(note(
                labels::workbook_summary(docs, workbook.files.len() - docs, workbook.estimated_tokens_total),
                cx,
            ));
        if let Some((pending, count)) = self.deleting
            && pending == id
        {
            detail = detail.child(
                panel(cx)
                    .p_3()
                    .gap_2()
                    .child(note(
                        count.map_or_else(|| labels::WORKBOOKS_LOADING.to_owned(), labels::workbook_references),
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("project-workbook-confirm-delete")
                                    .label(labels::WORKBOOK_CONFIRM_DELETE)
                                    .danger()
                                    .small()
                                    .on_click(cx.listener(move |view, _, _, cx| view.delete(id, cx))),
                            )
                            .child(
                                Button::new("project-workbook-cancel-delete")
                                    .label(labels::WORKBOOK_CANCEL)
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.deleting = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        if !workbook.description.is_empty() {
            detail = detail.child(div().child(workbook.description.clone()));
        }
        detail
            .child(self.render_files(WorkbookFileRole::Doc, Some(workbook), false, cx))
            .child(self.render_files(WorkbookFileRole::Exemplar, Some(workbook), false, cx))
    }
}

impl Render for WorkbookEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.search.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(workshop_labels::LIBRARY_SEARCH));
            let subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.search = Some((input, subscription));
        }
        // Project and Workshop both draw the library sidebar: title, New and search, then the page's switch.
        let rail = self.render_rail(cx);
        let rail = match &self.search {
            Some((search, _)) => {
                let (id, action) = if self.project_id.is_some() {
                    ("project-workbook-new", labels::WORKBOOK_NEW)
                } else {
                    ("workbook-global-new", workshop_labels::WORKBOOK_GLOBAL_NEW)
                };
                let create = library::new_button(id, action)
                    .on_click(cx.listener(|view, _, window, cx| view.edit(None, window, cx)));
                library::sidebar_with(
                    "project-workbooks-rail",
                    workshop_labels::WORKBOOKS_SIDEBAR,
                    create,
                    Input::new(search),
                    self.switch.as_ref(),
                    rail,
                    cx,
                )
                .into_any_element()
            }
            None => library::list("project-workbooks-rail", rail, cx).into_any_element(),
        };
        let detail = self.render_detail(cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(library::frame(
                rail,
                library::detail("project-workbooks-detail", detail),
                cx,
            ))
    }
}
