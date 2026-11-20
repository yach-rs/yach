//! Temporary, proximity-revealed application navigation.

use std::rc::Rc;

use gpui::{
    Anchor, App, AppContext as _, Bounds, Context, Div, Entity, EventEmitter, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Point, Render, Role, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, button::ButtonVariants as _};
use linkme::distributed_slice;

use super::super::adapters::menu::{
    Category, Section, available_categories, category_commands, matching_groups, sections,
};
use super::super::commands::{
    COMMANDS, Command as RegisteredCommand, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection,
    install_handler,
};
use super::super::components;
use super::super::labels::tray::APPLICATION_NAME;
use super::super::labels::{menubar as labels, palette as command_labels};
use super::super::shell::YachUserInterface;
use super::coordinator::Overlay;
use crate::application_runtime::Workspace as BindingWorkspace;

pub(crate) type ShortcutResolver = Rc<dyn Fn(&str, BindingWorkspace) -> Option<String>>;

pub(crate) type MenuAction = Box<dyn Fn(&'static dyn RegisteredCommand, &mut Window, &mut App)>;

pub(crate) type MenuCallback<T> = Box<dyn Fn(&T, &mut Window, &mut App)>;

type SharedMenuCallbacks = Rc<MenuCallbacks>;

pub(super) struct MenuConfiguration {
    pub(super) open: bool,
    pub(super) revealed: bool,
    pub(super) workspace: BindingWorkspace,
    pub(super) context: CommandContext,
    pub(super) shortcut_resolver: ShortcutResolver,
}

const REVEAL_WIDTH: f32 = 76.0;
const REVEAL_HEIGHT: f32 = 70.0;
const BIRD_LEFT: f32 = 18.0;
const BIRD_TOP: f32 = 14.0;
const BIRD_SIZE: f32 = 32.0;
const MENU_GAP: f32 = 8.0;
const WINDOW_MARGIN: f32 = 18.0;
const MAX_PANEL_WIDTH: f32 = 650.0;
const MAX_PANEL_HEIGHT: f32 = 460.0;
const TRIGGER_ID: &str = "yach-application-menu-trigger";

#[distributed_slice(COMMANDS)]
static TOGGLE_BIRD_MENU: &dyn RegisteredCommand = &ToggleBirdMenu;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct ToggleBirdMenu;

impl RegisteredCommand for ToggleBirdMenu {
    fn id(&self) -> &'static str {
        "yach.toggle-bird-menu"
    }

    fn label(&self) -> &'static str {
        command_labels::TOGGLE_BIRD_MENU
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }

    fn default_shortcut(&self) -> Option<&'static str> {
        Some("secondary-m")
    }

    fn menu(&self) -> Option<MenuPlacement> {
        Some(MenuPlacement {
            section: MenuSection::View,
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
        if !shell.overlay_allowed(Overlay::TopbarMenu) {
            return;
        }
        if shell.current_overlay(cx).is_some() {
            shell.dismiss_overlay(cx);
        } else {
            shell.open_overlay(Overlay::TopbarMenu, window, cx);
        }
        cx.notify();
    }
}

struct MenuContent<'a> {
    active_category: Category,
    active_section: Option<Section>,
    query: &'a str,
    search_input: &'a Entity<components::InputState>,
    shortcut_for_command: &'a dyn Fn(&str, BindingWorkspace) -> Option<String>,
    workspace: BindingWorkspace,
    context: CommandContext,
    scroll_handle: &'a ScrollHandle,
    callbacks: SharedMenuCallbacks,
}

struct MenuCallbacks {
    pub(crate) open_change: MenuCallback<bool>,
    pub(crate) category: MenuCallback<Category>,
    pub(crate) section: MenuCallback<Option<Section>>,
    /// Receives the selected static registry command; execution remains shell-owned.
    pub(crate) action: MenuAction,
    pub(crate) escape: MenuCallback<KeyDownEvent>,
}

