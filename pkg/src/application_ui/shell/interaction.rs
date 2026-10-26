use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use crate::application_ui::commands::{
    COMMANDS, Command, CommandScope, MenuPlacement, MenuSection, MenuSubsection, install_handler,
};
use crate::application_ui::labels::chat as labels;
use crate::application_ui::labels::palette as palette_labels;
use crate::application_ui::shell::YachUserInterface;

#[distributed_slice(COMMANDS)]
static START_NEW_SESSION: &dyn Command = &StartNewSession;

#[distributed_slice(COMMANDS)]
static QUIT_APPLICATION: &dyn Command = &QuitApplication;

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

    fn execute(&self, shell: &mut YachUserInterface, _: &mut Window, cx: &mut Context<YachUserInterface>) {
        shell.start_new_session(cx);
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct QuitApplication;

impl Command for QuitApplication {
    fn id(&self) -> &'static str {
        "yach.quit"
    }

    fn label(&self) -> &'static str {
        palette_labels::QUIT_APPLICATION
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }

    fn default_shortcut(&self) -> Option<&'static str> {
        Some("secondary-q")
    }

    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::File,
            subsection: None,
            order: 0,
        })
    }

    fn execute(&self, _shell: &mut YachUserInterface, _window: &mut Window, cx: &mut Context<YachUserInterface>) {
        cx.quit();
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}
