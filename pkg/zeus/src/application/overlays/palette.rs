/// Search and execution state for the native command palette.
use gpui::{
    Action, Anchor, Animation, AnimationExt as _, App, AppContext as _, Context, Div, ElementId, Entity, EventEmitter,
    Focusable as _, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, Role, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_kit::component::Disableable;
use gpui_kit::component::input::{Enter, Escape, MoveDown, MoveUp};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Selectable as _, button::ButtonVariants as _};
use linkme::distributed_slice;

use super::super::shell::YachUserInterface;
use super::coordinator::{OVERLAY_TRANSITION_DURATION, Overlay, TransitionPhase, overlay_transition_easing};
use super::manager::PluginLayerRequest;
use crate::commands::RuntimeCommand;
use crate::commands::keyboard::EffectiveBindingProvider;
use crate::commands::palette::PaletteModel;
use crate::commands::{
    COMMANDS, Command, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection, install_handler,
};
use crate::components;
use crate::labels::plugin_chat as plugin_labels;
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
const PUZZLE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M19 12h-2a2 2 0 1 0-4 0v2H9v-2a2 2 0 1 0-4 0H3V5a2 2 0 0 1 2-2h5a2 2 0 1 0 4 0h5a2 2 0 0 1 2 2v5a2 2 0 1 0 0 4v5a2 2 0 0 1-2 2h-5a2 2 0 1 0-4 0H5a2 2 0 0 1-2-2v-5"/></svg>"#;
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

#[derive(Clone)]
pub(crate) enum PaletteEvent {
    Dismiss,
    Execute(&'static dyn Command),
    ExecuteRuntime(RuntimeCommand),
}

struct Layers {
    request: PluginLayerRequest,
    stack: Vec<hermes::ChoiceLayer>,
    path: Vec<String>,
    breadcrumbs: Vec<String>,
    selected: usize,
    busy: bool,
    error: Option<&'static str>,
    epoch: u64,
    revision_guard: tokio::sync::watch::Receiver<u64>,
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) struct CommandPaletteOverlay {
    search: Entity<components::InputState>,
    _search_subscription: Subscription,
    model: PaletteModel,
    workspace: BindingWorkspace,
    scroll_handle: ScrollHandle,
    transition: Transition,
    layers: Option<Layers>,
    layer_epoch: u64,
    layer_watch: Option<gpui::Task<()>>,
    selection: usize,
    error: Option<&'static str>,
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
            layers: None,
            layer_epoch: 0,
            layer_watch: None,
            selection: 0,
            error: None,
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
        self.clear_layers();
        self.error = None;
        self.model.set_workspace(workspace);
        self.model.set_context(context.clone());
        self.workspace = workspace;
        self.model.reset();
        self.selection = self.model.selected_index();
        self.scroll_handle
            .scroll_to_top_of_item(self.model.selected_index());
        self.search
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.transition = transition;
        cx.notify();
    }

    pub(crate) fn set_runtime_commands(&mut self, commands: Vec<RuntimeCommand>, cx: &mut Context<Self>) {
        self.model.set_runtime_commands(commands);
        self.selection = self.model.selected_index();
        cx.notify();
    }

    pub(crate) fn clear_layers(&mut self) {
        self.layer_epoch = self.layer_epoch.wrapping_add(1);
        self.layers = None;
        self.layer_watch = None;
    }

    pub(crate) fn show_invoke_error(&mut self, cx: &mut Context<Self>) {
        self.error = Some(plugin_labels::INVOKE_FAILED);
        cx.notify();
    }

