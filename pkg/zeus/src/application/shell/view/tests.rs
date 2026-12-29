use std::{future, sync::Arc};

use aves::config::{ConfigDomain, ConfigRequest, ConfigRequestPayload, ConfigResponse};
use gpui::{
    App, Context, Entity, IntoElement, Modifiers, Point, Render, Styled as _, TestAppContext, VisualContext as _,
    Window, div,
};

use {
    crate::settings::ApplicationSettings, crate::settings::KeyboardShortcuts,
    crate::settings::store::AppearanceSettings, crate::settings::store::KeybindingOverridesSettings,
    crate::settings::store::LastView, crate::settings::store::ShellStateSettings,
    crate::settings::store::WorkshopOrderSettings,
};

use super::super::super::overlays::coordinator::OVERLAY_TRANSITION_DURATION;
use super::super::last_view::UserInterfaceStatePersistence;
use super::super::services::{SettingsSurfaceClose, UserInterfaceEventTasks, UserInterfaceSurfaces};
use super::*;
use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};
use hades::project::{ProjectDomain, ProjectRequest, ProjectRequestPayload, ProjectResponse};
use hades::ticket::{TicketDomain, TicketRequest, TicketRequestPayload, TicketResponse};
use hades::user::{UserDomain, UserRequest, UserRequestPayload, UserResponse, UserState};

fn completed_user() -> UserState {
    let mut state = UserState::default();
    state.first_touch.finished = true;
    state
}

#[gpui::test]
async fn sticky_notes_are_allowed_in_terminal(app: &mut TestAppContext) {
    let (_runtime, domains) = test_domains();
    app.executor().allow_parking();
    let (shell, cx) = create_test_shell(app, true, domains);
    load_completed_profile(&shell, cx).await;
    cx.update_window_entity(&shell, |view, _, _| {
        view.workspace = Workspace::Terminal;
        assert!(view.overlay_allowed(Overlay::StickyNotes));
    });
}

fn reply_config(request: ConfigRequest) {
    let value = match request.payload {
        ConfigRequestPayload::GetConfigSection { section } if section == "terminal" => {
            serde_json::to_value(TerminalSettings::default()).expect("terminal defaults should serialize")
        }
        ConfigRequestPayload::GetConfigSection { section } if section == "workshop_order" => {
            serde_json::to_value(WorkshopOrderSettings::default()).expect("workshop order defaults should serialize")
        }
        _ => panic!("unexpected config request"),
    };
    let _ = request
        .reply_to
        .send(Ok(ConfigResponse::ConfigSection { value }));
}

/// Answers the profile; the store's other user reads (avatar, sticky notes, saved responses) stay unavailable.
fn reply_user(request: UserRequest) {
    if matches!(request.payload, UserRequestPayload::GetUserState) {
        let _ = request.reply_to.send(Ok(UserResponse::UserStateRead {
            state: completed_user(),
        }));
    }
}

fn test_domains() -> (tokio::runtime::Runtime, super::super::services::DomainServices) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime should start");
    let (sender, mut bus) = MockBus::new(16);
    let requests = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let domains = super::super::services::DomainServices::for_test(requests, runtime.handle().clone());
    runtime.spawn(async move {
        while let Some(envelope) = bus.recv_request().await {
            if envelope.test_target() == std::any::TypeId::of::<ConfigDomain>() {
                let request = envelope
                    .test_downcast::<ConfigRequest>()
                    .unwrap_or_else(|_| panic!("expected config request"));
                reply_config(request);
            } else if envelope.test_target() == std::any::TypeId::of::<UserDomain>() {
                let request = envelope
                    .test_downcast::<UserRequest>()
                    .unwrap_or_else(|_| panic!("expected user request"));
                reply_user(request);
            } else if envelope.test_target() == std::any::TypeId::of::<ProjectDomain>() {
                let request = envelope
                    .test_downcast::<ProjectRequest>()
                    .unwrap_or_else(|_| panic!("expected project request"));
                assert!(matches!(request.payload, ProjectRequestPayload::ListProjects));
                let _ = request
                    .reply_to
                    .send(Ok(ProjectResponse::ProjectsListed { projects: vec![] }));
            } else if envelope.test_target() == std::any::TypeId::of::<TicketDomain>() {
                let request = envelope
                    .test_downcast::<TicketRequest>()
                    .unwrap_or_else(|_| panic!("expected ticket request"));
                assert!(matches!(
                    request.payload,
                    TicketRequestPayload::ListTicketViews { project_id: None }
                ));
                let _ = request
                    .reply_to
                    .send(Ok(TicketResponse::TicketViewsListed { tickets: vec![] }));
            } else if envelope.test_target() == std::any::TypeId::of::<aves::machine::MachineDomain>()
                || envelope.test_target() == std::any::TypeId::of::<corv::DiscussDomain>()
            {
                // The status bar treats unavailable optional reads as unavailable facts.
                drop(envelope);
            } else {
                panic!("unexpected domain request");
            }
        }
    });
    (runtime, domains)
}

