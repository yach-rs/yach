use std::path::PathBuf;

use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
    prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _, text::TextView,
};
use hades::project::{
    InstructionInventory, ListProjectInstructionsInput, ProjectText, ReadProjectInstructionInput,
    dispatch_list_project_instructions, dispatch_read_project_instruction,
};

use crate::application::shell::services::DomainServices;
use crate::components::{Button, Input, InputState};
use crate::labels::context as labels;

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
}

impl Instructions {
    pub(crate) fn new(id: String, domains: DomainServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder(labels::FOLDER_HINT));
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
        }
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
        let mut list = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::RULE_FILES)
            .child(labels::RULE_FILES_DESCRIPTION);
        let state = self.preview.as_ref().unwrap_or(&self.inventory);
        if self.preview.is_some() {
            list = list.child(labels::PREVIEW);
        }
        match state {
            Load::Loading => list = list.child(labels::CONTEXT_LOADING),
            Load::Unavailable => list = list.child(labels::CONTEXT_UNAVAILABLE),
            Load::Failed => list = list.child(labels::CONTEXT_FAILED),
            Load::Ready(inventory) => {
                list = list.child(labels::total_estimate(inventory.estimated_tokens_total));
                if inventory.truncated {
                    list = list.child(labels::TRUNCATED);
                }
                if inventory.applicable_files.is_empty() {
                    list = list.child(labels::INSTRUCTIONS_EMPTY);
                }
                for entry in &inventory.applicable_files {
                    let path = entry.path.clone();
                    let name = path.to_string_lossy().into_owned();
                    let id = gpui::ElementId::Name(["instruction-", &name].concat().into());
                    let selected = self.selected.as_ref() == Some(&path);
                    list = list
                        .child(
                            Button::new(id)
                                .label(name)
                                .ghost()
                                .small()
                                .selected(selected)
                                .on_click(cx.listener(move |view, _, _, cx| view.open(path.clone(), cx))),
                        )
                        .child(labels::estimate(entry.byte_size, entry.estimated_tokens));
                }
            }
        }
        let mut reader = div().flex().flex_col().gap_3();
        if let Some(path) = &self.selected {
            reader = reader.child(path.to_string_lossy().into_owned());
        }
        match &self.document {
            None => reader = reader.child(labels::SELECT_DOCUMENT),
            Some(Load::Loading) => reader = reader.child(labels::CONTEXT_LOADING),
            Some(Load::Unavailable) => reader = reader.child(labels::CONTEXT_UNAVAILABLE),
            Some(Load::Failed) => reader = reader.child(labels::READ_FAILED),
            Some(Load::Ready(document)) => {
                if document.truncated {
                    reader = reader.child(labels::TRUNCATED);
                }
                reader = reader.child(TextView::markdown("instruction-reader", document.text.clone()));
            }
        }
        let preview = Button::new("instruction-preview")
            .label(labels::PREVIEW_BUTTON)
            .outline()
            .small()
            .on_click(cx.listener(|view, _, _, cx| {
                let folder = PathBuf::from(view.folder.read(cx).value().to_string());
                view.load_inventory(Some(folder), cx);
            }));
        let mut controls = div().flex().gap_2();
        if self.root.is_some() {
            controls = controls.child(Input::new(&self.folder)).child(preview);
            if self.preview.is_some() {
                controls = controls.child(
                    Button::new("instruction-inventory")
                        .label(labels::SHOW_INVENTORY)
                        .ghost()
                        .small()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.preview_generation = view.preview_generation.wrapping_add(1);
                            view.preview = None;
                            cx.notify();
                        })),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(controls)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(
                        div()
                            .id("instruction-list")
                            .w(px(260.0))
                            .overflow_y_scroll()
                            .border_r_1()
                            .border_color(cx.theme().border)
                            .child(list),
                    )
                    .child(
                        div()
                            .id("instruction-document")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .p_3()
                            .child(reader),
                    ),
            )
    }
}
