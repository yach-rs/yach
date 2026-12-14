use gpui::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, WeakEntity, Window, div,
    prelude::*,
};

use crate::application::shell::YachUserInterface;
use crate::components::project_store::ProjectStore;
use crate::labels::just_do_it as labels;
use hades::project::ProjectMachineKind;
use hades::ticket::{
    CreateJustDoItInput, LaunchCurrentStageInput, ProjectId, dispatch_create_just_do_it, dispatch_launch_current_stage,
};
use {crate::components::Button, crate::components::WindowExt as _};

#[derive(Default)]
pub(crate) struct State {
    generation: u64,
    visible: bool,
    busy: bool,
    projects: Vec<(String, String)>,
    /// The chosen project's ID; Just do it always runs in an existing project.
    project: Option<String>,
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
    if shell.domain_services().is_none() {
        return;
    }
    shell.dismiss_overlay(cx);
    let state = &mut shell.just_do_it;
    state.generation = state.generation.wrapping_add(1);
    state.visible = true;
    state.busy = false;
    state.error = None;
    state.projects.clear();
    state.project = project.map(|id| id.0);
    if state.project.is_some() {
        start(shell, cx);
        return;
    }
    let projects = ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned());
    match projects {
        Some(Ok(projects)) => {
            state.projects = projects
                .into_iter()
                .filter(|project| !project.archived && project.machine_kind == ProjectMachineKind::UserRepository)
                .map(|project| (project.id, project.name))
                .collect();
        }
        _ => state.error = Some(labels::LOAD_FAILED.to_owned()),
    }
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

fn start(shell: &mut YachUserInterface, cx: &mut Context<YachUserInterface>) {
    let Some(domains) = shell.domain_services().cloned() else {
        return;
    };
    let state = &mut shell.just_do_it;
    let Some(project) = state.project.clone() else { return };
    if state.busy {
        return;
    }
    state.busy = true;
    state.error = None;
    let generation = state.generation;
    let requests = domains.requests.clone();
    let runtime = domains.runtime.clone();
    let creation = runtime.spawn({
        let requests = requests.clone();
        async move {
            dispatch_create_just_do_it(
                &requests,
                CreateJustDoItInput {
                    chat: None,
                    project_id: project,
                    title: labels::TITLE.to_owned(),
                    creation_key: None,
                    work_instruction: None,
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
                    if !state.dialog_open {
                        state.visible = false;
                        shell.gate_command_message = Some(labels::CREATE_FAILED);
                    } else {
                        state.project = None;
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
            async move { dispatch_launch_current_stage(&requests, LaunchCurrentStageInput { ticket_id }).await }
        });
        let shown = weak
            .update(cx, |shell, cx| {
                let state = &mut shell.just_do_it;
                if state.generation != generation || !state.visible {
                    return false;
                }
                state.busy = false;
                state.visible = false;
                shell.just_do_it_open = Some(ticket);
                cx.notify();
                true
            })
            .unwrap_or(false);
        if matches!(launch.await, Ok(Ok(_))) || !shown {
            return;
        }
        let _ = weak.update(cx, |shell, cx| {
            shell.gate_command_message = Some(labels::LAUNCH_FAILED);
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

fn render(shell: &YachUserInterface, cx: &mut Context<YachUserInterface>) -> impl IntoElement + use<> {
    let state = &shell.just_do_it;
    let mut body = div().flex().flex_col().gap_3();
    if state.busy {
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
                        start(shell, cx);
                    })),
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
