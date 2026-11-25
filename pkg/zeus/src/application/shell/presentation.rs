use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, StyleRefinement,
    Styled as _, Window, div, px, svg,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};

use super::view::{FirstTouchScreen, LaunchStep, YachUserInterface};
use super::workspace::Workspace;
use crate::app::queue_desktop_action;
use crate::application::theme::{code_text, page_heading, ticket_heading};
use crate::components::layout::PAGE_PADDING;
use crate::labels::tickets_ui as labels;
use crate::labels::{first_touch, palette};
use crate::utils::desktop_action::DesktopAction;
use {crate::components::AppSpinner, crate::components::YACH_MARK};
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
            return match self.first_touch {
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
                    .when_some(self.chat.clone(), |this, chat| this.child(chat.cached(full())))
                    .into_any_element(),
                Workspace::Project => div()
                    .size_full()
                    .when_some(self.project_view.clone(), |this, page| this.child(page.cached(full())))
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
                    .when_some(self.workshop.clone(), |this, page| this.child(page.cached(full())))
                    .into_any_element(),
                Workspace::Reports => div()
                    .size_full()
                    .when_some(self.reports.clone(), |this, page| this.child(page.cached(full())))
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
    let steps = current.sequence();
    let done = steps.iter().filter(|step| **step < current).count();
    let progress = done as f32 / steps.len() as f32;
    let theme = cx.theme();
    let (border, foreground, muted, passed, active, danger) = (
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.green,
        theme.cyan,
        theme.danger,
    );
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
    let line = match failure {
        Some(reason) => div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.0))
            .child(div().text_color(danger).child(first_touch::SERVICES_FAILED))
            .child(div().text_color(muted).child(reason))
            .child(
                Button::new("launch-quit")
                    .outline()
                    .label(palette::QUIT_APPLICATION)
                    .on_click(|_, _, cx| queue_desktop_action(DesktopAction::Quit, cx)),
            ),
        None => div()
            .flex()
            .items_center()
            .gap_1()
            .text_color(muted)
            .child(step_label(current))
            .when_some(provider, |line, provider| {
                line.child(first_touch::ON_PROVIDER)
                    .child(code_text(provider))
            }),
    };
    let body = div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(28.0))
        .child(AppSpinner::new(px(200.0), progress))
        .child(page_heading(first_touch::LAUNCH_TITLE))
        .child(line);
    let strip = div()
        .h(px(40.0))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(20.0))
        .border_t_1()
        .border_color(border)
        .text_xs()
        .children(steps.iter().map(|&step| {
            let dot = div().size(px(8.0)).rounded_full();
            let dot = match step.cmp(&current) {
                std::cmp::Ordering::Less => dot.bg(passed),
                std::cmp::Ordering::Equal => dot.bg(active),
                std::cmp::Ordering::Greater => dot.border_1().border_color(muted),
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_color(if step == current { foreground } else { muted })
                .child(dot)
                .child(step_label(step))
        }));
    div()
        .size_full()
        .p(px(crate::components::layout::PAGE_GUTTER))
        .flex()
        .flex_col()
        .child(toolbar)
        .child(body)
        .child(strip)
        .into_any_element()
}

/// Layout of a retained page or bar drawn as a cached view: it fills its slot, so a frame in which
/// only another view changed reuses its last drawing.
fn full() -> StyleRefinement {
    StyleRefinement::default().size_full()
}
