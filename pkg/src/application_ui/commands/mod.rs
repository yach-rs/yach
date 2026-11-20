//! Compiled-in command contracts and decentralized registration.

pub(crate) mod just_do_it;
mod project;
pub(crate) mod ticket;

use crate::application_ui::labels::project_view as project_labels;

use gpui::{Action, App, Context, Div, InteractiveElement, Window};
use linkme::distributed_slice;

use super::shell::YachUserInterface;
use crate::application_runtime::Workspace;
use crate::ticket::{ProjectId, TicketId};
use crate::utils::error::YachError;

#[distributed_slice]
pub(crate) static COMMANDS: [&'static dyn Command];

pub(crate) const BACK_TO_PROJECT_ID: &str = "yach.back-to-project";
pub(crate) const SHOW_EVERYTHING_ID: &str = "yach.show-everything";

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ShowEverything;

#[distributed_slice(COMMANDS)]
static SHOW_EVERYTHING: &dyn Command = &ShowEverything;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct EditCaches;

#[distributed_slice(COMMANDS)]
static EDIT_CACHES: &dyn Command = &EditCaches;

impl Command for EditCaches {
    fn id(&self) -> &'static str {
        "yach.project.edit-caches"
    }
    fn label(&self) -> &'static str {
        project_labels::CACHE_COMMAND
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
            shell.edit_project_caches(project_id.clone(), window, cx);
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
        project_labels::SHOW_EVERYTHING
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
                super::shell::SonyaRequest::ShowEverything(project_id.clone()),
                window,
                cx,
            );
        }
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CommandScope {
    Global,
    Workspaces(&'static [Workspace]),
    Project,
    Ticket,
}

/// Typed invocation context supplied by the active Project or Ticket workspace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CommandContext {
    None,
    Project(ProjectId),
    Ticket {
        ticket_id: TicketId,
        project_id: ProjectId,
        gate_controls: Option<ticket::GateControls>,
    },
}

impl CommandContext {
    pub(crate) fn project_id(&self) -> Option<&ProjectId> {
        match self {
            Self::None => None,
            Self::Project(project_id) | Self::Ticket { project_id, .. } => Some(project_id),
        }
    }

