//! Profile commands.

use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use crate::application::overlays::coordinator::Overlay;
use crate::application::shell::YachUserInterface;
use crate::commands::{COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, install_handler};
use crate::labels::my_day as my_day_labels;

#[distributed_slice(COMMANDS)]
static TOGGLE_MY_DAY: &dyn Command = &ToggleMyDay;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ToggleMyDay;

impl Command for ToggleMyDay {
    fn id(&self) -> &'static str {
        "yach.toggle-my-day"
    }
    fn label(&self) -> &'static str {
        my_day_labels::TOGGLE
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("secondary-j")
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
        shell.toggle_overlay(Overlay::MyDay, window, cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}
