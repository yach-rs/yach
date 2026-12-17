//! Typed projection of registered commands for the application menu.

use crate::commands::{
    Command as RegisteredCommand, CommandContext, CommandScope, MenuSection, MenuSubsection, RuntimeCommand,
    available_in, ordered_menu_commands,
};
use crate::labels::menubar as labels;
use crate::settings::store::Workspace;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Category {
    File,
    View,
    Tools,
    Chat,
}

impl Category {
    pub(crate) const fn all() -> [Self; 3] {
        [Self::File, Self::View, Self::Tools]
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::File => labels::FILE,
            Self::View => labels::VIEW,
            Self::Tools => labels::TOOLS,
            Self::Chat => crate::labels::switcher::CHAT,
        }
    }

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::File => "yach-menu-category-file",
            Self::View => "yach-menu-category-view",
            Self::Tools => "yach-menu-category-tools",
            Self::Chat => "yach-menu-category-chat",
        }
    }

    pub(crate) const fn popover_id(self) -> &'static str {
        match self {
            Self::File => "yach-application-menu-file",
            Self::View => "yach-application-menu-view",
            Self::Tools => "yach-application-menu-tools",
            Self::Chat => "yach-application-menu-chat",
        }
    }
}

impl From<MenuSection> for Category {
    fn from(section: MenuSection) -> Self {
        match section {
            MenuSection::File => Self::File,
            MenuSection::View => Self::View,
            MenuSection::Tools => Self::Tools,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Section {
    Preferences,
    Shortcuts,
    Commands,
    Ticket,
}

impl Section {
    const fn all() -> [Self; 4] {
        [Self::Preferences, Self::Shortcuts, Self::Commands, Self::Ticket]
    }
}

impl From<MenuSubsection> for Section {
    fn from(section: MenuSubsection) -> Self {
        match section {
            MenuSubsection::Preferences => Self::Preferences,
            MenuSubsection::Shortcuts => Self::Shortcuts,
            MenuSubsection::Commands => Self::Commands,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Command {
    pub(crate) command: &'static dyn RegisteredCommand,
    pub(crate) section: Option<Section>,
    pub(crate) shortcut: Option<String>,
}

pub(crate) fn available_categories_with(
    workspace: Workspace,
    context: &CommandContext,
    runtime: &[RuntimeCommand],
) -> Vec<Category> {
    let mut categories: Vec<_> = Category::all()
        .into_iter()
        .filter(|category| {
            available_in(workspace, context).iter().any(|command| {
                command
                    .menu()
                    .is_some_and(|placement| Category::from(placement.section) == *category)
            })
        })
        .collect();
    if !runtime.is_empty() {
        categories.push(Category::Chat);
    }
    categories
}

/// Returns runtime entries in the session's plugin order, without shortcuts.
pub(crate) fn runtime_menu_commands(runtime: &[RuntimeCommand]) -> Vec<RuntimeCommand> {
    runtime.to_vec()
}

pub(crate) fn category_commands(
    category: Category,
    shortcut_for_command: &dyn Fn(&str, Workspace) -> Option<String>,
    workspace: Workspace,
    context: &CommandContext,
) -> Vec<Command> {
    ordered_menu_commands()
        .into_iter()
        .filter(|command| command.available(workspace, context))
        .filter_map(|command| {
            let placement = command.menu()?;
            (Category::from(placement.section) == category).then(|| Command {
                command,
                section: if category == Category::Tools && command.scope() == CommandScope::Ticket {
                    Some(Section::Ticket)
                } else {
                    placement.subsection.map(Section::from)
                },
                shortcut: shortcut_for_command(command.id(), workspace)
                    .and_then(|sequence| labels::format_keystrokes(&sequence)),
            })
        })
        .collect()
}

/// The category's commands in dropdown order: unsectioned first, then each section; empty groups are skipped.
pub(crate) fn groups(commands: &[Command]) -> Vec<Vec<Command>> {
    std::iter::once(None)
        .chain(Section::all().into_iter().map(Some))
        .map(|section| {
            commands
                .iter()
                .filter(|command| command.section == section)
                .cloned()
                .collect::<Vec<_>>()
        })
        .filter(|group| !group.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Category, available_categories_with, runtime_menu_commands};
    use crate::commands::{CommandContext, RuntimeCommand};
    use crate::settings::store::Workspace;

    #[test]
    fn runtime_commands_add_chat_category_without_changing_static_projection() {
        let context = CommandContext::None;
        let command = RuntimeCommand {
            id: "plugin:example:change".into(),
            label: "Change Priority".into(),
            slash: "/change".into(),
            plugin_id: "example".into(),
            command_id: "change".into(),
        };
        let original = available_categories_with(Workspace::Chat, &context, &[]);
        assert_eq!(original, available_categories_with(Workspace::Chat, &context, &[]));
        assert!(!original.contains(&Category::Chat));
        let runtime = vec![command];
        let mut expected = original;
        expected.push(Category::Chat);
        assert_eq!(available_categories_with(Workspace::Chat, &context, &runtime), expected);
        assert_eq!(runtime_menu_commands(&runtime), runtime);
    }
}
