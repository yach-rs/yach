use std::path::PathBuf;

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div,
};
use hades::project::{
    InstructionInventory, InstructionKind, ListProjectInstructionsInput, ProjectText, ReadProjectInstructionInput,
    dispatch_list_project_instructions, dispatch_read_project_instruction,
};

use crate::application::shell::services::DomainServices;
use crate::components::library::{self, LibrarySwitch};
use crate::components::{Input, InputEvent, InputState};
use crate::labels::context as labels;
use crate::labels::workshop as workshop_labels;

enum Load<T> {
    Loading,
    Unavailable,
    Failed,
    Ready(T),
}

pub(crate) struct Instructions {
    id: String,
    root: Option<PathBuf>,
    initialized: bool,
    domains: DomainServices,
    folder: Entity<InputState>,
    search: Entity<InputState>,
    inventory: Load<InstructionInventory>,
    preview: Option<Load<InstructionInventory>>,
    selected: Option<PathBuf>,
    document: Option<Load<ProjectText>>,
    generation: u64,
    preview_generation: u64,
    read_generation: u64,
    /// The Context tab's view switch, drawn under the sidebar's field.
    switch: Option<LibrarySwitch>,
    order: Entity<library::OrderState>,
    _order_watch: Subscription,
    _folder_events: Subscription,
    _search_events: Subscription,
}

