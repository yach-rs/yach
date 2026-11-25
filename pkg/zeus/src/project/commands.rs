use aves::auth::MachineIssuerId;
use aves::flow::FlowId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use gpui::{Context, Div, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div, prelude::*};
use gpui_kit::component::Disableable as _;
use linkme::distributed_slice;

use crate::application::shell::{YachUserInterface, services::DomainServices};
use crate::commands::{COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, install_handler};
use crate::labels::machines as machine_labels;
use crate::labels::project_view as labels;
use crate::settings::store::Workspace;
use hades::project::{
    BindProjectRootInput, HandOffProjectTaskInput, ListProjectTasksInput, ProjectError, ProjectTaskView,
    dispatch_list_project_routines,
};
use hermes::Scope;
use {
    crate::components::Button, crate::components::Input, crate::components::InputState,
    crate::components::WindowExt as _,
};

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct OpenManage;

#[distributed_slice(COMMANDS)]
static OPEN_MANAGE: &dyn Command = &OpenManage;

impl Command for OpenManage {
    fn id(&self) -> &'static str {
        "yach.project.open-manage"
    }
    fn label(&self) -> &'static str {
        labels::OPEN_MANAGE_COMMAND
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Project
    }
    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        matches!(workspace, Workspace::Dashboard | Workspace::Project | Workspace::Ticket)
            && context.project_id().is_some()
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        _window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let Some(project_id) = context.project_id() {
            shell.open_project_manage(project_id.clone(), cx);
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct OpenTerrain;

#[distributed_slice(COMMANDS)]
static OPEN_TERRAIN: &dyn Command = &OpenTerrain;

impl Command for OpenTerrain {
    fn id(&self) -> &'static str {
        "yach.project.open-terrain"
    }
    fn label(&self) -> &'static str {
        labels::OPEN_TERRAIN_COMMAND
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Project
    }
    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        matches!(workspace, Workspace::Dashboard | Workspace::Project | Workspace::Ticket)
            && context.project_id().is_some()
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        _window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let Some(project_id) = context.project_id() {
            shell.open_project_terrain(project_id.clone(), cx);
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct HandOffTask;

#[distributed_slice(COMMANDS)]
static HAND_OFF_TASK: &dyn Command = &HandOffTask;

impl Command for HandOffTask {
    fn id(&self) -> &'static str {
        "yach.project.hand-off-task"
    }
    fn label(&self) -> &'static str {
        machine_labels::ROUTINE_MOVE_TITLE
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Project
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        let Some(project) = context.project_id() else { return };
        let Some(domains) = shell.domain_services().cloned() else {
            return;
        };
        if window.has_active_dialog(cx) {
            return;
        }
        let project_id = project.0.clone();
        let chooser = cx.new(|_| TaskChooser {
            project_id: project_id.clone(),
            domains: domains.clone(),
            tasks: None,
            machines: Vec::new(),
            selected: None,
            error: None,
            busy: false,
            saved: false,
        });
        let body = chooser.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(machine_labels::ROUTINE_MOVE_TITLE)
                .centered()
                .child(body.clone())
        });
        let weak = chooser.downgrade();
        let requests = domains.requests.clone();
        let store = domains.store.clone();
        let task = domains.runtime.spawn(async move {
            let tasks = store
                .query(Scope::Project, &project_id, "", |requests| {
                    let project_id = project_id.clone();
                    async move { dispatch_list_project_routines(&requests, ListProjectTasksInput { project_id }).await }
                })
                .await
                .map_err(|_| ())?
                .tasks
                .clone();
            let status = dispatch_read_machine_status(&requests, ReadMachineStatusInput {})
                .await
                .map_err(|_| ())?
                .status;
            let machines = status
                .peers
                .admitted_remote_machines
                .iter()
                .filter_map(|id| id.parse::<MachineIssuerId>().ok())
                .collect();
            Ok::<_, ()>((tasks, machines))
        });
        cx.spawn(async move |_, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok((tasks, machines)) => {
                        view.tasks = Some(tasks);
                        view.machines = machines;
                    }
                    Err(()) => view.error = Some(machine_labels::ROUTINE_MOVE_LOAD_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

struct TaskChooser {
    project_id: String,
    domains: DomainServices,
    tasks: Option<Vec<ProjectTaskView>>,
    machines: Vec<MachineIssuerId>,
    selected: Option<FlowId>,
    error: Option<String>,
    busy: bool,
    saved: bool,
}

impl TaskChooser {
    fn choose(&mut self, target: MachineIssuerId, cx: &mut Context<Self>) {
        let Some(task_id) = self.selected else { return };
        if self.busy || self.saved {
            return;
        }
        self.busy = true;
        self.error = None;
        let input = HandOffProjectTaskInput {
            project_id: self.project_id.clone(),
            task_id,
            target,
        };
        let service = self.domains.project.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { service.hand_off_project_task(input).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(Ok(_)) => view.saved = true,
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(machine_labels::OPERATION_INTERRUPTED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for TaskChooser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap_2();
        if self.tasks.is_none() && self.error.is_none() {
            body = body.child(machine_labels::LOADING);
        } else if self.selected.is_none() {
            body = body.child(machine_labels::ROUTINE_MOVE_SELECT);
            if let Some(tasks) = &self.tasks {
                if tasks.is_empty() {
                    body = body.child(machine_labels::ROUTINE_MOVE_EMPTY);
                }
                for (index, task) in tasks.iter().enumerate() {
                    let id = task.flow_id;
                    body = body.child(
                        Button::new(("task-choice", index))
                            .label(task.name.clone())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.selected = Some(id);
                                cx.notify();
                            })),
                    );
                }
            }
        } else {
            body = body.child(machine_labels::ROUTINE_MOVE_MACHINE);
            if self.machines.is_empty() {
                body = body.child(machine_labels::NO_PEERS);
            }
            for (index, machine) in self.machines.iter().cloned().enumerate() {
                let label = machine_labels::peer_label(&machine.to_string());
                body = body.child(
                    Button::new(("task-machine", index))
                        .label(label)
                        .disabled(self.busy || self.saved)
                        .on_click(cx.listener(move |view, _, _, cx| view.choose(machine.clone(), cx))),
                );
            }
        }
        if let Some(error) = &self.error {
            body = body.child(error.clone());
        }
        if self.saved {
            body = body.child(machine_labels::ROUTINE_MOVE_SAVED);
        }
        body
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct OpenExecutionRecords;

#[distributed_slice(COMMANDS)]
static OPEN_EXECUTION_RECORDS: &dyn Command = &OpenExecutionRecords;

impl Command for OpenExecutionRecords {
    fn id(&self) -> &'static str {
        "yach.project.open-execution-records"
    }
    fn label(&self) -> &'static str {
        labels::RECORDS_COMMAND
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Project
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let Some(project_id) = context.project_id() {
            shell.open_project_records(project_id.clone(), window, cx);
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct MoveHere;

#[distributed_slice(COMMANDS)]
static MOVE_HERE: &dyn Command = &MoveHere;

impl Command for MoveHere {
    fn id(&self) -> &'static str {
        "yach.project.move-here"
    }
    fn label(&self) -> &'static str {
        labels::MOVE_HERE
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Project
    }
    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        matches!(workspace, Workspace::Dashboard | Workspace::Project | Workspace::Ticket)
            && context.project_id().is_some()
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        let Some(project_id) = context.project_id() else { return };
        let Some(domains) = shell.domain_services().cloned() else {
            return;
        };
        if window.has_active_dialog(cx) {
            return;
        }
        let project_id = project_id.0.clone();
        let editor = cx.new(|cx| MoveHereDialog {
            input: cx.new(|cx| InputState::new(window, cx)),
            project_id,
            domains,
            error: None,
            busy: false,
            saved: false,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(labels::MOVE_HERE)
                .centered()
                .child(editor.clone())
        });
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

struct MoveHereDialog {
    input: Entity<InputState>,
    project_id: String,
    domains: DomainServices,
    error: Option<ProjectError>,
    busy: bool,
    saved: bool,
}

impl MoveHereDialog {
    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.saved {
            return;
        }
        let root_path = std::path::PathBuf::from(self.input.read(cx).value().to_string());
        let project = self.domains.project.clone();
        let project_id = self.project_id.clone();
        self.busy = true;
        self.error = None;
        let task = self.domains.runtime.spawn(async move {
            project
                .bind_project_root(BindProjectRootInput {
                    project_id,
                    root_path: Some(root_path),
                })
                .await
                .map(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(Ok(())) => view.saved = true,
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(ProjectError::ChannelReceive),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for MoveHereDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(labels::MOVE_HERE_PATH)
            .child(Input::new(&self.input).disabled(self.busy || self.saved));
        if let Some(error) = &self.error {
            body = body.child(error.to_string());
        }
        if self.saved {
            body = body.child(labels::MOVE_HERE_SAVED);
        }
        body.child(
            Button::new("move-here-save")
                .label(labels::MOVE_HERE)
                .disabled(self.busy || self.saved)
                .on_click(cx.listener(|view, _, _, cx| view.submit(cx))),
        )
    }
}

pub(crate) const SHOW_EVERYTHING_ID: &str = "yach.show-everything";

#[distributed_slice(COMMANDS)]
static OPEN_PROJECT_FLYOVER: &dyn Command = &OpenProjectFlyover;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct OpenProjectFlyover;

impl Command for OpenProjectFlyover {
    fn id(&self) -> &'static str {
        crate::project::flyover::OPEN_PROJECT_FLYOVER_ID
    }
    fn label(&self) -> &'static str {
        crate::labels::project_view::OPEN_FLYOVER
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Project
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("secondary-alt-p")
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let Some(project_id) = context.project_id() {
            shell.open_project_flyover(project_id.clone(), window, cx);
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ShowEverything;

#[distributed_slice(COMMANDS)]
static SHOW_EVERYTHING: &dyn Command = &ShowEverything;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct WorkspaceSetup;

#[distributed_slice(COMMANDS)]
static WORKSPACE_SETUP: &dyn Command = &WorkspaceSetup;

impl Command for WorkspaceSetup {
    fn id(&self) -> &'static str {
        "yach.project.workspace-setup"
    }
    fn label(&self) -> &'static str {
        labels::SETUP_COMMAND
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Project
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let Some(project_id) = context.project_id() {
            shell.edit_workspace_setup(project_id.clone(), window, cx);
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

impl Command for ShowEverything {
    fn id(&self) -> &'static str {
        SHOW_EVERYTHING_ID
    }
    fn label(&self) -> &'static str {
        labels::SHOW_EVERYTHING
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Project
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let Some(project_id) = context.project_id() {
            shell.request_sonya(
                crate::application::shell::SonyaRequest::ShowEverything(project_id.clone()),
                window,
                cx,
            );
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}
