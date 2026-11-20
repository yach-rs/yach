//! Retained top-edge pendant for switching workspaces, drawn compact or comfortable.

use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, button::ButtonVariants as _,
};

use crate::application_runtime::WorkspaceSwitcherStyle;

use super::super::components::Button;
use super::super::labels::switcher as labels;
use super::super::theme;

const PROXIMITY_WIDTH: f32 = 520.0;
const PROXIMITY_HEIGHT: f32 = 70.0;
const PADDING_X: f32 = 10.0;
const COMFORTABLE_CELL: (f32, f32) = (64.0, 44.0);
const COMFORTABLE_GAP: f32 = 2.0;
const COMFORTABLE_HEIGHT: f32 = 6.0 + COMFORTABLE_CELL.1 + 8.0;
const COMPACT_CELL: (f32, f32) = (32.0, 28.0);
const COMPACT_GAP: f32 = 4.0;
const COMPACT_HEIGHT: f32 = 4.0 + COMPACT_CELL.1 + 6.0;
const CAPTION_GAP: f32 = 8.0;
const CAPTION_HEIGHT: f32 = 24.0;
const CORNER: f32 = 18.0;

const MONITOR_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/><line x1="12" x2="12" y1="17" y2="21"/></svg>"#;
// Lucide message-circle, supplied by gpui-kit-assets but not in its default icon set.
const CHAT_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2.992 16.342a2 2 0 0 1 .094 1.167l-1.065 3.29a1 1 0 0 0 1.236 1.168l3.413-.998a2 2 0 0 1 1.099.092 10 10 0 1 0-4.777-4.719"/></svg>"#;
const BOT_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/></svg>"#;
const TERMINAL_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m7 11 2-2-2-2"/><path d="M11 13h4"/><rect width="18" height="18" x="3" y="3" rx="2" ry="2"/></svg>"#;
const WRENCH_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/></svg>"#;
const USER_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 12a5 5 0 1 0 0-10 5 5 0 0 0 0 10Zm0 2c-5.33 0-9 2.69-9 6v2h18v-2c0-3.31-3.67-6-9-6Z"/></svg>"#;
const REPORTS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 3v17h17"/><path d="M8 16v-4M12 16V7M16 16v-6M20 16V5"/></svg>"#;
/// The workspaces offered by the pendant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceChoice {
    Machine,
    Chat,
    Agents,
    Myself,
    Terminal,
    Workshop,
    Reports,
}

impl WorkspaceChoice {
    const ALL: [Self; 7] = [
        Self::Machine,
        Self::Chat,
        Self::Terminal,
        Self::Agents,
        Self::Workshop,
        Self::Reports,
        Self::Myself,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Machine => "workspace-machine",
            Self::Chat => "workspace-chat",
            Self::Agents => "workspace-agents",
            Self::Myself => "workspace-myself",
            Self::Terminal => "workspace-terminal",
            Self::Workshop => "workspace-workshop",
            Self::Reports => "workspace-reports",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Machine => labels::MACHINE,
            Self::Chat => labels::CHAT,
            Self::Agents => labels::AGENTS,
            Self::Myself => labels::MYSELF,
            Self::Terminal => labels::TERMINAL,
            Self::Workshop => labels::WORKSHOP,
            Self::Reports => labels::REPORTS,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Machine => labels::MACHINE_DESCRIPTION,
            Self::Chat => labels::CHAT_DESCRIPTION,
            Self::Agents => labels::AGENTS_DESCRIPTION,
            Self::Myself => labels::MYSELF_DESCRIPTION,
            Self::Terminal => labels::TERMINAL_DESCRIPTION,
            Self::Workshop => labels::WORKSHOP_DESCRIPTION,
            Self::Reports => labels::REPORTS_DESCRIPTION,
        }
    }

    fn accessibility_label(self) -> &'static str {
        match self {
            Self::Machine => labels::SELECT_MACHINE,
            Self::Chat => labels::SELECT_CHAT,
            Self::Agents => labels::SELECT_AGENTS,
            Self::Myself => labels::SELECT_MYSELF,
            Self::Terminal => labels::SELECT_TERMINAL,
            Self::Workshop => labels::SELECT_WORKSHOP,
            Self::Reports => labels::SELECT_REPORTS,
        }
    }

    fn icon(self) -> Icon {
        Icon::default().data(match self {
            Self::Machine => MONITOR_ICON,
            Self::Chat => CHAT_ICON,
            Self::Agents => BOT_ICON,
            Self::Myself => USER_ICON,
            Self::Terminal => TERMINAL_ICON,
            Self::Workshop => WRENCH_ICON,
            Self::Reports => REPORTS_ICON,
        })
    }

    fn available(self, workshop_visible: bool) -> bool {
        !matches!(self, Self::Workshop) || workshop_visible
    }
}