impl Instructions {
    pub(crate) fn new(id: String, domains: DomainServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder(labels::FOLDER_HINT));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(workshop_labels::LIBRARY_SEARCH));
        let search_events = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        // Enter previews the rule files a folder would get; an emptied field returns to the project's own.
        let folder_events = cx.subscribe(&folder, |view: &mut Self, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => {
                let value = view.folder.read(cx).value().to_string();
                if value.trim().is_empty() {
                    view.clear_preview(cx);
                } else {
                    view.load_inventory(Some(PathBuf::from(value)), cx);
                }
            }
            InputEvent::Change if view.folder.read(cx).value().is_empty() && view.preview.is_some() => {
                view.clear_preview(cx);
            }
            _ => {}
        });
        let order = library::OrderState::persisted(Some(&domains), cx);
        let order_watch = cx.observe(&order, |_, _, cx| cx.notify());
        Self {
            order,
            _order_watch: order_watch,
            id,
            root: None,
            initialized: false,
            domains,
            folder,
            search,
            inventory: Load::Loading,
            preview: None,
            selected: None,
            document: None,
            generation: 0,
            preview_generation: 0,
            read_generation: 0,
            switch: None,
            _folder_events: folder_events,
            _search_events: search_events,
        }
    }

    fn clear_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.preview = None;
        self.select_from_inventory(cx);
        cx.notify();
    }

    pub(crate) fn set_switch(&mut self, switch: LibrarySwitch) {
        self.switch = Some(switch);
    }

    pub(crate) fn set_project_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.initialized && self.root == root {
            return;
        }
        self.initialized = true;
        self.root = root;
        self.generation = self.generation.wrapping_add(1);
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.read_generation = self.read_generation.wrapping_add(1);
        self.preview = None;
        self.selected = None;
        self.document = None;
        if self.root.is_none() {
            self.inventory = Load::Unavailable;
            cx.notify();
            return;
        }
        self.load_inventory(None, cx);
    }

    fn load_inventory(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        let preview = folder.is_some();
        let generation = if preview {
            self.preview_generation = self.preview_generation.wrapping_add(1);
            self.preview = Some(Load::Loading);
            self.preview_generation
        } else {
            self.generation = self.generation.wrapping_add(1);
            self.inventory = Load::Loading;
            self.generation
        };
        let requests = self.domains.requests.clone();
        let id = self.id.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_list_project_instructions(&requests, ListProjectInstructionsInput { project_id: id, folder }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if generation
                    != if preview {
                        view.preview_generation
                    } else {
                        view.generation
                    }
                {
                    return;
                }
                let value = match result {
                    Ok(Ok(output)) => Load::Ready(output.inventory),
                    _ => Load::Failed,
                };
                if preview {
                    view.preview = Some(value);
                } else {
                    view.inventory = value;
                }
                view.select_from_inventory(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Keep a selection that is still listed; otherwise open the first applicable file.
    fn select_from_inventory(&mut self, cx: &mut Context<Self>) {
        let Load::Ready(inventory) = self.preview.as_ref().unwrap_or(&self.inventory) else {
            return;
        };
        if inventory
            .applicable_files
            .iter()
            .any(|entry| self.selected.as_ref() == Some(&entry.path))
        {
            return;
        }
        if let Some(first) = inventory.applicable_files.first() {
            self.open(first.path.clone(), cx);
        } else {
            self.read_generation = self.read_generation.wrapping_add(1);
            self.selected = None;
            self.document = None;
        }
    }

    fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.read_generation = self.read_generation.wrapping_add(1);
        let generation = self.read_generation;
        self.selected = Some(path.clone());
        self.document = Some(Load::Loading);
        let requests = self.domains.requests.clone();
        let id = self.id.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_read_project_instruction(&requests, ReadProjectInstructionInput { project_id: id, path }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.read_generation != generation {
                    return;
                }
                view.document = Some(match result {
                    Ok(Ok(output)) => Load::Ready(output.document),
                    _ => Load::Failed,
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Instructions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = div().flex().flex_col();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let state = self.preview.as_ref().unwrap_or(&self.inventory);
        let mut opened = None;
        match state {
            Load::Loading => rows = rows.child(library::list_note(labels::CONTEXT_LOADING, cx)),
            Load::Unavailable => rows = rows.child(library::list_note(labels::CONTEXT_UNAVAILABLE, cx)),
            Load::Failed => rows = rows.child(library::list_note(labels::CONTEXT_FAILED, cx)),
            Load::Ready(inventory) => {
                let mut cards = library::Cards::new("project-instructions", &self.order);
                let mut face = None;
                let mut shown = false;
                for entry in &inventory.applicable_files {
                    let path = entry.path.clone();
                    let name = path.to_string_lossy().into_owned();
                    let id = gpui::ElementId::Name(["instruction-", &name].concat().into());
                    let chosen = self.selected.as_ref() == Some(&path);
                    let kind = match entry.kind {
                        InstructionKind::Agents => labels::INSTRUCTION_AGENTS,
                        InstructionKind::Design => labels::INSTRUCTION_DESIGN,
                        InstructionKind::Product => labels::INSTRUCTION_PRODUCT,
                    };
                    if !name.to_lowercase().contains(&query) && !kind.to_lowercase().contains(&query) {
                        continue;
                    }
                    shown = true;
                    if chosen {
                        face = Some((name.clone(), entry.estimated_tokens, kind));
                    }
                    cards.push(
                        name.clone(),
                        name.clone(),
                        library::workshop_card(
                            id,
                            name,
                            workshop_labels::workbook_tokens(entry.estimated_tokens),
                            chosen,
                            library::pill(kind, library::PillTone::Green, cx),
                            (
                                library::CardIcon::Glyph(gpui_kit::component::IconName::FileText),
                                entry.modified_at,
                            ),
                            cx,
                        ),
                        cx.listener(move |view, _, _, cx| view.open(path.clone(), cx)),
                        // Rule files belong to the repository; they are renamed or removed there.
                        library::CardMenu::new(library::ItemAction::NotOffered, library::ItemAction::NotOffered),
                    );
                }
                // The open rule file's header repeats its card, with the card's own ⋮.
                opened = face.and_then(|(name, tokens, kind)| {
                    let actions = cards.actions(&name)?;
                    Some(
                        library::DetailHeader::new(
                            library::CardIcon::Glyph(gpui_kit::component::IconName::FileText),
                            name,
                            workshop_labels::workbook_tokens(tokens),
                        )
                        .pill(library::pill(kind, library::PillTone::Green, cx))
                        .actions(actions),
                    )
                });
                rows = cards.render(rows, cx);
                if !shown {
                    let note = if inventory.applicable_files.is_empty() {
                        labels::INSTRUCTIONS_EMPTY
                    } else {
                        workshop_labels::LIBRARY_NO_MATCHES
                    };
                    rows = rows.child(library::list_note(note, cx));
                }
                if inventory.truncated {
                    rows = rows.child(library::list_note(labels::TRUNCATED, cx));
                }
            }
        }
        let sidebar = library::sidebar_with(
            "instruction-list",
            labels::INSTRUCTIONS,
            div(),
            Input::new(&self.search),
            self.switch.as_ref(),
            rows,
            cx,
        );
        let mut reader = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(Input::new(&self.folder).disabled(self.root.is_none()));
        match &self.document {
            None => reader = reader.child(library::list_note(labels::SELECT_DOCUMENT, cx)),
            Some(Load::Loading) => reader = reader.child(library::list_note(labels::CONTEXT_LOADING, cx)),
            Some(Load::Unavailable) => reader = reader.child(library::list_note(labels::CONTEXT_UNAVAILABLE, cx)),
            Some(Load::Failed) => reader = reader.child(library::list_note(labels::READ_FAILED, cx)),
            Some(Load::Ready(document)) => {
                if document.truncated {
                    reader = reader.child(library::list_note(labels::TRUNCATED, cx));
                }
                reader = reader.child(crate::components::markdown::markdown(
                    "instruction-reader",
                    document.text.clone(),
                ));
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(library::frame(
                sidebar,
                match opened {
                    Some(header) => library::detail(
                        "instruction-document",
                        header,
                        div().p_4().child(reader),
                        library::DetailFooter::disabled(),
                        cx,
                    ),
                    // Nothing open: the folder preview field stays, above the quiet line.
                    None => library::empty_detail_with(reader),
                },
                cx,
            ))
    }
}
