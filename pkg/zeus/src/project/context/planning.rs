use std::path::PathBuf;

use gpui::{
    Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
    img, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _, text::TextView,
};
use hades::project::{
    ListProjectPlanningInput, PlanningPrd, PlanningTree, ProjectText, ReadProjectPlanningDocInput,
    dispatch_list_project_planning, dispatch_read_project_planning_doc,
};

use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::labels::context as labels;

pub(crate) enum PlanningEvent {
    AskSonya(String),
}
enum Load<T> {
    Loading,
    Unavailable,
    Failed,
    Ready(T),
}

pub(crate) struct Planning {
    id: String,
    root: Option<PathBuf>,
    initialized: bool,
    domains: DomainServices,
    tree: Load<PlanningTree>,
    selected: Option<PlanningPrd>,
    document: Option<Load<ProjectText>>,
    generation: u64,
    read_generation: u64,
}

impl EventEmitter<PlanningEvent> for Planning {}

impl Planning {
    pub(crate) fn new(id: String, domains: DomainServices) -> Self {
        Self {
            id,
            root: None,
            initialized: false,
            domains,
            tree: Load::Loading,
            selected: None,
            document: None,
            generation: 0,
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
        self.read_generation = self.read_generation.wrapping_add(1);
        self.selected = None;
        self.document = None;
        if self.root.is_none() {
            self.tree = Load::Unavailable;
            cx.notify();
            return;
        }
        self.tree = Load::Loading;
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let id = self.id.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_list_project_planning(&requests, ListProjectPlanningInput { project_id: id }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.tree = match result {
                    Ok(Ok(output)) => Load::Ready(output.tree),
                    _ => Load::Failed,
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open(&mut self, prd: PlanningPrd, cx: &mut Context<Self>) {
        self.read_generation = self.read_generation.wrapping_add(1);
        let generation = self.read_generation;
        let path = prd.path.join("prd.md");
        let has_prd = prd.has_prd;
        self.selected = Some(prd);
        self.document = None;
        if !has_prd {
            cx.notify();
            return;
        }
        self.document = Some(Load::Loading);
        let requests = self.domains.requests.clone();
        let id = self.id.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_read_project_planning_doc(&requests, ReadProjectPlanningDocInput { project_id: id, path }).await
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

impl Render for Planning {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_1();
        match &self.tree {
            Load::Loading => list = list.child(labels::CONTEXT_LOADING),
            Load::Unavailable => list = list.child(labels::CONTEXT_UNAVAILABLE),
            Load::Failed => list = list.child(labels::CONTEXT_FAILED),
            Load::Ready(tree) => {
                if tree.stages.iter().all(|stage| stage.prds.is_empty()) {
                    list = list.child(labels::PLANNING_EMPTY);
                }
                if tree.truncated {
                    list = list.child(labels::TRUNCATED);
                }
                for stage in &tree.stages {
                    list = list.child(stage.label.clone());
                    for prd in &stage.prds {
                        let selected = self
                            .selected
                            .as_ref()
                            .is_some_and(|item| item.path == prd.path);
                        let title = prd.title.clone().unwrap_or_else(|| {
                            prd.path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned()
                        });
                        let id = gpui::ElementId::Name(["planning-", &prd.path.to_string_lossy()].concat().into());
                        let item = prd.clone();
                        list = list.child(
                            Button::new(id)
                                .label(title)
                                .ghost()
                                .small()
                                .selected(selected)
                                .on_click(cx.listener(move |view, _, _, cx| view.open(item.clone(), cx))),
                        );
                    }
                }
            }
        }
        let mut reader = div().flex().flex_col().gap_3();
        if let Some(prd) = &self.selected {
            reader = reader.child(
                prd.title
                    .clone()
                    .unwrap_or_else(|| prd.path.to_string_lossy().into_owned()),
            );
            if !prd.designs.is_empty() {
                let mut images = div().flex().flex_wrap().gap_2();
                if let Some(root) = &self.root {
                    for path in &prd.designs {
                        images = images.child(img(root.join(path)).w(px(180.0)).h(px(110.0)));
                    }
                }
                reader = reader.child(labels::DESIGNS).child(images);
            }
            if prd.designs_truncated {
                reader = reader.child(labels::TRUNCATED);
            }
            match &self.document {
                None => reader = reader.child(labels::NO_PRD),
                Some(Load::Loading) => reader = reader.child(labels::CONTEXT_LOADING),
                Some(Load::Unavailable) => reader = reader.child(labels::CONTEXT_UNAVAILABLE),
                Some(Load::Failed) => reader = reader.child(labels::READ_FAILED),
                Some(Load::Ready(doc)) => {
                    let path = prd.path.join("prd.md").to_string_lossy().into_owned();
                    reader = reader.child(
                        Button::new("planning-ask-sonya")
                            .label(labels::ASK_SONYA)
                            .outline()
                            .small()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(PlanningEvent::AskSonya(labels::ask_update(&path)))
                            })),
                    );
                    if doc.truncated {
                        reader = reader.child(labels::TRUNCATED);
                    }
                    reader = reader.child(TextView::markdown("planning-reader", doc.text.clone()));
                }
            }
        } else {
            reader = reader.child(labels::SELECT_DOCUMENT);
        }
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
                div()
                    .id("planning-list")
                    .w(px(240.0))
                    .overflow_y_scroll()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(list),
            )
            .child(
                div()
                    .id("planning-document")
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .p_3()
                    .child(reader),
            )
    }
}