async fn load_completed_profile(shell: &Entity<YachUserInterface>, cx: &mut gpui::VisualTestContext) {
    let observer_context = cx.cx.clone();
    let mut changed = shell.next_notification(std::time::Duration::ZERO, &observer_context);
    cx.update_window_entity(shell, |shell, _, cx| shell.refresh_first_touch(cx));
    loop {
        changed.await;
        let state = cx.update_window_entity(shell, |shell, _, _| {
            assert!(shell.first_touch != FirstTouchScreen::Failed, "profile launch failed");
            shell.first_touch == FirstTouchScreen::Finished
        });
        if state {
            break;
        }
        changed = shell.next_notification(std::time::Duration::ZERO, &observer_context);
    }
}

struct EmptyView;

impl Render for EmptyView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

struct TestPersistence;

impl UserInterfaceStatePersistence for TestPersistence {
    fn save(&self, _: ShellStateSettings) {}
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

struct TicketTestSurfaces(super::super::services::DomainServices);

impl UserInterfaceSurfaces for TicketTestSurfaces {
    fn domains(&self) -> Option<super::super::services::DomainServices> {
        Some(self.0.clone())
    }

    fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks {
        TestSurfaces.watch_events(cx)
    }

    fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings> {
        TestSurfaces.settings(cx, close)
    }

