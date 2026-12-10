//! The workspace setup dialog: a project's setup commands and their approval, opened from Manage or
//! lazily when a phase's launch waits on them.

use crate::components::layout;
use gpui::{App, AppContext as _, Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, button::ButtonVariants as _};

use hades::project::{
    ApproveWorkspaceSetupCommandInput, ListWorkspaceSetupInput, SetupFile, SetupHook, WorkspaceSetupCommand,
    dispatch_list_workspace_setup,
};
use hades::ticket::{LaunchCurrentStageInput, ProjectId, TicketError, TicketId, dispatch_launch_current_stage};
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::components::WindowExt as _, crate::labels::project_view as labels,
};

/// Opens the dialog. With `launch`, it lists only the commands still awaiting approval, and approving them
/// launches that ticket's current phase.
pub(crate) fn open(
    window: &mut Window,
    cx: &mut App,
    domains: DomainServices,
    project_id: ProjectId,
    launch: Option<TicketId>,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    if let Some(ticket_id) = &launch {
        tracing::debug!(ticket_id = %ticket_id.0, "Opening workspace setup approval dialog");
    }
    let title = if launch.is_some() {
        labels::SETUP_APPROVAL_TITLE
    } else {
        labels::SETUP_COMMAND
    };
    let editor = cx.new(|_| SetupEditor {
        domains,
        project_id,
        launch,
        commands: Vec::new(),
        loading: true,
        busy: false,
        error: None,
    });
    let weak = editor.downgrade();
    let body = editor.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let weak = weak.clone();
        // Same width as the other Manage modals, such as Build access.
        let width = (window.viewport_size().width - px(48.0)).min(px(960.0));
        dialog
            .title(title)
            .w(width)
            .centered()
            .close_button(false)
            .overlay_closable(false)
            .on_cancel(move |_, _, cx| weak.read_with(cx, |editor, _| !editor.busy).unwrap_or(true))
            .child(body.clone())
    });
    editor.update(cx, |editor, cx| editor.load(cx));
}

/// Retained dialog body listing setup commands for approval.
struct SetupEditor {
    domains: DomainServices,
    project_id: ProjectId,
    launch: Option<TicketId>,
    commands: Vec<WorkspaceSetupCommand>,
    loading: bool,
    busy: bool,
    error: Option<&'static str>,
}