    pub(crate) fn prepare_layers(&mut self, request: PluginLayerRequest, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_layers();
        let epoch = self.layer_epoch;
        let mut revisions = request.service.subscribe();
        let revision_guard = revisions.clone();
        let service = request.service.clone();
        let runtime = request.runtime.clone();
        let session = request.session;
        let generation = request.generation;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let watcher = runtime.spawn(async move {
            let revision = *revisions.borrow_and_update();
            let initial = service.session(session);
            if initial.revision != generation && tx.send((initial, revision)).is_err() {
                return;
            }
            while revisions.changed().await.is_ok() {
                let revision = *revisions.borrow_and_update();
                if tx.send((service.session(session), revision)).is_err() {
                    break;
                }
            }
        });
        self.layer_watch = Some(cx.spawn(async move |weak, cx| {
            let _watcher = AbortOnDrop(watcher);
            while let Some((projection, revision)) = rx.recv().await {
                if weak
                    .update(cx, |this, cx| {
                        if this.layer_epoch != epoch {
                            return;
                        }
                        if let Some(layers) = this.layers.as_mut()
                            && *layers.revision_guard.borrow() == revision
                        {
                            layers.revision_guard.borrow_and_update();
                        }
                        this.refresh_layers(projection, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        self.layers = Some(Layers {
            stack: vec![request.layer.clone()],
            request,
            path: Vec::new(),
            breadcrumbs: Vec::new(),
            selected: 0,
            busy: false,
            error: None,
            epoch,
            revision_guard,
        });
        self.reset_layer_search(window, cx);
        cx.notify();
    }

    fn refresh_layers(&mut self, projection: hermes::SessionPlugins, cx: &mut Context<Self>) {
        let Some(layers) = self.layers.as_mut() else {
            return;
        };
        if projection.revision == layers.request.generation {
            return;
        }
        let command = projection.commands.iter().find(|command| {
            command.plugin_id == layers.request.plugin_id && command.command.id == layers.request.command_id
        });
        if let Some(layer) = command.and_then(|command| command.command.choice.clone()) {
            layers.request.generation = projection.revision;
            layers.stack = vec![layer];
            layers.path.clear();
            layers.breadcrumbs.clear();
            layers.selected = 0;
            layers.error = Some(plugin_labels::STALE);
        } else if layers.busy {
            layers.request.generation = projection.revision;
            layers.stack.clear();
            layers.path.clear();
            layers.breadcrumbs.clear();
            layers.selected = 0;
            layers.error = Some(plugin_labels::STALE);
        } else {
            self.clear_layers();
            self.error = Some(plugin_labels::STALE);
        }
        cx.notify();
    }

    fn reset_layer_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.scroll_handle.scroll_to_top_of_item(0);
    }

    fn choose_command(&mut self, command: &'static dyn Command, window: &mut Window, cx: &mut Context<Self>) {
        if command.subcommands().is_empty() {
            cx.emit(PaletteEvent::Execute(command));
            return;
        }
        self.model.reset();
        self.model.parent = Some(command);
        self.model.refresh();
        self.selection = 0;
        self.reset_layer_search(window, cx);
        self.focus(window, cx);
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.layers.is_none() && self.model.parent.is_some() {
            self.model.reset();
            self.selection = self.model.selected_index();
            self.reset_layer_search(window, cx);
            self.focus(window, cx);
            cx.notify();
            return;
        }
        if let Some(layers) = self.layers.as_mut()
            && layers.stack.len() > 1
        {
            layers.stack.pop();
            layers.path.pop();
            layers.breadcrumbs.pop();
            layers.selected = 0;
            self.reset_layer_search(window, cx);
            cx.notify();
            return;
        }
        self.clear_layers();
        cx.emit(PaletteEvent::Dismiss);
    }

    fn choose_layer(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let Some(layers) = self.layers.as_mut() else {
            return;
        };
        if layers.busy || layers.revision_guard.has_changed().unwrap_or(true) {
            return;
        }
        let Some(option) = layers
            .stack
            .last()
            .and_then(|layer| {
                layer
                    .options
                    .iter()
                    .filter(|option| matches_plugin_choice(option, &query))
                    .nth(index)
            })
            .cloned()
        else {
            return;
        };
        if let Some(next) = option.next {
            layers.path.push(option.id);
            layers.breadcrumbs.push(option.label);
            layers.stack.push(next);
            layers.selected = 0;
            self.reset_layer_search(window, cx);
            cx.notify();
            return;
        }
        let request = layers.request.clone();
        let mut path = layers.path.clone();
        path.push(option.id);
        let epoch = layers.epoch;
        layers.busy = true;
        let runtime = request.runtime.clone();
        let task = runtime.spawn(async move {
            let projection = request.service.session(request.session);
            if projection.revision != request.generation {
                return (Err(hermes::PluginError::Stale), Some(projection));
            }
            let result = request
                .service
                .choose(
                    request.session,
                    &request.plugin_id,
                    &request.command_id,
                    path,
                    request.generation,
                )
                .await;
            let projection =
                matches!(result, Err(hermes::PluginError::Stale)).then(|| request.service.session(request.session));
            (result, projection)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.layer_epoch != epoch {
                    return;
                }
                match result {
                    Ok((Ok(()), _)) => {
                        this.clear_layers();
                        cx.emit(PaletteEvent::Dismiss);
                    }
                    Ok((Err(hermes::PluginError::Stale), Some(projection))) => {
                        if let Some(layers) = this.layers.as_mut() {
                            layers.busy = false;
                            layers.error = Some(plugin_labels::STALE);
                        }
                        this.refresh_layers(projection, cx);
                    }
                    _ => {
                        if let Some(layers) = this.layers.as_mut() {
                            layers.busy = false;
                            layers.error = Some(plugin_labels::INVOKE_FAILED);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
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
        if let Some(layers) = self.layers.as_mut() {
            layers.selected = 0;
            self.scroll_handle.scroll_to_top_of_item(0);
            return;
        }
        self.model.set_query(query);
        self.selection = self.model.selected_index();
        self.scroll_handle
            .scroll_to_top_of_item(self.model.selected_index());
    }

    fn move_selection(&mut self, direction: i8, cx: &mut Context<Self>) {
        if let Some(layers) = self.layers.as_mut() {
            let query = self.search.read(cx).value().trim().to_lowercase();
            let len = layers.stack.last().map_or(0, |layer| {
                layer
                    .options
                    .iter()
                    .filter(|option| matches_plugin_choice(option, &query))
                    .count()
            });
            if direction < 0 {
                layers.selected = layers.selected.saturating_sub(1);
            } else if layers.selected + 1 < len {
                layers.selected += 1;
            }
            self.scroll_handle.scroll_to_item(layers.selected);
            cx.notify();
            return;
        }
        let len = self.model.results().len() + self.model.runtime_results().len();
        let available = |index: usize| {
            self.model
                .results()
                .get(index)
                .is_none_or(|command| self.model.disabled_reason(*command).is_none())
        };
        let next = if direction < 0 {
            (0..self.selection).rev().find(|&i| available(i))
        } else {
            (self.selection + 1..len).find(|&i| available(i))
        };
        if let Some(index) = next {
            self.selection = index;
        }
        self.scroll_handle.scroll_to_item(self.selection);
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
        let selected_index =
            (self.selection < actions.len() + self.model.runtime_results().len()).then_some(self.selection);
        let runtime_results = self.model.runtime_results().to_vec();
        let parent = self.model.parent;
        let error = self.error;
        let layer_view = self.layers.as_ref().map(|layers| {
            let query = self.search.read(cx).value().trim().to_lowercase();
            let mut layer = layers.stack.last().cloned();
            if let Some(layer) = layer.as_mut() {
                layer
                    .options
                    .retain(|option| matches_plugin_choice(option, &query));
            }
            (
                layer,
                layers.breadcrumbs.clone(),
                layers.selected,
                layers.busy,
                layers.error,
            )
        });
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
        let key_down = cx.listener(
            |this, event: &KeyDownEvent, window, cx| match event.keystroke.key.as_str() {
                "up" => this.move_selection(-1, cx),
                "down" => this.move_selection(1, cx),
                "enter" => {
                    if let Some(layers) = &this.layers {
                        this.choose_layer(layers.selected, window, cx);
                    } else if let Some(command) = this.model.results().get(this.selection).copied() {
                        if this.model.disabled_reason(command).is_none() {
                            this.choose_command(command, window, cx);
                        }
                    } else if let Some(command) = this
                        .model
                        .runtime_results()
                        .get(this.selection.saturating_sub(this.model.results().len()))
                        .cloned()
                    {
                        cx.emit(PaletteEvent::ExecuteRuntime(command));
                    }
                }
                "escape" => {
                    this.back(window, cx);
                    cx.stop_propagation();
                }
                _ => {}
            },
        );
        let content_entity = entity.clone();
        let content_search = search.clone();
        let content_actions = actions.clone();
        let content_runtime = runtime_results.clone();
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
                let content = if let Some((layer, breadcrumbs, selected, busy, error)) = &layer_view {
                    render_layers(
                        LayerContent {
                            entity: &content_entity,
                            search: &content_search,
                            scroll: &content_scroll_handle,
                            max_height: panel_height - 2.0,
                            layer: layer.as_ref(),
                            breadcrumbs,
                            selected: *selected,
                            busy: *busy,
                            error: *error,
                        },
                        popover_cx,
                    )
                    .into_any_element()
                } else {
                    render_content(
                        PaletteContent {
                            parent,
                            entity: &content_entity,
                            search: &content_search,
                            actions: &content_actions,
                            runtime: &content_runtime,
                            error,
                            selected_index,
                            scroll_handle: &content_scroll_handle,
                            result_height,
                        },
                        popover_cx,
                    )
                    .into_any_element()
                };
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

struct PaletteContent<'a> {
    parent: Option<&'static dyn Command>,
    entity: &'a Entity<CommandPaletteOverlay>,
    search: &'a Entity<components::InputState>,
    actions: &'a [(&'static dyn Command, Option<String>, Option<&'static str>)],
    runtime: &'a [RuntimeCommand],
    error: Option<&'static str>,
    selected_index: Option<usize>,
    scroll_handle: &'a ScrollHandle,
    result_height: f32,
}

fn render_content(
    content: PaletteContent<'_>,
    cx: &mut Context<gpui_kit::component::popover::PopoverState>,
) -> impl IntoElement {
    let PaletteContent {
        parent,
        entity,
        search,
        actions,
        runtime,
        error,
        selected_index,
        scroll_handle,
        result_height,
    } = content;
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
    let results = if actions.is_empty() && runtime.is_empty() {
        results.child(
            div()
                .p_3()
                .text_sm()
                .text_color(muted)
                .child(labels::NO_MATCHING_COMMANDS),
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
                        let on_action = move |_: &gpui::ClickEvent, window: &mut Window, app: &mut App| {
                            entity.update(app, |view, cx| view.choose_command(command, window, cx));
                        };
                        let shortcut = keystrokes
                            .as_deref()
                            .and_then(menu_labels::format_keystrokes);
                        let mut row = div()
                            .flex()
                            .w_full()
                            .justify_between()
                            .child(command.label())
                            .when(!command.subcommands().is_empty(), |row| {
                                row.child(Icon::new(IconName::ChevronRight))
                            });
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
            .children(
                runtime
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(offset, command)| {
                        let entity = entity.clone();
                        let index = actions.len() + offset;
                        components::Button::new(command.id.clone())
                            .accessibility_label(command.label.clone())
                            .ghost()
                            .compact()
                            .rounded(px(2.0))
                            .shadow_none()
                            .role(Role::MenuItem)
                            .w_full()
                            .border_1()
                            .selected(Some(index) == selected_index)
                            .when(Some(index) == selected_index, |button| {
                                button.bg(selected_background).border_color(selected_border)
                            })
                            .child(
                                div()
                                    .flex()
                                    .w_full()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(Icon::default().data(PUZZLE))
                                            .child(command.label.clone()),
                                    )
                                    .child(div().text_color(muted).child(command.slash.clone())),
                            )
                            .on_click(move |_, _, app| {
                                entity.update(app, |_, cx| cx.emit(PaletteEvent::ExecuteRuntime(command.clone())))
                            })
                    }),
            )
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .when_some(parent, |panel, parent| {
            let entity = entity.clone();
            panel.child(
                components::Button::new("palette-back")
                    .ghost()
                    .compact()
                    .icon(IconName::ChevronLeft)
                    .label(parent.label())
                    .on_click(move |_, window, app| entity.update(app, |view, cx| view.back(window, cx))),
            )
        })
        .child(
            components::Input::new(search)
                .aria_label(labels::SEARCH)
                .h(px(SEARCH_HEIGHT))
                .rounded(px(2.0))
                .w_full(),
        )
        .child(results)
        .when_some(error, |view, error| {
            view.child(div().text_color(cx.theme().danger).child(error))
        })
        .child(palette_footer(
            selected_index.map(|_| labels::RUN_HINT),
            if parent.is_some() {
                plugin_labels::BACK_HINT
            } else {
                labels::CLOSE_HINT
            },
            cx,
        ))
}

fn palette_footer(action: Option<&'static str>, dismissal: &'static str, cx: &App) -> Div {
    div()
        .h(px(FOOTER_HEIGHT))
        .flex()
        .items_center()
        .justify_end()
        .gap_4()
        .px_2()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(labels::NAVIGATE_HINT)
        .children(action)
        .child(dismissal)
}

fn matches_plugin_choice(option: &hermes::plugins::ChoiceOption, query: &str) -> bool {
    query.is_empty()
        || option.label.to_lowercase().contains(query)
        || option
            .detail
            .as_ref()
            .is_some_and(|detail| detail.to_lowercase().contains(query))
}

struct LayerContent<'a> {
    entity: &'a Entity<CommandPaletteOverlay>,
    search: &'a Entity<components::InputState>,
    scroll: &'a ScrollHandle,
    max_height: f32,
    layer: Option<&'a hermes::ChoiceLayer>,
    breadcrumbs: &'a [String],
    selected: usize,
    busy: bool,
    error: Option<&'static str>,
}

fn render_layers(
    content: LayerContent<'_>,
    cx: &mut Context<gpui_kit::component::popover::PopoverState>,
) -> impl IntoElement {
    let LayerContent {
        entity,
        search,
        scroll,
        max_height,
        layer,
        breadcrumbs,
        selected,
        busy,
        error,
    } = content;
    let muted = cx.theme().muted_foreground;
    let selected_background = cx.theme().list_active;
    let selected_border = cx.theme().list_active_border;
    let palette = entity.downgrade();
    // Input actions dispatch before raw key events, so the picker must claim both paths.
    let handle_key = move |key: &str, window: &mut Window, cx: &mut App| {
        let _ = palette.update(cx, |this, cx| {
            let Some(layers) = &this.layers else { return };
            match key {
                "up" => this.move_selection(-1, cx),
                "down" => this.move_selection(1, cx),
                "enter" => this.choose_layer(layers.selected, window, cx),
                "escape" => this.back(window, cx),
                _ => return,
            }
            cx.stop_propagation();
        });
    };
    let up = handle_key.clone();
    let down = handle_key.clone();
    let enter = handle_key.clone();
    let escape = handle_key.clone();
    let back = entity.clone();
    let mut header = div().flex().items_center().gap_2();
    if !breadcrumbs.is_empty() {
        header = header.child(
            components::Button::new("plugin-layer-back")
                .ghost()
                .compact()
                .label(plugin_labels::BACK)
                .on_click(move |_, window, app| back.update(app, |this, cx| this.back(window, cx))),
        );
    }
    header = header.children(
        breadcrumbs
            .iter()
            .cloned()
            .map(|label| div().text_sm().text_color(muted).child(label)),
    );
    let options = layer
        .into_iter()
        .flat_map(|layer| layer.options.iter())
        .cloned()
        .enumerate()
        .map(|(index, option)| {
            let entity = entity.clone();
            components::Button::new(("plugin-choice", index))
                .ghost()
                .compact()
                .rounded(px(2.0))
                .shadow_none()
                .role(Role::MenuItem)
                .flex_shrink_0()
                .w_full()
                .border_1()
                .disabled(busy)
                .selected(index == selected)
                .when(index == selected, |button| {
                    button.bg(selected_background).border_color(selected_border)
                })
                .child(
                    div()
                        .flex()
                        .w_full()
                        .justify_between()
                        .child(option.label)
                        .when_some(option.detail, |row, detail| {
                            row.child(div().text_color(muted).child(detail))
                        })
                        .when(option.marked, |row| row.child("✓")),
                )
                .on_click(move |_, window, app| entity.update(app, |this, cx| this.choose_layer(index, window, cx)))
        });
    // The title and breadcrumbs vary in height, so the list takes what the panel has left.
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .max_h(px(max_height))
        .capture_action(move |_: &MoveUp, window, cx| up("up", window, cx))
        .capture_action(move |_: &MoveDown, window, cx| down("down", window, cx))
        .capture_action(move |_: &Enter, window, cx| enter("enter", window, cx))
        .capture_action(move |_: &Escape, window, cx| escape("escape", window, cx))
        .capture_key_down(move |event: &KeyDownEvent, window, cx| {
            handle_key(event.keystroke.key.as_str(), window, cx);
        })
        .when(!breadcrumbs.is_empty(), |view| view.child(header))
        .when_some(layer, |view, layer| view.child(div().child(layer.title.clone())))
        .child(
            components::Input::new(search)
                .aria_label(labels::SEARCH)
                .h(px(SEARCH_HEIGHT))
                .rounded(px(2.0))
                .w_full(),
        )
        .child(
            div()
                .id("plugin-choice-results")
                .flex()
                .flex_col()
                .gap_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .vertical_scrollbar(scroll)
                .children(options),
        )
        .when_some(error, |view, error| {
            view.child(div().text_color(cx.theme().danger).child(error))
        })
        .child(palette_footer(Some(plugin_labels::SELECT_HINT), plugin_labels::BACK_HINT, cx).flex_none())
}
