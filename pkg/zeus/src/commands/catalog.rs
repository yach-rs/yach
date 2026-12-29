//! The command registry: the contract every command implements, its scopes and context, menu placement,
//! and the lookup, validation and dispatch entry points.

use gpui::{Action, App, Context, Div, InteractiveElement, Window};
use linkme::distributed_slice;

use crate::application::shell::YachUserInterface;
use crate::settings::store::Workspace;
use hades::ticket::{ProjectId, TicketId};
use hades::utils::error::YachError;

#[distributed_slice]
pub(crate) static COMMANDS: [&'static dyn Command];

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
        gate_controls: Option<crate::ticket::commands::GateControls>,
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
    /// A second key bound alongside the default while the default is not overridden (`j` beside Down).
    fn alternate_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement>;
    /// Choices dispatched through the same action handler, not separate top-level entries.
    fn subcommands(&self) -> &'static [&'static dyn Command] {
        &[]
    }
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
            (CommandContext::Ticket { project_id, .. }, CommandContext::Project(active_project))
                if action.id() == crate::ticket::commands::EXPORT_ARCHIVE_ID && project_id == active_project =>
            {
                requested
            }
            (CommandContext::Ticket { .. }, _) => return,
            _ => requested,
        };
        if action.available(shell.binding_workspace(), &context) {
            action.execute(shell, context, window, cx);
        } else if action.id() == crate::ticket::commands::APPROVE_ID {
            shell.gate_command_message = Some(match context {
                CommandContext::Ticket {
                    gate_controls: Some(controls),
                    ..
                } => controls
                    .approve_reason
                    .unwrap_or(crate::labels::tickets_commands::UNAVAILABLE),
                _ => crate::labels::tickets_commands::LOAD_FAILED,
            });
            cx.notify();
        }
    }))
}

/// Validates registrations before the native application proceeds to window creation.
pub(crate) fn validate_registry() -> Result<(), YachError> {
    validate_commands(&registry_entries().collect::<Vec<_>>())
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
    registry_entries().find(|command| command.id() == id)
}

fn registry_entries() -> impl Iterator<Item = &'static dyn Command> {
    COMMANDS
        .iter()
        .copied()
        .flat_map(|command| std::iter::once(command).chain(command.subcommands().iter().copied()))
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
mod tests;
