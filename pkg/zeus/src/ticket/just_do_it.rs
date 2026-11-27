use std::rc::Rc;

use corv::{ListProvidersInput, dispatch_list_providers};
use gpui::{
    App, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, WeakEntity, Window, div,
    prelude::*,
};

use crate::application::shell::YachUserInterface;
use crate::components::project_store::ProjectStore;
use crate::labels::just_do_it as labels;
use hades::project::ProjectMachineKind;
use hades::ticket::{
    CreateJustDoItInput, LaunchCurrentStageInput, ProjectId, dispatch_create_just_do_it, dispatch_launch_current_stage,
};
use hades::utils::config::{load_last_chat_provider, save_last_chat_provider};
use {crate::components::Button, crate::components::WindowExt as _};

/// Result of a dashboard-seeded provider selection and launch.
pub(crate) enum SeededOutcome {
    Cancelled,
    Failed(String),
    Created { launch_error: Option<String> },
}

/// Completion is delivered on the UI thread, including cancellation.
pub(crate) type SeededCompletion = Rc<dyn Fn(SeededOutcome, &mut App)>;

/// Instruction and completion for a dashboard-seeded submission.
pub(crate) struct Seed {
    pub(crate) title: String,
    pub(crate) instruction: String,
    pub(crate) creation_key: String,
    pub(crate) completion: SeededCompletion,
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
    /// The chosen project's ID; Just do it always runs in an existing project.
    project: Option<String>,
    error: Option<String>,
    dialog_open: bool,
    seed: Option<Seed>,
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
    begin_inner(shell, project, None, window, cx);
}

/// Opens the existing provider picker for an instruction-bearing submission.
pub(crate) fn begin_seeded(
    shell: &mut YachUserInterface,
    project: ProjectId,
    seed: Seed,
    window: &mut Window,
    cx: &mut Context<YachUserInterface>,
) {
    begin_inner(shell, Some(project), Some(seed), window, cx);
}

fn begin_inner(
    shell: &mut YachUserInterface,
    project: Option<ProjectId>,
    seed: Option<Seed>,
    window: &mut Window,
    cx: &mut Context<YachUserInterface>,
) {
    if shell.just_do_it.visible || window.has_active_dialog(cx) {
        if let Some(seed) = seed {
            (seed.completion)(SeededOutcome::Cancelled, cx);
        }
        return;
    }
    let Some(domains) = shell.domain_services().cloned() else {
        if let Some(seed) = seed {
            (seed.completion)(SeededOutcome::Cancelled, cx);
        }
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
    state.project = project.map(|id| id.0);
    state.dialog_open = true;
    state.seed = seed;
    let shell_entity = cx.entity().clone();
    let body: Entity<DialogBody> = cx.new(|cx| DialogBody {
        shell: shell_entity.downgrade(),
        _observe: cx.observe(&shell_entity, |_, _, cx| cx.notify()),
    });
    let weak = shell_entity.downgrade();
    window.open_dialog(cx, move |dialog, _, _| {
        let weak = weak.clone();
        dialog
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
    let projects = ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned());
    // The Discuss bridge holds the installed providers.
    let providers = shell
        .ticket_session_inputs
        .as_ref()
        .and_then(|(bridge, _)| bridge.installed_providers());
    let task = domains.runtime.spawn(async move {
        let projects = projects.ok_or(())??;
        let providers = providers.ok_or(())?;
        let preferred = load_last_chat_provider(&requests).await.map_err(|_| ())?;
        Ok::<_, ()>((
            // Agent projects (Sonya's own) are not places the user does work.
            projects
                .into_iter()
                .filter(|project| project.machine_kind == ProjectMachineKind::UserRepository)
                .map(|project| (project.id, project.name))
                .collect(),
            providers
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
    if let Some(seed) = shell.just_do_it.seed.take() {
        (seed.completion)(SeededOutcome::Cancelled, cx);
    }
    cx.notify();
}

pub(crate) fn sync_dialog(shell: &mut YachUserInterface, window: &mut Window, cx: &mut Context<YachUserInterface>) {
    if !shell.just_do_it.visible && shell.just_do_it.dialog_open {
        shell.just_do_it.dialog_open = false;
        window.close_dialog(cx);
    }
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
    let title = state
        .seed
        .as_ref()
        .map(|seed| seed.title.clone())
        .unwrap_or_else(|| labels::TITLE.to_owned());
    let instruction = state.seed.as_ref().map(|seed| seed.instruction.clone());
    let creation_key = state.seed.as_ref().map(|seed| seed.creation_key.clone());
    let requests = domains.requests.clone();
    let runtime = domains.runtime.clone();
    let creation = runtime.spawn({
        let requests = requests.clone();
        let provider = provider.clone();
        async move {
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
            dispatch_create_just_do_it(
                &requests,
                CreateJustDoItInput {
                    project_id: project,
                    title,
                    creation_key,
                    work_instruction: instruction,
                },
            )
            .await
            .map(|output| output.ticket.id)
            .map_err(|error| error.to_string())
        }
    });
    cx.spawn(async move |weak, cx| {
        let created = creation
            .await
            .unwrap_or_else(|_| Err(labels::CREATE_FAILED.to_owned()));
        let ticket = match created {
            Ok(ticket) => ticket,
            Err(error) => {
                let _ = weak.update(cx, |shell, cx| {
                    let state = &mut shell.just_do_it;
                    if state.generation != generation || !state.visible {
                        return;
                    }
                    state.busy = false;
                    if let Some(seed) = state.seed.take() {
                        state.visible = false;
                        (seed.completion)(SeededOutcome::Failed(error), cx);
                    } else {
                        state.error = Some(error);
                    }
                    cx.notify();
                });
                return;
            }
        };
        // The launch continues behind the open ticket; the dialog only waits for the ticket to exist.
        let launch = runtime.spawn({
            let ticket_id = ticket.clone();
            async move {
                let launch_error = dispatch_launch_current_stage(&requests, LaunchCurrentStageInput { ticket_id })
                    .await
                    .err()
                    .map(|error| error.to_string());
                let saved = launch_error.is_some() || save_last_chat_provider(&requests, &provider).await.is_ok();
                (launch_error, saved)
            }
        });
        let shown = weak
            .update(cx, |shell, cx| {
                let state = &mut shell.just_do_it;
                if state.generation != generation || !state.visible {
                    return None;
                }
                state.busy = false;
                state.visible = false;
                let seed = state.seed.take();
                shell.just_do_it_open = Some(ticket);
                cx.notify();
                Some(seed)
            })
            .ok()
            .flatten();
        let (launch_error, saved) = launch
            .await
            .unwrap_or_else(|_| (Some(labels::LAUNCH_FAILED.to_owned()), true));
        let Some(seed) = shown else { return };
        let _ = weak.update(cx, |shell, cx| {
            if launch_error.is_some() {
                shell.gate_command_message = Some(labels::LAUNCH_FAILED);
            } else if !saved {
                shell.gate_command_message = Some(labels::PROVIDER_SAVE_FAILED);
            }
            if let Some(seed) = seed {
                (seed.completion)(SeededOutcome::Created { launch_error }, cx);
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
                        shell.just_do_it.project = Some(id.clone());
                        if let Some(provider) = shell.just_do_it.preferred.clone() {
                            start(shell, provider, cx);
                        }
                        cx.notify();
                    })),
            );
        }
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
