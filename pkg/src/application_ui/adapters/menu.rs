//! Typed projection of registered commands for the application menu.

use crate::application_runtime::Workspace;

use super::super::commands::{
    Command as RegisteredCommand, CommandScope, MenuSection, MenuSubsection, available_in, ordered_menu_commands,
};
use super::super::labels::menubar as labels;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Category {
    File,
    View,
    Tools,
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
        }
    }

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::File => "yach-menu-category-file",
            Self::View => "yach-menu-category-view",
            Self::Tools => "yach-menu-category-tools",
        }
    }

    pub(crate) const fn popover_id(self) -> &'static str {
        match self {
            Self::File => "yach-application-menu-file",
            Self::View => "yach-application-menu-view",
            Self::Tools => "yach-application-menu-tools",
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
}

impl Section {
    pub(crate) const fn all() -> [Self; 3] {
        [Self::Preferences, Self::Shortcuts, Self::Commands]
    }

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Preferences => "yach-menu-section-preferences",
            Self::Shortcuts => "yach-menu-section-shortcuts",
            Self::Commands => "yach-menu-section-commands",
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Preferences => labels::SECTION_PREFERENCES,
            Self::Shortcuts => labels::SECTION_SHORTCUTS,
            Self::Commands => labels::SECTION_COMMANDS,
        }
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

pub(crate) struct Group {
    pub(crate) section: Option<Section>,
    pub(crate) commands: Vec<Command>,
}

pub(crate) fn available_categories(workspace: Workspace) -> Vec<Category> {
    Category::all()
        .into_iter()
        .filter(|category| {
            available_in(workspace).iter().any(|command| {
                command
                    .menu()
                    .is_some_and(|placement| Category::from(placement.section) == *category)
            })
        })
        .collect()
}

pub(crate) fn category_commands(
    category: Category,
    shortcut_for_command: &dyn Fn(&str, Workspace) -> Option<String>,
    workspace: Workspace,
) -> Vec<Command> {
    ordered_menu_commands()
        .into_iter()
        .filter(|command| match command.scope() {
            CommandScope::Global => true,
            CommandScope::Workspaces(workspaces) => workspaces.contains(&workspace),
        })
        .filter_map(|command| {
            let placement = command.menu()?;
            (Category::from(placement.section) == category).then(|| Command {
                command,
                section: placement.subsection.map(Section::from),
                shortcut: shortcut_for_command(command.id(), workspace)
                    .and_then(|sequence| labels::format_keystrokes(&sequence)),
            })
        })
        .collect()
}

pub(crate) fn sections(commands: &[Command]) -> Vec<Section> {
    Section::all()
        .into_iter()
        .filter(|section| {
            commands
                .iter()
                .any(|command| command.section == Some(*section))
        })
        .collect()
}

pub(crate) fn matching_groups(
    sections: &[Section],
    selected_section: Option<Section>,
    query: &str,
    commands: &[Command],
) -> Vec<Group> {
    let section_keys = std::iter::once(None).chain(sections.iter().copied().map(Some));
    section_keys
        .filter(|section| !query.is_empty() || *section == selected_section)
        .filter_map(|section| {
            let commands = commands
                .iter()
                .filter(|command| command.section == section)
                .filter(|command| query.is_empty() || command.command.label().to_lowercase().contains(query))
                .cloned()
                .collect::<Vec<_>>();
            (!commands.is_empty()).then_some(Group { section, commands })
        })
        .collect()
}
