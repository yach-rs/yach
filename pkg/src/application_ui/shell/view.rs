use std::{rc::Rc, sync::Arc};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseMoveEvent, ParentElement as _, Render, Styled as _, Subscription, Task, Window, div,
};

use crate::application_runtime::{ShellStateSettings, Workspace as BindingWorkspace};
use crate::chat_ui::{ChatPage, ChatPageEvent};
use crate::delivery_ui::{DashboardEvent, DeliveryDashboard};
use crate::utils::error::YachError;

use super::super::adapters::keyboard::{EffectiveBindingProvider, init as keyboard_init, workspace_key_context};
use super::super::commands::{COMMANDS, validate_registry};
use super::super::overlays::{
    coordinator::{Overlay, UserInterfaceStatePersistence},
    manager::{HostEvent, OverlayManager},
};
use super::super::theme::init as theme_init;

use super::services::{LiveSettingsSurfaceFactory, UserInterfaceInputs, UserInterfaceRuntime, UserInterfaceSurfaces};
use super::workspace::Workspace;

pub(crate) struct YachUserInterface {
    pub(super) runtime_services: UserInterfaceRuntime,
    pub(super) overlays: Entity<OverlayManager>,
    pub(super) workspace: Workspace,
    pub(super) delivery: Entity<DeliveryDashboard>,
    pub(super) chat: Option<Entity<ChatPage>>,
    pub(super) workspace_focus_handle: FocusHandle,
    pub(super) shell_state: ShellStateSettings,
    pub(super) onboarding_commit_attempted: bool,

    _bus_events: Task<()>,
    _host_events: Subscription,
    _dashboard_events: Subscription,
    _chat_events: Option<Subscription>,
    _discuss_events: Task<()>,

    initial_focus_scheduled: bool,
    pending_host_events: Vec<HostEvent>,
    pending_dashboard_events: Vec<DashboardEvent>,
    pending_chat_events: Vec<ChatPageEvent>,
}

impl YachUserInterface {
    /// Validates and initializes app-wide UI services before constructing the shell entity.
    pub(crate) fn new(inputs: UserInterfaceInputs, cx: &mut App) -> Result<Entity<Self>, YachError> {
        validate_registry()?;
        if !cx.has_global::<EffectiveBindingProvider>() {
            theme_init(cx, inputs.appearance.clone());
            keyboard_init(cx, inputs.keybinding_overrides.clone());
        }
        let UserInterfaceInputs {
            application,
            discuss,
            shell_state,
            shell_state_writer,
            runtime,
            notifications,
            appearance,
            assistant_reading,
            credential_owner,
            credential_supply,
            config_dir,
            ..
        } = inputs;
        let boot_state = shell_state.borrow().clone();
        let chat = cx.new(|cx| {
            ChatPage::new(
                discuss.clone(),
                runtime.clone(),
                application.harness_connection().bus_requests,
                assistant_reading.clone(),
                cx,
            )
        });
        let surfaces = LiveSettingsSurfaceFactory {
            application: Arc::clone(&application),
            discuss,
            runtime: runtime.clone(),
            notifications,
            appearance,
            credential_owner,
            credential_supply,
            config_dir,
        };
        let surfaces: Box<dyn UserInterfaceSurfaces> = Box::new(surfaces);
        Ok(cx.new(|cx| Self::with_services(boot_state, Arc::new(shell_state_writer), Some(chat), surfaces, cx)))
    }

