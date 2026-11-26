use std::path::{Component, Path};

use aves::bus::BusRpcContext;
use gpui::{AppContext as _, Context, Div, Entity, ParentElement as _, Styled as _, Window, div};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Editor, EditorState as CodeState, Input, InputState},
};
use serde::Deserialize;
use serde_json::{from_value, json, to_value};

use crate::workshop::WorkshopPage;
use {crate::application::theme, crate::components::Button, crate::labels::workshop as labels};

use super::intake::{AgentInput, SkillFile, SkillInput};
use super::library::{EntryKind, EntryOrigin, LibraryEntry};
use super::markdown::parse_markdown;
use super::{TeamError, dispatch};

#[derive(Default)]
pub(super) struct EditorState {
    generation: u64,
    loading: bool,
    saving: bool,
    failed: bool,
    error: Option<String>,
    failure: Option<TeamError>,
    form: Option<AssetForm>,
}

struct AssetForm {
    name: Entity<InputState>,
    description: Entity<InputState>,
    job_title: Entity<InputState>,
    path: Entity<InputState>,
    files: Vec<EditorFile>,
    active: usize,
    adding: bool,
}

struct EditorFile {
    path: String,
    input: Entity<CodeState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    name: String,
    description: String,
    job_title: Option<String>,
}
#[derive(Deserialize)]
struct Agent {
    metadata: Metadata,
    body: String,
}
#[derive(Deserialize)]
struct AgentOutput {
    agent: Agent,
}
#[derive(Deserialize)]
struct Skill {
    files: Vec<BundleFile>,
}
#[derive(Deserialize)]
struct SkillOutput {
    skill: Skill,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundleFile {
    relative_path: String,
    contents: String,
}

enum Loaded {
    Agent(Agent),
    Skill(Skill),
}

async fn load(context: BusRpcContext, entry: LibraryEntry) -> Result<Loaded, TeamError> {
    match entry.kind {
        EntryKind::Agent => {
            let value = dispatch(context, "getCustomAgent", json!({"agentId": entry.id})).await?;
            from_value::<AgentOutput>(value)
                .map(|output| Loaded::Agent(output.agent))
                .map_err(TeamError::from)
        }
        EntryKind::Skill => {
            let value = dispatch(context, "getCustomSkill", json!({"skillId": entry.id})).await?;
            from_value::<SkillOutput>(value)
                .map(|output| Loaded::Skill(output.skill))
                .map_err(TeamError::from)
        }
    }
}

fn input(value: String, window: &mut Window, cx: &mut Context<WorkshopPage>) -> Entity<InputState> {
    cx.new(|cx| {
        let mut state = InputState::new(window, cx);
        state.set_value(value, window, cx);
        state
    })
}

fn file(path: String, contents: String, window: &mut Window, cx: &mut Context<WorkshopPage>) -> EditorFile {
    let input = cx.new(|cx| {
        let mut state = CodeState::new(window, cx);
        state.set_value(contents, window, cx);
        state
    });
    EditorFile { path, input }
}

fn form(loaded: Loaded, window: &mut Window, cx: &mut Context<WorkshopPage>) -> AssetForm {
    let (name, description, job_title, mut files) = match loaded {
        Loaded::Agent(agent) => (
            agent.metadata.name,
            agent.metadata.description,
            agent.metadata.job_title.unwrap_or_default(),
            vec![BundleFile {
                relative_path: String::new(),
                contents: agent.body,
            }],
        ),
        Loaded::Skill(skill) => (String::new(), String::new(), String::new(), skill.files),
    };
    files.sort_by(|a, b| {
        (a.relative_path != "SKILL.md", &a.relative_path).cmp(&(b.relative_path != "SKILL.md", &b.relative_path))
    });
    AssetForm {
        name: input(name, window, cx),
        description: input(description, window, cx),
        job_title: input(job_title, window, cx),
        path: input(String::new(), window, cx),
        files: files
            .into_iter()
            .map(|item| file(item.relative_path, item.contents, window, cx))
            .collect(),
        active: 0,
        adding: false,
    }
}

impl WorkshopPage {
    pub(super) fn select_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.team.selected.clone() else {
            return;
        };
        self.team.editor.generation = self.team.editor.generation.wrapping_add(1);
        let generation = self.team.editor.generation;
        self.team.editor.form = None;
        self.team.editor.error = None;
        self.team.editor.failure = None;
        self.team.editor.failed = false;
        self.team.editor.loading = true;
        self.team.editor.saving = false;
        let Some(domains) = self.data.domains.clone() else {
            self.team.editor.loading = false;
            self.team.editor.failed = true;
            cx.notify();
            return;
        };
        let handle = window.window_handle();
        let task = domains.runtime.spawn(load(domains.requests, selected));
        cx.spawn(async move |weak, cx| {
            let result = task
                .await
                .map_err(TeamError::from)
                .and_then(|result| result);
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = weak.update(cx, |page, cx| {
                    if page.team.editor.generation != generation
                        || !page
                            .team
                            .selected
                            .as_ref()
                            .is_some_and(|entry| entry.origin == EntryOrigin::Custom)
                    {
                        return;
                    }
                    page.team.editor.loading = false;
                    match result {
                        Ok(loaded) => page.team.editor.form = Some(form(loaded, window, cx)),
                        Err(error) => {
                            page.team.editor.failed = true;
                            page.team.editor.failure = Some(error);
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    fn add_custom_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.team.editor.form.as_mut() else {
            return;
        };
        let path = form.path.read(cx).value().to_string();
        let valid = !path.trim().is_empty()
            && !path.contains(['\\', ':'])
            && path
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..")
            && Path::new(&path)
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
            && !form.files.iter().any(|file| file.path == path);
        if !valid {
            self.team.editor.error = Some(labels::TEAM_FILE_INVALID.to_owned());
            cx.notify();
            return;
        }
        form.files.push(file(path, String::new(), window, cx));
        form.active = form.files.len() - 1;
        form.adding = false;
        self.team.editor.error = None;
        cx.notify();
    }

    fn save_custom(&mut self, cx: &mut Context<Self>) {
        if self.team.editor.loading || self.team.editor.saving {
            return;
        }
        let Some(selected) = self
            .team
            .selected
            .clone()
            .filter(|entry| entry.origin == EntryOrigin::Custom)
        else {
            return;
        };
        let Some(form) = self.team.editor.form.as_ref() else {
            return;
        };
        let payload = match selected.kind {
            EntryKind::Agent => {
                let Some(body) = form.files.first() else {
                    return;
                };
                (
                    "updateCustomAgent",
                    to_value(AgentInput {
                        agent_id: Some(selected.id),
                        name: form.name.read(cx).value().to_string(),
                        description: form.description.read(cx).value().to_string(),
                        job_title: form.job_title.read(cx).value().to_string(),
                        body: body.input.read(cx).value().to_string(),
                    }),
                )
            }
            EntryKind::Skill => {
                let Some(skill) = form.files.iter().find(|file| file.path == "SKILL.md") else {
                    self.team.editor.error = Some(labels::TEAM_FILE_MISSING.to_owned());
                    cx.notify();
                    return;
                };
                let source = skill.input.read(cx).value().to_string();
                let (name, description, _) = match parse_markdown(&source) {
                    Ok(value) => value,
                    Err(error) => {
                        self.team.editor.error = Some(error.to_string());
                        cx.notify();
                        return;
                    }
                };
                let files = form
                    .files
                    .iter()
                    .map(|file| SkillFile {
                        relative_path: file.path.clone(),
                        contents: file.input.read(cx).value().to_string(),
                    })
                    .collect();
                (
                    "updateCustomSkill",
                    to_value(SkillInput {
                        skill_id: Some(selected.id),
                        name,
                        description,
                        files,
                    }),
                )
            }
        };
        let Some(domains) = self.data.domains.clone() else {
            self.team.editor.failed = true;
            cx.notify();
            return;
        };
        self.team.editor.saving = true;
        self.team.editor.failed = false;
        self.team.editor.error = None;
        self.team.editor.failure = None;
        let generation = self.team.editor.generation;
        let task = domains
            .runtime
            .spawn(async move { dispatch(domains.requests, payload.0, payload.1?).await });
        cx.spawn(async move |weak, cx| {
            let result = task
                .await
                .map_err(TeamError::from)
                .and_then(|result| result);
            let _ = weak.update(cx, |page, cx| {
                if page.team.editor.generation != generation {
                    return;
                }
                page.team.editor.saving = false;
                match result {
                    Ok(_) => page.refresh_team(cx),
                    Err(error) => {
                        page.team.editor.failed = true;
                        page.team.editor.failure = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

pub(super) fn render(page: &WorkshopPage, selected: &LibraryEntry, cx: &mut Context<WorkshopPage>) -> Div {
    let state = &page.team.editor;
    let mut view = div().flex().flex_col().size_full().min_h_0().child(
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(theme::section_heading(selected.name.clone()))
            .child(theme::mono_text(selected.id.clone()))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::TEAM_CUSTOM),
            ),
    );
    if state.loading {
        return view.child(labels::TEAM_LOADING);
    }
    let Some(form) = &state.form else {
        return view.child(
            div().p_3().child(labels::TEAM_EDITOR_FAILED).child(
                Button::new("team-custom-retry")
                    .label(labels::TEAM_RETRY)
                    .on_click(cx.listener(|page, _, window, cx| page.select_custom(window, cx))),
            ),
        );
    };
    if selected.kind == EntryKind::Agent {
        view = view.child(
            div()
                .flex()
                .gap_3()
                .p_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(labels::TEAM_NAME)
                        .child(Input::new(&form.name)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(labels::TEAM_DESCRIPTION)
                        .child(Input::new(&form.description)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(labels::TEAM_JOB_TITLE)
                        .child(Input::new(&form.job_title)),
                ),
        );
    } else {
        let mut tabs = div()
            .flex()
            .flex_wrap()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border);
        for (index, file) in form.files.iter().enumerate() {
            let button = Button::new(("team-file", index))
                .label(file.path.clone())
                .ghost();
            let button = if index == form.active { button.outline() } else { button };
            tabs = tabs.child(button.on_click(cx.listener(move |page, _, _, cx| {
                if let Some(form) = page.team.editor.form.as_mut() {
                    form.active = index;
                    cx.notify();
                }
            })));
        }
        tabs = tabs.child(
            Button::new("team-file-add")
                .label(labels::TEAM_ADD_FILE)
                .ghost()
                .on_click(cx.listener(|page, _, _, cx| {
                    if let Some(form) = page.team.editor.form.as_mut() {
                        form.adding = true;
                        cx.notify();
                    }
                })),
        );
        view = view.child(tabs);
        if form.adding {
            view = view.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(labels::TEAM_FILE_PATH)
                    .child(div().flex_1().child(Input::new(&form.path)))
                    .child(
                        Button::new("team-file-confirm")
                            .label(labels::TEAM_ADD_FILE)
                            .on_click(cx.listener(|page, _, window, cx| page.add_custom_file(window, cx))),
                    ),
            );
        }
    }
    if let Some(file) = form.files.get(form.active) {
        view = view.child(
            div().h(gpui::rems(24.0)).flex_none().child(
                Editor::new(&file.input)
                    .h_full()
                    .w_full()
                    .bordered(false)
                    .disabled(state.saving),
            ),
        );
    }
    let mut footer = div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            Button::new("team-custom-save")
                .label(labels::TEAM_SAVE)
                .primary()
                .disabled(state.saving)
                .on_click(cx.listener(|page, _, _, cx| page.save_custom(cx))),
        )
        .child(
            Button::new("team-custom-discard")
                .label(labels::TEAM_DISCARD)
                .outline()
                .disabled(state.saving)
                .on_click(cx.listener(|page, _, window, cx| page.select_custom(window, cx))),
        );
    if state.failed || state.error.is_some() {
        footer = footer.child(
            div()
                .flex_1()
                .text_right()
                .text_color(cx.theme().danger)
                .child(
                    state
                        .error
                        .clone()
                        .unwrap_or_else(|| labels::TEAM_EDITOR_FAILED.to_owned()),
                ),
        );
    }
    view.child(footer)
}
