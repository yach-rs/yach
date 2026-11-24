use gpui::{Action, Context, Div, Window};

use crate::settings::store::Workspace;

use super::*;

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = yach_test, no_json)]
struct MockCommand {
    id: &'static str,
    label: &'static str,
    scope: CommandScope,
    menu: Option<MenuPlacement>,
}

impl Command for MockCommand {
    fn id(&self) -> &'static str {
        self.id
    }
    fn label(&self) -> &'static str {
        self.label
    }
    fn scope(&self) -> CommandScope {
        self.scope
    }
    fn default_shortcut(&self) -> Option<&'static str> {
        None
    }
    fn menu(&self) -> Option<MenuPlacement> {
        self.menu
    }
    fn execute(
        &self,
        _shell: &mut YachUserInterface,
        _: CommandContext,
        _window: &mut Window,
        _cx: &mut Context<YachUserInterface>,
    ) {
    }
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }
}

static GLOBAL: MockCommand = MockCommand {
    id: "mock.global",
    label: "Global",
    scope: CommandScope::Global,
    menu: None,
};
static READ_ONLY: MockCommand = MockCommand {
    id: "mock.read",
    label: "Read",
    scope: CommandScope::Workspaces(&[Workspace::Dashboard]),
    menu: None,
};
static ORDER_LATE: MockCommand = MockCommand {
    id: "mock.z",
    label: "Same",
    scope: CommandScope::Global,
    menu: Some(MenuPlacement {
        section: MenuSection::Tools,
        subsection: Some(MenuSubsection::Commands),
        order: 2,
    }),
};
static ORDER_LABEL: MockCommand = MockCommand {
    id: "mock.a",
    label: "Alpha",
    scope: CommandScope::Global,
    menu: Some(MenuPlacement {
        section: MenuSection::Tools,
        subsection: Some(MenuSubsection::Commands),
        order: 1,
    }),
};
static ORDER_ID: MockCommand = MockCommand {
    id: "mock.b",
    label: "Alpha",
    scope: CommandScope::Global,
    menu: Some(MenuPlacement {
        section: MenuSection::Tools,
        subsection: Some(MenuSubsection::Commands),
        order: 1,
    }),
};
static NO_MENU: MockCommand = MockCommand {
    id: "mock.none",
    label: "None",
    scope: CommandScope::Global,
    menu: None,
};

#[test]
fn compiled_catalog_contains_unique_stable_ids() {
    let ids = COMMANDS
        .iter()
        .map(|command| command.id())
        .collect::<Vec<_>>();
    for id in [
        "yach.start-new-session",
        "yach.just-do-it",
        "yach.open-settings",
        "yach.quit",
    ] {
        assert_eq!(ids.iter().filter(|candidate| **candidate == id).count(), 1, "{id}");
    }
    let start_new_session = COMMANDS
        .iter()
        .find(|command| command.id() == "yach.start-new-session")
        .expect("the Start new session command should be registered");
    assert_eq!(start_new_session.scope(), CommandScope::Global);
    assert_eq!(
        start_new_session.menu(),
        Some(MenuPlacement {
            section: MenuSection::File,
            subsection: Some(MenuSubsection::Commands),
            order: 0,
        })
    );
    assert!(validate_registry().is_ok());
}

#[test]
fn validation_rejects_duplicate_ids_in_an_isolated_catalog() {
    static DUPLICATE: MockCommand = MockCommand {
        id: "mock.global",
        label: "Duplicate",
        scope: CommandScope::Global,
        menu: None,
    };
    let commands: [&'static dyn Command; 2] = [&GLOBAL, &DUPLICATE];
    assert!(matches!(
        validate_commands(&commands),
        Err(hades::utils::error::YachError::DuplicateCommandId("mock.global"))
    ));
}

#[test]
fn workspace_filter_keeps_global_and_matching_scoped_commands() {
    let commands: [&'static dyn Command; 2] = [&GLOBAL, &READ_ONLY];
    assert_eq!(
        available_in_commands(&commands, Workspace::Dashboard, &CommandContext::None)
            .iter()
            .map(|command| command.id())
            .collect::<Vec<_>>(),
        ["mock.global", "mock.read"]
    );
    assert_eq!(
        available_in_commands(&commands, Workspace::Chat, &CommandContext::None)
            .iter()
            .map(|command| command.id())
            .collect::<Vec<_>>(),
        ["mock.global"]
    );
    assert_eq!(
        available_in(Workspace::Global, &CommandContext::None)
            .iter()
            .filter(|command| command.scope() == CommandScope::Global)
            .count(),
        COMMANDS
            .iter()
            .filter(|command| command.scope() == CommandScope::Global)
            .count()
    );
}

#[test]
fn menu_order_uses_section_subsection_order_label_then_id_and_skips_unplaced() {
    let commands: [&'static dyn Command; 4] = [&ORDER_LATE, &ORDER_ID, &NO_MENU, &ORDER_LABEL];
    let ids = ordered_menu_commands_from(&commands)
        .iter()
        .map(|command| command.id())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["mock.a", "mock.b", "mock.z"]);
}
