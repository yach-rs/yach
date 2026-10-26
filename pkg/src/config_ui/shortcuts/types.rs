use std::rc::Rc;

use gpui::{App, Window};

use crate::application_runtime::Workspace;
use crate::utils::error::YachError;

pub(super) type CloseHandler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone, Debug)]
pub(super) struct BindingDraft {
    pub(super) mode: EditorMode,
    pub(super) command_id: &'static str,
    pub(super) action_label: &'static str,
    pub(super) workspaces: Vec<Workspace>,
    pub(super) keystrokes: String,
    pub(super) recorded: bool,
    pub(super) invalid: bool,
    pub(super) show_matches: bool,
    pub(super) replace_conflicts: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct BindingKey {
    pub(super) command_id: &'static str,
    pub(super) workspace: Workspace,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EditorMode {
    Create,
    Edit,
}

pub(super) enum LoadState {
    Loading,
    Loaded,
    Failed(YachError),
    Unavailable,
}
