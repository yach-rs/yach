//! Chat commands.

use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use crate::application::shell::YachUserInterface;
use crate::commands::{
    COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection, install_handler,
};
use crate::labels::chat as labels;

#[distributed_slice(COMMANDS)]
static START_NEW_SESSION: &dyn Command = &StartNewSession;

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
