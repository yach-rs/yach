use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StyleRefinement, Styled as _, Window, div, px, svg,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};

use super::view::{FirstTouchScreen, LaunchStep, YachUserInterface};
use super::workspace::Workspace;
use crate::app::queue_desktop_action;
use crate::application::theme::{code_text, ticket_heading};
use crate::components::YACH_MARK;
use crate::components::layout::PAGE_PADDING;
use crate::components::moment::{StepFailure, StepSpinner, StepState, step_screen};
use crate::labels::tickets_ui as labels;
use crate::labels::{first_touch, palette};
use crate::utils::desktop_action::DesktopAction;
use {crate::components::Button, crate::labels::shortcuts};

/// Terminal keeps a small inset of its own so its text never touches the window edge.
const TERMINAL_INSET: f32 = 8.0;

fn step_label(step: LaunchStep) -> &'static str {
    match step {
        LaunchStep::Services => first_touch::STEP_SERVICES,
        LaunchStep::Profile => first_touch::STEP_PROFILE,
        LaunchStep::Keys => first_touch::STEP_KEYS,
        LaunchStep::Sonya => first_touch::STEP_SONYA,
        LaunchStep::WelcomeChat => first_touch::STEP_WELCOME,
        LaunchStep::Projects => first_touch::STEP_PROJECTS,
    }
}

impl YachUserInterface {
    /// The project the current page is about, for the status bar's path and branch.
    fn current_project(&self, cx: &Context<Self>) -> Option<String> {
        match self.workspace {
            Workspace::Project => self
                .project_view
                .as_ref()
                .map(|view| view.read(cx).project_id().0.clone()),
            Workspace::Ticket => self.command_context.project_id().map(|id| id.0.clone()),
            Workspace::Dashboard => self.dashboard.read(cx).selected_project().map(|id| id.0),
            _ => None,
        }
    }

    /// The app row, the workspace, then the status bar; no frame around them. Pages run full width with a 16px side
    /// inset and sit flush against both bars.
    pub(crate) fn framed_workspace_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(bar) = self.status_bar.clone() {
            let project = self.current_project(cx);
            let chat = (self.workspace == Workspace::Chat)
                .then(|| self.chat.clone())
                .flatten();
            bar.update(cx, |bar, cx| {
                bar.show_project(project, cx);
                bar.show_chat(chat, cx);
            });
        }
        let view = self.workspace_view(cx);
        if self.first_touch != FirstTouchScreen::Finished {
            return view;
        }
        let terminal = self.workspace == Workspace::Terminal;
        let app_row = (!terminal || self.terminal_chrome.allow_menu_flyover).then(|| self.app_row(window, cx));
        let status_bar = !terminal || self.terminal_chrome.show_status_bar;
        let theme = cx.theme();
        let (muted, border) = (theme.muted, theme.border);
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(app_row)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(terminal, |content| content.p(px(TERMINAL_INSET)))
                    .when(!terminal, |content| content.px(px(PAGE_PADDING)))
                    .child(view),
            )
            .when(status_bar, |frame| {
                frame.child(
                    div()
                        .w_full()
                        .h(px(super::app_row::APP_ROW_HEIGHT))
                        .flex_none()
                        .bg(muted)
                        .border_t_1()
                        .border_color(border)
                        .when_some(self.status_bar.clone(), |slot, bar| slot.child(bar.cached(full()))),
                )
            })
            .into_any_element()
    }

    /// The shell's own launch splash, continuing the steps the launch root began.
    fn launch_splash(&self, cx: &mut Context<Self>) -> AnyElement {
        let provider = (self.launch_step >= LaunchStep::Sonya)
            .then(|| self.welcome_provider.clone())
            .flatten();
        launch_splash(self.launch_step, provider, None, cx)
    }

    pub(crate) fn workspace_view(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.first_touch != FirstTouchScreen::Finished
            && !(self.first_touch == FirstTouchScreen::Welcome && self.workspace == Workspace::Workshop)
        {
            return match &self.first_touch {
                FirstTouchScreen::Checking => self.launch_splash(cx),
                FirstTouchScreen::Failed => div()
                    .p(px(crate::components::layout::PAGE_GUTTER))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(12.0))
                    .child(first_touch::LOAD_FAILED)
                    .when_some(self.first_touch_error.clone(), |row, error| row.child(error))
                    .child(
                        Button::new("first-touch-load-retry")
                            .text()
                            .label(shortcuts::RETRY)
                            .rounded(px(2.0))
                            .min_h(px(32.0))
                            .on_click(cx.listener(|this, _, _, cx| this.retry_first_touch(cx))),
                    )
                    .child(
                        Button::new("first-touch-provider-change")
                            .text()
                            .label(first_touch::CHANGE_PROVIDER)
                            .rounded(px(2.0))
                            .min_h(px(32.0))
                            .on_click(cx.listener(|this, _, _, cx| this.return_to_provider_setup(cx))),
                    )
                    .into_any_element(),
                FirstTouchScreen::Provider => div()
                    .size_full()
                    .when_some(self.provider_screen.clone(), |el, view| el.child(view))
                    .when(self.provider_screen.is_none(), |el| {
                        el.p(px(crate::components::layout::PAGE_GUTTER))
                            .child(first_touch::PROVIDER_PENDING)
                    })
                    .into_any_element(),
                FirstTouchScreen::Returning => div()
                    .size_full()
                    .when_some(self.returning_screen.clone(), |el, view| el.child(view))
                    .into_any_element(),
                FirstTouchScreen::ImportMapping { .. } => div()
                    .size_full()
                    .when_some(self.import_screen.clone(), |el, view| el.child(view))
                    .into_any_element(),
                FirstTouchScreen::RestartRequired => div()
                    .p(px(crate::components::layout::PAGE_GUTTER))
                    .child(crate::labels::returning_user::IMPORT_PENDING)
                    .child(
                        Button::new("returning-quit")
                            .outline()
                            .label(crate::labels::returning_user::RESTART)
                            .on_click(cx.listener(|_, _, _, cx| cx.quit())),
                    )
                    .into_any_element(),
                FirstTouchScreen::Passphrase => div()
                    .size_full()
                    .when_some(self.passphrase_screen.clone(), |el, view| el.child(view))
                    .when(self.passphrase_screen.is_none(), |el| {
                        el.p(px(crate::components::layout::PAGE_GUTTER))
                            .child(first_touch::PASSPHRASE_PENDING)
                    })
                    .into_any_element(),
                FirstTouchScreen::Welcome => div()
                    .size_full()
                    .when_some(self.welcome_screen.clone(), |el, view| el.child(view))
                    .when(self.welcome_screen.is_none(), |el| {
                        el.p(px(crate::components::layout::PAGE_GUTTER))
                            .child(first_touch::WELCOME_PENDING)
                    })
                    .into_any_element(),
                FirstTouchScreen::Finished => unreachable!(),
            };
        }
        div()
            .size_full()
            .debug_selector(|| "yach-retained-workspace".to_owned())
            .child(match self.workspace {
                Workspace::Dashboard => div()
                    .size_full()
                    .child(self.dashboard.clone().cached(full()))
                    .into_any_element(),
                Workspace::Chat => div()
                    .size_full()
                    // Uncached: a cached page that re-renders switches off the transcript's own cache below it,
                    // and every keystroke re-renders the page.
                    .when_some(self.chat.clone(), |this, chat| this.child(chat))
                    .into_any_element(),
                Workspace::Project => div()
                    .size_full()
                    .when(self.received_page_active, |this| {
                        this.when_some(self.received_page.clone(), |this, page| this.child(page.cached(full())))
                    })
                    // Uncached, as Chat is: the page embeds a chat whose transcript keeps its own cache.
                    .when(!self.received_page_active, |this| {
                        this.when_some(self.project_view.clone(), |this, page| this.child(page))
                    })
                    .into_any_element(),
                Workspace::Ticket => div()
                    .size_full()
                    .when_some(self.ticket_page.clone(), |this, page| this.child(page.cached(full())))
                    .when(self.ticket_page.is_none(), |this| this.child(labels::NO_TICKET))
                    .into_any_element(),
                Workspace::Terminal => div()
                    .size_full()
                    .when_some(self.terminal.clone(), |this, page| this.child(page))
                    .into_any_element(),
                Workspace::Workshop => div()
                    .size_full()
                    // Uncached, as Chat is: the page embeds a chat whose transcript keeps its own cache.
                    .when_some(self.workshop.clone(), |this, page| this.child(page))
                    .into_any_element(),
                Workspace::Welcome => div().into_any_element(),
            })
            .into_any_element()
    }
}