/// Pendant size for a style: (width, height of the hover area).
fn pendant_size(style: WorkspaceSwitcherStyle) -> (f32, f32) {
    let count = WorkspaceChoice::ALL.len() as f32;
    match style {
        WorkspaceSwitcherStyle::Comfortable => (
            count * COMFORTABLE_CELL.0 + (count - 1.0) * COMFORTABLE_GAP + 2.0 * PADDING_X,
            COMFORTABLE_HEIGHT,
        ),
        WorkspaceSwitcherStyle::Compact => (
            count * COMPACT_CELL.0 + (count - 1.0) * COMPACT_GAP + 2.0 * PADDING_X,
            COMPACT_HEIGHT + CAPTION_GAP + CAPTION_HEIGHT,
        ),
    }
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
    workshop_visible: bool,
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
            workshop_visible: false,
        }
    }

    pub(crate) fn set_selected(&mut self, selected: WorkspaceChoice, cx: &mut Context<Self>) {
        if self.selected != selected {
            self.selected = selected;
            cx.notify();
        }
    }

    pub(crate) fn set_workshop_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.workshop_visible = visible;
        cx.notify();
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
        self.pointer_inside = pointer_over_pendant(position, window_width, theme::workspace_switcher_style(cx));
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
        let style = theme::workspace_switcher_style(cx);
        let (width, height) = pendant_size(style);
        let offset = (window.viewport_size().width.as_f32() - width) / 2.0;
        let comfortable = style == WorkspaceSwitcherStyle::Comfortable;
        let mut pendant = div()
            .flex()
            .flex_row()
            .gap(px(if comfortable { COMFORTABLE_GAP } else { COMPACT_GAP }))
            .px(px(PADDING_X))
            .pt(px(if comfortable { 6.0 } else { 4.0 }))
            .pb(px(if comfortable { 8.0 } else { 6.0 }))
            .bg(cx.theme().popover)
            .border_1()
            .border_t_0()
            .border_color(cx.theme().border)
            .rounded_bl(px(CORNER))
            .rounded_br(px(CORNER));
        for choice in WorkspaceChoice::ALL {
            pendant = pendant.child(if comfortable {
                self.captioned_cell(choice, cx).into_any_element()
            } else {
                self.icon_cell(choice, cx).into_any_element()
            });
        }
        div()
            .absolute()
            .top(px(if self.visible { 0.0 } else { -height - 1.0 }))
            .left(px(offset))
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(CAPTION_GAP))
            .track_focus(&self.focus_handle)
            .child(pendant)
            .when(!comfortable, |root| root.child(self.caption(cx)))
    }
}

impl WorkspaceSelectorOverlay {
    fn select(&self, choice: WorkspaceChoice, cx: &mut Context<Self>) {
        if choice.available(self.workshop_visible) {
            cx.emit(WorkspaceSelectorEvent::Selected(choice));
        }
    }

    /// Comfortable: icon over its name; the current workspace takes the selection tint.
    fn captioned_cell(&self, choice: WorkspaceChoice, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = self.selected == choice;
        let theme = cx.theme();
        let (icon_color, text_color) = if selected {
            (theme.primary, theme.foreground)
        } else {
            (theme.muted_foreground, theme.muted_foreground)
        };
        let (active, hover) = (theme.list_active, theme.list_hover);
        div()
            .id(choice.id())
            .w(px(COMFORTABLE_CELL.0))
            .h(px(COMFORTABLE_CELL.1))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(2.0))
            .rounded(px(10.0))
            .text_size(px(12.0))
            .text_color(text_color)
            .when(selected, |cell| cell.bg(active))
            .when(!choice.available(self.workshop_visible), |cell| cell.opacity(0.4))
            .when(choice.available(self.workshop_visible) && !selected, |cell| {
                cell.cursor_pointer().hover(move |cell| cell.bg(hover))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.select(choice, cx)))
            .child(choice.icon().with_size(px(16.0)).text_color(icon_color))
            .child(choice.name())
    }

    /// Compact: an icon-only button; the caption below names the current workspace.
    fn icon_cell(&self, choice: WorkspaceChoice, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = self.selected == choice;
        let button = Button::new(choice.id())
            .icon(choice.icon())
            .accessibility_label(choice.accessibility_label())
            .selected(selected)
            .disabled(!choice.available(self.workshop_visible))
            .w(px(COMPACT_CELL.0))
            .h(px(COMPACT_CELL.1))
            .rounded(px(12.0))
            .on_click(cx.listener(move |this, _, _, cx| this.select(choice, cx)));
        if selected { button.primary() } else { button.ghost() }
    }

    fn caption(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .h(px(CAPTION_HEIGHT))
            .px(px(8.0))
            .flex()
            .items_center()
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(px(4.0))
            .text_size(px(12.0))
            .child(labels::current(self.selected.name(), self.selected.description()))
    }
}

impl EventEmitter<WorkspaceSelectorEvent> for WorkspaceSelectorOverlay {}

fn pointer_in_proximity(position: Point<Pixels>, window_width: Pixels) -> bool {
    (0.0..=PROXIMITY_HEIGHT).contains(&position.y.as_f32())
        && (position.x.as_f32() - window_width.as_f32() / 2.0).abs() <= PROXIMITY_WIDTH / 2.0
}

fn pointer_over_pendant(position: Point<Pixels>, window_width: Pixels, style: WorkspaceSwitcherStyle) -> bool {
    let (width, height) = pendant_size(style);
    (0.0..=height).contains(&position.y.as_f32())
        && (position.x.as_f32() - window_width.as_f32() / 2.0).abs() <= width / 2.0
}
