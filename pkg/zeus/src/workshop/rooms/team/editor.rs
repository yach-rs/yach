use std::path::{Component, Path};

use aves::bus::BusRpcContext;
use gpui::{
    AppContext as _, Context, Div, Entity, ParentElement as _, SharedString, Styled as _, Window, div, px, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    input::{Editor, EditorState as CodeState, Input, InputState},
};
use serde::Deserialize;
use serde_json::{from_value, json, to_value};

use crate::workshop::WorkshopPage;
use {
    crate::components::Button, crate::components::layout, crate::components::library, crate::labels::workshop as labels,
};

use super::intake::{AgentInput, SkillFile, SkillInput};
use super::library::{EntryKind, EntryOrigin, LibraryEntry};
use super::markdown::{parse_markdown, split_frontmatter, with_frontmatter};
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
    /// Rename was chosen before the agent loaded; its name takes the cursor once it has.
    rename_on_load: bool,
}

struct AssetForm {
    name: Entity<InputState>,
    /// A skill's SKILL.md frontmatter, apart from the name and description shown in their own fields; Save
    /// writes all three back above the Markdown.
    frontmatter: String,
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
    let markdown = path.is_empty()
        || Path::new(&path)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
            });
    let input = cx.new(|cx| {
        let mut state = CodeState::new(window, cx);
        if markdown {
            state = state.language("markdown");
        }
        state.set_value(contents, window, cx);
        state
    });
    EditorFile { path, input }
}

fn form(loaded: Loaded, window: &mut Window, cx: &mut Context<WorkshopPage>) -> AssetForm {
    let (name, description, job_title, files) = match loaded {
        Loaded::Agent(agent) => (
            agent.metadata.name,
            agent.metadata.description,
            agent.metadata.job_title.unwrap_or_default(),
            vec![BundleFile {
                relative_path: String::new(),
                contents: agent.body,
            }],
        ),
        Loaded::Skill(mut skill) => {
            // SKILL.md opens as its Markdown only: the name goes to the header, the description to its own field,
            // and the rest of the frontmatter is kept to write back on Save.
            let (mut name, mut description, mut frontmatter) = (String::new(), String::new(), String::new());
            if let Some(file) = skill
                .files
                .iter_mut()
                .find(|file| file.relative_path == "SKILL.md")
                && let Some((yaml, body)) =
                    split_frontmatter(&file.contents).map(|(yaml, body)| (yaml.to_owned(), body.to_owned()))
            {
                if let Ok((parsed_name, parsed_description, _)) = parse_markdown(&file.contents) {
                    (name, description) = (parsed_name, parsed_description);
                }
                frontmatter = yaml;
                file.contents = body;
            }
            return finish(name, description, String::new(), frontmatter, skill.files, window, cx);
        }
    };
    finish(name, description, job_title, String::new(), files, window, cx)
}

