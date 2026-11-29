/// Search and execution state for the native command palette.
use gpui::{
    Action, Anchor, Animation, AnimationExt as _, App, AppContext as _, Context, Div, ElementId, Entity, EventEmitter,
    Focusable as _, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, Role, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_kit::component::Disableable;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, button::ButtonVariants as _};
use linkme::distributed_slice;

use super::super::shell::YachUserInterface;
use super::coordinator::{OVERLAY_TRANSITION_DURATION, Overlay, TransitionPhase, overlay_transition_easing};
use crate::commands::keyboard::EffectiveBindingProvider;
use crate::commands::palette::PaletteModel;
use crate::commands::{
    COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection, install_handler,
};
use crate::components;
use crate::labels::{menubar as menu_labels, palette as labels};
use crate::settings::store::Workspace as BindingWorkspace;

const PANEL_WIDTH: f32 = 580.0;
const PANEL_TOP_RATIO: f32 = 0.1;
const WINDOW_MARGIN: f32 = 16.0;
const PANEL_BOTTOM_MARGIN: f32 = 32.0;
const PANEL_MAX_HEIGHT: f32 = 430.0;
const SEARCH_HEIGHT: f32 = 36.0;
const FOOTER_HEIGHT: f32 = 28.0;
const TRIGGER_ID: &str = "yach-command-palette-anchor";
const POPOVER_ID: &str = "yach-command-palette";
pub(crate) const OPEN_COMMAND_PALETTE_ID: &str = "yach.open-command-palette";

#[distributed_slice(COMMANDS)]
static OPEN_PALETTE: &dyn Command = &OpenCommandPalette;

#[derive(Clone, Debug, Default, PartialEq, Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct OpenCommandPalette;

