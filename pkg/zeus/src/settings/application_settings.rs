//! Retained Settings surface ownership and focus.

use gpui::{App, Context, Div, Entity, Window};
use linkme::distributed_slice;

use crate::application::overlays::coordinator::Overlay;
use crate::application::shell::YachUserInterface;
use crate::labels::palette as labels;
use crate::settings::ApplicationSettings;
use {
    crate::commands::COMMANDS, crate::commands::Command, crate::commands::CommandContext,
    crate::commands::CommandScope, crate::commands::MenuPlacement, crate::commands::MenuSection,
    crate::commands::MenuSubsection, crate::commands::install_handler,
};

#[distributed_slice(COMMANDS)]
static OPEN_SETTINGS: &dyn Command = &OpenSettings;

#[distributed_slice(COMMANDS)]
static OPEN_MACHINES_SETTINGS: &dyn Command = &OpenMachinesSettings;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct OpenMachinesSettings;

impl Command for OpenMachinesSettings {
    fn id(&self) -> &'static str {
        "yach.open-machines-settings"
    }
    fn label(&self) -> &'static str {
        crate::labels::workshop::REFINED_OPEN_MACHINES
    }
    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        None
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<OpenMachinesSettings>(root, cx)
    }
    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.open_machines_settings(window, cx);
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct OpenSettings;

impl Command for OpenSettings {
    fn id(&self) -> &'static str {
        "yach.open-settings"
    }

    fn label(&self) -> &'static str {
        labels::OPEN_SETTINGS
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }

    fn default_shortcut(&self) -> Option<&'static str> {
        Some("secondary-,")
    }

    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::File,
            subsection: Some(MenuSubsection::Preferences),
            order: 0,
        })
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<OpenSettings>(root, cx)
    }

    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.toggle_overlay(Overlay::ApplicationSettings, window, cx);
    }
}

#[derive(Default)]
pub(crate) struct ApplicationSettingsOverlay {
    surface: Option<Entity<ApplicationSettings>>,
}

impl ApplicationSettingsOverlay {
    pub(crate) fn surface(
        &mut self,
        create: impl FnOnce() -> Entity<ApplicationSettings>,
    ) -> Entity<ApplicationSettings> {
        self.surface.get_or_insert_with(create).clone()
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(surface) = &self.surface {
            surface.update(cx, |sheet, cx| sheet.focus(window, cx));
        }
    }

    pub(crate) fn clear_identity_inputs(&self, window: &mut Window, cx: &mut App) {
        if let Some(surface) = &self.surface {
            surface.update(cx, |sheet, cx| sheet.clear_identity_inputs(window, cx));
        }
    }
}
