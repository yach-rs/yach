//! Workspace-aware command palette results and selection state.

use crate::application_runtime::Workspace;

use super::super::commands::{self, Command};
use super::keyboard::EffectiveBindingProvider;

/// Retained palette state, independent of the overlay presentation.
pub(crate) struct PaletteModel {
    query: String,
    workspace: Workspace,
    results: Vec<&'static dyn Command>,
    selected_index: usize,
    catalog: fn(Workspace) -> Vec<&'static dyn Command>,
}

impl PaletteModel {
    /// Creates a model for the caller's current workspace.
    pub(crate) fn new(workspace: Workspace) -> Self {
        Self::with_catalog(workspace, commands::available_in)
    }

    fn with_catalog(workspace: Workspace, catalog: fn(Workspace) -> Vec<&'static dyn Command>) -> Self {
        let mut model = Self {
            query: String::new(),
            workspace,
            results: Vec::new(),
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

    pub(crate) fn set_workspace(&mut self, workspace: Workspace) {
        if self.workspace != workspace {
            self.workspace = workspace;
            self.selected_index = 0;
            self.refresh();
        }
    }

    pub(crate) fn refresh(&mut self) {
        self.results = matching_commands_from(&self.query, &(self.catalog)(self.workspace));
        self.selected_index = self
            .selected_index
            .min(self.results.len().saturating_sub(1));
    }

    pub(crate) fn move_selection(&mut self, direction: i8) {
        let Some(last_index) = self.results.len().checked_sub(1) else {
            self.selected_index = 0;
            return;
        };
        self.selected_index = if direction < 0 {
            self.selected_index.saturating_sub(1)
        } else {
            self.selected_index.saturating_add(1).min(last_index)
        };
    }

    pub(crate) fn selected_command(&self) -> Option<&'static dyn Command> {
        self.results.get(self.selected_index).copied()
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
    use crate::application_runtime::Workspace;
    use crate::application_ui::commands::{Command, CommandScope};
    use crate::application_ui::shell::YachUserInterface;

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
        fn menu(&self) -> Option<crate::application_ui::commands::MenuPlacement> {
            None
        }
        fn execute(&self, _shell: &mut YachUserInterface, _window: &mut Window, _cx: &mut Context<YachUserInterface>) {}
        fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
            crate::application_ui::commands::install_handler::<Self>(root, cx)
        }
    }

    static READ: MockCommand = MockCommand {
        id: "mock.read",
        label: "Read",
        scope: CommandScope::Workspaces(&[Workspace::Delivery]),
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

    fn test_catalog(workspace: Workspace) -> Vec<&'static dyn Command> {
        [&READ as &dyn Command, &WRITE, &GLOBAL]
            .into_iter()
            .filter(|command| match command.scope() {
                CommandScope::Global => true,
                CommandScope::Workspaces(workspaces) => workspaces.contains(&workspace),
            })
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
        let mut model = PaletteModel::new(Workspace::Global);
        model.move_selection(1);
        assert!(model.selected_command().is_some());
        model.set_query("no registered command has this label".to_owned());
        assert!(model.selected_command().is_none());
        model.reset();
        assert!(model.query.is_empty());
    }

    #[test]
    fn workspace_switch_filters_scoped_commands_and_keeps_selection_valid() {
        let mut model = PaletteModel::with_catalog(Workspace::Delivery, test_catalog);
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
        let mut model = PaletteModel::with_catalog(Workspace::Delivery, test_catalog);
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
        let mut model = PaletteModel::with_catalog(Workspace::Delivery, test_catalog);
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
        let mut model = PaletteModel::with_catalog(Workspace::Delivery, test_catalog);
        model.move_selection(1);
        model.set_query("no match".to_owned());
        model.move_selection(1);
        assert_eq!(model.selected_index(), 0);
        assert!(model.selected_command().is_none());
    }

    fn result_ids(model: &PaletteModel) -> Vec<&'static str> {
        model.results().iter().map(|command| command.id()).collect()
    }
}
