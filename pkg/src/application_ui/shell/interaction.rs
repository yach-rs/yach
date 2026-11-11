use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use crate::application_runtime::Workspace;
use crate::application_ui::commands::{
    BACK_TO_PROJECT_ID, COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection,
    install_handler,
};
use crate::application_ui::labels::{chat as labels, palette as palette_labels, tickets_commands as ticket_labels};
use crate::application_ui::shell::YachUserInterface;

#[distributed_slice(COMMANDS)]
static START_NEW_SESSION: &dyn Command = &StartNewSession;

#[distributed_slice(COMMANDS)]
static QUIT_APPLICATION: &dyn Command = &QuitApplication;

#[distributed_slice(COMMANDS)]
static BACK_TO_PROJECT: &dyn Command = &BackToProject;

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

    fn execute(
        &self,
        _shell: &mut YachUserInterface,
        _: CommandContext,
        _window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        cx.quit();
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct BackToProject;

impl Command for BackToProject {
    fn id(&self) -> &'static str {
        BACK_TO_PROJECT_ID
    }

    fn label(&self) -> &'static str {
        ticket_labels::BACK_TO_PROJECT
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Workspaces(&[Workspace::Ticket])
    }

    fn available(&self, workspace: Workspace, context: &CommandContext) -> bool {
        workspace == Workspace::Ticket && context.project_id().is_some() && context.ticket_id().is_some()
    }

    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }

    fn menu(&self) -> Option<MenuPlacement> {
        None
    }

    fn execute(
        &self,
        shell: &mut YachUserInterface,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let CommandContext::Ticket { project_id, .. } = context {
            shell.back_to_project(project_id, window, cx);
        }
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}
