use std::path::PathBuf;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, prelude::*,
};
use gpui_kit::component::{Disableable as _, text::TextView};
use hades::project::{
    InstructionInventory, ListProjectInstructionsInput, ProjectText, ReadProjectInstructionInput,
    dispatch_list_project_instructions, dispatch_read_project_instruction,
};

use crate::application::shell::services::DomainServices;
use crate::application::theme::section_heading;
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
    inventory: Load<InstructionInventory>,
    preview: Option<Load<InstructionInventory>>,
    selected: Option<PathBuf>,
    document: Option<Load<ProjectText>>,
    generation: u64,
    preview_generation: u64,
    read_generation: u64,
    /// The Context tab's view switch, drawn under the sidebar's field.
    switch: Option<LibrarySwitch>,
    _folder_events: Subscription,
}

impl Instructions {
    pub(crate) fn new(id: String, domains: DomainServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder(labels::FOLDER_HINT));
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
        Self {
            id,
            root: None,
            initialized: false,
            domains,
            folder,
            inventory: Load::Loading,
            preview: None,
            selected: None,
            document: None,
            generation: 0,
            preview_generation: 0,
            read_generation: 0,
            switch: None,
            _folder_events: folder_events,
        }
    }

    fn clear_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.preview = None;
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
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
        // The Workbooks layout: a titled sidebar whose field previews the rule files a folder would get (Enter;
        // emptying it returns to the project's own), the switch, then one row per file; the file beside it.
        let mut rows = div().flex().flex_col();
        let state = self.preview.as_ref().unwrap_or(&self.inventory);
        match state {
            Load::Loading => rows = rows.child(library::list_note(labels::CONTEXT_LOADING, cx)),
            Load::Unavailable => rows = rows.child(library::list_note(labels::CONTEXT_UNAVAILABLE, cx)),
            Load::Failed => rows = rows.child(library::list_note(labels::CONTEXT_FAILED, cx)),
            Load::Ready(inventory) => {
                if inventory.applicable_files.is_empty() {
                    rows = rows.child(library::list_note(labels::INSTRUCTIONS_EMPTY, cx));
                }
                for entry in &inventory.applicable_files {
                    let path = entry.path.clone();
                    let name = path.to_string_lossy().into_owned();
                    let id = gpui::ElementId::Name(["instruction-", &name].concat().into());
                    let chosen = self.selected.as_ref() == Some(&path);
                    // The Workshop library's standard card, as Workbooks uses.
                    rows = rows.child(
                        library::card(
                            id,
                            div().truncate().child(name).into_any_element(),
                            workshop_labels::workbook_tokens(entry.estimated_tokens),
                            chosen,
                            None,
                            (gpui_kit::component::IconName::FileText, None),
                            cx,
                        )
                        .cursor_pointer()
                        .on_click(cx.listener(move |view, _, _, cx| view.open(path.clone(), cx))),
                    );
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
            Input::new(&self.folder).disabled(self.root.is_none()),
            self.switch.as_ref(),
            rows,
            cx,
        );
        let mut reader = div().flex().flex_col().gap_3();
        if let Some(path) = &self.selected {
            reader = reader.child(section_heading(path.to_string_lossy().into_owned()));
        }
        match &self.document {
            None => reader = reader.child(library::list_note(labels::SELECT_DOCUMENT, cx)),
            Some(Load::Loading) => reader = reader.child(library::list_note(labels::CONTEXT_LOADING, cx)),
            Some(Load::Unavailable) => reader = reader.child(library::list_note(labels::CONTEXT_UNAVAILABLE, cx)),
            Some(Load::Failed) => reader = reader.child(library::list_note(labels::READ_FAILED, cx)),
            Some(Load::Ready(document)) => {
                if document.truncated {
                    reader = reader.child(library::list_note(labels::TRUNCATED, cx));
                }
                reader = reader.child(TextView::markdown("instruction-reader", document.text.clone()));
            }
        }
        div().flex().flex_col().flex_1().min_h_0().child(library::frame(
            sidebar,
            div()
                .id("instruction-document")
                .flex_1()
                .min_w_0()
                .overflow_y_scroll()
                .p_4()
                .child(reader),
            cx,
        ))
    }
}
