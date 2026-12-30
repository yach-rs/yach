//! The app row's application menu: a hamburger that opens into a menubar in place.

use std::rc::Rc;

use gpui::{
    Anchor, App, Context, Div, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Selectable as _, button::ButtonVariants as _};
use linkme::distributed_slice;

use super::super::shell::YachUserInterface;
use super::coordinator::Overlay;
use crate::commands::RuntimeCommand;
use crate::commands::menu::{
    Category, Command as MenuCommand, available_categories_with, category_commands, groups, runtime_menu_commands,
};
use crate::commands::{
    COMMANDS, Command as RegisteredCommand, CommandContext, CommandScope, MenuPlacement, MenuSection, MenuSubsection,
    install_handler,
};
use crate::components;
use crate::labels::{menubar as labels, palette as command_labels};
use crate::settings::store::Workspace as BindingWorkspace;

pub(crate) type ShortcutResolver = Rc<dyn Fn(&str, BindingWorkspace) -> Option<String>>;

pub(crate) struct MenuConfiguration {
    pub(crate) open: bool,
    pub(crate) workspace: BindingWorkspace,
    pub(crate) context: CommandContext,
    pub(crate) shortcut_resolver: ShortcutResolver,
    pub(crate) runtime: Vec<RuntimeCommand>,
}

const MENU_GAP: f32 = 4.0;
const PANEL_WIDTH: f32 = 300.0;
const TRIGGER_ID: &str = "yach-application-menu-trigger";
// Lucide menu.
const MENU_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><line x1="4" x2="20" y1="6" y2="6"/><line x1="4" x2="20" y1="12" y2="12"/><line x1="4" x2="20" y1="18" y2="18"/></svg>"#;

#[distributed_slice(COMMANDS)]
static TOGGLE_MENUBAR: &dyn RegisteredCommand = &ToggleMenubar;

#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct ToggleMenubar;

impl RegisteredCommand for ToggleMenubar {
    fn id(&self) -> &'static str {
        "yach.toggle-bird-menu"
    }

    fn label(&self) -> &'static str {
        command_labels::TOGGLE_MENUBAR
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

#[derive(Clone)]
pub(crate) enum MenuEvent {
    OpenRequested,
    DismissRequested,
    Execute(&'static dyn RegisteredCommand),
    ExecuteRuntime(RuntimeCommand),
}

pub(crate) struct MenubarOverlay {
    open: bool,
    workspace: BindingWorkspace,
    context: CommandContext,
    shortcut_resolver: ShortcutResolver,
    active_category: Category,
    submenu: Option<&'static dyn RegisteredCommand>,
    focus_handle: FocusHandle,
    runtime: Vec<RuntimeCommand>,
}

impl EventEmitter<MenuEvent> for MenubarOverlay {}

impl MenubarOverlay {
    pub(crate) fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            open: false,
            workspace: BindingWorkspace::Dashboard,
            context: CommandContext::None,
            shortcut_resolver: Rc::new(|_, _| None),
            active_category: Category::File,
            submenu: None,
            focus_handle: cx.focus_handle(),
            runtime: Vec::new(),
        }
    }

    pub(crate) fn configure(&mut self, configuration: MenuConfiguration, cx: &mut Context<Self>) {
        let MenuConfiguration {
            open,
            workspace,
            context,
            shortcut_resolver,
            runtime,
        } = configuration;
        if open && !self.open {
            self.active_category = Category::File;
        }
        if !open || self.workspace != workspace || self.context != context {
            self.submenu = None;
        }
        self.workspace = workspace;
        self.context = context;
        self.open = open;
        self.shortcut_resolver = shortcut_resolver;
        self.runtime = runtime;
        cx.notify();
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }
}

