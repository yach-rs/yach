//! Workspace-aware command palette results and selection state.

use super::keyboard::EffectiveBindingProvider;
use crate::commands::{self, Command, CommandContext, RuntimeCommand};
use crate::labels::tickets_commands as labels;
use crate::settings::store::Workspace;

/// Retained palette state, independent of the overlay presentation.
pub(crate) struct PaletteModel {
    query: String,
    workspace: Workspace,
    context: CommandContext,
    results: Vec<&'static dyn Command>,
    pub(crate) parent: Option<&'static dyn Command>,
    runtime_commands: Vec<RuntimeCommand>,
    runtime_results: Vec<RuntimeCommand>,
    selected_index: usize,
    catalog: fn(Workspace, &CommandContext) -> Vec<&'static dyn Command>,
}

impl PaletteModel {
    /// Creates a model for the caller's current workspace.
    pub(crate) fn new(workspace: Workspace, context: CommandContext) -> Self {
        Self::with_catalog(workspace, context, commands::available_in)
    }

    fn with_catalog(
        workspace: Workspace,
        context: CommandContext,
        catalog: fn(Workspace, &CommandContext) -> Vec<&'static dyn Command>,
    ) -> Self {
        let mut model = Self {
            query: String::new(),
            workspace,
            context,
            results: Vec::new(),
            parent: None,
            runtime_commands: Vec::new(),
            runtime_results: Vec::new(),
            selected_index: 0,
            catalog,
        };
        model.refresh();
        model
    }

    pub(crate) fn set_query(&mut self, query: String) {
        if self.query != query {
            self.query = query;
            self.selected_index = 0;
            self.refresh();
        }
    }

    /// Replaces the current session's runtime command projection.
    pub(crate) fn set_runtime_commands(&mut self, commands: Vec<RuntimeCommand>) {
        self.runtime_commands = commands;
        self.refresh();
    }

    pub(crate) fn runtime_results(&self) -> &[RuntimeCommand] {
        &self.runtime_results
    }

    pub(crate) fn set_workspace(&mut self, workspace: Workspace) -> bool {
        if self.workspace != workspace {
            self.workspace = workspace;
            self.selected_index = 0;
            self.refresh();
            return true;
        }
        false
    }

    pub(crate) fn set_context(&mut self, context: CommandContext) -> bool {
        if self.context != context {
            self.context = context;
            self.selected_index = 0;
            self.refresh();
            return true;
        }
        false
    }

    pub(crate) fn refresh(&mut self) {
        if let Some(parent) = self.parent {
            if parent.available(self.workspace, &self.context) {
                self.results = matching_commands_from(&self.query, parent.subcommands());
                self.runtime_results.clear();
                return;
            }
            self.parent = None;
        }
        let mut commands = (self.catalog)(self.workspace, &self.context);
        if self.workspace == Workspace::Ticket
            && matches!(self.context, CommandContext::Ticket { .. })
            && let Some(approve) = commands::registered_command(crate::ticket::commands::APPROVE_ID)
            && !commands.iter().any(|command| command.id() == approve.id())
        {
            commands.push(approve);
        }
        self.results = matching_commands_from(&self.query, &commands);
        let query = self.query.trim().to_lowercase();
        self.runtime_results = self
            .runtime_commands
            .iter()
            .filter(|command| command.label.to_lowercase().contains(&query))
            .cloned()
            .collect();
        if self.selected_command().is_none() {
            self.selected_index = self
                .results
                .iter()
                .position(|command| command.available(self.workspace, &self.context))
                .unwrap_or(0);
        }
    }