    fn with_services(
        boot_state: ShellStateSettings,
        shell_state_writer: Arc<dyn UserInterfaceStatePersistence>,
        chat: Option<Entity<ChatPage>>,
        surfaces: Box<dyn UserInterfaceSurfaces>,
        cx: &mut Context<Self>,
    ) -> Self {
        let events = surfaces.watch_events(cx);
        let surfaces: Rc<dyn UserInterfaceSurfaces> = Rc::from(surfaces);
        let delivery = cx.new(DeliveryDashboard::new);
        let workspace = if boot_state.first_launch_complete {
            match boot_state.last_workspace {
                BindingWorkspace::Chat => Workspace::Chat,
                BindingWorkspace::Global | BindingWorkspace::Delivery => Workspace::Delivery,
            }
        } else {
            Workspace::Delivery
        };
        let binding_workspace = match workspace {
            Workspace::Delivery => BindingWorkspace::Delivery,
            Workspace::Chat => BindingWorkspace::Chat,
        };
        let workspace_focus_handle = cx.focus_handle();
        let host = cx.new(|_| {
            OverlayManager::new(
                surfaces.clone(),
                binding_workspace,
                !boot_state.first_launch_complete,
                workspace_focus_handle.downgrade(),
            )
        });
        let host_events = cx.subscribe(&host, |this, _, event, cx| match event {
            HostEvent::SettingsPresented => this.complete_onboarding_after_presentation(cx),
            HostEvent::Dismissed | HostEvent::ExecuteCommand(_) => {
                this.pending_host_events.push(match event {
                    HostEvent::Dismissed => HostEvent::Dismissed,
                    HostEvent::ExecuteCommand(command) => HostEvent::ExecuteCommand(*command),
                    HostEvent::SettingsPresented => unreachable!(),
                });
                cx.notify();
            }
        });
        let dashboard_events = cx.subscribe(&delivery, |this, _, event, cx| {
            this.pending_dashboard_events.push(*event);
            cx.notify();
        });
        let chat_events = chat.as_ref().map(|chat| {
            cx.subscribe(chat, |this, _, event, cx| {
                this.pending_chat_events.push(match event {
                    ChatPageEvent::BackToDashboard => ChatPageEvent::BackToDashboard,
                    ChatPageEvent::OpenDiscussSettings => ChatPageEvent::OpenDiscussSettings,
                });
                cx.notify();
            })
        });
        Self {
            runtime_services: UserInterfaceRuntime { shell_state_writer },
            _discuss_events: events.discuss,
            _bus_events: events.bus,
            _chat_events: chat_events,
            _dashboard_events: dashboard_events,
            delivery,
            chat,
            workspace,
            overlays: host,
            shell_state: boot_state,
            onboarding_commit_attempted: false,
            initial_focus_scheduled: false,
            pending_host_events: Vec::new(),
            pending_dashboard_events: Vec::new(),
            pending_chat_events: Vec::new(),
            _host_events: host_events,
            workspace_focus_handle,
        }
    }

    pub(crate) fn open_overlay(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        self.overlays
            .update(cx, |host, cx| host.open(overlay, window, cx));
        cx.notify();
    }

    pub(crate) fn current_overlay(&self, cx: &App) -> Option<Overlay> {
        self.overlays.read(cx).current()
    }

    pub(crate) fn toggle_overlay(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        self.overlays
            .update(cx, |host, cx| host.toggle(overlay, window, cx));
        cx.notify();
    }

    pub(crate) fn dismiss_overlay(&mut self, cx: &mut Context<Self>) {
        self.overlays.update(cx, |host, cx| {
            host.dismiss();
            cx.notify();
        });
    }

    pub(crate) fn select_workspace(&mut self, workspace: Workspace, cx: &mut Context<Self>) {
        if self.workspace == workspace {
            return;
        }
        self.workspace = workspace;
        let binding_workspace = match workspace {
            Workspace::Delivery => BindingWorkspace::Delivery,
            Workspace::Chat => BindingWorkspace::Chat,
        };
        self.overlays
            .update(cx, |host, _| host.set_workspace(binding_workspace));
        self.shell_state.last_workspace = binding_workspace;
        self.runtime_services
            .shell_state_writer
            .save(self.shell_state.clone());
        cx.notify();
    }