/// Closed: the hamburger. Open: one tab per category, the active one's dropdown hanging under it.
impl Render for MenubarOverlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        if !self.open {
            let entity = entity.clone();
            return div()
                .track_focus(&self.focus_handle)
                .child(
                    components::Button::new(TRIGGER_ID)
                        .ghost()
                        .icon(Icon::default().data(MENU_ICON))
                        .accessibility_label(labels::OPEN_MENU)
                        .tooltip(labels::OPEN_MENU)
                        .debug_selector(|| TRIGGER_ID.to_owned())
                        .w(px(28.0))
                        .h(px(24.0))
                        .rounded(px(2.0))
                        .on_click(move |_, _, app| entity.update(app, |_, cx| cx.emit(MenuEvent::OpenRequested))),
                )
                .into_any_element();
        }
        let workspace = self.workspace;
        let context = self.context.clone();
        let active = self.active_category;
        let submenu = self.submenu;
        let shortcuts = Rc::clone(&self.shortcut_resolver);
        let runtime = self.runtime.clone();
        let tabs = available_categories_with(workspace, &context, &runtime)
            .into_iter()
            .map(|category| {
                let hover = entity.clone();
                let click = entity.clone();
                let open_change = entity.clone();
                let trigger = components::Button::new(category.id())
                    .label(category.label())
                    .ghost()
                    .compact()
                    .rounded(px(2.0))
                    .h(px(24.0))
                    .role(Role::Tab)
                    .selected(category == active)
                    .debug_selector(|| category.id().to_owned())
                    .on_hover(move |hovered, _, app| {
                        if *hovered {
                            hover.update(app, |menu, cx| {
                                if menu.active_category != category {
                                    menu.submenu = None;
                                }
                                menu.active_category = category;
                                cx.notify();
                            });
                        }
                    })
                    .on_click(move |_, _, app| {
                        click.update(app, |menu, cx| {
                            menu.submenu = None;
                            menu.active_category = category;
                            cx.notify();
                        })
                    });
                let parent = submenu.filter(|_| category == active);
                let commands = if let Some(parent) = parent {
                    parent
                        .subcommands()
                        .iter()
                        .map(|&command| MenuCommand {
                            command,
                            section: None,
                            shortcut: None,
                        })
                        .collect()
                } else {
                    category_commands(category, shortcuts.as_ref(), workspace, &context)
                };
                let runtime_commands = if category == Category::Chat {
                    runtime_menu_commands(&runtime)
                } else {
                    Vec::new()
                };
                let execute = entity.clone();
                Popover::new(category.popover_id())
                    .anchor(Anchor::TopLeft)
                    .offset(px(MENU_GAP))
                    .trigger(trigger)
                    .open(category == active)
                    .overlay_closable(true)
                    .appearance(true)
                    .on_open_change(move |open, _, app| {
                        if !*open && category == active {
                            open_change.update(app, |_, cx| cx.emit(MenuEvent::DismissRequested));
                        }
                    })
                    .content(move |_, _, cx| {
                        dropdown(&commands, &runtime_commands, parent, execute.clone(), cx).into_any_element()
                    })
                    .border_0()
                    .p_0()
                    .shadow_none()
            })
            .collect::<Vec<_>>();
        div()
            .track_focus(&self.focus_handle)
            .flex()
            .items_center()
            .gap(px(2.0))
            .on_key_down(move |event, _, app| {
                if event.keystroke.key == "escape" {
                    entity.update(app, |menu, cx| {
                        if menu.submenu.take().is_some() {
                            cx.notify();
                        } else {
                            cx.emit(MenuEvent::DismissRequested);
                        }
                    });
                }
            })
            .children(tabs)
            .into_any_element()
    }
}

/// The category's commands, grouped by section with a rule between groups; shortcuts right-aligned.
fn dropdown(
    commands: &[MenuCommand],
    runtime: &[RuntimeCommand],
    parent: Option<&'static dyn RegisteredCommand>,
    menu: gpui::Entity<MenubarOverlay>,
    cx: &mut Context<PopoverState>,
) -> impl IntoElement {
    let theme = cx.theme();
    let (popover, border, muted) = (theme.popover, theme.border, theme.muted_foreground);
    div()
        .w(px(PANEL_WIDTH))
        .py(px(6.0))
        .flex()
        .flex_col()
        .bg(popover)
        .border_1()
        .border_color(border)
        .rounded(px(4.0))
        .debug_selector(|| "yach-menu-panel".to_owned())
        .when_some(parent, |panel, parent| {
            let menu = menu.clone();
            panel.child(
                components::Button::new("menu-back")
                    .ghost()
                    .compact()
                    .icon(IconName::ChevronLeft)
                    .label(parent.label())
                    .on_click(move |_, _, app| {
                        menu.update(app, |menu, cx| {
                            menu.submenu = None;
                            cx.notify();
                        })
                    }),
            )
        })
        .children(
            groups(commands)
                .into_iter()
                .enumerate()
                .map(|(index, group)| {
                    div()
                        .flex()
                        .flex_col()
                        .px(px(4.0))
                        .when(index > 0, |group| {
                            group
                                .mt(px(6.0))
                                .pt(px(6.0))
                                .border_t_1()
                                .border_color(border)
                        })
                        .children(group.into_iter().map(|command| {
                            let registered = command.command;
                            let menu = menu.clone();
                            let row = div()
                                .flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .child(registered.label())
                                .when(!registered.subcommands().is_empty(), |row| {
                                    row.child(Icon::new(IconName::ChevronRight))
                                })
                                .when_some(command.shortcut.clone(), |row, shortcut| {
                                    row.child(
                                        div()
                                            .ml_4()
                                            .flex_shrink_0()
                                            .text_color(muted)
                                            .child(shortcut),
                                    )
                                });
                            components::Button::new(registered.id())
                                .accessibility_label(labels::command_accessible_name(
                                    registered.label(),
                                    command.shortcut.as_deref(),
                                ))
                                .ghost()
                                .compact()
                                .rounded(px(2.0))
                                .h(px(28.0))
                                .w_full()
                                .role(Role::MenuItem)
                                .on_click(move |_, _, app| {
                                    menu.update(app, |menu, cx| {
                                        if registered.subcommands().is_empty() {
                                            cx.emit(MenuEvent::Execute(registered));
                                        } else {
                                            menu.submenu = Some(registered);
                                            cx.notify();
                                        }
                                    })
                                })
                                .child(row)
                        }))
                }),
        )
        .children(runtime.iter().cloned().map(|command| {
            let menu = menu.clone();
            components::Button::new(command.id.clone())
                .accessibility_label(command.label.clone())
                .ghost()
                .compact()
                .rounded(px(2.0))
                .h(px(28.0))
                .w_full()
                .role(Role::MenuItem)
                .child(
                    div()
                        .flex()
                        .w_full()
                        .justify_between()
                        .child(command.label.clone())
                        .child(div().text_color(muted).child(command.slash.clone())),
                )
                .on_click(move |_, _, app| {
                    menu.update(app, |_, cx| cx.emit(MenuEvent::ExecuteRuntime(command.clone())))
                })
        }))
}

