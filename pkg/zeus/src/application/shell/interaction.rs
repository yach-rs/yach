use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use super::workspace::Workspace as ShellWorkspace;
use crate::app::queue_desktop_action;
use crate::application::shell::YachUserInterface;
use crate::commands::{COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, install_handler};
use crate::labels::profile as profile_labels;
use crate::labels::reports as reports_labels;
use crate::labels::switcher as switcher_labels;
use crate::labels::tray as tray_labels;
use crate::labels::{palette as palette_labels, tickets_commands as ticket_labels};
use crate::reports::Report;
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
static SHOW_TERMINAL: &dyn Command = &ShowTerminal;
#[distributed_slice(COMMANDS)]
static SHOW_MYSELF: &dyn Command = &ShowMyself;
#[distributed_slice(COMMANDS)]
static SHOW_WORKSHOP: &dyn Command = &ShowWorkshop;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ToggleWorkshopChat;

#[distributed_slice(COMMANDS)]
static TOGGLE_WORKSHOP_CHAT: &dyn Command = &ToggleWorkshopChat;

impl Command for ToggleWorkshopChat {
    fn id(&self) -> &'static str {
        "yach.workshop.toggle-chat"
    }
    fn label(&self) -> &'static str {
        crate::labels::workshop::TOGGLE_CHAT
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Workspaces(&[Workspace::Workshop])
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
        _: CommandContext,
        _: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let Some(page) = &shell.workshop {
            page.update(cx, |page, cx| page.toggle_researcher_chat(cx));
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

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
        shell.select_project_collection(cx);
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

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct OpenReportsMenu(Option<Report>);

#[distributed_slice(COMMANDS)]
static OPEN_REPORTS_MENU: &dyn Command = &OpenReportsMenu(None);

impl Command for OpenReportsMenu {
    fn id(&self) -> &'static str {
        match self.0 {
            None => "yach.dashboard.open-reports-menu",
            Some(Report::UsageByWork) => "yach.reports.usage-by-work",
            Some(Report::UsageByProvider) => "yach.reports.usage-by-provider",
            Some(Report::AllowanceBurn) => "yach.reports.allowance-burn",
            Some(Report::AllowancePace) => "yach.reports.allowance-pace",
            Some(Report::Velocity) => "yach.reports.velocity",
        }
    }

    fn label(&self) -> &'static str {
        self.0.map_or(reports_labels::OPEN_MENU, Report::label)
    }

    fn subcommands(&self) -> &'static [&'static dyn Command] {
        static CHOICES: [&dyn Command; Report::ALL.len()] = [
            &OpenReportsMenu(Some(Report::UsageByWork)),
            &OpenReportsMenu(Some(Report::UsageByProvider)),
            &OpenReportsMenu(Some(Report::AllowanceBurn)),
            &OpenReportsMenu(Some(Report::AllowancePace)),
            &OpenReportsMenu(Some(Report::Velocity)),
        ];
        if self.0.is_none() { &CHOICES } else { &[] }
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }

    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }

    fn menu(&self) -> Option<MenuPlacement> {
        self.0.is_none().then_some(MenuPlacement {
            section: MenuSection::View,
            subsection: None,
            order: 50,
        })
    }

    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if shell.workspace != ShellWorkspace::Dashboard {
            shell.select_workspace(ShellWorkspace::Dashboard, cx);
        }
        shell.dashboard.update(cx, |dashboard, cx| match self.0 {
            Some(report) => dashboard.show_report(report, window, cx),
            None => dashboard.open_reports_menu(window, cx),
        });
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

/// A keyboard command over the shown page: its id, label, scope, default and alternate keys, and what it does.
macro_rules! page_command {
    (
        $name:ident, $registration:ident, $id:literal, $label:ident, $scope:expr, $shortcut:literal, $alternate:expr,
        |$shell:ident, $window:ident, $cx:ident| $body:expr
    ) => {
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
                $scope
            }
            fn default_shortcut(&self) -> Option<&'static str> {
                Some($shortcut)
            }
            fn alternate_shortcut(&self) -> Option<&'static str> {
                $alternate
            }
            fn menu(&self) -> Option<MenuPlacement> {
                None
            }
            fn execute(
                &self,
                $shell: &mut YachUserInterface,
                _: CommandContext,
                $window: &mut Window,
                $cx: &mut Context<YachUserInterface>,
            ) {
                $body
            }
            fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
                install_handler::<Self>(root, cx)
            }
        }
    };
}

const TICKET_LISTS: CommandScope = CommandScope::Workspaces(&[Workspace::Dashboard, Workspace::Project]);

page_command!(
    NextTicket,
    NEXT_TICKET,
    "yach.ticket-list.next",
    NEXT_TICKET,
    TICKET_LISTS,
    "down",
    Some("j"),
    |shell, _window, cx| shell.move_ticket_selection(1, cx)
);
page_command!(
    PreviousTicket,
    PREVIOUS_TICKET,
    "yach.ticket-list.previous",
    PREVIOUS_TICKET,
    TICKET_LISTS,
    "up",
    Some("k"),
    |shell, _window, cx| shell.move_ticket_selection(-1, cx)
);
page_command!(
    OpenSelectedTicket,
    OPEN_SELECTED_TICKET,
    "yach.ticket-list.open",
    OPEN_SELECTED_TICKET,
    TICKET_LISTS,
    "enter",
    None,
    |shell, _window, cx| shell.open_selected_ticket(false, cx)
);
page_command!(
    OpenSelectedTicketFlyover,
    OPEN_SELECTED_TICKET_FLYOVER,
    "yach.ticket-list.open-flyover",
    OPEN_SELECTED_TICKET_FLYOVER,
    TICKET_LISTS,
    "shift-enter",
    None,
    |shell, _window, cx| shell.open_selected_ticket(true, cx)
);
page_command!(
    OpenSelectedProject,
    OPEN_SELECTED_PROJECT,
    "yach.dashboard.open-selected-project",
    OPEN_SELECTED_PROJECT,
    CommandScope::Workspaces(&[Workspace::Dashboard]),
    "secondary-o",
    None,
    |shell, _window, cx| shell.open_selected_project(cx)
);
page_command!(
    GoToDashboard,
    GO_TO_DASHBOARD,
    "yach.go-to-dashboard",
    GO_TO_DASHBOARD,
    CommandScope::Workspaces(&[Workspace::Project, Workspace::Ticket]),
    "secondary-shift-d",
    None,
    |shell, _window, cx| shell.select_workspace(ShellWorkspace::Dashboard, cx)
);
page_command!(
    NextAgent,
    NEXT_AGENT,
    "yach.chat.next-agent",
    NEXT_AGENT,
    CommandScope::Workspaces(&[Workspace::Chat]),
    "secondary-.",
    None,
    |shell, _window, cx| shell.cycle_chat_agent(1, cx)
);
page_command!(
    PreviousAgent,
    PREVIOUS_AGENT,
    "yach.chat.previous-agent",
    PREVIOUS_AGENT,
    CommandScope::Workspaces(&[Workspace::Chat]),
    "secondary-shift-.",
    None,
    |shell, _window, cx| shell.cycle_chat_agent(-1, cx)
);
page_command!(
    CloseChatTab,
    CLOSE_CHAT_TAB,
    "yach.chat.close-tab",
    CLOSE_CHAT_TAB,
    CommandScope::Workspaces(&[Workspace::Chat]),
    "secondary-w",
    None,
    |shell, window, cx| shell.close_chat_tab(window, cx)
);
