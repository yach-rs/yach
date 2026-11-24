//! The first window's root: the launch splash while the backend starts, then the shell inside the same window.

use gpui::{Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div};

use crate::application::shell::presentation::launch_splash;
use {crate::application::shell::view::LaunchStep, crate::application::shell::view::YachUserInterface};

/// Paints the splash on the first frame; the shell replaces it once the backend is ready.
pub(crate) struct LaunchRoot {
    shell: Option<Entity<YachUserInterface>>,
    failure: Option<String>,
}

impl LaunchRoot {
    pub(crate) fn new() -> Self {
        Self {
            shell: None,
            failure: None,
        }
    }

    pub(crate) fn show_shell(&mut self, shell: Entity<YachUserInterface>, cx: &mut Context<Self>) {
        self.shell = Some(shell);
        cx.notify();
    }

    /// Startup failed: the splash shows the reason and a Quit button.
    pub(crate) fn show_failure(&mut self, reason: String, cx: &mut Context<Self>) {
        self.failure = Some(reason);
        cx.notify();
    }
}

impl Render for LaunchRoot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.shell {
            Some(shell) => div().size_full().child(shell.clone()),
            None => div()
                .size_full()
                .child(launch_splash(LaunchStep::Services, None, self.failure.clone(), cx)),
        }
    }
}
