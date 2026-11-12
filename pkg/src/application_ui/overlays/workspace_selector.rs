//! Retained compact-cup selector for the two project collections.

use std::time::Duration;

use gpui::{
    App, Bounds, Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _,
    PathBuilder, Pixels, Point, Render, Styled as _, Subscription, Task, Window, canvas, div, px, relative,
};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, button::ButtonVariants as _};

use super::super::components::Button;
use super::super::labels::switcher as labels;

const ARC_WIDTH: f32 = 320.0;
const ARC_RADIUS: f32 = ARC_WIDTH / 2.0;
const PROXIMITY_WIDTH: f32 = 520.0;
const PROXIMITY_HEIGHT: f32 = 70.0;

/// The project collection displayed by the dashboard and navigator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceChoice {
    Machine,
    Agents,
}

/// Selection and visibility requests for the overlay owner.
pub(crate) enum WorkspaceSelectorEvent {
    Selected(WorkspaceChoice),
    RevealRequested,
    DismissRequested,
}

pub(crate) struct WorkspaceSelectorOverlay {
    selected: WorkspaceChoice,
    visible: bool,
    pointer_inside: bool,
    focused: bool,
    exit_generation: u64,
    exit_task: Option<Task<()>>,
    focus_handle: FocusHandle,
    focus_observers: Vec<Subscription>,
    focus_observers_registered: bool,
}

impl WorkspaceSelectorOverlay {
    pub(crate) fn new(selected: WorkspaceChoice, cx: &mut Context<Self>) -> Self {
        Self {
            selected,
            visible: false,
            pointer_inside: false,
            focused: false,
            exit_generation: 0,
            exit_task: None,
            focus_handle: cx.focus_handle(),
            focus_observers: Vec::new(),
            focus_observers_registered: false,
        }
    }

    pub(crate) fn set_selected(&mut self, selected: WorkspaceChoice, cx: &mut Context<Self>) {
        if self.selected != selected {
            self.selected = selected;
            cx.notify();
        }
    }

    pub(crate) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if !visible {
            self.cancel_exit();
            self.pointer_inside = false;
        }
        cx.notify();
    }

    pub(crate) fn update_pointer(
        &mut self,
        position: Point<Pixels>,
        window_width: Pixels,
        reveals_allowed: bool,
        cx: &mut Context<Self>,
    ) {
        if !reveals_allowed {
            self.set_visible(false, cx);
            return;
        }
        self.pointer_inside = pointer_over_arc(position, window_width);
        if self.pointer_inside {
            self.cancel_exit();
        }
        if (self.pointer_inside || pointer_in_proximity(position, window_width)) && !self.visible {
            self.visible = true;
            cx.emit(WorkspaceSelectorEvent::RevealRequested);
            cx.notify();
        }
        if !self.pointer_inside {
            self.schedule_exit(cx);
        }
    }

    fn cancel_exit(&mut self) {
        self.exit_generation = self.exit_generation.wrapping_add(1);
        self.exit_task = None;
    }

    fn schedule_exit(&mut self, cx: &mut Context<Self>) {
        if !self.visible || self.pointer_inside || self.focused || self.exit_task.is_some() {
            return;
        }
        self.exit_generation = self.exit_generation.wrapping_add(1);
        let generation = self.exit_generation;
        self.exit_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(450))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.exit_generation == generation && !this.pointer_inside && !this.focused {
                    this.visible = false;
                    this.exit_task = None;
                    cx.emit(WorkspaceSelectorEvent::DismissRequested);
                    cx.notify();
                }
            });
        }));
    }

    fn register_focus_observers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_observers_registered {
            return;
        }
        let focused = cx.on_focus_in(&self.focus_handle, window, |this, _, cx| {
            this.focused = true;
            this.cancel_exit();
            if !this.visible {
                this.visible = true;
                cx.emit(WorkspaceSelectorEvent::RevealRequested);
            }
            cx.notify();
        });
        let blurred = cx.on_focus_out(&self.focus_handle, window, |this, _, _, cx| {
            this.focused = false;
            this.schedule_exit(cx);
        });
        self.focus_observers.extend([focused, blurred]);
        self.focus_observers_registered = true;
    }
}