#[derive(Clone, Copy)]
pub(crate) enum MenuEvent {
    RevealRequested,
    OpenRequested,
    DismissRequested,
    Execute(&'static dyn RegisteredCommand),
}

pub(crate) struct TopbarMenuOverlay {
    open: bool,
    revealed: bool,
    workspace: BindingWorkspace,
    context: CommandContext,
    shortcut_resolver: ShortcutResolver,
    active_category: Category,
    active_section: Option<Section>,
    search_input: Entity<components::InputState>,
    _search_subscription: gpui::Subscription,
    focus_handle: FocusHandle,
    _focus_observers: Vec<gpui::Subscription>,
    scroll_handle: ScrollHandle,
    pointer_in_zone: bool,
}

impl EventEmitter<MenuEvent> for TopbarMenuOverlay {}

impl TopbarMenuOverlay {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| components::InputState::new(window, cx));
        let subscription = cx.subscribe(&search_input, |this, _, event, cx| {
            if matches!(event, components::InputEvent::Change) {
                this.scroll_handle.scroll_to_top_of_item(0);
                cx.notify();
            }
        });
        let focus_handle = cx.focus_handle();
        let focused = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            this.revealed = true;
            cx.notify();
        });
        let blurred = cx.on_focus_out(&focus_handle, window, |this, _, _, cx| {
            if !this.open {
                this.revealed = false;
            }
            cx.notify();
        });
        Self {
            open: false,
            revealed: false,
            workspace: BindingWorkspace::Dashboard,
            context: CommandContext::None,
            shortcut_resolver: Rc::new(|_, _| None),
            active_category: Category::File,
            active_section: None,
            search_input,
            _search_subscription: subscription,
            focus_handle,
            _focus_observers: vec![focused, blurred],
            scroll_handle: ScrollHandle::new(),
            pointer_in_zone: false,
        }
    }

    pub(super) fn configure(&mut self, configuration: MenuConfiguration, window: &mut Window, cx: &mut Context<Self>) {
        let MenuConfiguration {
            open,
            revealed,
            workspace,
            context,
            shortcut_resolver,
        } = configuration;
        if self.workspace != workspace || open && !self.open {
            self.active_category = Category::File;
            self.active_section = None;
            self.reset_search(window, cx);
            self.scroll_handle.scroll_to_top_of_item(0);
        }
        self.workspace = workspace;
        self.context = context;
        self.open = open;
        self.revealed = revealed;
        self.shortcut_resolver = shortcut_resolver;
        cx.notify();
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    /// Sends pointer intent to the coordinator without changing authoritative visibility props.
    pub(crate) fn pointer_moved(
        &mut self,
        position: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
        reveal_allowed: bool,
    ) {
        if !reveal_allowed {
            self.pointer_in_zone = false;
            return;
        }
        let in_zone = pointer_in_reveal_zone(position);
        let entered_zone = in_zone && !self.pointer_in_zone;
        let left_zone = !in_zone && self.pointer_in_zone;
        self.pointer_in_zone = in_zone;
        if entered_zone && !self.revealed {
            cx.emit(MenuEvent::RevealRequested);
        }
        if left_zone && self.revealed && !self.open {
            self.revealed = false;
            cx.emit(MenuEvent::DismissRequested);
            cx.notify();
        }
    }

    fn search_text(&self, cx: &App) -> String {
        self.search_input.read(cx).value().to_string()
    }

    fn activate_category(&mut self, category: Category, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_category == category {
            return;
        }
        self.active_category = category;
        self.active_section = None;
        self.reset_search(window, cx);
        self.scroll_handle.scroll_to_top_of_item(0);
    }

    fn activate_section(&mut self, section: Option<Section>) {
        self.active_section = section;
    }

    fn reset_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = labels::filter_category(self.active_category.label());
        self.search_input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
            input.set_placeholder(placeholder, window, cx);
        });
    }
}