impl SetupEditor {
    /// Approves `approve` (if any), then rereads the project's commands.
    fn run(&mut self, approve: Vec<String>, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        let domains = self.domains.clone();
        let project_id = self.project_id.0.clone();
        let task = domains.runtime.clone().spawn(async move {
            for command in approve {
                domains
                    .project
                    .approve_workspace_setup_command(ApproveWorkspaceSetupCommandInput {
                        project_id: project_id.clone(),
                        command,
                    })
                    .await
                    .map_err(|_| labels::SETUP_APPROVE_FAILED)?;
            }
            dispatch_list_workspace_setup(&domains.requests, ListWorkspaceSetupInput { project_id })
                .await
                .map(|output| output.commands)
                .map_err(|_| labels::SETUP_LOAD_FAILED)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(labels::SETUP_LOAD_FAILED));
            let _ = weak.update(cx, |editor, cx| {
                editor.loading = false;
                editor.busy = false;
                match result {
                    Ok(commands) => editor.commands = commands,
                    Err(error) => editor.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.run(Vec::new(), cx);
    }

    /// Approves every pending command, then launches the waiting phase and closes on success.
    fn approve_and_launch(&mut self, ticket: TicketId, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        let pending = self
            .pending()
            .map(|command| command.command.clone())
            .collect::<Vec<_>>();
        let domains = self.domains.clone();
        let project_id = self.project_id.0.clone();
        let task = domains.runtime.clone().spawn(async move {
            for command in pending {
                domains
                    .project
                    .approve_workspace_setup_command(ApproveWorkspaceSetupCommandInput {
                        project_id: project_id.clone(),
                        command,
                    })
                    .await
                    .map_err(|_| Some(labels::SETUP_APPROVE_FAILED))?;
            }
            match dispatch_launch_current_stage(&domains.requests, LaunchCurrentStageInput { ticket_id: ticket }).await
            {
                Ok(_) => Ok(()),
                // A command appeared or changed meanwhile: show the list again.
                Err(TicketError::SetupNotApproved) => Err(None),
                Err(_) => Err(Some(labels::SETUP_LAUNCH_FAILED)),
            }
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await.unwrap_or(Err(Some(labels::SETUP_LAUNCH_FAILED)));
            let _ = weak.update_in(cx, |editor, window, cx| match result {
                Ok(()) => {
                    editor.busy = false;
                    window.close_dialog(cx);
                }
                Err(None) => editor.load(cx),
                Err(Some(error)) => {
                    editor.load(cx);
                    editor.error = Some(error);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn pending(&self) -> impl Iterator<Item = &WorkspaceSetupCommand> {
        self.commands
            .iter()
            .filter(|command| command.hook != SetupHook::Background && !command.approved)
    }
}

impl Render for SetupEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap_3();
        let shown: Vec<_> = if self.launch.is_some() {
            self.pending().cloned().collect()
        } else {
            self.commands.clone()
        };
        if self.loading {
            body = body.child(layout::loading_line(labels::SETUP_LOADING, cx));
        } else if self.launch.is_some() {
            body = body.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::SETUP_APPROVAL_NOTE),
            );
        } else if shown.is_empty() && self.error.is_none() {
            body = body.child(labels::SETUP_EMPTY);
        }
        for (index, command) in shown.iter().enumerate() {
            let file = match command.file {
                SetupFile::Project => labels::SETUP_PROJECT_FILE,
                SetupFile::Personal => labels::SETUP_PERSONAL_FILE,
            };
            let hook = match command.hook {
                SetupHook::Takeoff => labels::SETUP_TAKEOFF,
                SetupHook::Background => labels::SETUP_BACKGROUND,
                SetupHook::Landing => labels::SETUP_LANDING,
            };
            let state = if command.approved {
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::SETUP_APPROVED)
                    .into_any_element()
            } else if self.launch.is_some() {
                div().into_any_element()
            } else {
                let text = command.command.clone();
                Button::new(("setup-approve", index))
                    .label(labels::SETUP_APPROVE)
                    .outline()
                    .small()
                    .disabled(self.busy || self.loading)
                    .on_click(cx.listener(move |editor, _, _, cx| {
                        if !editor.busy {
                            editor.run(vec![text.clone()], cx);
                        }
                    }))
                    .into_any_element()
            };
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w_0()
                            .child(theme::mono_text(command.command.clone()))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(labels::setup_origin(file, hook)),
                            ),
                    )
                    .child(state),
            );
        }
        if let Some(error) = self.error {
            body = body
                .child(div().text_color(cx.theme().danger).child(error))
                .child(
                    Button::new("setup-retry")
                        .label(labels::SETUP_RETRY)
                        .outline()
                        .small()
                        .disabled(self.busy)
                        .on_click(cx.listener(|editor, _, _, cx| {
                            editor.loading = true;
                            editor.load(cx);
                        })),
                );
        }
        let mut actions = div().flex().justify_end().gap_2();
        match self.launch.clone() {
            Some(ticket) => {
                actions = actions
                    .child(
                        Button::new("setup-cancel")
                            .label(labels::SETUP_CANCEL)
                            .outline()
                            .disabled(self.busy)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("setup-approve-launch")
                            .label(labels::SETUP_APPROVE_AND_LAUNCH)
                            .primary()
                            // After a failed read there is nothing shown to approve; Retry re-reads first.
                            .disabled(self.busy || self.loading || self.error.is_some())
                            .on_click(cx.listener(move |editor, _, window, cx| {
                                if !editor.busy && editor.error.is_none() {
                                    editor.approve_and_launch(ticket.clone(), window, cx);
                                }
                            })),
                    );
            }
            None => {
                actions = actions.child(
                    Button::new("setup-close")
                        .label(labels::SETUP_CLOSE)
                        .outline()
                        .disabled(self.busy)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                );
            }
        }
        body.child(actions)
    }
}
