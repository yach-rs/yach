use std::path::PathBuf;

use corv::{ListProvidersInput, dispatch_list_providers};
use gpui::{
    Context, Entity, IntoElement, ParentElement as _, PathPromptOptions, Render, Styled as _, Subscription, WeakEntity,
    Window, div, prelude::*,
};

use crate::application_runtime::{load_last_chat_provider, save_last_chat_provider};
use crate::application_ui::components::{Button, WindowExt as _};
use crate::application_ui::labels::just_do_it as labels;
use crate::application_ui::shell::YachUserInterface;
use crate::project::{CreateProjectInput, ListProjectsInput, dispatch_create_project, dispatch_list_projects};
use crate::ticket::{
    CreateJustDoItInput, LaunchCurrentStageInput, ProjectId, dispatch_create_just_do_it, dispatch_launch_current_stage,
};

#[derive(Clone)]
enum ProjectChoice {
    Existing(String),
    Folder(PathBuf),
}

#[derive(Default)]
pub(crate) struct State {
    generation: u64,
    visible: bool,
    busy: bool,
    loading: bool,
    projects: Vec<(String, String)>,
    providers: Vec<String>,
    preferred: Option<String>,
    project: Option<ProjectChoice>,
    error: Option<String>,
    dialog_open: bool,
}

struct DialogBody {
    shell: WeakEntity<YachUserInterface>,
    _observe: Subscription,
}

impl Render for DialogBody {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shell
            .update(cx, |shell, cx| render(shell, cx).into_any_element())
            .unwrap_or_else(|_| div().into_any_element())
    }
}