    /// Shared implementation for the registered command and dashboard navigator entry.
    pub(crate) fn start_new_session(&mut self, cx: &mut Context<Self>) {
        self.select_workspace(Workspace::Chat, cx);
        if let Some(chat) = &self.chat {
            chat.update(cx, |chat, cx| chat.start_new_session_action(cx));
        }
    }

    pub(super) fn complete_onboarding_after_presentation(&mut self, cx: &mut Context<Self>) {
        if self.shell_state.first_launch_complete || self.onboarding_commit_attempted {
            return;
        }
        self.onboarding_commit_attempted = true;
        let mut updated = self.shell_state.clone();
        updated.first_launch_complete = true;
        let writer = self.runtime_services.shell_state_writer.clone();
        let followup_writer = writer.clone();
        cx.spawn(async move |this, cx| {
            let persisted = writer.save_onboarding(updated).await;
            let _ = this.update(cx, |this, cx| {
                if persisted {
                    this.shell_state.first_launch_complete = true;
                    followup_writer.save(this.shell_state.clone());
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for YachUserInterface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.initial_focus_scheduled && !self.overlays.read(cx).has_overlay() && window.focused(cx).is_none() {
            self.initial_focus_scheduled = true;
            window.focus(&self.workspace_focus_handle, cx);
        }
        let host_events = std::mem::take(&mut self.pending_host_events);
        let dashboard_events = std::mem::take(&mut self.pending_dashboard_events);
        let chat_events = std::mem::take(&mut self.pending_chat_events);
        for event in host_events {
            match event {
                HostEvent::Dismissed => {
                    if window.focused(cx).is_none() {
                        window.focus(&self.workspace_focus_handle, cx);
                    }
                }
                HostEvent::ExecuteCommand(command) => command.dispatch(window, cx),
                HostEvent::SettingsPresented => {}
            }
        }
        for event in dashboard_events {
            match event {
                DashboardEvent::OpenTicket(ticket) => {
                    self.overlays
                        .update(cx, |host, cx| host.open_ticket_flyover(ticket, window, cx));
                    cx.notify();
                }
                DashboardEvent::StartNewSessionRequested => self.start_new_session(cx),
                DashboardEvent::OpenCommandPalette => self.toggle_overlay(Overlay::CommandPalette, window, cx),
            }
        }
        for event in chat_events {
            match event {
                ChatPageEvent::BackToDashboard => self.select_workspace(Workspace::Delivery, cx),
                ChatPageEvent::OpenDiscussSettings => self.open_overlay(Overlay::ApplicationSettings, window, cx),
            }
        }
        let scope = match self.workspace {
            Workspace::Delivery => BindingWorkspace::Delivery,
            Workspace::Chat => BindingWorkspace::Chat,
        };
        let input_scope = if self.overlays.read(cx).has_overlay() {
            BindingWorkspace::Global
        } else {
            scope
        };

        let workspace_visible = match self.overlays.read(cx).current() {
            None | Some(Overlay::CommandPalette) => true,
            Some(Overlay::ApplicationSettings | Overlay::KeyboardShortcuts) => false,
            Some(Overlay::TopbarMenu | Overlay::TicketFlyover) => true,
        };

        let view = self.workspace_view();
        let root = div()
            .size_full()
            .key_context(workspace_key_context(BindingWorkspace::Global))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.overlays
                    .update(cx, |host, cx| host.handle_key_down(event, window, cx));
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.overlays
                    .update(cx, |host, cx| host.update_pointer(event.position, window, cx));
            }))
            .on_mouse_exit(cx.listener(|this, _, window, cx| {
                this.overlays.update(cx, |host, cx| {
                    host.update_pointer(gpui::point(gpui::px(-1.0), gpui::px(-1.0)), window, cx)
                });
            }))
            .child(
                div()
                    .size_full()
                    .key_context(workspace_key_context(input_scope))
                    .track_focus(&self.workspace_focus_handle)
                    .when(workspace_visible, |this| this.child(view)),
            )
            .child(self.overlays.clone());

        COMMANDS
            .iter()
            .fold(root, |root, command| command.install_handler(root, cx))
    }
}

#[cfg(test)]
mod test {
    use std::{future, future::Future, pin::Pin, sync::Arc};

    use gpui::{
        App, AppContext as _, Context, Entity, IntoElement, Modifiers, Point, Render, Styled as _, TestAppContext,
        VisualContext as _, Window, div,
    };

    use crate::{
        application_runtime::{
            AppearanceSettings, KeybindingOverridesSettings, ShellStateSettings, Workspace as BindingWorkspace,
        },
        config_ui::{ApplicationSettings, KeyboardShortcuts},
    };

    use super::super::super::overlays::coordinator::{OVERLAY_TRANSITION_DURATION, UserInterfaceStatePersistence};
    use super::super::services::{SettingsSurfaceClose, UserInterfaceEventTasks, UserInterfaceSurfaces};
    use super::*;

    struct EmptyView;

    impl Render for EmptyView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    struct TestPersistence;

    impl UserInterfaceStatePersistence for TestPersistence {
        fn save(&self, _: ShellStateSettings) {}

        fn save_onboarding(&self, _: ShellStateSettings) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
            Box::pin(async { true })
        }
    }

    struct TestSurfaces;

    impl UserInterfaceSurfaces for TestSurfaces {
        fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks {
            UserInterfaceEventTasks {
                discuss: cx.spawn(async move |_, _| future::pending::<()>().await),
                bus: cx.spawn(async move |_, _| future::pending::<()>().await),
            }
        }

        fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings> {
            let areas = std::array::from_fn(|_| cx.new(|_| EmptyView).into());
            cx.new(|cx| ApplicationSettings::new(cx, close, areas))
        }

        fn shortcuts(&self, _: SettingsSurfaceClose, _: &mut Window, _: &mut App) -> Entity<KeyboardShortcuts> {
            unreachable!("the settings regression test does not open keyboard shortcuts")
        }
    }

    #[gpui::test]
    async fn real_shell_opens_renders_dismisses_and_reopens_settings() {
        let mut app = TestAppContext::single();
        app.update(|cx| {
            let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
            let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
            validate_registry().expect("default command registry should be valid");
            theme_init(cx, appearance);
            keyboard_init(cx, keybindings);
        });
        let (shell, mut cx) = app.add_window_view(|_, cx| {
            YachUserInterface::with_services(
                ShellStateSettings {
                    first_launch_complete: true,
                    last_workspace: BindingWorkspace::Delivery,
                },
                Arc::new(TestPersistence),
                None,
                Box::new(TestSurfaces),
                cx,
            )
        });
        let window_size = cx.update(|window, _| window.bounds().size);
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("settings-sheet"), None);
        cx.update_window_entity(&shell, |view, window, app| {
            assert!(view.workspace_focus_handle.contains_focused(window, app));
        });

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-,").expect("valid settings shortcut"),
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(cx.debug_bounds("settings-sheet").is_some());
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        assert_settings_bounds(&mut cx, &shell, window_size);

        let window = cx.windows()[0];
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("escape").expect("valid dismissal key"));
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("settings-sheet"), None);
        cx.update_window_entity(&shell, |view, window, app| {
            assert!(view.workspace_focus_handle.contains_focused(window, app));
        });

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-,").expect("valid settings shortcut"),
        );
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_settings_bounds(&mut cx, &shell, window_size);

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-,").expect("valid settings shortcut"),
        );
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("settings-sheet"), None);

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-,").expect("valid settings shortcut"),
        );
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_settings_bounds(&mut cx, &shell, window_size);

        let window = cx.windows()[0];
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("escape").expect("valid dismissal key"));
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("settings-sheet"), None);
    }

    #[gpui::test]
    async fn real_shell_toggles_bird_menu_shortcut_and_escape_closes_it() {
        let mut app = TestAppContext::single();
        app.update(|cx| {
            let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
            let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
            validate_registry().expect("default command registry should be valid");
            theme_init(cx, appearance);
            keyboard_init(cx, keybindings);
        });
        let (_, cx) = app.add_window_view(|_, cx| {
            YachUserInterface::with_services(
                ShellStateSettings {
                    first_launch_complete: true,
                    last_workspace: BindingWorkspace::Delivery,
                },
                Arc::new(TestPersistence),
                None,
                Box::new(TestSurfaces),
                cx,
            )
        });
        cx.update(|window, app| window.draw(app).clear(app));

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-m").expect("valid bird menu shortcut"),
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(cx.debug_bounds("yach-menu-panel").is_some());

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-m").expect("valid bird menu shortcut"),
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("yach-menu-panel"), None);

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-m").expect("valid bird menu shortcut"),
        );
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(cx.debug_bounds("yach-menu-panel").is_some());
        let window = cx.windows()[0];
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("escape").expect("valid dismissal key"));
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("yach-menu-panel"), None);
    }

    #[gpui::test]
    async fn dashboard_ticket_event_uses_retained_overlay_and_returns_to_delivery() {
        let mut app = TestAppContext::single();
        let (shell, cx) = create_test_shell(&mut app, true);
        cx.update(|window, app| window.draw(app).clear(app));

        click_ticket_inspect(cx, "delivery-tool-scope");
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));

        assert!(cx.debug_bounds("ticket-flyover-panel").is_some());
        assert!(cx.debug_bounds("yach-retained-workspace").is_some());
        cx.update_window_entity(&shell, |view, _, app| {
            assert_eq!(view.current_overlay(app), Some(Overlay::TicketFlyover));
            assert!(matches!(&view.workspace, Workspace::Delivery));
        });

        let window = cx.windows()[0];
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("escape").expect("valid dismissal key"));
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));

        assert_eq!(cx.debug_bounds("ticket-flyover-panel"), None);
        cx.update_window_entity(&shell, |view, window, app| {
            assert_eq!(view.current_overlay(app), None);
            assert!(matches!(&view.workspace, Workspace::Delivery));
            assert!(view.workspace_focus_handle.contains_focused(window, app));
        });
    }

    #[gpui::test]
    async fn dashboard_commands_affordance_opens_the_existing_palette_overlay() {
        let mut app = TestAppContext::single();
        let (shell, cx) = create_test_shell(&mut app, true);
        cx.update(|window, app| window.draw(app).clear(app));

        click_debug_control(cx, "delivery-command-palette");
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));

        assert!(cx.debug_bounds("yach-command-palette-content").is_some());
        cx.update_window_entity(&shell, |view, _, app| {
            assert_eq!(view.current_overlay(app), Some(Overlay::CommandPalette));
            assert!(matches!(&view.workspace, Workspace::Delivery));
        });
    }

    #[gpui::test]
    async fn navigator_start_session_uses_the_shared_shell_route_without_chat_service() {
        let mut app = TestAppContext::single();
        let (shell, cx) = create_test_shell(&mut app, true);
        cx.update(|window, app| window.draw(app).clear(app));

        click_debug_control(cx, "delivery-project-navigator-trigger");
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(
            cx.debug_bounds("delivery-project-navigator-panel")
                .is_some()
        );

        click_navigator_start_session(cx);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));

        cx.update_window_entity(&shell, |view, _, _| {
            assert!(matches!(&view.workspace, Workspace::Chat));
            assert!(view.chat.is_none());
            assert_eq!(view.shell_state.last_workspace, BindingWorkspace::Chat);
        });
    }

    #[gpui::test]
    async fn first_launch_settings_escape_restores_workspace_shortcuts() {
        let mut app = TestAppContext::single();
        let (shell, cx) = create_test_shell(&mut app, false);
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(cx.debug_bounds("settings-sheet").is_some());

        // Test executors do not deliver on_next_frame callbacks during run_until_parked.
        cx.update(|window, app| {
            assert!(
                window.simulate_next_frame(app) > 0,
                "the rendered Settings frame should schedule focus"
            );
        });
        cx.run_until_parked();
        cx.update_window_entity(&shell, |view, window, app| {
            assert!(
                window.focused(app).is_some(),
                "Settings should own window focus before Escape"
            );
            assert!(
                !view.workspace_focus_handle.contains_focused(window, app),
                "the workspace should not retain focus while Settings is open"
            );
        });

        let window = cx.windows()[0];
        let escape_handled = cx
            .update_window(window, |_, window, app| {
                window.dispatch_keystroke(gpui::Keystroke::parse("escape").expect("valid dismissal key"), app)
            })
            .expect("the test window should remain available");
        assert!(
            escape_handled,
            "the focused Settings surface should stop Escape propagation"
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update_window_entity(&shell, |view, _, app| {
            assert_eq!(
                view.current_overlay(app),
                None,
                "the Settings exit timer should complete and unmount the overlay"
            );
        });
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("settings-sheet"), None);
        cx.update_window_entity(&shell, |view, window, app| {
            assert!(view.workspace_focus_handle.contains_focused(window, app));
        });

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-shift-p").expect("valid command-palette shortcut"),
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(cx.debug_bounds("yach-command-palette-content").is_some());
    }

    fn click_debug_control(cx: &mut gpui::VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .expect("the dashboard control should be mounted");
        let center = Point::new(
            bounds.origin.x + bounds.size.width / 2.0,
            bounds.origin.y + bounds.size.height / 2.0,
        );
        cx.simulate_click(center, Modifiers::none());
    }

    fn click_ticket_inspect(cx: &mut gpui::VisualTestContext, ticket_selector: &'static str) {
        let row = cx
            .debug_bounds(ticket_selector)
            .expect("the selected ticket row should be mounted");
        // This fixture places a 32px human-action button, 4px gap, then Inspect at the row bottom.
        let point = Point::new(
            row.origin.x + row.size.width * 0.85,
            row.origin.y + row.size.height - gpui::px(69.0),
        );
        cx.simulate_click(point, Modifiers::none());
    }

    fn click_navigator_start_session(cx: &mut gpui::VisualTestContext) {
        let panel = cx
            .debug_bounds("delivery-project-navigator-panel")
            .expect("the project navigator should be open");
        // The button follows a 32px header after 16px panel padding and a 12px gap.
        let point = Point::new(panel.origin.x + panel.size.width / 2.0, panel.origin.y + gpui::px(76.0));
        cx.simulate_click(point, Modifiers::none());
    }

    fn create_test_shell<'a>(
        app: &'a mut TestAppContext,
        first_launch_complete: bool,
    ) -> (Entity<YachUserInterface>, &'a mut gpui::VisualTestContext) {
        app.update(|cx| {
            let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
            let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
            validate_registry().expect("default command registry should be valid");
            theme_init(cx, appearance);
            keyboard_init(cx, keybindings);
        });
        app.add_window_view(|_, cx| {
            YachUserInterface::with_services(
                ShellStateSettings {
                    first_launch_complete,
                    last_workspace: BindingWorkspace::Delivery,
                },
                Arc::new(TestPersistence),
                None,
                Box::new(TestSurfaces),
                cx,
            )
        })
    }

    fn assert_settings_bounds(
        cx: &mut gpui::VisualTestContext,
        shell: &Entity<YachUserInterface>,
        window_size: gpui::Size<gpui::Pixels>,
    ) {
        cx.update(|window, app| window.draw(app).clear(app));
        let bounds = cx
            .debug_bounds("settings-sheet")
            .expect("the real settings sheet should be rendered");
        assert_eq!(bounds.size, window_size);
        assert_eq!(bounds.origin, gpui::Point::default());
        cx.update_window_entity(shell, |view, _, app| {
            assert_eq!(view.overlays.read(app).current(), Some(Overlay::ApplicationSettings));
        });
    }
}