    pub(crate) fn ticket_id(&self) -> Option<&TicketId> {
        match self {
            Self::Ticket { ticket_id, .. } => Some(ticket_id),
            Self::None | Self::Project(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MenuPlacement {
    pub(crate) section: MenuSection,
    pub(crate) subsection: Option<MenuSubsection>,
    pub(crate) order: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MenuSection {
    File,
    View,
    Tools,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MenuSubsection {
    Preferences,
    Shortcuts,
    Commands,
}

/// A compiled-in command with stable identity and typed invocation context.
pub(crate) trait Command: Action + Sync {
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;
    fn scope(&self) -> CommandScope;
    fn default_shortcut(&self) -> Option<&'static str>;
    fn menu(&self) -> Option<MenuPlacement>;
    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        match self.scope() {
            CommandScope::Global => true,
            CommandScope::Workspaces(workspaces) => workspaces.contains(&workspace),
            CommandScope::Project => {
                matches!(workspace, Workspace::Project | Workspace::Ticket)
                    && matches!(context, CommandContext::Project(_) | CommandContext::Ticket { .. })
            }
            CommandScope::Ticket => workspace == Workspace::Ticket && matches!(context, CommandContext::Ticket { .. }),
        }
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    );
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div;
    fn action(&self) -> Box<dyn Action> {
        self.boxed_clone()
    }
    fn dispatch(&self, window: &mut Window, cx: &mut App) {
        window.dispatch_action(self.action(), cx);
    }
}

pub(crate) fn install_handler<C: Command>(root: Div, cx: &mut Context<YachUserInterface>) -> Div {
    root.on_action(cx.listener(|shell, action: &C, window, cx| {
        let requested = shell
            .take_pending_command_context()
            .unwrap_or_else(|| shell.command_context());
        let current = shell.command_context();
        let context = match (&requested, &current) {
            (
                CommandContext::Ticket {
                    ticket_id, project_id, ..
                },
                CommandContext::Ticket {
                    ticket_id: active,
                    project_id: active_project,
                    ..
                },
            ) if ticket_id == active && project_id == active_project => current,
            (CommandContext::Ticket { .. }, _) => return,
            _ => requested,
        };
        if action.available(shell.binding_workspace(), &context) {
            action.execute(shell, context, window, cx);
        } else if action.id() == ticket::APPROVE_ID {
            shell.gate_command_message = Some(match context {
                CommandContext::Ticket {
                    gate_controls: Some(controls),
                    ..
                } => controls
                    .approve_reason
                    .unwrap_or(crate::application_ui::labels::tickets_commands::UNAVAILABLE),
                _ => crate::application_ui::labels::tickets_commands::LOAD_FAILED,
            });
            cx.notify();
        }
    }))
}

/// Validates registrations before the native application proceeds to window creation.
pub(crate) fn validate_registry() -> Result<(), YachError> {
    validate_commands(&COMMANDS)
}

/// Dispatches a command by stable ID from the compiled registry.
pub(crate) fn dispatch_registered_command(id: &str, window: &mut Window, cx: &mut App) -> bool {
    let Some(command) = registered_command(id) else {
        return false;
    };
    command.dispatch(window, cx);
    true
}

/// Resolves a stable identity against the command registry.
pub(crate) fn registered_command(id: &str) -> Option<&'static dyn Command> {
    COMMANDS.iter().copied().find(|command| command.id() == id)
}

fn validate_commands(commands: &[&'static dyn Command]) -> Result<(), YachError> {
    for (index, command) in commands.iter().enumerate() {
        if commands[..index]
            .iter()
            .any(|prior| prior.id() == command.id())
        {
            return Err(YachError::DuplicateCommandId(command.id()));
        }
    }
    Ok(())
}

/// Returns commands available for the workspace and its active typed context.
pub(crate) fn available_in(workspace: Workspace, context: &CommandContext) -> Vec<&'static dyn Command> {
    available_in_commands(&COMMANDS, workspace, context)
}

fn available_in_commands(
    commands: &[&'static dyn Command],
    workspace: Workspace,
    context: &CommandContext,
) -> Vec<&'static dyn Command> {
    commands
        .iter()
        .copied()
        .filter(|command| command.available(workspace, context))
        .collect()
}

/// Orders placed commands by precedence, then localized label and stable ID.
pub(crate) fn ordered_menu_commands() -> Vec<&'static dyn Command> {
    ordered_menu_commands_from(&COMMANDS)
}

fn ordered_menu_commands_from(commands: &[&'static dyn Command]) -> Vec<&'static dyn Command> {
    let mut commands = commands
        .iter()
        .copied()
        .filter(|command| command.menu().is_some())
        .collect::<Vec<_>>();
    commands.sort_by(|left, right| {
        let left_menu = left.menu().expect("filtered menu placement");
        let right_menu = right.menu().expect("filtered menu placement");
        (
            left_menu.section as u8,
            left_menu.subsection.map(|value| value as u8),
            left_menu.order,
            left.label(),
            left.id(),
        )
            .cmp(&(
                right_menu.section as u8,
                right_menu.subsection.map(|value| value as u8),
                right_menu.order,
                right.label(),
                right.id(),
            ))
    });
    commands
}

#[cfg(test)]
mod test {
    use gpui::{Action, Context, Div, Window};

    use crate::application_runtime::Workspace;
    use crate::application_ui::labels::palette;

    use super::*;

    #[derive(Clone, Debug, PartialEq, Action)]
    #[action(namespace = yach_test, no_json)]
    struct MockCommand {
        id: &'static str,
        label: &'static str,
        scope: CommandScope,
        menu: Option<MenuPlacement>,
    }

    impl Command for MockCommand {
        fn id(&self) -> &'static str {
            self.id
        }
        fn label(&self) -> &'static str {
            self.label
        }
        fn scope(&self) -> CommandScope {
            self.scope
        }
        fn default_shortcut(&self) -> Option<&'static str> {
            None
        }
        fn menu(&self) -> Option<MenuPlacement> {
            self.menu
        }
        fn execute(
            &self,
            _shell: &mut YachUserInterface,
            _: CommandContext,
            _window: &mut Window,
            _cx: &mut Context<YachUserInterface>,
        ) {
        }
        fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
            install_handler::<Self>(root, cx)
        }
    }

    static GLOBAL: MockCommand = MockCommand {
        id: "mock.global",
        label: "Global",
        scope: CommandScope::Global,
        menu: None,
    };
    static READ_ONLY: MockCommand = MockCommand {
        id: "mock.read",
        label: "Read",
        scope: CommandScope::Workspaces(&[Workspace::Dashboard]),
        menu: None,
    };
    static ORDER_LATE: MockCommand = MockCommand {
        id: "mock.z",
        label: "Same",
        scope: CommandScope::Global,
        menu: Some(MenuPlacement {
            section: MenuSection::Tools,
            subsection: Some(MenuSubsection::Commands),
            order: 2,
        }),
    };
    static ORDER_LABEL: MockCommand = MockCommand {
        id: "mock.a",
        label: "Alpha",
        scope: CommandScope::Global,
        menu: Some(MenuPlacement {
            section: MenuSection::Tools,
            subsection: Some(MenuSubsection::Commands),
            order: 1,
        }),
    };
    static ORDER_ID: MockCommand = MockCommand {
        id: "mock.b",
        label: "Alpha",
        scope: CommandScope::Global,
        menu: Some(MenuPlacement {
            section: MenuSection::Tools,
            subsection: Some(MenuSubsection::Commands),
            order: 1,
        }),
    };
    static NO_MENU: MockCommand = MockCommand {
        id: "mock.none",
        label: "None",
        scope: CommandScope::Global,
        menu: None,
    };

    #[test]
    fn compiled_catalog_contains_unique_stable_ids() {
        let ids = COMMANDS
            .iter()
            .map(|command| command.id())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 33);
        for id in [
            "yach.start-new-session",
            "yach.just-do-it",
            "yach.open-settings",
            "yach.open-keyboard-shortcuts",
            "yach.open-command-palette",
            "yach.toggle-bird-menu",
            "yach.quit",
            "yach.back-to-project",
            "yach.show-everything",
            "yach.show-myself",
            "yach.show-chat",
            "yach.show-workshop",
            "yach.toggle-my-day",
            "yach.show-terminal",
            "yach.show-reports",
            "yach.project.edit-caches",
            "yach.project.open-execution-records",
            "yach.project.open-manage",
            "yach.project.open-terrain",
            "yach.project.move-here",
            "yach.project.hand-off-task",
            "yach.ticket.approve",
            "yach.ticket.decline",
            "yach.ticket.override",
            "yach.ticket.move-to",
            "yach.ticket.share",
        ] {
            assert_eq!(ids.iter().filter(|candidate| **candidate == id).count(), 1, "{id}");
        }
        let start_new_session = COMMANDS
            .iter()
            .find(|command| command.id() == "yach.start-new-session")
            .expect("the Start new session command should be registered");
        assert_eq!(start_new_session.scope(), CommandScope::Global);
        assert_eq!(
            start_new_session.menu(),
            Some(MenuPlacement {
                section: MenuSection::File,
                subsection: Some(MenuSubsection::Commands),
                order: 0,
            })
        );
        let bird_menu = COMMANDS
            .iter()
            .find(|command| command.id() == "yach.toggle-bird-menu")
            .expect("the bird menu command should be registered");
        assert_eq!(bird_menu.default_shortcut(), Some("secondary-m"));
        assert_eq!(bird_menu.label(), palette::TOGGLE_BIRD_MENU);
        assert_eq!(
            bird_menu.menu(),
            Some(MenuPlacement {
                section: MenuSection::View,
                subsection: Some(MenuSubsection::Commands),
                order: 0,
            })
        );
        let quit = COMMANDS
            .iter()
            .find(|command| command.id() == "yach.quit")
            .expect("the quit command should be registered");
        assert_eq!(quit.default_shortcut(), Some("secondary-q"));
        assert_eq!(quit.scope(), CommandScope::Global);
        assert_eq!(quit.label(), palette::QUIT_APPLICATION);
        assert_eq!(
            quit.menu(),
            Some(MenuPlacement {
                section: MenuSection::File,
                subsection: None,
                order: 0,
            })
        );
        assert!(validate_registry().is_ok());
    }