fn finish(
    name: String,
    description: String,
    job_title: String,
    frontmatter: String,
    mut files: Vec<BundleFile>,
    window: &mut Window,
    cx: &mut Context<WorkshopPage>,
) -> AssetForm {
    files.sort_by(|a, b| {
        (a.relative_path != "SKILL.md", &a.relative_path).cmp(&(b.relative_path != "SKILL.md", &b.relative_path))
    });
    AssetForm {
        frontmatter,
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
        self.team.editor.rename_on_load = false;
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
                        Ok(loaded) => {
                            let form = form(loaded, window, cx);
                            if std::mem::take(&mut page.team.editor.rename_on_load) {
                                library::focus_name(&form.name, window, cx);
                            }
                            page.team.editor.form = Some(form);
                        }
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

    /// Opens the custom agent or skill, unless it is already open with its edits, and puts the cursor in its name.
    pub(super) fn rename_custom(&mut self, entry: LibraryEntry, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.team.selected.as_ref().is_some_and(|selected| {
            selected.kind == entry.kind && selected.origin == entry.origin && selected.id == entry.id
        });
        if open && let Some(form) = &self.team.editor.form {
            library::focus_name(&form.name, window, cx);
            return;
        }
        self.team.selected = Some(entry);
        self.select_custom(window, cx);
        self.team.editor.rename_on_load = true;
    }

    /// The open custom agent's or skill's name, for its header; a skill's is its SKILL.md frontmatter name.
    pub(super) fn custom_name(&self) -> Option<&Entity<InputState>> {
        self.team.editor.form.as_ref().map(|form| &form.name)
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

    fn save_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                let name = form.name.read(cx).value().to_string();
                let description = form.description.read(cx).value().to_string();
                let body = skill.input.read(cx).value().to_string();
                let source = match with_frontmatter(&form.frontmatter, &name, &description, &body) {
                    Ok(source) => source,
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
                        contents: if file.path == "SKILL.md" {
                            source.clone()
                        } else {
                            file.input.read(cx).value().to_string()
                        },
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
        let handle = window.window_handle();
        let task = domains
            .runtime
            .spawn(async move { dispatch(domains.requests, payload.0, payload.1?).await });
        cx.spawn(async move |weak, cx| {
            let result = task
                .await
                .map_err(TeamError::from)
                .and_then(|result| result);
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = weak.update(cx, |page, cx| {
                    if page.team.editor.generation != generation {
                        return;
                    }
                    page.team.editor.saving = false;
                    match result {
                        // Reloading shows the saved files, including a renamed skill's rewritten frontmatter.
                        Ok(_) => {
                            page.refresh_team(cx);
                            page.select_custom(window, cx);
                        }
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
}

pub(super) fn render(
    page: &WorkshopPage,
    selected: &LibraryEntry,
    cx: &mut Context<WorkshopPage>,
) -> (Div, library::DetailFooter) {
    let state = &page.team.editor;
    let mut view = div()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .min_h_0()
        .gap(px(28.0));
    if state.loading {
        return (
            view.child(layout::loading_line(labels::TEAM_LOADING, cx)),
            library::DetailFooter::disabled(),
        );
    }
    let Some(form) = &state.form else {
        let failure = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::TEAM_EDITOR_FAILED),
            )
            .child(
                Button::new("team-custom-retry")
                    .outline()
                    .small()
                    .label(labels::TEAM_RETRY)
                    .on_click(cx.listener(|page, _, window, cx| page.select_custom(window, cx))),
            );
        return (view.child(failure), library::DetailFooter::disabled());
    };
    let editor = form.files.get(form.active).map(|file| {
        div().flex_1().min_h(rems(16.0)).min_w_0().child(
            Editor::new(&file.input)
                .h_full()
                .w_full()
                .disabled(state.saving),
        )
    });
    if selected.kind == EntryKind::Agent {
        view = view
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(div().flex_1().min_w_0().child(library::field(
                        labels::TEAM_JOB_TITLE,
                        Input::new(&form.job_title),
                        cx,
                    )))
                    .child(div().flex_1().min_w_0().child(library::field(
                        labels::TEAM_DESCRIPTION,
                        Input::new(&form.description),
                        cx,
                    ))),
            )
            .child(
                library::section(
                    labels::TEAM_SYSTEM_PROMPT,
                    None::<Div>,
                    div().flex().flex_col().flex_1().min_h_0().children(editor),
                    cx,
                )
                .flex_1()
                .min_h_0(),
            );
    } else {
        // The skill's frontmatter description, edited apart from SKILL.md's Markdown.
        view = view.child(library::field(
            labels::TEAM_DESCRIPTION,
            Input::new(&form.description),
            cx,
        ));
        let files = library::segmented(
            "team-file",
            form.files
                .iter()
                .map(|file| SharedString::from(file.path.clone())),
            Some(form.active),
            state.saving,
            cx.listener(|page, chosen: &usize, _, cx| {
                if let Some(form) = page.team.editor.form.as_mut() {
                    form.active = *chosen;
                    cx.notify();
                }
            }),
        );
        let add = Button::new("team-file-add")
            .outline()
            .small()
            .label(labels::TEAM_ADD_FILE)
            .disabled(state.saving)
            .on_click(cx.listener(|page, _, _, cx| {
                if let Some(form) = page.team.editor.form.as_mut() {
                    form.adding = true;
                    cx.notify();
                }
            }));
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .child(div().child(files));
        if form.adding {
            body = body.child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(library::field(labels::TEAM_FILE_PATH, Input::new(&form.path), cx)),
                    )
                    .child(
                        Button::new("team-file-confirm")
                            .outline()
                            .small()
                            .label(labels::TEAM_ADD_FILE)
                            .on_click(cx.listener(|page, _, window, cx| page.add_custom_file(window, cx))),
                    ),
            );
        }
        view = view.child(
            library::section(labels::TEAM_SKILL_FILES, Some(add), body.children(editor), cx)
                .flex_1()
                .min_h_0(),
        );
    }
    let mut footer = library::DetailFooter::new(
        library::cancel_button("team-custom-discard")
            .disabled(state.saving)
            .on_click(cx.listener(|page, _, window, cx| page.select_custom(window, cx))),
        library::save_button("team-custom-save")
            .disabled(state.saving)
            .on_click(cx.listener(|page, _, window, cx| page.save_custom(window, cx))),
    );
    if state.failed || state.error.is_some() {
        footer = footer.error(
            state
                .error
                .clone()
                .unwrap_or_else(|| labels::TEAM_EDITOR_FAILED.to_owned()),
        );
    }
    (view, footer)
}