    pub(crate) fn selected_command(&self) -> Option<&'static dyn Command> {
        self.results
            .get(self.selected_index)
            .copied()
            .filter(|command| command.available(self.workspace, &self.context))
    }

    pub(crate) fn disabled_reason(&self, command: &dyn Command) -> Option<&'static str> {
        if command.available(self.workspace, &self.context) {
            return None;
        }
        match &self.context {
            CommandContext::Ticket {
                gate_controls: Some(controls),
                ..
            } => controls.approve_reason.or(Some(labels::UNAVAILABLE)),
            _ => Some(labels::LOAD_FAILED),
        }
    }

    pub(crate) fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub(crate) fn results(&self) -> &[&'static dyn Command] {
        &self.results
    }

    pub(crate) fn shortcut_for<'a>(
        &self,
        command_id: &str,
        bindings: &'a EffectiveBindingProvider,
        workspace: Workspace,
    ) -> Option<&'a str> {
        bindings
            .for_command(command_id, workspace)
            .and_then(|binding| binding.keystrokes.as_deref())
    }

    pub(crate) fn reset(&mut self) {
        self.parent = None;
        self.query.clear();
        self.selected_index = 0;
        self.refresh();
    }
}

fn matching_commands_from(query: &str, commands: &[&'static dyn Command]) -> Vec<&'static dyn Command> {
    let query = query.trim().to_lowercase();
    commands
        .iter()
        .copied()
        .filter(|command| command.label().to_lowercase().contains(&query))
        .collect()
}

#[cfg(test)]
mod tests {
    use gpui::{Action, Context, Div, Window};

    use super::{PaletteModel, matching_commands_from};
    use crate::application::shell::YachUserInterface;
    use crate::commands::{Command, CommandContext, CommandScope, RuntimeCommand};
    use crate::settings::store::Workspace;

    impl PaletteModel {
        fn move_selection(&mut self, direction: i8) {
            let available = |index: usize| self.results[index].available(self.workspace, &self.context);
            let next = if direction < 0 {
                (0..self.selected_index)
                    .rev()
                    .find(|&index| available(index))
            } else {
                (self.selected_index + 1..self.results.len()).find(|&index| available(index))
            };
            if let Some(index) = next {
                self.selected_index = index;
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Action)]
    #[action(namespace = yach_palette_test, no_json)]
    struct MockCommand {
        id: &'static str,
        label: &'static str,
        scope: CommandScope,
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
        fn menu(&self) -> Option<crate::commands::MenuPlacement> {
            None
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
            crate::commands::install_handler::<Self>(root, cx)
        }
    }

    static READ: MockCommand = MockCommand {
        id: "mock.read",
        label: "Read",
        scope: CommandScope::Workspaces(&[Workspace::Dashboard]),
    };
    static WRITE: MockCommand = MockCommand {
        id: "mock.write",
        label: "Write",
        scope: CommandScope::Workspaces(&[Workspace::Chat]),
    };
    static GLOBAL: MockCommand = MockCommand {
        id: "mock.global",
        label: "Global",
        scope: CommandScope::Global,
    };

    fn test_catalog(workspace: Workspace, context: &CommandContext) -> Vec<&'static dyn Command> {
        [&READ as &dyn Command, &WRITE, &GLOBAL]
            .into_iter()
            .filter(|command| command.available(workspace, context))
            .collect()
    }

    #[test]
    fn filters_catalog_case_insensitively_by_label() {
        let catalog: [&'static dyn Command; 2] = [&READ, &WRITE];
        let matches = matching_commands_from("rEa", &catalog);
        assert_eq!(
            matches
                .iter()
                .map(|command| command.id())
                .collect::<Vec<_>>(),
            ["mock.read"]
        );
    }

    #[test]
    fn trims_query_whitespace_before_matching() {
        let catalog: [&'static dyn Command; 2] = [&READ, &WRITE];
        let matches = matching_commands_from("  rEa  ", &catalog);
        assert_eq!(
            matches
                .iter()
                .map(|command| command.id())
                .collect::<Vec<_>>(),
            ["mock.read"]
        );
    }

    #[test]
    fn model_clamps_selection_and_resets_query() {
        let mut model = PaletteModel::new(Workspace::Global, CommandContext::None);
        model.move_selection(1);
        assert!(model.selected_command().is_some());
        model.set_query("no registered command has this label".to_owned());
        assert!(model.selected_command().is_none());
        model.reset();
        assert!(model.query.is_empty());
    }

    #[test]
    fn workspace_switch_filters_scoped_commands_and_keeps_selection_valid() {
        let mut model = PaletteModel::with_catalog(Workspace::Dashboard, CommandContext::None, test_catalog);
        assert_eq!(result_ids(&model), ["mock.read", "mock.global"]);
        model.move_selection(1);
        assert_eq!(model.selected_command().map(Command::id), Some("mock.global"));

        model.set_workspace(Workspace::Chat);

        assert_eq!(result_ids(&model), ["mock.write", "mock.global"]);
        assert_eq!(model.selected_index(), 0);
        assert_eq!(model.selected_command().map(Command::id), Some("mock.write"));
    }

    #[test]
    fn query_updates_reset_selection_and_refresh_clamps_it() {
        let mut model = PaletteModel::with_catalog(Workspace::Dashboard, CommandContext::None, test_catalog);
        model.move_selection(1);
        model.set_query("Read".to_owned());
        assert_eq!(model.selected_index(), 0);
        assert_eq!(result_ids(&model), ["mock.read"]);
        model.move_selection(1);
        model.refresh();
        assert_eq!(model.selected_index(), 0);
        model.set_query("missing".to_owned());
        assert_eq!(model.selected_index(), 0);
        assert!(model.selected_command().is_none());
    }

    #[test]
    fn selection_moves_within_bounds_and_selected_command_matches_row() {
        let mut model = PaletteModel::with_catalog(Workspace::Dashboard, CommandContext::None, test_catalog);
        model.move_selection(1);
        assert_eq!(model.selected_index(), 1);
        assert_eq!(model.selected_command().map(Command::id), Some("mock.global"));
        model.move_selection(1);
        assert_eq!(model.selected_index(), 1);
        model.move_selection(-1);
        assert_eq!(model.selected_command().map(Command::id), Some("mock.read"));
        model.move_selection(-1);
        assert_eq!(model.selected_index(), 0);
    }

    #[test]
    fn empty_results_clear_selection() {
        let mut model = PaletteModel::with_catalog(Workspace::Dashboard, CommandContext::None, test_catalog);
        model.move_selection(1);
        model.set_query("no match".to_owned());
        model.move_selection(1);
        assert_eq!(model.selected_index(), 0);
        assert!(model.selected_command().is_none());
    }

    #[test]
    fn runtime_results_follow_query_and_replacement() {
        let mut model = PaletteModel::with_catalog(Workspace::Chat, CommandContext::None, test_catalog);
        let command = RuntimeCommand {
            id: "plugin:example:change".into(),
            label: "Change Priority".into(),
            slash: "/change".into(),
            plugin_id: "example".into(),
            command_id: "change".into(),
        };
        model.set_runtime_commands(vec![command.clone()]);
        model.set_query("  PRIORITY  ".into());
        assert_eq!(model.runtime_results(), &[command]);
        model.set_query("missing".into());
        assert!(model.runtime_results().is_empty());
        model.set_runtime_commands(Vec::new());
        model.reset();
        assert!(model.runtime_results().is_empty());
    }

    #[test]
    fn unavailable_rows_are_visible_but_never_selected() {
        let mut model = PaletteModel::with_catalog(Workspace::Chat, CommandContext::None, |_, _| {
            vec![&READ, &WRITE, &READ, &GLOBAL]
        });
        assert_eq!(model.selected_index(), 1);
        model.move_selection(1);
        assert_eq!(model.selected_index(), 3);
        model.move_selection(-1);
        assert_eq!(model.selected_index(), 1);

        model.set_query("Read".to_owned());
        assert_eq!(result_ids(&model), ["mock.read", "mock.read"]);
        assert!(model.selected_command().is_none());
    }

    fn result_ids(model: &PaletteModel) -> Vec<&'static str> {
        model.results().iter().map(|command| command.id()).collect()
    }
}