    #[test]
    fn validation_rejects_duplicate_ids_in_an_isolated_catalog() {
        static DUPLICATE: MockCommand = MockCommand {
            id: "mock.global",
            label: "Duplicate",
            scope: CommandScope::Global,
            menu: None,
        };
        let commands: [&'static dyn Command; 2] = [&GLOBAL, &DUPLICATE];
        assert!(matches!(
            validate_commands(&commands),
            Err(crate::utils::error::YachError::DuplicateCommandId("mock.global"))
        ));
    }

    #[test]
    fn workspace_filter_keeps_global_and_matching_scoped_commands() {
        let commands: [&'static dyn Command; 2] = [&GLOBAL, &READ_ONLY];
        assert_eq!(
            available_in_commands(&commands, Workspace::Dashboard, &CommandContext::None)
                .iter()
                .map(|command| command.id())
                .collect::<Vec<_>>(),
            ["mock.global", "mock.read"]
        );
        assert_eq!(
            available_in_commands(&commands, Workspace::Chat, &CommandContext::None)
                .iter()
                .map(|command| command.id())
                .collect::<Vec<_>>(),
            ["mock.global"]
        );
        assert_eq!(
            available_in(Workspace::Global, &CommandContext::None)
                .iter()
                .filter(|command| command.scope() == CommandScope::Global)
                .count(),
            COMMANDS
                .iter()
                .filter(|command| command.scope() == CommandScope::Global)
                .count()
        );
    }

    #[test]
    fn menu_order_uses_section_subsection_order_label_then_id_and_skips_unplaced() {
        let commands: [&'static dyn Command; 4] = [&ORDER_LATE, &ORDER_ID, &NO_MENU, &ORDER_LABEL];
        let ids = ordered_menu_commands_from(&commands)
            .iter()
            .map(|command| command.id())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["mock.a", "mock.b", "mock.z"]);
    }
}
