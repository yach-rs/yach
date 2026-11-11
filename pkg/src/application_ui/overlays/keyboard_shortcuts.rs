//! Retained Keyboard Shortcuts surface ownership and focus.

use gpui::{App, Context, Div, Entity, Window};
use linkme::distributed_slice;

use super::super::commands::{
    COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection, install_handler,
};
use super::super::labels::palette as labels;
use super::super::shell::YachUserInterface;
use super::coordinator::Overlay;
use crate::config_ui::KeyboardShortcuts;

#[distributed_slice(COMMANDS)]
static OPEN_SHORTCUTS: &dyn Command = &OpenKeyboardShortcuts;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct OpenKeyboardShortcuts;

impl Command for OpenKeyboardShortcuts {
    fn id(&self) -> &'static str {
        "yach.open-keyboard-shortcuts"
    }

    fn label(&self) -> &'static str {
        labels::OPEN_SHORTCUTS
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }

    fn default_shortcut(&self) -> Option<&'static str> {
        Some("secondary-k")
    }

    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::File,
            subsection: Some(MenuSubsection::Shortcuts),
            order: 0,
        })
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }

    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.toggle_overlay(Overlay::KeyboardShortcuts, window, cx);
    }
}

#[derive(Default)]
pub(crate) struct KeyboardShortcutsOverlay {
    surface: Option<Entity<KeyboardShortcuts>>,
}

impl KeyboardShortcutsOverlay {
    pub(crate) fn surface(&mut self, create: impl FnOnce() -> Entity<KeyboardShortcuts>) -> Entity<KeyboardShortcuts> {
        self.surface.get_or_insert_with(create).clone()
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(surface) = &self.surface {
            surface.update(cx, |shortcuts, cx| shortcuts.focus(window, cx));
        }
    }
}
