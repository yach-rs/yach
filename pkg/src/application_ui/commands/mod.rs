//! Compiled-in command contracts and decentralized registration.

use gpui::{Action, App, Context, Div, InteractiveElement, Window};
use linkme::distributed_slice;

use crate::application_runtime::Workspace;
use crate::utils::error::YachError;

use super::shell::YachUserInterface;

#[distributed_slice]
pub(crate) static COMMANDS: [&'static dyn Command];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CommandScope {
    Global,
    // TODO: REMOVE THE ALLOWANCE
    #[allow(dead_code)]
    Workspaces(&'static [Workspace]),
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

/// A parameterless, compiled-in command. IDs are stable machine identities; labels are localized.
pub(crate) trait Command: Action + Sync {
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;
    fn scope(&self) -> CommandScope;
    fn default_shortcut(&self) -> Option<&'static str>;
    fn menu(&self) -> Option<MenuPlacement>;
    fn execute(&self, shell: &mut YachUserInterface, window: &mut Window, cx: &mut Context<YachUserInterface>);
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div;
    fn action(&self) -> Box<dyn Action> {
        self.boxed_clone()
    }
    fn dispatch(&self, window: &mut Window, cx: &mut App) {
        window.dispatch_action(self.action(), cx);
    }
}

pub(crate) fn install_handler<C: Command>(root: Div, cx: &mut Context<YachUserInterface>) -> Div {
    root.on_action(cx.listener(|shell, action: &C, window, cx| action.execute(shell, window, cx)))
}

/// Validates registrations before the native application proceeds to window creation.
pub(crate) fn validate_registry() -> Result<(), YachError> {
    validate_commands(&COMMANDS)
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

/// Returns commands available in a workspace; global commands appear everywhere.
pub(crate) fn available_in(workspace: Workspace) -> Vec<&'static dyn Command> {
    available_in_commands(&COMMANDS, workspace)
}

fn available_in_commands(commands: &[&'static dyn Command], workspace: Workspace) -> Vec<&'static dyn Command> {
    commands
        .iter()
        .copied()
        .filter(|command| match command.scope() {
            CommandScope::Global => true,
            CommandScope::Workspaces(workspaces) => workspaces.contains(&workspace),
        })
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
        fn execute(&self, _shell: &mut YachUserInterface, _window: &mut Window, _cx: &mut Context<YachUserInterface>) {}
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
        scope: CommandScope::Workspaces(&[Workspace::Delivery]),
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
    fn compiled_catalog_contains_six_unique_stable_ids() {
        let ids = COMMANDS
            .iter()
            .map(|command| command.id())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 6);
        for id in [
            "yach.start-new-session",
            "yach.open-settings",
            "yach.open-keyboard-shortcuts",
            "yach.open-command-palette",
            "yach.toggle-bird-menu",
            "yach.quit",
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
            available_in_commands(&commands, Workspace::Delivery)
                .iter()
                .map(|command| command.id())
                .collect::<Vec<_>>(),
            ["mock.global", "mock.read"]
        );
        assert_eq!(
            available_in_commands(&commands, Workspace::Chat)
                .iter()
                .map(|command| command.id())
                .collect::<Vec<_>>(),
            ["mock.global"]
        );
        assert_eq!(
            available_in(Workspace::Global)
                .iter()
                .filter(|command| command.scope() == CommandScope::Global)
                .count(),
            COMMANDS.len()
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
