use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, StyleRefinement, Styled as _,
    Subscription, Window, div, px,
};
use gpui_kit::component::ActiveTheme as _;

use crate::application_runtime::{TerminalSettings, load_terminal_settings};
use crate::application_ui::labels::terminal as labels;
use crate::application_ui::shell::services::DomainServices;

use super::{
    launch::{HostOs, resolve_launch},
    session::{TerminalError, TerminalSession},
    view::{TerminalView, TerminalViewEvent, bind_terminal_keys},
};

enum TerminalPageState {
    Starting,
    Running(Entity<TerminalView>),
    Ended,
    Failed(TerminalError),
}

/// Retains the application's single terminal workspace and its current shell.
pub(crate) struct TerminalPage {
    domains: DomainServices,
    state: TerminalPageState,
    _subscription: Option<Subscription>,
}

impl TerminalPage {
    /// Creates the retained page and immediately begins loading terminal settings.
    pub(crate) fn new(domains: DomainServices, cx: &mut Context<Self>) -> Self {
        bind_terminal_keys(cx);
        let mut page = Self {
            domains,
            state: TerminalPageState::Starting,
            _subscription: None,
        };
        page.start(cx);
        page
    }

    /// Starts a fresh shell only after the previous shell ended or failed.
    pub(crate) fn show(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, TerminalPageState::Ended | TerminalPageState::Failed(_)) {
            self.start(cx);
        }
    }

    /// Focuses the view only when the shell has authorized the handoff.
    pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let TerminalPageState::Running(view) = &self.state {
            view.update(cx, |view, cx| view.focus(window, cx));
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.state = TerminalPageState::Starting;
        self._subscription = None;
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { load_terminal_settings(&requests).await });
        cx.spawn(async move |page, cx| {
            let settings = task.await;
            let _ = page.update(cx, |page, cx| {
                if !matches!(page.state, TerminalPageState::Starting) {
                    return;
                }
                match settings {
                    Ok(Ok(settings)) => page.start_session(settings, cx),
                    Ok(Err(error)) => {
                        page.state = TerminalPageState::Failed(TerminalError::Settings(error));
                        cx.notify();
                    }
                    Err(error) => {
                        page.state = TerminalPageState::Failed(TerminalError::Machine(Box::new(error)));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn start_session(&mut self, settings: TerminalSettings, cx: &mut Context<Self>) {
        let launch = resolve_launch(&settings, HostOs::current(), std::env::var("SHELL").ok().as_deref());
        let Some(home) = dirs::home_dir() else {
            self.state = TerminalPageState::Failed(TerminalError::HomeUnavailable);
            cx.notify();
            return;
        };
        match TerminalSession::spawn(&launch.program, launch.args, &home) {
            Ok((session, events)) => {
                let changes = self.domains.terminal_settings.clone();
                let view = cx.new(|cx| TerminalView::new(session, events, settings, changes, cx));
                self._subscription = Some(cx.subscribe(&view, |page, _, event, cx| {
                    if matches!(event, TerminalViewEvent::Exited) {
                        page.state = TerminalPageState::Ended;
                        page._subscription = None;
                        cx.notify();
                    }
                }));
                self.state = TerminalPageState::Running(view);
                cx.notify();
            }
            Err(error) => {
                self.state = TerminalPageState::Failed(error);
                cx.notify();
            }
        }
    }
}

impl Render for TerminalPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let surface = div().size_full().p(px(48.0)).bg(cx.theme().background);
        match &self.state {
            // Cached so overlay animations above the terminal reuse its last painted grid.
            TerminalPageState::Running(view) => {
                surface.child(view.clone().cached(StyleRefinement::default().size_full()))
            }
            TerminalPageState::Ended => surface.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::ENDED),
            ),
            TerminalPageState::Failed(error) => surface.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(error.to_string()),
            ),
            TerminalPageState::Starting => surface,
        }
    }
}
