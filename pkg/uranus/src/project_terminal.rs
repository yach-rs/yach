//! Project-page lifetime for the shared terminal bridge.

use crate::shell::Interaction;
use crate::terminal::TerminalState;
use slint::ComponentHandle;

use crate::{MobileApp, TerminalBridge};

/// One project's terminal and its retained host outcome, independent of slide selection.
#[derive(Default)]
pub(crate) struct ProjectTerminal {
    pub(crate) project: String,
    pub(crate) state: TerminalState,
}

/// Install the shared terminal callbacks once when the shell is bound.
pub(crate) fn bind(app: &MobileApp, interaction: Interaction) {
    crate::terminal::bind(app, interaction);
}

/// Reevaluate the retained pane when it becomes visible.
pub(crate) fn activate(app: &MobileApp) {
    app.global::<TerminalBridge>().invoke_focused();
}

/// Release the follow only when the project page leaves the view stack.
pub(crate) fn close(interaction: &Interaction, app: &MobileApp) {
    interaction.release_terminal();
    crate::terminal::release(interaction);
    app.global::<TerminalBridge>().set_model(Default::default());
}
