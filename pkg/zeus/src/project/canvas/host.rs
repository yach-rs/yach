use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Window, div,
};

use crate::application::shell::services::DomainServices;
use crate::commands::CommandContext;
use crate::components::layout;
use crate::components::project_store::ProjectStore;
use crate::labels::{canvas as canvas_labels, project_view as labels};
use crate::settings::store::Workspace;
use hades::project::canvas::{
    CanvasBlock, CanvasBuiltins, CanvasSession, CanvasSurface, ProjectCanvasContext, project_change_map,
};
use hades::project::{
    CanvasTab, GetProjectCanvasContextInput, ProjectFlyoverSection, ResolveCanvasScriptInput, ResolvedCanvasScript,
    ScriptSurface, dispatch_get_project_canvas_context, dispatch_resolve_canvas_script,
};
use hades::ticket::ProjectId;
use {crate::project::canvas::CanvasEvent, crate::project::canvas::CanvasHost, crate::project::canvas::CanvasView};

struct ProjectCapability;

impl CanvasHost for ProjectCapability {
    fn live_session(&self, _: &CanvasSession, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        None
    }
}

enum Body {
    Script(Option<(String, String)>),
    Native(Vec<CanvasBlock>),
}

pub(crate) enum ProjectCanvasEvent {
    ExecuteCommand(&'static str, CommandContext),
    AskSonya(String),
    /// The canvas finished resolving; `populated` is false when it has no script or failed to load.
    Resolved {
        populated: bool,
    },
}

/// What a project canvas shows: an agent-written script slot, or Yach's own change map.
#[derive(Clone, Copy)]
pub(crate) enum ProjectCanvasSource {
    Script { tab: CanvasTab, surface: ScriptSurface },
    ChangeMap,
}

/// Retains a project canvas and resolves its current context and script off the UI thread.
pub(crate) struct ProjectCanvas {
    project_id: ProjectId,
    domains: DomainServices,
    source: ProjectCanvasSource,
    width: f64,
    generation: u64,
    failed: bool,
    canvas: Option<Entity<CanvasView>>,
    subscription: Option<Subscription>,
    /// The stored context this canvas last drew, to tell a real change from an unrelated store notification.
    shown: Option<Arc<ProjectCanvasContext>>,
    store_observer: Option<Subscription>,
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
            CanvasTab::Context => "project.context",
        },
    }
}