impl Command for OpenCommandPalette {
    fn id(&self) -> &'static str {
        OPEN_COMMAND_PALETTE_ID
    }

    fn label(&self) -> &'static str {
        labels::OPEN_PALETTE
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }

    fn default_shortcut(&self) -> Option<&'static str> {
        Some("secondary-shift-p")
    }

    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::Tools,
            subsection: Some(MenuSubsection::Commands),
            order: 0,
        })
    }

    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div {
        install_handler::<Self>(root, cx)
    }

    fn execute(
        &self,
        shell: &mut YachUserInterface,
        _: CommandContext,
        window: &mut Window,
        cx: &mut Context<YachUserInterface>,
    ) {
        shell.toggle_overlay(Overlay::CommandPalette, window, cx);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Transition {
    pub(crate) phase: Option<TransitionPhase>,
    pub(crate) generation: u64,
    pub(crate) reduced_motion: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum PaletteEvent {
    Dismiss,
    Execute(&'static dyn Command),
}

pub(crate) struct CommandPaletteOverlay {
    search: Entity<components::InputState>,
    _search_subscription: Subscription,
    model: PaletteModel,
    workspace: BindingWorkspace,
    scroll_handle: ScrollHandle,
    transition: Transition,
}

impl CommandPaletteOverlay {
    pub(crate) fn new(
        workspace: BindingWorkspace,
        context: CommandContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| components::InputState::new(window, cx).placeholder(labels::SEARCH));
        let subscription = cx.subscribe(&search, |this, input, event, cx| {
            if matches!(event, components::InputEvent::Change) {
                this.search_changed(input.read(cx).value().to_string());
                cx.notify();
            }
        });
        Self {
            search,
            _search_subscription: subscription,
            model: PaletteModel::new(workspace, context.clone()),
            workspace,
            scroll_handle: ScrollHandle::new(),
            transition: Transition {
                phase: None,
                generation: 0,
                reduced_motion: false,
            },
        }
    }

    pub(crate) fn prepare_open(
        &mut self,
        workspace: BindingWorkspace,
        context: CommandContext,
        transition: Transition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.model.set_workspace(workspace);
        self.model.set_context(context.clone());
        self.workspace = workspace;
        self.model.reset();
        self.scroll_handle
            .scroll_to_top_of_item(self.model.selected_index());
        self.search
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.transition = transition;
        cx.notify();
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(crate) fn set_workspace(&mut self, workspace: BindingWorkspace, cx: &mut Context<Self>) {
        if self.model.set_workspace(workspace) {
            self.workspace = workspace;
            cx.notify();
        }
    }

    pub(crate) fn set_context(&mut self, context: CommandContext, cx: &mut Context<Self>) {
        if self.model.set_context(context) {
            cx.notify();
        }
    }
    pub(crate) fn clear_transition(&mut self) {
        self.transition.phase = None;
    }

    pub(crate) fn set_transition(&mut self, transition: Transition) {
        self.transition = transition;
    }

    fn search_changed(&mut self, query: String) {
        self.model.set_query(query);
        self.scroll_handle
            .scroll_to_top_of_item(self.model.selected_index());
    }

    fn move_selection(&mut self, direction: i8, cx: &mut Context<Self>) {
        self.model.move_selection(direction);
        self.scroll_handle.scroll_to_item(self.model.selected_index());
        cx.notify();
    }
}

impl EventEmitter<PaletteEvent> for CommandPaletteOverlay {}

impl Render for CommandPaletteOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = window.bounds();
        let bindings = EffectiveBindingProvider::global(cx).clone();
        let workspace = self.workspace;
        let actions = self
            .model
            .results()
            .iter()
            .map(|command| {
                (
                    *command,
                    self.model
                        .shortcut_for(command.id(), &bindings, workspace)
                        .map(str::to_owned),
                    self.model.disabled_reason(*command),
                )
            })
            .collect::<Vec<_>>();
        let selected_index = self
            .model
            .selected_command()
            .map(|_| self.model.selected_index());
        let search = self.search.clone();
        let scroll_handle = self.scroll_handle.clone();
        let focus_handle = search.read(cx).focus_handle(cx).clone();
        let panel_width = (bounds.size.width.as_f32() - WINDOW_MARGIN * 2.0).clamp(1.0, PANEL_WIDTH);
        let panel_top = (bounds.size.height.as_f32() * PANEL_TOP_RATIO).max(0.0);
        let panel_height = (bounds.size.height.as_f32() - panel_top - PANEL_BOTTOM_MARGIN)
            .max(1.0)
            .clamp(1.0, PANEL_MAX_HEIGHT);
        let result_height = (panel_height - SEARCH_HEIGHT - FOOTER_HEIGHT - 32.0).max(1.0);
        let border_color = cx.theme().colors.border;
        let popover_background = cx.theme().colors.popover;
        let transition = self.transition;
        // Travel only far enough to clear the top edge, so the whole transition is visible motion.
        let travel = panel_top + panel_height;
        let generation = transition.generation;
        let reduced_motion = transition.reduced_motion;
        let phase = transition.phase;
        let entity = cx.entity().clone();
        let key_down = cx.listener(|this, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
            "up" => this.move_selection(-1, cx),
            "down" => this.move_selection(1, cx),
            "enter" => {
                if let Some(command) = this.model.selected_command() {
                    cx.emit(PaletteEvent::Execute(command));
                }
            }
            "escape" => cx.emit(PaletteEvent::Dismiss),
            _ => {}
        });
        let content_entity = entity.clone();
        let content_search = search.clone();
        let content_actions = actions.clone();
        let content_scroll_handle = scroll_handle.clone();
        let popover = Popover::new(POPOVER_ID)
            .anchor(Anchor::TopCenter)
            .offset(px(panel_top))
            .trigger(
                components::Button::new(TRIGGER_ID)
                    .ghost()
                    .compact()
                    .shadow_none()
                    .tab_stop(false)
                    .w(px(1.0))
                    .h(px(1.0))
                    .p_0()
                    .opacity(0.0),
            )
            .open(true)
            .overlay_closable(true)
            .appearance(false)
            .track_focus(&focus_handle)
            .on_open_change(move |open, _, app| {
                if !*open {
                    entity.update(app, |_, cx| cx.emit(PaletteEvent::Dismiss));
                }
            })
            .content(move |_, _, popover_cx| {
                let content = render_content(
                    &content_entity,
                    &content_search,
                    &content_actions,
                    selected_index,
                    &content_scroll_handle,
                    result_height,
                    popover_cx,
                );
                let surface = div()
                    .id("yach-command-palette-content")
                    .debug_selector(|| "yach-command-palette-content".to_owned())
                    .w(px(panel_width))
                    .max_w(px(panel_width))
                    .max_h(px(panel_height))
                    .rounded(px(4.0))
                    .bg(popover_background)
                    .border_1()
                    .border_color(border_color)
                    .p_0()
                    .shadow_none()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(content);
                if reduced_motion {
                    return surface.into_any_element();
                }
                let Some(phase) = phase else {
                    return surface.into_any_element();
                };
                let animation = Animation::new(OVERLAY_TRANSITION_DURATION).with_easing(overlay_transition_easing);
                let identity = ElementId::Integer(generation);
                match phase {
                    TransitionPhase::Entering => surface
                        .with_animation(identity, animation, move |e, p| e.top(px(-travel * (1.0 - p))))
                        .into_any_element(),
                    TransitionPhase::Exiting => surface
                        .with_animation(identity, animation, move |e, p| e.top(px(-travel * p)))
                        .into_any_element(),
                }
            })
            .shadow_none();
        div()
            .size_full()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .id("yach-command-palette-dismiss-capture")
            .on_key_down(key_down)
            .on_click(|_, _, _| {})
            .child(
                div()
                    .absolute()
                    .top(px(0.0))
                    .left(relative(0.5))
                    .child(popover),
            )
    }
}

