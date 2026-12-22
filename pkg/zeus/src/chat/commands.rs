//! Chat commands.

use gpui::{Context, Div, Window};
use linkme::distributed_slice;

use super::page::Rail;
use crate::application::shell::YachUserInterface;
use crate::commands::{
    COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection, install_handler,
};
use crate::labels::chat as labels;
use crate::labels::debate as debate_labels;
use crate::labels::{plugin_chat, reviews, tasks, workshop};
use crate::settings::store::Workspace;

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

#[distributed_slice(COMMANDS)]
static LOOP_IN: &dyn Command = &LoopIn;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
struct LoopIn;

impl Command for LoopIn {
    fn id(&self) -> &'static str {
        "yach.chat.loop-in"
    }

    fn label(&self) -> &'static str {
        debate_labels::LOOP_IN
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Workspaces(&[Workspace::Chat])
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
        _: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        if let Some(chat) = &shell.chat {
            chat.update(cx, |page, cx| {
                if let Some(session) = page.current_session() {
                    page.open_loop_in(session, window, cx);
                }
            });
        }
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

macro_rules! rail_command {
    ($action:ident, $registration:ident, $id:literal, $label:path, $order:literal, $rail:ident) => {
        #[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
        #[action(namespace = yach, no_json)]
        struct $action;

        #[distributed_slice(COMMANDS)]
        static $registration: &dyn Command = &$action;

        impl Command for $action {
            fn id(&self) -> &'static str {
                $id
            }

            fn label(&self) -> &'static str {
                $label
            }

            fn scope(&self) -> CommandScope {
                CommandScope::Workspaces(&[Workspace::Chat])
            }

            fn default_shortcut(&self) -> Option<&'static str> {
                None
            }

            fn menu(&self) -> Option<MenuPlacement> {
                Some(MenuPlacement {
                    section: MenuSection::View,
                    subsection: None,
                    order: $order,
                })
            }

            fn execute(
                &self,
                shell: &mut YachUserInterface,
                _: CommandContext,
                _: &mut Window,
                cx: &mut Context<YachUserInterface>,
            ) {
                if let Some(chat) = &shell.chat {
                    chat.update(cx, |page, cx| page.toggle_rail(Rail::$rail, cx));
                }
            }

            fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
                install_handler::<Self>(root, cx)
            }
        }
    };
}

rail_command!(
    ChatPlugins,
    CHAT_PLUGINS,
    "yach.chat.plugins",
    plugin_chat::PLUGINS,
    19,
    Plugins
);
rail_command!(
    ChatWorkbooks,
    CHAT_WORKBOOKS,
    "yach.chat.workbooks",
    workshop::WORKBOOK_RAIL_BUTTON,
    20,
    Workbooks
);
rail_command!(ChatTasks, CHAT_TASKS, "yach.chat.tasks", tasks::RAIL_BUTTON, 21, Tasks);
rail_command!(
    ChatReviews,
    CHAT_REVIEWS,
    "yach.chat.reviews",
    reviews::RAIL_BUTTON,
    22,
    Reviews
);
rail_command!(ChatBuilds, CHAT_BUILDS, "yach.chat.builds", labels::BUILDS, 23, Builds);

macro_rules! voice_command {
    ($action:ident, $registration:ident, $id:literal, $label:path, $body:expr) => {
        #[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
        #[action(namespace = yach, no_json)]
        struct $action;
        #[distributed_slice(COMMANDS)]
        static $registration: &dyn Command = &$action;
        impl Command for $action {
            fn id(&self) -> &'static str {
                $id
            }
            fn label(&self) -> &'static str {
                $label
            }
            fn scope(&self) -> CommandScope {
                CommandScope::Workspaces(&[Workspace::Chat])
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
                _: CommandContext,
                window: &mut Window,
                cx: &mut Context<YachUserInterface>,
            ) {
                if let Some(chat) = &shell.chat {
                    chat.update(cx, |page, cx| ($body)(page, window, cx));
                }
            }
            fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
                install_handler::<Self>(root, cx)
            }
        }
    };
}

voice_command!(
    VoiceRecord,
    VOICE_RECORD,
    "yach.chat.voice-record",
    labels::VOICE_COMMAND_RECORD,
    |page: &mut super::page::ChatPage, window: &mut Window, cx: &mut Context<super::page::ChatPage>| {
        page.toggle_voice_recording(window, cx);
    }
);
voice_command!(
    ReadAloud,
    READ_ALOUD,
    "yach.chat.read-aloud",
    labels::READ_ALOUD_COMMAND,
    |page: &mut super::page::ChatPage, _: &mut Window, cx: &mut Context<super::page::ChatPage>| page
        .read_latest_aloud(cx)
);