#[cfg(test)]
mod test {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{
        AppContext as _, Context, Modifiers, ParentElement as _, Point, Render, TestAppContext, VisualContext as _,
        Window, div,
    };

    use super::{Category, MenuConfiguration, MenuEvent, MenubarOverlay};
    use crate::commands::CommandContext;
    use crate::settings::store::Workspace;

    struct Host {
        menu: gpui::Entity<MenubarOverlay>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            div().child(self.menu.clone())
        }
    }

    fn configuration(open: bool) -> MenuConfiguration {
        MenuConfiguration {
            open,
            workspace: Workspace::Dashboard,
            context: CommandContext::None,
            shortcut_resolver: Rc::new(|_, _| None),
            runtime: Vec::new(),
        }
    }

    #[gpui::test]
    async fn hamburger_opens_into_categories_and_closes_back() {
        let mut app = TestAppContext::single();
        app.update(|cx| {
            let (_, appearance) = tokio::sync::watch::channel(crate::settings::store::AppearanceSettings::default());
            let (_, keybindings) =
                tokio::sync::watch::channel(crate::settings::store::KeybindingOverridesSettings::default());
            crate::commands::validate_registry().expect("default command registry should validate");
            crate::application::theme::init(cx, appearance);
            crate::commands::keyboard::init(cx, keybindings);
        });
        let events = Rc::new(RefCell::new(Vec::new()));
        let subscription = Rc::new(RefCell::new(None));
        let (slot, observed) = (Rc::clone(&subscription), Rc::clone(&events));
        let (host, cx) = app.add_window_view(|window, cx| {
            let menu = cx.new(|cx| MenubarOverlay::new(window, cx));
            *slot.borrow_mut() = Some(cx.subscribe(&menu, move |_, _, event, _| {
                observed.borrow_mut().push(event.clone());
            }));
            Host { menu }
        });
        let menu = cx.update(|_, app| host.read(app).menu.clone());
        cx.update(|window, app| window.draw(app).clear(app));

        let trigger = cx
            .debug_bounds("yach-application-menu-trigger")
            .expect("the hamburger shows while the menu is closed");
        assert!(cx.debug_bounds(Category::File.id()).is_none());
        cx.simulate_click(
            Point::new(
                trigger.origin.x + trigger.size.width / 2.0,
                trigger.origin.y + trigger.size.height / 2.0,
            ),
            Modifiers::none(),
        );
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, MenuEvent::OpenRequested))
        );

        cx.update_window_entity(&menu, |menu, _, app| menu.configure(configuration(true), app));
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(
            cx.debug_bounds(Category::File.id()).is_some(),
            "opening shows the categories"
        );
        assert!(
            cx.debug_bounds("yach-application-menu-trigger").is_none(),
            "the hamburger turns into the menubar"
        );

        cx.update_window_entity(&menu, |menu, _, app| menu.configure(configuration(false), app));
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(
            cx.debug_bounds(Category::File.id()).is_none(),
            "closing restores the hamburger"
        );
        assert!(subscription.borrow().is_some());
    }
}
