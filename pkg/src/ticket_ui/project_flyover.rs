use corv::SessionLaunchConfig;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};
use std::path::PathBuf;

use super::project_canvas::{ProjectCanvas, ProjectCanvasEvent};
use super::sonya_bar::SonyaBar;
use crate::application_ui::{
    commands::CommandContext,
    components::Button,
    labels::{project_view, tickets_ui},
    shell::services::DomainServices,
    theme,
};
use crate::bridges::DiscussBridge;
use crate::project::{CanvasTab, GetProjectInput, ScriptSurface, dispatch_get_project, ensure_project_sonya_session};
use crate::ticket::ProjectId;
use crate::user::{GetUserStateInput, dispatch_get_user_state};

/// Stable identity reserved for the project flyover command.
pub(crate) const OPEN_PROJECT_FLYOVER_ID: &str = "yach.open-project-flyover";

pub(crate) enum ProjectFlyoverEvent {
    DismissRequested,
    ExecuteCommand(&'static str, CommandContext),
}

/// Fixed project flyover frame around the retained script-driven body.
pub(crate) struct ProjectFlyover {
    project_id: ProjectId,
    domains: DomainServices,
    title: Option<String>,
    failed: bool,
    generation: u64,
    canvas: Entity<ProjectCanvas>,
    sonya_bar: Entity<SonyaBar>,
    config_dir: Option<PathBuf>,
    focus: FocusHandle,
    _events: Subscription,
    _watch: Task<()>,
}

impl EventEmitter<ProjectFlyoverEvent> for ProjectFlyover {}

impl ProjectFlyover {
    pub(crate) fn new(
        project_id: ProjectId,
        domains: DomainServices,
        bridge: DiscussBridge,
        config_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sonya_bar = cx.new(|cx| SonyaBar::new(bridge, domains.runtime.clone(), window, cx));
        let canvas = cx.new(|_| {
            ProjectCanvas::new(
                project_id.clone(),
                domains.clone(),
                CanvasTab::Now,
                ScriptSurface::ProjectFlyover,
            )
        });
        let events = cx.subscribe(&canvas, |view: &mut Self, _, event, cx| match event {
            ProjectCanvasEvent::ExecuteCommand(id, context) => {
                cx.emit(ProjectFlyoverEvent::ExecuteCommand(id, context.clone()))
            }
            ProjectCanvasEvent::AskSonya(text) => view
                .sonya_bar
                .update(cx, |bar, cx| bar.ask(text.clone(), cx)),
        });
        let mut updates = domains.generation();
        let watch = cx.spawn(async move |weak, cx| {
            while updates.changed().await.is_ok() {
                if weak
                    .update(cx, |view: &mut Self, cx| view.refresh(cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut view = Self {
            project_id,
            domains,
            title: None,
            failed: false,
            generation: 0,
            canvas,
            sonya_bar,
            config_dir,
            focus: cx.focus_handle(),
            _events: events,
            _watch: watch,
        };
        view.refresh(cx);
        view
    }

    pub(crate) fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.canvas.update(cx, |canvas, cx| canvas.refresh(cx));
        self.sonya_bar.update(cx, |bar, cx| bar.bind(None, cx));
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let config_dir = self.config_dir.clone();
        let task = self.domains.runtime.spawn(async move {
            let project = dispatch_get_project(
                &requests,
                GetProjectInput {
                    project_id: project_id.clone(),
                },
            )
            .await;
            let session = if let Some(config_dir) = config_dir {
                if let Some(provider) = dispatch_get_user_state(&requests, GetUserStateInput {})
                    .await
                    .ok()
                    .and_then(|user| user.state.first_touch.selected_provider)
                {
                    ensure_project_sonya_session(
                        &config_dir,
                        &requests,
                        &project_id,
                        &provider,
                        &SessionLaunchConfig::default(),
                    )
                    .await
                    .ok()
                } else {
                    None
                }
            } else {
                None
            };
            (project, session)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok((Ok(output), session)) => {
                        view.title = Some(output.project.name);
                        view.failed = false;
                        view.sonya_bar.update(cx, |bar, cx| bar.bind(session, cx));
                    }
                    _ => view.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ProjectFlyover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = (window.bounds().size.width.as_f32() * 0.4)
            .clamp(540.0, 800.0)
            .min(window.bounds().size.width.as_f32() * 0.92);
        let title = if self.failed {
            project_view::FAILED.to_owned()
        } else {
            self.title
                .clone()
                .unwrap_or_else(|| project_view::LOADING.to_owned())
        };
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .id("project-flyover-backdrop")
            .bg(cx.theme().background.opacity(0.38))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectFlyoverEvent::DismissRequested)))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .bg(cx.theme().background)
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .track_focus(&self.focus)
                    .id("project-flyover-panel")
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(theme::page_heading(title))
                            .child(div().flex_1())
                            .child(
                                Button::new("project-flyover-close")
                                    .label(tickets_ui::CLOSE_FLYOVER)
                                    .ghost()
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(ProjectFlyoverEvent::DismissRequested)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("project-flyover-canvas")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(self.canvas.clone()),
                    )
                    .child(self.sonya_bar.clone()),
            )
    }
}
