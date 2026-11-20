use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use crate::application_runtime::Workspace;
use crate::application_ui::commands::{
    BACK_TO_PROJECT_ID, COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection,
    install_handler,
};
use crate::application_ui::labels::my_day as my_day_labels;
use crate::application_ui::labels::profile as profile_labels;
use crate::application_ui::labels::reports as reports_labels;
use crate::application_ui::labels::switcher as switcher_labels;
use crate::application_ui::labels::{chat as labels, palette as palette_labels, tickets_commands as ticket_labels};
use crate::application_ui::overlays::coordinator::Overlay;
use crate::application_ui::overlays::workspace_selector::WorkspaceChoice;
use crate::application_ui::shell::YachUserInterface;

#[distributed_slice(COMMANDS)]
static START_NEW_SESSION: &dyn Command = &StartNewSession;

#[distributed_slice(COMMANDS)]
static QUIT_APPLICATION: &dyn Command = &QuitApplication;

#[distributed_slice(COMMANDS)]
static BACK_TO_PROJECT: &dyn Command = &BackToProject;

#[distributed_slice(COMMANDS)]
static OPEN_PROJECT_FLYOVER: &dyn Command = &OpenProjectFlyover;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct OpenProjectFlyover;

impl Command for OpenProjectFlyover {
    fn id(&self) -> &'static str {
        crate::ticket_ui::OPEN_PROJECT_FLYOVER_ID
    }
    fn label(&self) -> &'static str {
        crate::application_ui::labels::project_view::OPEN_FLYOVER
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

#[distributed_slice(COMMANDS)]
static SHOW_MACHINE: &dyn Command = &ShowMachine;
#[distributed_slice(COMMANDS)]
static SHOW_CHAT: &dyn Command = &ShowChat;
#[distributed_slice(COMMANDS)]
static SHOW_AGENTS: &dyn Command = &ShowAgents;
#[distributed_slice(COMMANDS)]
static SHOW_TERMINAL: &dyn Command = &ShowTerminal;
#[distributed_slice(COMMANDS)]
static SHOW_MYSELF: &dyn Command = &ShowMyself;
#[distributed_slice(COMMANDS)]
static SHOW_REPORTS: &dyn Command = &ShowReports;
#[distributed_slice(COMMANDS)]
static SHOW_WORKSHOP: &dyn Command = &ShowWorkshop;
#[distributed_slice(COMMANDS)]
static TOGGLE_MY_DAY: &dyn Command = &ToggleMyDay;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ShowMachine;

impl Command for ShowMachine {
    fn id(&self) -> &'static str {
        "yach.show-machine-projects"
    }
    fn label(&self) -> &'static str {
        switcher_labels::SELECT_MACHINE
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("ctrl-1")
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.select_project_collection(WorkspaceChoice::Machine, cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ShowChat;

impl Command for ShowChat {
    fn id(&self) -> &'static str {
        "yach.show-chat"
    }
    fn label(&self) -> &'static str {
        switcher_labels::SELECT_CHAT
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("ctrl-2")
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.select_chat(cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ShowAgents;

impl Command for ShowAgents {
    fn id(&self) -> &'static str {
        "yach.show-agent-projects"
    }
    fn label(&self) -> &'static str {
        switcher_labels::SELECT_AGENTS
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("ctrl-4")
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.select_project_collection(WorkspaceChoice::Agents, cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ShowTerminal;

impl Command for ShowTerminal {
    fn id(&self) -> &'static str {
        "yach.show-terminal"
    }
    fn label(&self) -> &'static str {
        switcher_labels::SELECT_TERMINAL
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("ctrl-3")
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.select_terminal(cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ShowMyself;

impl Command for ShowMyself {
    fn id(&self) -> &'static str {
        "yach.show-myself"
    }
    fn label(&self) -> &'static str {
        profile_labels::OPEN_MY_PROFILE
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("ctrl-7")
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.select_myself(window, cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ShowWorkshop;

impl Command for ShowWorkshop {
    fn id(&self) -> &'static str {
        "yach.show-workshop"
    }
    fn label(&self) -> &'static str {
        switcher_labels::SELECT_WORKSHOP
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("ctrl-5")
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if shell
            .user_state
            .as_ref()
            .is_some_and(crate::user::UserState::workshop_visible)
        {
            shell.open_workshop(None, cx);
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ShowReports;

impl Command for ShowReports {
    fn id(&self) -> &'static str {
        "yach.show-reports"
    }
    fn label(&self) -> &'static str {
        reports_labels::SHOW_REPORTS_LABEL
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("ctrl-6")
    }
    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::View,
            subsection: Some(MenuSubsection::Commands),
            order: 1,
        })
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.select_reports(cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ToggleMyDay;

impl Command for ToggleMyDay {
    fn id(&self) -> &'static str {
        "yach.toggle-my-day"
    }
    fn label(&self) -> &'static str {
        my_day_labels::TOGGLE
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("secondary-j")
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.toggle_overlay(Overlay::MyDay, window, cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct StartNewSession;

impl Command for StartNewSession {
    fn id(&self) -> &'static str {
        "yach.start-new-session"
    }

    fn label(&self) -> &'static str {
        labels::NEW_SESSION
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }

    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }

    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::File,
            subsection: Some(MenuSubsection::Commands),
            order: 0,
        })
    }

    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.start_new_session(window, cx);
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct QuitApplication;

impl Command for QuitApplication {
    fn id(&self) -> &'static str {
        "yach.quit"
    }

    fn label(&self) -> &'static str {
        palette_labels::QUIT_APPLICATION
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }

    fn default_shortcut(&self) -> Option<&'static str> {
        Some("secondary-q")
    }

    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::File,
            subsection: None,
            order: 0,
        })
    }

    fn execute(
        &self,
        _shell: &mut YachUserInterface,
        _: CommandContext,
        _window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        cx.quit();
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct BackToProject;

impl Command for BackToProject {
    fn id(&self) -> &'static str {
        BACK_TO_PROJECT_ID
    }

    fn label(&self) -> &'static str {
        ticket_labels::BACK_TO_PROJECT
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Workspaces(&[Workspace::Ticket])
    }

    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        workspace == Workspace::Ticket && context.project_id().is_some() && context.ticket_id().is_some()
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
        if let CommandContext::Ticket { project_id, .. } = context {
            shell.back_to_project(project_id, window, cx);
        }
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}