impl Render for WorkspaceSelectorOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.register_focus_observers(window, cx);
        let selected = self.selected;
        let offset = (window.viewport_size().width.as_f32() - ARC_WIDTH) / 2.0;
        div()
            .absolute()
            .top(px(if self.visible { -1.0 } else { -ARC_RADIUS - 1.0 }))
            .left(px(offset))
            .w(px(ARC_WIDTH))
            .h(px(ARC_RADIUS))
            .track_focus(&self.focus_handle)
            .child(cup(selected))
            .child(
                div()
                    .absolute()
                    .top(px(50.0))
                    .left(relative(0.15))
                    .right(relative(0.15))
                    .flex()
                    .justify_between()
                    .child(workspace_button(
                        "workspace-machine",
                        labels::MACHINE,
                        labels::SELECT_MACHINE,
                        selected == WorkspaceChoice::Machine,
                        cx.listener(|_, _, _, cx| cx.emit(WorkspaceSelectorEvent::Selected(WorkspaceChoice::Machine))),
                    ))
                    .child(workspace_button(
                        "workspace-agents",
                        labels::AGENTS,
                        labels::SELECT_AGENTS,
                        selected == WorkspaceChoice::Agents,
                        cx.listener(|_, _, _, cx| cx.emit(WorkspaceSelectorEvent::Selected(WorkspaceChoice::Agents))),
                    )),
            )
    }
}

impl EventEmitter<WorkspaceSelectorEvent> for WorkspaceSelectorOverlay {}

fn pointer_in_proximity(position: Point<Pixels>, window_width: Pixels) -> bool {
    (0.0..=PROXIMITY_HEIGHT).contains(&position.y.as_f32())
        && (position.x.as_f32() - window_width.as_f32() / 2.0).abs() <= PROXIMITY_WIDTH / 2.0
}

fn pointer_over_arc(position: Point<Pixels>, window_width: Pixels) -> bool {
    let y = position.y.as_f32();
    (0.0..=ARC_RADIUS).contains(&y)
        && (position.x.as_f32() - window_width.as_f32() / 2.0).abs() <= (ARC_RADIUS.powi(2) - y.powi(2)).sqrt()
}

fn workspace_button(
    id: &'static str,
    label: &'static str,
    accessibility_label: &'static str,
    selected: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let button = Button::new(id)
        .label(label)
        .accessibility_label(accessibility_label)
        .selected(selected)
        .compact()
        .rounded(px(2.0))
        .on_click(on_click);
    if selected { button.primary() } else { button.ghost() }
}

fn cup(selected: WorkspaceChoice) -> impl IntoElement {
    canvas(
        move |bounds, _, cx| {
            let theme = cx.theme();
            (
                cup_path(bounds, false),
                cup_path(bounds, true),
                sector_path(bounds, selected),
                theme.colors.popover,
                theme.colors.foreground.opacity(0.42),
                theme.colors.list_active.opacity(0.42),
            )
        },
        |_, (fill, outline, sector, fill_color, outline_color, sector_color), window, _| {
            if let Some(path) = fill {
                window.paint_path(path, fill_color);
            }
            if let Some(path) = sector {
                window.paint_path(path, sector_color);
            }
            if let Some(path) = outline {
                window.paint_path(path, outline_color);
            }
        },
    )
    .size_full()
}

fn cup_path(bounds: Bounds<Pixels>, outline: bool) -> Option<gpui::Path<Pixels>> {
    let mut path = if outline {
        PathBuilder::stroke(px(1.0))
    } else {
        PathBuilder::fill()
    };
    path.move_to(point(0.0, 0.0));
    path.arc_to(
        point(ARC_RADIUS, ARC_RADIUS),
        px(0.0),
        false,
        false,
        point(ARC_WIDTH, 0.0),
    );
    if !outline {
        path.close();
    }
    path.translate(bounds.origin);
    path.build().ok()
}

fn sector_path(bounds: Bounds<Pixels>, selected: WorkspaceChoice) -> Option<gpui::Path<Pixels>> {
    let mut path = PathBuilder::fill();
    let (start, end) = match selected {
        WorkspaceChoice::Machine => (point(0.0, 0.0), point(ARC_RADIUS, ARC_RADIUS)),
        WorkspaceChoice::Agents => (point(ARC_RADIUS, ARC_RADIUS), point(ARC_WIDTH, 0.0)),
    };
    path.move_to(start);
    path.arc_to(point(ARC_RADIUS, ARC_RADIUS), px(0.0), false, false, end);
    path.line_to(point(ARC_RADIUS, 0.0));
    path.close();
    path.translate(bounds.origin);
    path.build().ok()
}

fn point(x: f32, y: f32) -> Point<Pixels> {
    Point::new(px(x), px(y))
}