    fn shortcuts(&self, close: SettingsSurfaceClose, window: &mut Window, cx: &mut App) -> Entity<KeyboardShortcuts> {
        TestSurfaces.shortcuts(close, window, cx)
    }
}

fn test_ticket_detail() -> hades::ticket::TicketDetail {
    serde_json::from_value(serde_json::json!({
        "view": {
            "ticket": {
                "id": "ticket-test-tool-scope",
                "projectId": "project-test",
                "title": "Tool scope",
                "state": "active",
                "currentStage": 1,
                "entries": [{
                    "stageNumber": 1,
                    "definition": {"stage": {"stage": {
                        "child": {"interactive": {"config": {"provider": "test"}}},
                        "gate": "userOpen",
                        "permissionSetIds": []
                    }}},
                    "status": "upcoming",
                    "childFlowId": null,
                    "executionId": null,
                    "sessionId": null
                }]
            },
            "projectName": "Test project",
            "gates": [null],
            "currentFact": {"kind": "waiting", "text": "waiting"},
            "record": {"level": "git_only", "reason": null, "shape": null, "files": [], "commits": [], "scripts": null}
        },
        "stages": null,
        "commits": [],
        "current_fields": null,
        "current_scripts": null
    }))
    .expect("test ticket projection should be valid")
}

#[gpui::test]
async fn real_shell_opens_renders_dismisses_and_reopens_settings(app: &mut TestAppContext) {
    let (_runtime, domains) = test_domains();
    app.executor().allow_parking();
    app.update(|cx| {
        let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
        let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
        validate_registry().expect("default command registry should be valid");
        theme_init(cx, appearance);
        keyboard_init(cx, keybindings);
    });
    let (shell, cx) = app.add_window_view(|_, cx| {
        YachUserInterface::with_services(
            ShellStateSettings {
                first_launch_complete: true,
                last_view: LastView::Dashboard,
            },
            Arc::new(TestPersistence),
            None,
            Box::new(TicketTestSurfaces(domains)),
            cx,
        )
    });
    load_completed_profile(&shell, cx).await;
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
    assert_settings_bounds(cx, &shell, window_size);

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
    assert_settings_bounds(cx, &shell, window_size);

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
    assert_settings_bounds(cx, &shell, window_size);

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
async fn real_shell_toggles_bird_menu_shortcut_and_escape_closes_it(app: &mut TestAppContext) {
    let (_runtime, domains) = test_domains();
    app.executor().allow_parking();
    app.update(|cx| {
        let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
        let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
        validate_registry().expect("default command registry should be valid");
        theme_init(cx, appearance);
        keyboard_init(cx, keybindings);
    });
    let (shell, cx) = app.add_window_view(|_, cx| {
        YachUserInterface::with_services(
            ShellStateSettings {
                first_launch_complete: true,
                last_view: LastView::Dashboard,
            },
            Arc::new(TestPersistence),
            None,
            Box::new(TicketTestSurfaces(domains)),
            cx,
        )
    });
    load_completed_profile(&shell, cx).await;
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
async fn dashboard_ticket_event_uses_retained_overlay_and_returns_to_delivery(app: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime should start");
    let (sender, mut bus) = MockBus::new(8);
    let requests = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let domains = super::super::services::DomainServices::for_test(requests, runtime.handle().clone());
    let detail = test_ticket_detail();
    let (start_reply, wait_for_observer) = tokio::sync::oneshot::channel();
    runtime.spawn(async move {
        wait_for_observer
            .await
            .expect("dashboard observer should be installed");
        while let Some(envelope) = bus.recv_request().await {
            if envelope.test_target() == std::any::TypeId::of::<ConfigDomain>() {
                let request = envelope
                    .test_downcast::<ConfigRequest>()
                    .unwrap_or_else(|_| panic!("expected config request"));
                reply_config(request);
                continue;
            }
            if envelope.test_target() == std::any::TypeId::of::<UserDomain>() {
                let request = envelope
                    .test_downcast::<UserRequest>()
                    .unwrap_or_else(|_| panic!("expected user request"));
                reply_user(request);
                continue;
            }
            if envelope.test_target() == std::any::TypeId::of::<ProjectDomain>() {
                let request = envelope
                    .test_downcast::<ProjectRequest>()
                    .unwrap_or_else(|_| panic!("expected project request"));
                // The store's first load reads the canvas context; the overlay interaction does not need it.
                if let ProjectRequestPayload::GetProjectCanvasContext { project_id } = &request.payload {
                    assert_eq!(project_id, "project-test");
                    let _ = request
                        .reply_to
                        .send(Err(hades::project::ProjectError::NotFound));
                    continue;
                }
                let response = match request.payload {
                    ProjectRequestPayload::ListProjects => ProjectResponse::ProjectsListed {
                        projects: vec![hades::project::Project {
                            id: "project-test".to_owned(),
                            name: "Test project".to_owned(),
                            local_binding: None,
                            created_at: 0,
                            machine_kind: hades::project::ProjectMachineKind::UserRepository,
                            build_log_dir: None,
                            archived: false,
                        }],
                    },
                    ProjectRequestPayload::ListProjectTicketOrder { project_id } => {
                        assert_eq!(project_id, "project-test");
                        ProjectResponse::ProjectTicketOrderListed { ticket_ids: vec![] }
                    }
                    ProjectRequestPayload::ListProjectTasks { project_id } => {
                        assert_eq!(project_id, "project-test");
                        ProjectResponse::ProjectTasksListed { tasks: vec![] }
                    }
                    ProjectRequestPayload::ReadProjectChecks { project_id } => {
                        use hades::project::canvas::{
                            ProjectCanvasAvailability as Availability, ProjectCanvasReadiness,
                        };
                        assert_eq!(project_id, "project-test");
                        ProjectResponse::ProjectChecksRead {
                            checks: hades::project::ProjectChecksRead {
                                readiness: ProjectCanvasReadiness {
                                    project_root: Availability::NotChosen,
                                    comparison_base: Availability::NotChosen,
                                    machine: Availability::Unavailable,
                                    network: Availability::Unavailable,
                                },
                                branch: None,
                                comparison_base: None,
                            },
                        }
                    }
                    ProjectRequestPayload::ListExecutionRecords { project_id } => {
                        assert_eq!(project_id, "project-test");
                        ProjectResponse::ExecutionRecordsListed {
                            records: vec![],
                            unavailable_peers: vec![],
                            truncated: false,
                        }
                    }
                    ProjectRequestPayload::CompareProjectUserCopy { project_id } => {
                        assert_eq!(project_id, "project-test");
                        ProjectResponse::ProjectUserCopyCompared {
                            comparison: hades::project::ProjectRefComparison::BaseUnavailable,
                        }
                    }
                    _ => panic!("unexpected project request"),
                };
                let _ = request.reply_to.send(Ok(response));
                continue;
            }
            if envelope.test_target() == std::any::TypeId::of::<aves::machine::MachineDomain>()
                || envelope.test_target() == std::any::TypeId::of::<corv::DiscussDomain>()
                || envelope.test_target() == std::any::TypeId::of::<hades::workshop::WorkshopDomain>()
            {
                // These independent facts are optional for the overlay interaction.
                drop(envelope);
                continue;
            }
            assert_eq!(envelope.test_target(), std::any::TypeId::of::<TicketDomain>());
            let request = envelope
                .test_downcast::<TicketRequest>()
                .unwrap_or_else(|_| panic!("expected ticket request"));
            let response = match request.payload {
                TicketRequestPayload::ListTicketViews { project_id: None } => TicketResponse::TicketViewsListed {
                    tickets: vec![detail.view.clone()],
                },
                TicketRequestPayload::GetTicketDetail { ticket_id } => {
                    assert_eq!(ticket_id, detail.view.ticket.id);
                    TicketResponse::TicketDetailFound { detail: detail.clone() }
                }
                _ => panic!("unexpected ticket request"),
            };
            request
                .reply_to
                .send(Ok(response))
                .expect("ticket request should be waiting");
        }
    });
    app.executor().allow_parking();
    let (shell, cx) = create_test_shell_with_domains(app, domains);
    let dashboard = cx.update_window_entity(&shell, |view, _, _| view.dashboard.clone());
    let observer_context = cx.cx.clone();
    let mut loaded = dashboard.next_notification(std::time::Duration::ZERO, &observer_context);
    start_reply.send(()).expect("mock bus should be running");
    load_completed_profile(&shell, cx).await;
    loop {
        loaded.await;
        cx.update(|window, app| window.draw(app).clear(app));
        if cx.debug_bounds("ticket-test-tool-scope").is_some() {
            break;
        }
        loaded = dashboard.next_notification(std::time::Duration::ZERO, &observer_context);
    }

    assert!(cx.debug_bounds("ticket-test-tool-scope").is_some());
    click_debug_control(cx, "ticket-test-tool-scope");
    cx.run_until_parked();
    cx.update(|window, app| window.draw(app).clear(app));
    cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
    cx.run_until_parked();
    cx.update(|window, app| window.draw(app).clear(app));

    assert!(cx.debug_bounds("ticket-flyover-panel").is_some());
    assert!(cx.debug_bounds("yach-retained-workspace").is_some());
    cx.update_window_entity(&shell, |view, _, app| {
        assert_eq!(view.current_overlay(app), Some(Overlay::TicketFlyover));
        assert!(matches!(&view.workspace, Workspace::Dashboard));
    });
    cx.update(|window, app| {
        assert!(window.simulate_next_frame(app) > 0);
    });
    cx.run_until_parked();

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
        assert!(matches!(&view.workspace, Workspace::Dashboard));
        assert!(view.workspace_focus_handle.contains_focused(window, app));
    });
}

#[gpui::test]
async fn app_row_commands_affordance_opens_the_existing_palette_overlay(app: &mut TestAppContext) {
    let (_runtime, domains) = test_domains();
    app.executor().allow_parking();
    let (shell, cx) = create_test_shell(app, true, domains);
    load_completed_profile(&shell, cx).await;
    cx.update(|window, app| window.draw(app).clear(app));

    click_debug_control(cx, "app-row-commands");
    cx.run_until_parked();
    cx.update(|window, app| window.draw(app).clear(app));
    cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
    cx.run_until_parked();
    cx.update(|window, app| window.draw(app).clear(app));

    assert!(cx.debug_bounds("yach-command-palette-content").is_some());
    cx.update_window_entity(&shell, |view, _, app| {
        assert_eq!(view.current_overlay(app), Some(Overlay::CommandPalette));
        assert!(matches!(&view.workspace, Workspace::Dashboard));
    });
}

#[gpui::test]
async fn settings_escape_restores_workspace_shortcuts(app: &mut TestAppContext) {
    let (_runtime, domains) = test_domains();
    app.executor().allow_parking();
    let (shell, cx) = create_test_shell(app, true, domains);
    load_completed_profile(&shell, cx).await;
    cx.update(|window, app| window.draw(app).clear(app));
    let window = cx.windows()[0];
    cx.dispatch_keystroke(
        window,
        gpui::Keystroke::parse("ctrl-,").expect("valid settings shortcut"),
    );
    cx.run_until_parked();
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

fn create_test_shell(
    app: &mut TestAppContext,
    first_launch_complete: bool,
    domains: super::super::services::DomainServices,
) -> (Entity<YachUserInterface>, &mut gpui::VisualTestContext) {
    app.update(|cx| {
        let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
        let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
        validate_registry().expect("default command registry should be valid");
        theme_init(cx, appearance);
        keyboard_init(cx, keybindings);
    });
    let mut shell = None;
    let (_, cx) = app.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            YachUserInterface::with_services(
                ShellStateSettings {
                    first_launch_complete,
                    last_view: LastView::Dashboard,
                },
                Arc::new(TestPersistence),
                None,
                Box::new(TicketTestSurfaces(domains)),
                cx,
            )
        });
        shell = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    (shell.expect("the test shell should be constructed"), cx)
}

