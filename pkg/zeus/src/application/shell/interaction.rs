use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use super::app_row::WorkspaceChoice;
use crate::app::queue_desktop_action;
use crate::application::shell::YachUserInterface;
use crate::commands::{
    COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection, install_handler,
};
use crate::labels::profile as profile_labels;
use crate::labels::reports as reports_labels;
use crate::labels::switcher as switcher_labels;
use crate::labels::tray as tray_labels;
use crate::labels::{palette as palette_labels, tickets_commands as ticket_labels};
use {crate::settings::store::Workspace, crate::utils::desktop_action::DesktopAction};

pub(crate) const BACK_TO_PROJECT_ID: &str = "yach.back-to-project";

macro_rules! chat_tab_command {
    ($name:ident, $registration:ident, $id:literal, $label:ident, $shortcut:literal, $navigate:ident) => {
        #[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
        #[action(namespace = yach, no_json)]
        struct $name;

        #[distributed_slice(COMMANDS)]
        static $registration: &dyn Command = &$name;

        impl Command for $name {
            fn id(&self) -> &'static str {
                $id
            }
            fn label(&self) -> &'static str {
                palette_labels::$label
            }
            fn scope(&self) -> CommandScope {
                // Every page with tabs; the shell ignores it where a page has none.
                CommandScope::Global
            }
            fn default_shortcut(&self) -> Option<&'static str> {
                Some($shortcut)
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
                shell.$navigate(window, cx);
            }
            fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
                install_handler::<Self>(root, cx)
            }
        }
    };
}

chat_tab_command!(
    NextChatTab,
    NEXT_CHAT_TAB,
    "yach.chat.next-tab",
    NEXT_CHAT_TAB,
    "ctrl-tab",
    next_chat_tab
);
chat_tab_command!(
    PreviousChatTab,
    PREVIOUS_CHAT_TAB,
    "yach.chat.previous-tab",
    PREVIOUS_CHAT_TAB,
    "ctrl-shift-tab",
    previous_chat_tab
);

#[distributed_slice(COMMANDS)]
static QUIT_APPLICATION: &dyn Command = &QuitApplication;

#[distributed_slice(COMMANDS)]
static NEW_WINDOW: &dyn Command = &NewWindow;

#[distributed_slice(COMMANDS)]
static RESTART_APPLICATION: &dyn Command = &RestartApplication;

#[distributed_slice(COMMANDS)]
static BACK_TO_PROJECT: &dyn Command = &BackToProject;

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
        if shell
            .user_state
            .as_ref()
            .is_some_and(hades::user::UserState::workshop_visible)
        {
            shell.select_workshop(cx);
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
struct NewWindow;

impl Command for NewWindow {
    fn id(&self) -> &'static str {
        tray_labels::NEW_WINDOW_ID
    }

    fn label(&self) -> &'static str {
        tray_labels::NEW_WINDOW_LABEL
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
            subsection: None,
            order: 0,
        })
    }

    fn execute(
        &self,
        _: &mut YachUserInterface,
        _: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        queue_desktop_action(DesktopAction::NewWindow, cx);
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct RestartApplication;

impl Command for RestartApplication {
    fn id(&self) -> &'static str {
        tray_labels::TRAY_MENU_RESTART_ID
    }

    fn label(&self) -> &'static str {
        tray_labels::TRAY_MENU_RESTART_LABEL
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
            subsection: None,
            order: 1,
        })
    }

    fn execute(
        &self,
        _: &mut YachUserInterface,
        _: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        queue_desktop_action(DesktopAction::Restart, cx);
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
            order: 2,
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