/// Renders the retained registry menu; commands remain owned by the application registry.
impl Render for TopbarMenuOverlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let search_input = self.search_input.clone();
        let category = self.active_category;
        let section = self.active_section;
        let query = self.search_text(cx);
        let scroll_handle = self.scroll_handle.clone();
        let focus_handle = self.focus_handle.clone();
        let menu_open = self.open;
        let workspace = self.workspace;
        let context = self.context.clone();
        let shortcut_for_command = self.shortcut_resolver.clone();
        let top = if self.revealed || self.open {
            BIRD_TOP
        } else {
            -BIRD_SIZE - BIRD_TOP
        };
        let categories = available_categories(workspace, &context);
        let bird_name = labels::bird_menu_accessible_name(APPLICATION_NAME);
        let bird = components::Button::new(TRIGGER_ID)
            .ghost()
            .compact()
            .rounded(px(2.0))
            .shadow_none()
            .accessibility_label(bird_name)
            .debug_selector(|| "yach-application-menu-trigger".to_owned())
            .child(
                components::Icon::default()
                    .data(include_bytes!("../../../logos/yach_mark_dark.svg").as_slice())
                    .size(px(26.0)),
            );
        let entity = cx.entity().clone();
        let callbacks = Rc::new(MenuCallbacks {
            open_change: Box::new({
                let entity = entity.clone();
                move |open, _, app| {
                    entity.update(app, |_, cx| {
                        cx.emit(if *open {
                            MenuEvent::OpenRequested
                        } else {
                            MenuEvent::DismissRequested
                        })
                    });
                }
            }),
            category: Box::new({
                let entity = entity.clone();
                move |category, window, app| {
                    entity.update(app, |this, cx| this.activate_category(*category, window, cx));
                }
            }),
            section: Box::new({
                let entity = entity.clone();
                move |section, _, app| {
                    entity.update(app, |this, cx| {
                        this.activate_section(*section);
                        cx.notify();
                    });
                }
            }),
            action: Box::new({
                let entity = entity.clone();
                move |command, _, app| {
                    entity.update(app, |_, cx| cx.emit(MenuEvent::Execute(command)));
                }
            }),
            escape: Box::new({
                move |event, _, app| {
                    if event.keystroke.key == "escape" {
                        entity.update(app, |_, cx| cx.emit(MenuEvent::DismissRequested));
                    }
                }
            }),
        });
        let shortcuts = Rc::clone(&shortcut_for_command);
        let context_for_content = context;
        let section_for_content = section;
        let scroll_for_content = scroll_handle.clone();
        let input_for_content = search_input.clone();
        let search_focus_handle = search_input.read(cx).focus_handle(cx);
        let bird = bird.on_click({
            let callback = Rc::clone(&callbacks);
            move |_, window, cx| (callback.open_change)(&!menu_open, window, cx)
        });
        let category_tabs = categories.iter().copied().map(|tab| {
            let hover_callbacks = Rc::clone(&callbacks);
            let click_callbacks = Rc::clone(&callbacks);
            let popover_callbacks = Rc::clone(&callbacks);
            let is_open = menu_open && tab == category;
            let tab_button = components::Button::new(tab.id())
                .label(tab.label())
                .ghost()
                .compact()
                .rounded(px(2.0))
                .shadow_none()
                .role(Role::Tab)
                .selected(tab == category)
                .debug_selector(|| tab.id().to_owned())
                .on_hover(move |hovered, window, cx| {
                    if *hovered {
                        (hover_callbacks.category)(&tab, window, cx);
                    }
                })
                .on_click(move |_, window, cx| (click_callbacks.category)(&tab, window, cx));
            let shortcuts = Rc::clone(&shortcuts);
            let query = query.clone();
            let section = section_for_content;
            let input = input_for_content.clone();
            let scroll = scroll_for_content.clone();
            let context_for_content = context_for_content.clone();
            let active_category = category;
            let content_callbacks = Rc::clone(&callbacks);
            Popover::new(tab.popover_id())
                .anchor(Anchor::TopLeft)
                .offset(px(MENU_GAP))
                .trigger(tab_button)
                .open(is_open)
                .overlay_closable(true)
                .appearance(true)
                .track_focus(&search_focus_handle)
                .on_open_change(move |open, window, cx| {
                    if tab == active_category || *open {
                        (popover_callbacks.open_change)(open, window, cx);
                    }
                })
                .content(move |_, window, cx| {
                    render_menu_content(
                        MenuContent {
                            active_category: tab,
                            active_section: if tab == active_category { section } else { None },
                            query: if tab == active_category { &query } else { "" },
                            search_input: &input,
                            shortcut_for_command: shortcuts.as_ref(),
                            workspace,
                            context: context_for_content.clone(),
                            scroll_handle: &scroll,
                            callbacks: Rc::clone(&content_callbacks),
                        },
                        window.bounds(),
                        cx,
                    )
                    .into_any_element()
                })
                .border_0()
                .p_0()
                .shadow_none()
        });

        div()
            .absolute()
            .top(px(top))
            .left(px(BIRD_LEFT))
            .track_focus(&focus_handle)
            .flex()
            .items_center()
            .gap_2()
            .child(bird)
            .when(menu_open, |element| element.children(category_tabs))
            .into_any_element()
    }
}