fn create_test_shell_with_domains(
    app: &mut TestAppContext,
    domains: super::super::services::DomainServices,
) -> (Entity<YachUserInterface>, &mut gpui::VisualTestContext) {
    app.update(|cx| {
        let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
        let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
        validate_registry().expect("default command registry should be valid");
        theme_init(cx, appearance);
        keyboard_init(cx, keybindings);
    });
    app.add_window_view(|_, cx| {
        let mut shell = YachUserInterface::with_services(
            ShellStateSettings {
                first_launch_complete: true,
                last_view: LastView::Dashboard,
            },
            Arc::new(TestPersistence),
            None,
            Box::new(TicketTestSurfaces(domains.clone())),
            cx,
        );
        let (_, reading) = tokio::sync::watch::channel(AssistantReadingSettings::default());
        let bridge = DiscussBridge::new(None, None);
        shell.ticket_session_inputs = Some((bridge.clone(), reading.clone()));
        shell
            .overlays
            .update(cx, |host, _| host.set_ticket_inputs((domains, bridge, reading)));
        shell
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
    cx.update_window_entity(shell, |view, _, app| {
        assert_eq!(view.overlays.read(app).current(), Some(Overlay::ApplicationSettings));
    });
}

const RESTORED_PROJECT: &str = "project-restored";

/// Answers launch reads and `getProject`; every other request is dropped unanswered.
fn restore_domains(project_exists: bool) -> (tokio::runtime::Runtime, super::super::services::DomainServices) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime should start");
    let (sender, mut bus) = MockBus::new(16);
    let requests = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let domains = super::super::services::DomainServices::for_test(requests, runtime.handle().clone());
    runtime.spawn(async move {
        while let Some(envelope) = bus.recv_request().await {
            let target = envelope.test_target();
            if target == std::any::TypeId::of::<UserDomain>() {
                let Ok(request) = envelope.test_downcast::<UserRequest>() else {
                    continue;
                };
                if matches!(request.payload, UserRequestPayload::GetUserState) {
                    let _ = request.reply_to.send(Ok(UserResponse::UserStateRead {
                        state: completed_user(),
                    }));
                }
            } else if target == std::any::TypeId::of::<ProjectDomain>() {
                let Ok(request) = envelope.test_downcast::<ProjectRequest>() else {
                    continue;
                };
                let reply = match request.payload {
                    ProjectRequestPayload::ListProjects => Ok(ProjectResponse::ProjectsListed { projects: vec![] }),
                    ProjectRequestPayload::GetProject { project_id } if project_exists => {
                        Ok(ProjectResponse::ProjectFound {
                            project: hades::project::Project {
                                id: project_id,
                                name: "Restored".to_owned(),
                                local_binding: None,
                                created_at: 0,
                                machine_kind: hades::project::ProjectMachineKind::UserRepository,
                                build_log_dir: None,
                                archived: false,
                            },
                        })
                    }
                    ProjectRequestPayload::GetProject { .. } => Err(hades::project::ProjectError::NotFound),
                    _ => continue,
                };
                let _ = request.reply_to.send(reply);
            } else if target == std::any::TypeId::of::<TicketDomain>() {
                let Ok(request) = envelope.test_downcast::<TicketRequest>() else {
                    continue;
                };
                if matches!(
                    request.payload,
                    TicketRequestPayload::ListTicketViews { project_id: None }
                ) {
                    let _ = request
                        .reply_to
                        .send(Ok(TicketResponse::TicketViewsListed { tickets: vec![] }));
                }
            }
        }
    });
    (runtime, domains)
}

struct RecordingPersistence(Arc<std::sync::Mutex<Vec<ShellStateSettings>>>);

impl UserInterfaceStatePersistence for RecordingPersistence {
    fn save(&self, settings: ShellStateSettings) {
        self.0
            .lock()
            .expect("saves should not be poisoned")
            .push(settings);
    }
}

/// Boots a shell whose saved view is the restored project, then finishes launch.
async fn launch_saved_project(
    app: &mut TestAppContext,
    project_exists: bool,
) -> (
    tokio::runtime::Runtime,
    Entity<YachUserInterface>,
    &mut gpui::VisualTestContext,
    Arc<std::sync::Mutex<Vec<ShellStateSettings>>>,
) {
    let (runtime, domains) = restore_domains(project_exists);
    app.executor().allow_parking();
    app.update(|cx| {
        let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
        let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
        theme_init(cx, appearance);
        keyboard_init(cx, keybindings);
    });
    let saves = Arc::new(std::sync::Mutex::new(Vec::new()));
    let persistence = Arc::new(RecordingPersistence(Arc::clone(&saves)));
    let (shell, cx) = app.add_window_view(|_, cx| {
        YachUserInterface::with_services(
            ShellStateSettings {
                first_launch_complete: true,
                last_view: LastView::Project(ProjectId(RESTORED_PROJECT.to_owned())),
            },
            persistence,
            None,
            Box::new(TicketTestSurfaces(domains)),
            cx,
        )
    });
    load_completed_profile(&shell, cx).await;
    (runtime, shell, cx, saves)
}

/// Draws after each shell notification until `done` holds.
async fn settle_until(
    shell: &Entity<YachUserInterface>,
    cx: &mut gpui::VisualTestContext,
    mut done: impl FnMut(&YachUserInterface, &App) -> bool,
) {
    let observer_context = cx.cx.clone();
    loop {
        let changed = shell.next_notification(std::time::Duration::ZERO, &observer_context);
        cx.update(|window, app| window.draw(app).clear(app));
        if cx.update_window_entity(shell, |view, _, app| done(view, app)) {
            return;
        }
        changed.await;
    }
}

#[gpui::test]
async fn saved_project_view_reopens_that_project_after_launch(app: &mut TestAppContext) {
    let (_runtime, shell, cx, _) = launch_saved_project(app, true).await;

    settle_until(&shell, cx, |view, _| view.workspace == Workspace::Project).await;

    cx.update_window_entity(&shell, |view, _, app| {
        let project = view
            .project_view
            .as_ref()
            .expect("project page should be open");
        assert_eq!(project.read(app).project_id(), &ProjectId(RESTORED_PROJECT.to_owned()));
        assert_eq!(
            view.shell_state.last_view,
            LastView::Project(ProjectId(RESTORED_PROJECT.to_owned()))
        );
    });
}

#[gpui::test]
async fn saved_project_that_no_longer_exists_resets_to_dashboard(app: &mut TestAppContext) {
    let (_runtime, shell, cx, saves) = launch_saved_project(app, false).await;

    settle_until(&shell, cx, |view, _| view.shell_state.last_view == LastView::Dashboard).await;

    cx.update_window_entity(&shell, |view, _, _| {
        assert!(view.workspace == Workspace::Dashboard);
        assert!(view.project_view.is_none());
    });
    let saves = saves.lock().expect("saves should not be poisoned");
    assert_eq!(saves.last().map(|saved| &saved.last_view), Some(&LastView::Dashboard));
}
