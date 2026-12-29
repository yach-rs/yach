//! Profile commands.

use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use crate::application::overlays::coordinator::Overlay;
use crate::application::shell::YachUserInterface;
use crate::commands::{
    COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection, install_handler,
};
use crate::labels::sticky_notes as labels;

#[distributed_slice(COMMANDS)]
static TOGGLE_STICKY_NOTES: &dyn Command = &ToggleStickyNotes;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct ToggleStickyNotes;

impl Command for ToggleStickyNotes {
    fn id(&self) -> &'static str {
        "yach.toggle-sticky-notes"
    }
    fn label(&self) -> &'static str {
        labels::TOGGLE
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        Some("secondary-j")
    }
    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::View,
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
        shell.toggle_overlay(Overlay::StickyNotes, window, cx);
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}