fn render_menu_content(
    content: MenuContent<'_>,
    bounds: Bounds<Pixels>,
    cx: &mut Context<PopoverState>,
) -> impl IntoElement {
    let MenuContent {
        active_category,
        active_section,
        query,
        search_input,
        shortcut_for_command,
        workspace,
        context,
        scroll_handle,
        callbacks,
    } = content;
    let normalized_query = query.trim().to_lowercase();
    let commands = category_commands(active_category, shortcut_for_command, workspace, &context);
    let sections = sections(&commands);
    let selected = if active_section.is_some() {
        active_section
    } else if commands.iter().any(|command| command.section.is_none()) {
        None
    } else {
        sections.first().copied()
    };
    let groups = matching_groups(&sections, selected, &normalized_query, &commands);
    let selected_section = groups
        .iter()
        .find(|group| group.section == selected)
        .or_else(|| groups.first())
        .map(|group| group.section)
        .unwrap_or(selected);
    let viewport_width = bounds.size.width.as_f32();
    let viewport_height = bounds.size.height.as_f32();
    let panel_width = (viewport_width - BIRD_LEFT - BIRD_SIZE - WINDOW_MARGIN).clamp(1.0, MAX_PANEL_WIDTH);
    let panel_height = (viewport_height - BIRD_TOP - BIRD_SIZE - MENU_GAP - WINDOW_MARGIN).clamp(1.0, MAX_PANEL_HEIGHT);
    let results_height = (panel_height - 72.0).max(1.0);
    let popover_color = cx.theme().colors.popover;
    let border_color = cx.theme().colors.border;
    let secondary_text_color = cx.theme().muted_foreground.opacity(0.72);

    let rail = div()
        .w(px(116.0))
        .border_r_1()
        .border_color(border_color)
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .children(sections.iter().copied().map(|rail_section| {
            let matches = groups
                .iter()
                .position(|group| group.section == Some(rail_section));
            let target_index = matches.unwrap_or(0);
            let section_handler = Rc::clone(&callbacks);
            let scroll = scroll_handle.clone();
            components::Button::new(rail_section.id())
                .label(rail_section.label())
                .ghost()
                .compact()
                .rounded(px(2.0))
                .shadow_none()
                .w_full()
                .role(Role::Tab)
                .selected(Some(rail_section) == selected_section)
                .on_click(move |_, window, cx| {
                    scroll.scroll_to_top_of_item(target_index);
                    (section_handler.section)(&Some(rail_section), window, cx);
                })
        }));

    let search = components::Input::new(search_input)
        .aria_label(labels::filter_category(active_category.label()))
        .cleanable(true)
        .w_full();
    let result_items = if groups.is_empty() {
        div()
            .p_3()
            .text_sm()
            .text_color(secondary_text_color)
            .child(labels::NO_MATCHING_COMMANDS)
            .into_any_element()
    } else {
        div()
            .max_h(px(results_height))
            .id("yach-menu-results")
            .overflow_y_scroll()
            .track_scroll(scroll_handle)
            .vertical_scrollbar(scroll_handle)
            .flex()
            .flex_col()
            .gap_3()
            .children(groups.iter().enumerate().map(|(group_index, group)| {
                let callbacks = Rc::clone(&callbacks);
                let mut rows = div().flex().flex_col().gap_1();
                for command in &group.commands {
                    let registered = command.command;
                    let handler = Rc::clone(&callbacks);
                    let mut row = div()
                        .flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(registered.label());
                    if let Some(shortcut) = &command.shortcut {
                        row = row.child(
                            div()
                                .ml_4()
                                .flex_shrink_0()
                                .text_sm()
                                .text_color(secondary_text_color)
                                .child(shortcut.clone()),
                        );
                    }
                    let button = components::Button::new(registered.id())
                        .accessibility_label(labels::command_accessible_name(
                            registered.label(),
                            command.shortcut.as_deref(),
                        ))
                        .ghost()
                        .compact()
                        .rounded(px(2.0))
                        .shadow_none()
                        .role(Role::MenuItem)
                        .w_full()
                        .on_click(move |_, window, cx| (handler.action)(registered, window, cx));
                    rows = rows.child(button.child(row));
                }
                let section_header = group.section.map_or_else(
                    || div().into_any_element(),
                    |section| {
                        div()
                            .text_lg()
                            .text_color(cx.theme().colors.foreground)
                            .child(section.label())
                            .into_any_element()
                    },
                );
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(group_index > 0, |element| {
                        element.border_t_1().border_color(border_color).pt_2()
                    })
                    .child(section_header)
                    .child(rows)
            }))
            .id("yach-menu-results")
            .into_any_element()
    };

    let right_pane = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .child(
            div()
                .pb_2()
                .border_b_1()
                .border_color(border_color)
                .child(search),
        )
        .child(result_items);
    let panel = div()
        .w(px(panel_width))
        .max_h(px(panel_height))
        .overflow_hidden()
        .flex()
        .items_stretch()
        .bg(popover_color)
        .border_1()
        .border_color(border_color)
        .rounded(px(4.0))
        .shadow_none()
        .debug_selector(|| "yach-menu-panel".to_owned())
        .child(rail)
        .child(right_pane)
        .id("yach-menu-panel");
    div()
        .on_key_down(move |event, window, cx| (callbacks.escape)(event, window, cx))
        .child(panel)
}

