//! Compiled-in command contracts and decentralized registration, plus the views derived from them: effective
//! key bindings, the menubar projection and the palette's results.

mod catalog;
mod runtime;

pub(crate) mod keyboard;
pub(crate) mod menu;
pub(crate) mod palette;

pub(crate) use catalog::{
    COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection, available_in,
    dispatch_registered_command, install_handler, ordered_menu_commands, registered_command, validate_registry,
};
pub(crate) use runtime::RuntimeCommand;