/// Launch splash: toolbar mark, the filling yak, the current step and the ruled step strip.
/// A startup `failure` replaces the step line with the reason and a Quit button.
pub(crate) fn launch_splash(
    current: LaunchStep,
    provider: Option<String>,
    failure: Option<String>,
    cx: &App,
) -> AnyElement {
    let steps: Vec<_> = current
        .sequence()
        .iter()
        .map(|&step| {
            let state = match step.cmp(&current) {
                std::cmp::Ordering::Less => StepState::Done,
                std::cmp::Ordering::Equal => StepState::Current,
                std::cmp::Ordering::Greater => StepState::Upcoming,
            };
            (SharedString::from(step_label(step)), state)
        })
        .collect();
    let theme = cx.theme();
    let (border, foreground, muted) = (theme.border, theme.foreground, theme.muted_foreground);
    let toolbar = div()
        .h(px(56.0))
        .flex_none()
        .flex()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(border)
        .child(svg().data(YACH_MARK).size(px(24.0)).text_color(foreground))
        .child(ticket_heading(first_touch::APP_NAME));
    let failure = failure.map(|reason| StepFailure {
        what: first_touch::SERVICES_FAILED.into(),
        why: reason.into(),
        action: Button::new("launch-quit")
            .outline()
            .label(palette::QUIT_APPLICATION)
            .on_click(|_, _, cx| queue_desktop_action(DesktopAction::Quit, cx))
            .into_any_element(),
    });
    let line = div()
        .flex()
        .items_center()
        .gap_1()
        .text_color(muted)
        .child(step_label(current))
        .when_some(provider, |line, provider| {
            line.child(first_touch::ON_PROVIDER)
                .child(code_text(provider))
        })
        .into_any_element();
    div()
        .size_full()
        .p(px(crate::components::layout::PAGE_GUTTER))
        .flex()
        .flex_col()
        .child(toolbar)
        .child(
            step_screen(
                StepSpinner::Progress(px(200.0)),
                first_touch::LAUNCH_TITLE.into(),
                line,
                failure,
                &steps,
                cx,
            )
            .flex_1()
            .min_h_0(),
        )
        .into_any_element()
}

/// Layout of a retained page or bar drawn as a cached view: it fills its slot, so a frame in which
/// only another view changed reuses its last drawing.
fn full() -> StyleRefinement {
    StyleRefinement::default().size_full()
}