fn tab_label(tab: CanvasTab) -> &'static str {
    match tab {
        CanvasTab::Now => labels::NOW,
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
    pub(crate) fn new(project_id: ProjectId, domains: DomainServices, source: ProjectCanvasSource) -> Self {
        Self {
            project_id,
            domains,
            source,
            width: 0.0,
            generation: 0,
            failed: false,
            canvas: None,
            subscription: None,
            shown: None,
            store_observer: None,
        }
    }

    /// Shows the project's shared context from the project store, re-running only the script for this width.
    /// Every canvas of a project reads the same stored context; a change to it arrives through the store.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.width <= 0.0 {
            return;
        }
        let store = ProjectStore::global(cx);
        if self.store_observer.is_none()
            && let Some(store) = &store
        {
            self.store_observer = Some(cx.observe(store, |view, store, cx| {
                let latest = store.read(cx).canvas_context(&view.project_id.0);
                let changed = match (&latest, &view.shown) {
                    (Some(Ok(latest)), Some(shown)) => !Arc::ptr_eq(latest, shown),
                    (Some(_), None) => true,
                    _ => false,
                };
                if changed {
                    view.refresh(cx);
                }
            }));
        }
        // Without a store (isolated views) the context is read directly, as one request.
        let stored = match &store {
            Some(store) => match store.read(cx).canvas_context(&self.project_id.0) {
                Some(Ok(context)) => Some(context),
                Some(Err(())) => {
                    self.failed = true;
                    cx.emit(ProjectCanvasEvent::Resolved { populated: false });
                    cx.notify();
                    return;
                }
                None => return,
            },
            None => None,
        };
        self.shown = stored.clone();
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let id = self.project_id.0.clone();
        let source = self.source;
        let width = self.width;
        let task = self.domains.runtime.spawn(async move {
            let context = match stored {
                Some(context) => (*context).clone(),
                None => {
                    dispatch_get_project_canvas_context(
                        &requests,
                        GetProjectCanvasContextInput { project_id: id.clone() },
                    )
                    .await
                    .map_err(|_| ())?
                    .context
                }
            };
            let ProjectCanvasSource::Script { tab, surface } = source else {
                return Ok::<_, ()>((context, None));
            };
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
            Ok((context, Some(script)))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok((project, resolved))) => {
                        let visual_surface = match source {
                            ProjectCanvasSource::Script {
                                surface: ScriptSurface::ProjectFlyover { .. } | ScriptSurface::Flyover,
                                ..
                            } => CanvasSurface::Flyover,
                            _ => CanvasSurface::Page,
                        };
                        let builtins = CanvasBuiltins::for_project(project, visual_surface, width);
                        let context = CommandContext::Project(view.project_id.clone());
                        let populated = !matches!(resolved, Some(ResolvedCanvasScript::NoScript));
                        let body = match (source, resolved) {
                            (ProjectCanvasSource::Script { tab, surface }, Some(resolved)) => {
                                Body::Script(match resolved {
                                    ResolvedCanvasScript::NoScript => None,
                                    ResolvedCanvasScript::Script { source, .. } => {
                                        Some((script_key(tab, surface).to_owned(), source))
                                    }
                                })
                            }
                            _ => Body::Native(vec![project_change_map(&builtins)]),
                        };
                        if let Some(canvas) = &view.canvas {
                            canvas.update(cx, |canvas, cx| match body {
                                Body::Script(script) => {
                                    canvas.update(script, builtins, Workspace::Project, context, cx)
                                }
                                Body::Native(blocks) => {
                                    canvas.set_native(blocks, builtins, Workspace::Project, context, cx)
                                }
                            });
                        } else {
                            let host = Rc::new(ProjectCapability);
                            let canvas = cx.new(|_| match body {
                                Body::Script(script) => {
                                    CanvasView::new(script, builtins, Workspace::Project, context, host)
                                }
                                Body::Native(blocks) => {
                                    CanvasView::native(blocks, builtins, Workspace::Project, context, host)
                                }
                            });
                            view.subscription = Some(cx.subscribe(&canvas, |view, _, event, cx| match event {
                                CanvasEvent::ExecuteCommand(id, context) => {
                                    cx.emit(ProjectCanvasEvent::ExecuteCommand(id, context.clone()))
                                }
                                CanvasEvent::AskSonya => {
                                    // Flyover sections name their own section, never the placeholder tab.
                                    let ProjectCanvasSource::Script { tab, surface } = view.source else {
                                        return;
                                    };
                                    let (subject, surface_label) = match surface {
                                        ScriptSurface::ProjectFlyover { section } => {
                                            (section_label(section), canvas_labels::PROJECT_FLYOVER_SURFACE)
                                        }
                                        _ => (tab_label(tab), canvas_labels::PROJECT_PAGE_SURFACE),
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
                        cx.emit(ProjectCanvasEvent::Resolved { populated });
                    }
                    _ => {
                        view.failed = true;
                        cx.emit(ProjectCanvasEvent::Resolved { populated: false });
                    }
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
            let text = match self.source {
                ProjectCanvasSource::ChangeMap => labels::LOADING_CHANGE_MAP.to_owned(),
                ProjectCanvasSource::Script {
                    surface: ScriptSurface::ProjectFlyover { section },
                    ..
                } => labels::loading(section_label(section)),
                ProjectCanvasSource::Script { tab, .. } => labels::loading(tab_label(tab)),
            };
            body = body.child(layout::loading_line(text, cx));
        }
        body
    }
}
