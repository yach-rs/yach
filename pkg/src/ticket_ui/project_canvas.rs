use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Window, div,
};

use crate::application_runtime::Workspace;
use crate::application_ui::{
    commands::CommandContext,
    labels::{canvas as canvas_labels, project_view as labels},
    shell::services::DomainServices,
};
use crate::canvas_ui::{CanvasEvent, CanvasHost, CanvasView};
use crate::project::canvas::{CanvasBuiltins, CanvasSession, CanvasSurface};
use crate::project::{
    CanvasTab, GetProjectCanvasContextInput, ProjectFlyoverSection, ResolveCanvasScriptInput, ResolvedCanvasScript,
    ScriptSurface, dispatch_get_project_canvas_context, dispatch_resolve_canvas_script,
};
use crate::ticket::ProjectId;

struct ProjectCapability;

impl CanvasHost for ProjectCapability {
    fn live_session(&self, _: &CanvasSession, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        None
    }
}

pub(super) enum ProjectCanvasEvent {
    ExecuteCommand(&'static str, CommandContext),
    AskSonya(String),
}

/// Retains a project canvas and resolves its current context and script off the UI thread.
pub(super) struct ProjectCanvas {
    project_id: ProjectId,
    domains: DomainServices,
    tab: CanvasTab,
    surface: ScriptSurface,
    width: f64,
    generation: u64,
    failed: bool,
    canvas: Option<Entity<CanvasView>>,
    subscription: Option<Subscription>,
}

impl EventEmitter<ProjectCanvasEvent> for ProjectCanvas {}

/// Machine identity of a script slot; flyover sections are identified by section, not by tab.
fn script_key(tab: CanvasTab, surface: ScriptSurface) -> &'static str {
    match surface {
        ScriptSurface::ProjectFlyover { section } => match section {
            ProjectFlyoverSection::Readiness => "project.flyover.readiness",
            ProjectFlyoverSection::Changes => "project.flyover.changes",
            ProjectFlyoverSection::Actors => "project.flyover.actors",
            ProjectFlyoverSection::Tasks => "project.flyover.tasks",
        },
        _ => match tab {
            CanvasTab::Now => "project.now",
            CanvasTab::Flows => "project.flows",
            CanvasTab::River => "project.river",
            CanvasTab::Context => "project.context",
        },
    }
}

fn tab_label(tab: CanvasTab) -> &'static str {
    match tab {
        CanvasTab::Now => labels::NOW,
        CanvasTab::Flows => labels::FLOWS,
        CanvasTab::River => labels::RIVER,
        CanvasTab::Context => labels::CONTEXT,
    }
}

fn section_label(section: ProjectFlyoverSection) -> &'static str {
    match section {
        ProjectFlyoverSection::Readiness => labels::FLYOVER_READINESS,
        ProjectFlyoverSection::Changes => labels::FLYOVER_CHANGES,
        ProjectFlyoverSection::Actors => labels::FLYOVER_ACTORS,
        ProjectFlyoverSection::Tasks => labels::TASKS,
    }
}

impl ProjectCanvas {
    pub(super) fn new(project_id: ProjectId, domains: DomainServices, tab: CanvasTab, surface: ScriptSurface) -> Self {
        Self {
            project_id,
            domains,
            tab,
            surface,
            width: 0.0,
            generation: 0,
            failed: false,
            canvas: None,
            subscription: None,
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.width <= 0.0 {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let id = self.project_id.0.clone();
        let tab = self.tab;
        let surface = self.surface;
        let width = self.width;
        let task = self.domains.runtime.spawn(async move {
            let context =
                dispatch_get_project_canvas_context(&requests, GetProjectCanvasContextInput { project_id: id.clone() })
                    .await
                    .map_err(|_| ())?
                    .context;
            let script = dispatch_resolve_canvas_script(
                &requests,
                ResolveCanvasScriptInput {
                    project_id: Some(id),
                    tab,
                    surface,
                    width,
                },
            )
            .await
            .map_err(|_| ())?
            .result;
            Ok::<_, ()>((context, script))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok((project, script))) => {
                        let script = match script {
                            ResolvedCanvasScript::NoScript => None,
                            ResolvedCanvasScript::Script { source, .. } => {
                                Some((script_key(tab, surface).to_owned(), source))
                            }
                        };
                        let visual_surface = match surface {
                            ScriptSurface::ProjectFlyover { .. } | ScriptSurface::Flyover => CanvasSurface::Flyover,
                            _ => CanvasSurface::Page,
                        };
                        let builtins = CanvasBuiltins::for_project(project, visual_surface, width);
                        let context = CommandContext::Project(view.project_id.clone());
                        if let Some(canvas) = &view.canvas {
                            canvas.update(cx, |canvas, cx| {
                                canvas.update(script, builtins, Workspace::Project, context, cx)
                            });
                        } else {
                            let canvas = cx.new(|_| {
                                CanvasView::new(
                                    script,
                                    builtins,
                                    Workspace::Project,
                                    context,
                                    Rc::new(ProjectCapability),
                                )
                            });
                            view.subscription = Some(cx.subscribe(&canvas, |view, _, event, cx| match event {
                                CanvasEvent::ExecuteCommand(id, context) => {
                                    cx.emit(ProjectCanvasEvent::ExecuteCommand(id, context.clone()))
                                }
                                CanvasEvent::AskSonya => {
                                    // Flyover sections name their own section, never the placeholder tab.
                                    let (subject, surface_label) = match view.surface {
                                        ScriptSurface::ProjectFlyover { section } => {
                                            (section_label(section), canvas_labels::PROJECT_FLYOVER_SURFACE)
                                        }
                                        _ => (tab_label(view.tab), canvas_labels::PROJECT_PAGE_SURFACE),
                                    };
                                    cx.emit(ProjectCanvasEvent::AskSonya(canvas_labels::request_layout(
                                        subject,
                                        surface_label,
                                    )));
                                }
                            }));
                            view.canvas = Some(canvas);
                        }
                        view.failed = false;
                    }
                    _ => view.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ProjectCanvas {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();
        let measure = gpui::canvas(
            move |bounds, _, cx| {
                let width = f64::from(f32::from(bounds.size.width));
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if width > 0.0 && view.width != width {
                            view.width = width;
                            view.refresh(cx);
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .w_full()
        .h_0();
        let mut body = div().w_full().child(measure);
        if self.failed {
            body = body.child(labels::CANVAS_FAILED);
        } else if let Some(canvas) = &self.canvas {
            body = body.child(canvas.clone());
        } else {
            body = body.child(labels::LOADING);
        }
        body
    }
}