fn render_content(
    entity: &Entity<CommandPaletteOverlay>,
    search: &Entity<components::InputState>,
    actions: &[(&'static dyn Command, Option<String>, Option<&'static str>)],
    selected_index: Option<usize>,
    scroll_handle: &ScrollHandle,
    result_height: f32,
    cx: &mut Context<gpui_kit::component::popover::PopoverState>,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let selected_background = cx.theme().list_active;
    let selected_border = cx.theme().list_active_border;
    // The scroll handle indexes immediate children, so each command is a viewport child.
    let results = div()
        .max_h(px(result_height))
        .id("yach-command-palette-results")
        .flex()
        .flex_col()
        .gap_1()
        .overflow_y_scroll()
        .track_scroll(scroll_handle)
        .vertical_scrollbar(scroll_handle);
    let results = if actions.is_empty() {
        results.child(
            div().p_3().text_sm().text_color(muted).child(labels::NO_MATCHING_COMMANDS),
        )
    } else {
        results
            .children(
                actions
                    .iter()
                    .enumerate()
                    .map(|(index, (command, keystrokes, reason))| {
                        let command = *command;
                        let entity = entity.clone();
                        let on_action = move |_: &gpui::ClickEvent, _: &mut Window, app: &mut App| {
                            entity.update(app, |_, cx| cx.emit(PaletteEvent::Execute(command)));
                        };
                        let shortcut = keystrokes
                            .as_deref()
                            .and_then(menu_labels::format_keystrokes);
                        let mut row = div()
                            .flex()
                            .w_full()
                            .justify_between()
                            .child(command.label());
                        if let Some(shortcut) = shortcut {
                            row = row.child(
                                div()
                                    .flex_shrink_0()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(shortcut),
                            );
                        }
                        if let Some(reason) = reason {
                            row = row.child(div().text_sm().text_color(muted).child(*reason));
                        }
                        components::Button::new(command.id())
                            .accessibility_label(command.label())
                            .ghost()
                            .compact()
                            .rounded(px(2.0))
                            .shadow_none()
                            .role(Role::MenuItem)
                            .flex_shrink_0()
                            .w_full()
                            .border_1()
                            .selected(Some(index) == selected_index)
                            .when(Some(index) == selected_index, |button| {
                                button.bg(selected_background).border_color(selected_border)
                            })
                            .disabled(reason.is_some())
                            .child(row)
                            .on_click(on_action)
                    }),
            )
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .child(
            components::Input::new(search)
                .aria_label(labels::SEARCH)
                .h(px(SEARCH_HEIGHT))
                .rounded(px(2.0))
                .w_full(),
        )
        .child(results)
        .child(
            div()
                .h(px(FOOTER_HEIGHT))
                .flex()
                .items_center()
                .justify_end()
                .gap_4()
                .px_2()
                .text_xs()
                .text_color(muted)
                .child(labels::NAVIGATE_HINT)
                .when(selected_index.is_some(), |footer| footer.child(labels::RUN_HINT))
                .child(labels::CLOSE_HINT),
        )
}