pub(crate) fn pointer_in_reveal_zone(position: gpui::Point<Pixels>) -> bool {
    (0.0..=REVEAL_WIDTH).contains(&position.x.as_f32()) && (0.0..=REVEAL_HEIGHT).contains(&position.y.as_f32())
}

#[cfg(test)]
mod test {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{
        AppContext as _, Context, Modifiers, ParentElement as _, Point, Render, Styled as _, TestAppContext,
        VisualContext as _, Window, div, px,
    };

    use super::{Category, MenuConfiguration, MenuEvent, TopbarMenuOverlay};
    use crate::application_runtime::Workspace;
    use crate::application_ui::commands::CommandContext;

    struct OverlayHost {
        menu: gpui::Entity<TopbarMenuOverlay>,
    }

    impl Render for OverlayHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(self.menu.clone())
        }
    }

    #[gpui::test]
    async fn proximity_reveal_shows_only_bird_until_menu_opens() {
        let mut app = TestAppContext::single();
        app.update(|cx| {
            let (_, appearance) =
                tokio::sync::watch::channel(crate::application_runtime::AppearanceSettings::default());
            let (_, keybindings) =
                tokio::sync::watch::channel(crate::application_runtime::KeybindingOverridesSettings::default());
            crate::application_ui::commands::validate_registry().expect("default command registry should validate");
            crate::application_ui::theme::init(cx, appearance);
            crate::application_ui::adapters::keyboard::init(cx, keybindings);
        });

        let events = Rc::new(RefCell::new(Vec::new()));
        let events_subscription = Rc::new(RefCell::new(None));
        let subscription_slot = Rc::clone(&events_subscription);
        let observed_events = Rc::clone(&events);
        let (host, cx) = app.add_window_view(|window, cx| {
            let menu = cx.new(|cx| TopbarMenuOverlay::new(window, cx));
            *subscription_slot.borrow_mut() = Some(cx.subscribe(&menu, move |_, _, event, _| {
                observed_events.borrow_mut().push(*event);
            }));
            menu.update(cx, |menu, cx| {
                menu.configure(
                    MenuConfiguration {
                        open: false,
                        revealed: false,
                        workspace: Workspace::Dashboard,
                        context: CommandContext::None,
                        shortcut_resolver: Rc::new(|_, _| None),
                    },
                    window,
                    cx,
                );
            });
            OverlayHost { menu }
        });
        let menu = cx.update(|_, app| host.read(app).menu.clone());
        cx.update(|window, app| {
            window.draw(app).clear(app);
        });

        let bird = cx
            .debug_bounds("yach-application-menu-trigger")
            .expect("the trigger remains mounted while hidden");
        assert!(
            bird.origin.y < px(0.0),
            "hidden trigger should remain above the window; bounds: origin={:?}, size={:?}",
            bird.origin,
            bird.size
        );

        cx.update_window_entity(&menu, |menu, window, app| {
            menu.pointer_moved(Point::new(px(20.0), px(20.0)), window, app, true);
        });
        cx.update_window_entity(&menu, |menu, window, app| {
            menu.configure(
                MenuConfiguration {
                    open: false,
                    revealed: true,
                    workspace: Workspace::Dashboard,
                    context: CommandContext::None,
                    shortcut_resolver: Rc::new(|_, _| None),
                },
                window,
                app,
            );
        });
        cx.update(|window, app| {
            window.draw(app).clear(app);
        });
        let bird = cx
            .debug_bounds("yach-application-menu-trigger")
            .expect("proximity should reveal the bird");
        assert_eq!(bird.origin.y, px(14.0));
        assert!(cx.debug_bounds(Category::File.id()).is_none());
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, MenuEvent::RevealRequested))
        );

        let bird_center = Point::new(
            bird.origin.x + bird.size.width / 2.0,
            bird.origin.y + bird.size.height / 2.0,
        );
        cx.simulate_click(bird_center, Modifiers::none());
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, MenuEvent::OpenRequested))
        );

        cx.update_window_entity(&menu, |menu, window, app| {
            menu.configure(
                MenuConfiguration {
                    open: true,
                    revealed: true,
                    workspace: Workspace::Dashboard,
                    context: CommandContext::None,
                    shortcut_resolver: Rc::new(|_, _| None),
                },
                window,
                app,
            );
        });
        cx.update(|window, app| {
            window.draw(app).clear(app);
        });
        assert!(
            cx.debug_bounds(Category::File.id()).is_some(),
            "opening should reveal category tabs"
        );

        cx.update_window_entity(&menu, |menu, window, app| {
            menu.pointer_moved(Point::new(px(300.0), px(300.0)), window, app, true);
        });
        cx.update(|window, app| {
            window.draw(app).clear(app);
        });
        assert!(
            cx.debug_bounds(Category::File.id()).is_some(),
            "outside hover must not dismiss an open menu"
        );

        cx.update_window_entity(&menu, |menu, window, app| {
            menu.configure(
                MenuConfiguration {
                    open: false,
                    revealed: true,
                    workspace: Workspace::Dashboard,
                    context: CommandContext::None,
                    shortcut_resolver: Rc::new(|_, _| None),
                },
                window,
                app,
            );
        });
        cx.update(|window, app| {
            window.draw(app).clear(app);
        });
        assert!(
            cx.debug_bounds(Category::File.id()).is_none(),
            "dismissal should restore bird-only reveal"
        );
        assert!(events_subscription.borrow().is_some());
    }
}