pub(crate) fn begin(
    shell: &mut YachUserInterface,
    project: Option<ProjectId>,
    window: &mut Window,
    cx: &mut Context<YachUserInterface>,
) {
    if shell.just_do_it.visible || window.has_active_dialog(cx) {
        return;
    }
    let Some(domains) = shell.domain_services().cloned() else {
        return;
    };
    shell.dismiss_overlay(cx);
    let state = &mut shell.just_do_it;
    state.generation = state.generation.wrapping_add(1);
    let generation = state.generation;
    state.visible = true;
    state.busy = false;
    state.loading = true;
    state.error = None;
    state.projects.clear();
    state.providers.clear();
    state.preferred = None;
    state.project = project.map(|id| ProjectChoice::Existing(id.0));
    state.dialog_open = true;
    let shell_entity = cx.entity().clone();
    let body: Entity<DialogBody> = cx.new(|cx| DialogBody {
        shell: shell_entity.downgrade(),
        _observe: cx.observe(&shell_entity, |_, _, cx| cx.notify()),
    });
    let weak = shell_entity.downgrade();
    window.open_dialog(cx, move |dialog, _, _| {
        let weak = weak.clone();
        dialog
            .title(labels::COMMAND)
            .centered()
            .close_button(false)
            .overlay_closable(false)
            .on_cancel(move |_, _, cx| {
                weak.update(cx, |shell, cx| {
                    if shell.just_do_it.busy {
                        return false;
                    }
                    shell.just_do_it.dialog_open = false;
                    cancel(shell, cx);
                    true
                })
                .unwrap_or(true)
            })
            .child(body.clone())
    });
    let requests = domains.requests.clone();
    let task = domains.runtime.spawn(async move {
        let projects = dispatch_list_projects(&requests, ListProjectsInput {})
            .await
            .map_err(|_| ())?;
        let providers = dispatch_list_providers(&requests, ListProvidersInput {})
            .await
            .map_err(|_| ())?;
        let preferred = load_last_chat_provider(&requests).await.map_err(|_| ())?;
        Ok::<_, ()>((
            projects
                .projects
                .into_iter()
                .map(|project| (project.id, project.name))
                .collect(),
            providers
                .providers
                .into_iter()
                .map(|provider| provider.provider_name)
                .collect(),
            preferred,
        ))
    });
    cx.spawn(async move |weak, cx| {
        let result = task.await;
        let _ = weak.update(cx, |shell, cx| {
            let state = &mut shell.just_do_it;
            if state.generation != generation || !state.visible {
                return;
            }
            state.loading = false;
            match result {
                Ok(Ok((projects, providers, preferred))) => {
                    state.projects = projects;
                    state.providers = providers;
                    state.preferred = preferred.filter(|name| state.providers.contains(name));
                    let launch = state.project.as_ref().and(state.preferred.clone());
                    if let Some(provider) = launch {
                        start(shell, provider, cx);
                    }
                }
                _ => state.error = Some(labels::LOAD_FAILED.to_owned()),
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

pub(crate) fn cancel(shell: &mut YachUserInterface, cx: &mut Context<YachUserInterface>) {
    if shell.just_do_it.busy {
        return;
    }
    shell.just_do_it.visible = false;
    shell.just_do_it.generation = shell.just_do_it.generation.wrapping_add(1);
    cx.notify();
}

pub(crate) fn sync_dialog(shell: &mut YachUserInterface, window: &mut Window, cx: &mut Context<YachUserInterface>) {
    if !shell.just_do_it.visible && shell.just_do_it.dialog_open {
        shell.just_do_it.dialog_open = false;
        window.close_dialog(cx);
    }
}

fn choose_folder(shell: &mut YachUserInterface, cx: &mut Context<YachUserInterface>) {
    let generation = shell.just_do_it.generation;
    shell.just_do_it.loading = true;
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(labels::CHOOSE_FOLDER.into()),
    });
    cx.spawn(async move |weak, cx| {
        let result = receiver.await;
        let _ = weak.update(cx, |shell, cx| {
            let state = &mut shell.just_do_it;
            if state.generation != generation || !state.visible {
                return;
            }
            state.loading = false;
            match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        state.project = Some(ProjectChoice::Folder(path));
                        state.error = None;
                        let preferred = state.preferred.clone();
                        if let Some(provider) = preferred {
                            start(shell, provider, cx);
                        }
                    } else {
                        state.visible = false;
                        state.generation = state.generation.wrapping_add(1);
                    }
                }
                Ok(Ok(None)) => {
                    state.visible = false;
                    state.generation = state.generation.wrapping_add(1);
                }
                _ => state.error = Some(labels::PICKER_FAILED.to_owned()),
            }
            cx.notify();
        });
    })
    .detach();
}

fn start(shell: &mut YachUserInterface, provider: String, cx: &mut Context<YachUserInterface>) {
    let Some(domains) = shell.domain_services().cloned() else {
        return;
    };
    let state = &mut shell.just_do_it;
    let Some(project) = state.project.clone() else { return };
    if state.busy || !state.providers.contains(&provider) {
        return;
    }
    state.busy = true;
    state.error = None;
    let generation = state.generation;
    let requests = domains.requests.clone();
    let runtime = domains.runtime.clone();
    let task = runtime.spawn(async move {
        let providers = dispatch_list_providers(&requests, ListProvidersInput {})
            .await
            .map_err(|_| labels::LOAD_FAILED.to_owned())?;
        if !providers
            .providers
            .iter()
            .any(|item| item.provider_name == provider)
        {
            return Err(labels::LOAD_FAILED.to_owned());
        }
        let project_id = match project {
            ProjectChoice::Existing(id) => id,
            ProjectChoice::Folder(path) => {
                let path = path
                    .to_str()
                    .ok_or_else(|| labels::CREATE_FAILED.to_owned())?;
                dispatch_create_project(
                    &requests,
                    CreateProjectInput {
                        root_path: path.to_owned(),
                    },
                )
                .await
                .map_err(|error| error.to_string())?
                .project
                .id
            }
        };
        let ticket = dispatch_create_just_do_it(
            &requests,
            CreateJustDoItInput {
                project_id,
                title: labels::TITLE.to_owned(),
                provider: provider.clone(),
                creation_key: None,
            },
        )
        .await
        .map_err(|error| error.to_string())?
        .ticket;
        let launched = dispatch_launch_current_stage(
            &requests,
            LaunchCurrentStageInput {
                ticket_id: ticket.id.clone(),
            },
        )
        .await
        .is_ok();
        let saved = !launched || save_last_chat_provider(&requests, &provider).await.is_ok();
        Ok((ticket.id, launched, saved))
    });
    cx.spawn(async move |weak, cx| {
        let result = task.await;
        let _ = weak.update(cx, |shell, cx| {
            let state = &mut shell.just_do_it;
            if state.generation != generation || !state.visible {
                return;
            }
            state.busy = false;
            match result {
                Ok(Ok((ticket, launched, saved))) => {
                    state.visible = false;
                    shell.just_do_it_open = Some(ticket);
                    if !launched {
                        shell.gate_command_message = Some(labels::LAUNCH_FAILED);
                    } else if !saved {
                        shell.gate_command_message = Some(labels::PROVIDER_SAVE_FAILED);
                    }
                }
                Ok(Err(error)) => state.error = Some(error),
                Err(_) => state.error = Some(labels::CREATE_FAILED.to_owned()),
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

fn render(shell: &YachUserInterface, cx: &mut Context<YachUserInterface>) -> impl IntoElement + use<> {
    let state = &shell.just_do_it;
    let mut body = div().flex().flex_col().gap_3();
    if state.loading || state.busy {
        body = body.child(labels::LOADING);
    } else if state.project.is_none() {
        body = body.child(labels::CHOOSE_PROJECT);
        for (index, (id, name)) in state.projects.iter().enumerate() {
            let id = id.clone();
            body = body.child(
                Button::new(("just-do-it-project", index))
                    .label(name.clone())
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.just_do_it.project = Some(ProjectChoice::Existing(id.clone()));
                        if let Some(provider) = shell.just_do_it.preferred.clone() {
                            start(shell, provider, cx);
                        }
                        cx.notify();
                    })),
            );
        }
        body = body.child(
            Button::new("just-do-it-folder")
                .label(labels::CHOOSE_FOLDER)
                .on_click(cx.listener(|shell, _, _, cx| choose_folder(shell, cx))),
        );
    } else {
        body = body.child(labels::CHOOSE_PROVIDER);
        if state.providers.is_empty() {
            body = body.child(labels::NO_PROVIDERS);
        }
        for (index, provider) in state.providers.iter().enumerate() {
            let provider = provider.clone();
            let name = provider.clone();
            body = body.child(
                Button::new(("just-do-it-provider", index))
                    .label(name)
                    .on_click(cx.listener(move |shell, _, _, cx| start(shell, provider.clone(), cx))),
            );
        }
    }
    if let Some(error) = &state.error {
        body = body.child(error.clone());
    }
    if !state.busy {
        body = body.child(
            Button::new("just-do-it-cancel")
                .label(labels::CANCEL)
                .on_click(cx.listener(|shell, _, _, cx| cancel(shell, cx))),
        );
    }
    body
}
