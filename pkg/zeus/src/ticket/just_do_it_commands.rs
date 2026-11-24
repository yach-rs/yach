use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use crate::application::shell::YachUserInterface;
use crate::labels::just_do_it as labels;
use crate::ticket::just_do_it;

use {
    crate::commands::COMMANDS, crate::commands::Command, crate::commands::CommandContext,
    crate::commands::CommandScope, crate::commands::MenuPlacement, crate::commands::MenuSection,
    crate::commands::MenuSubsection, crate::commands::install_handler,
};

pub(crate) const ID: &str = "yach.just-do-it";

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct JustDoIt;

#[distributed_slice(COMMANDS)]
static JUST_DO_IT: &dyn Command = &JustDoIt;

impl Command for JustDoIt {
    fn id(&self) -> &'static str {
        ID
    }
    fn label(&self) -> &'static str {
        labels::COMMAND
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
            order: 1,
        })
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        just_do_it::begin(shell, context.project_id().cloned(), window, cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}
