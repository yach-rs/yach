//! Launch and first-touch flow: profile read, password gate, welcome session and provider choice.

use gpui::{AnyView, AppContext as _, Context};

use super::passphrase_screen::{
    PassphraseEvent, PassphraseGate, PassphraseMode, create_root_with, read_launch_gate, read_onboarding_gate,
    unlock_fido_with, unlock_root_with,
};
use super::provider_screen::{ProviderChoice, ProviderScreen, ProviderSelected, confirm_provider_choice};
use crate::application::shell::workspace::Workspace;
use crate::components::project_store::ProjectStore;
use crate::labels::first_touch as first_touch_labels;
use hades::project::ensure_my_day_task;
use hades::utils::error::YachError;
use {
    crate::application::shell::view::FirstTouchScreen, crate::application::shell::view::LaunchStep,
    crate::application::shell::view::YachUserInterface,
};

impl YachUserInterface {
    /// Re-read progress after provider connection or welcome completion.
    pub(crate) fn refresh_first_touch(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.first_touch,
            FirstTouchScreen::RestartRequired | FirstTouchScreen::ImportMapping { .. }
        ) {
            return;
        }
        let Some(domains) = self.runtime_services.domains.clone() else {
            self.first_touch = FirstTouchScreen::Failed;
            cx.notify();
            return;
        };
        self.first_touch_read_generation = self.first_touch_read_generation.wrapping_add(1);
        self.launch_step = LaunchStep::Profile;
        let generation = self.first_touch_read_generation;
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            hades::user::dispatch_get_user_state(&domains.requests, hades::user::GetUserStateInput {}).await
        });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| {
                if shell.first_touch_read_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(output)) if output.state.first_touch.pending_profile_import.is_some() => {
                        shell.first_touch = FirstTouchScreen::ImportMapping {
                            peer: output
                                .state
                                .first_touch
                                .pending_profile_import
                                .expect("checked above"),
                        };
                        cx.notify();
                        return;
                    }
                    Ok(Ok(output)) if output.state.first_touch.finished => {
                        shell.launch_step = LaunchStep::Keys;
                        shell.welcome_generation = shell.welcome_generation.wrapping_add(1);
                        shell.gate_launch(cx);
                        return;
                    }
                    Ok(Ok(output)) => {
                        let state = output.state;
                        shell.launch_step = LaunchStep::Keys;
                        shell.welcome_connected = state
                            .first_touch
                            .welcome_session_id
                            .filter(|_| state.first_touch.provider_connected);
                        let established = state.first_touch.existing_profile_observed
                            || state.first_touch.provider_connected
                            || state.first_touch.welcome_session_id.is_some()
                            || state.first_touch.project_id.is_some()
                            || state.identity_collected
                            || state.display_name.is_some()
                            || state.avatar_letter.is_some()
                            || !state.bills.is_empty()
                            || !state.unlocked_views.is_empty()
                            || !state.visited_views.is_empty();
                        match state.first_touch.selected_provider {
                            Some(_)
                                if !shell.new_user_chosen
                                    && !state.first_touch.provider_connected
                                    && state.first_touch.welcome_session_id.is_none()
                                    && state.first_touch.project_id.is_none()
                                    && !state.identity_collected =>
                            {
                                shell.first_touch = FirstTouchScreen::Returning;
                            }
                            Some(provider) => shell.gate_onboarding(provider, established, cx),
                            None => {
                                shell.welcome_generation = shell.welcome_generation.wrapping_add(1);
                                shell.welcome_provider = None;
                                shell.welcome_session = None;
                                shell.welcome_starting = false;
                                shell.install_provider_screen(None, cx);
                                shell.first_touch = FirstTouchScreen::Provider;
                            }
                        }
                    }
                    _ => shell.first_touch = FirstTouchScreen::Failed,
                }
                if shell.first_touch == FirstTouchScreen::Welcome {
                    shell.workspace = Workspace::Welcome;
                    shell.check_first_touch_completion(cx);
                } else if shell.first_touch == FirstTouchScreen::Finished && shell.workspace == Workspace::Welcome {
                    shell.workspace = Workspace::Dashboard;
                }
                if shell.first_touch == FirstTouchScreen::Finished {
                    shell.refresh_bills(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks the onboarding password question before the welcome session can start.
    fn gate_onboarding(&mut self, provider: String, established: bool, cx: &mut Context<Self>) {
        if self.welcome_provider.as_deref() == Some(provider.as_str())
            && (self.welcome_starting || self.welcome_session.is_some())
        {
            return;
        }
        let Some(domains) = self.runtime_services.domains.clone() else {
            self.first_touch = FirstTouchScreen::Failed;
            cx.notify();
            return;
        };
        let generation = self.first_touch_read_generation;
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move { read_onboarding_gate(&domains, established).await });
        cx.spawn(async move |shell, cx| {
            let gate = task.await.unwrap_or(PassphraseGate::Unavailable);
            let _ = shell.update(cx, |shell, cx| {
                if shell.first_touch_read_generation == generation {
                    shell.apply_onboarding_gate(gate, provider, cx);
                }
            });
        })
        .detach();
    }

    /// Finished users are asked for a password only when a locked root must be unlocked at launch.
    fn gate_launch(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = self.runtime_services.domains.clone() else {
            self.first_touch = FirstTouchScreen::Failed;
            cx.notify();
            return;
        };
        let generation = self.first_touch_read_generation;
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move { read_launch_gate(&domains).await });
        cx.spawn(async move |shell, cx| {
            let gate = task.await.unwrap_or(PassphraseGate::Unavailable);
            let _ = shell.update(cx, |shell, cx| {
                if shell.first_touch_read_generation != generation {
                    return;
                }
                match gate {
                    PassphraseGate::Ask(mode) => shell.show_passphrase(mode, cx),
                    PassphraseGate::Proceed => shell.finish_launch(cx),
                    PassphraseGate::Unavailable => {
                        shell.first_touch_error = Some(first_touch_labels::PASSPHRASE_STATUS_UNAVAILABLE.to_owned());
                        shell.first_touch = FirstTouchScreen::Failed;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_onboarding_gate(&mut self, gate: PassphraseGate, provider: String, cx: &mut Context<Self>) {
        match gate {
            PassphraseGate::Proceed => {
                self.clear_passphrase();
                self.start_welcome(provider, cx);
            }
            PassphraseGate::Ask(mode) => self.show_passphrase(mode, cx),
            PassphraseGate::Unavailable => {
                self.first_touch_error = Some(first_touch_labels::PASSPHRASE_STATUS_UNAVAILABLE.to_owned());
                self.first_touch = FirstTouchScreen::Failed;
            }
        }
        cx.notify();
    }

    /// Shows the password screen once; a re-read that asks the same question keeps typed input.
    fn show_passphrase(&mut self, mode: PassphraseMode, cx: &mut Context<Self>) {
        if self.first_touch == FirstTouchScreen::Passphrase && self.passphrase_entity.is_some() {
            return;
        }
        self.passphrase_mode = Some(mode);
        self.first_touch = FirstTouchScreen::Passphrase;
        cx.notify();
    }

    fn clear_passphrase(&mut self) {
        self.passphrase_mode = None;
        self.passphrase_screen = None;
        self.passphrase_entity = None;
        self.passphrase_events = None;
    }

    /// Opens the workspace once the project list has loaded; until then the splash shows the Projects step.
    pub(crate) fn finish_launch(&mut self, cx: &mut Context<Self>) {
        self.clear_passphrase();
        if ProjectStore::global(cx).is_some_and(|store| !store.read(cx).loaded()) {
            self.first_touch = FirstTouchScreen::Checking;
            self.launch_step = LaunchStep::Projects;
            cx.notify();
            return;
        }
        self.launch_step = LaunchStep::Profile;
        self.first_touch = FirstTouchScreen::Finished;
        if self.workspace == Workspace::Welcome {
            self.workspace = Workspace::Dashboard;
        }
        self.refresh_bills(cx);
        self.restore_last_view(cx);
        cx.notify();
    }

    /// Runs the root operation on the Tokio runtime; success re-reads authoritative state before continuing.
    pub(crate) fn handle_passphrase(&mut self, event: PassphraseEvent, cx: &mut Context<Self>) {
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            match event {
                PassphraseEvent::Create(passphrase) => create_root_with(&domains, passphrase).await,
                PassphraseEvent::Unlock(id, passphrase) => unlock_root_with(&domains, id, passphrase).await,
                PassphraseEvent::UnlockFido(id, pin) => unlock_fido_with(&domains, id, pin).await,
            }
        });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| match result {
                Ok(Ok(())) => {
                    shell.clear_passphrase();
                    shell.refresh_first_touch(cx);
                }
                Ok(Err(error)) => shell.fail_passphrase(error.to_string(), cx),
                Err(_) => shell.fail_passphrase(first_touch_labels::PASSPHRASE_FAILED.to_owned(), cx),
            });
        })
        .detach();
    }

    fn fail_passphrase(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(screen) = self.passphrase_entity.clone() {
            screen.update(cx, |screen, cx| screen.fail(message, cx));
        }
    }

    fn start_welcome(&mut self, provider: String, cx: &mut Context<Self>) {
        if self.welcome_provider.as_deref() == Some(provider.as_str())
            && (self.welcome_starting || self.welcome_session.is_some())
        {
            return;
        }
        let (Some(domains), Some(_)) = (self.runtime_services.domains.clone(), self.project_chat_inputs.clone()) else {
            self.first_touch = FirstTouchScreen::Failed;
            return;
        };
        self.welcome_generation = self.welcome_generation.wrapping_add(1);
        self.first_touch_error = None;
        let generation = self.welcome_generation;
        self.welcome_provider = Some(provider.clone());
        self.welcome_session = None;
        self.welcome_screen = None;
        self.welcome_bound = None;
        self.welcome_starting = true;
        self.welcome_recording = false;
        self.first_touch = FirstTouchScreen::Checking;
        self.launch_step = LaunchStep::Sonya;
        let task = domains.runtime.spawn(async move {
            hades::project::bootstrap_nudges(&domains.roots, &domains.requests, &provider).await?;
            let id = hades::project::dispatch_ensure_sonya_scope_session(
                &domains.requests,
                hades::project::EnsureSonyaScopeSessionInput {
                    scope: hades::project::SonyaScope::Application,
                    mode: hades::project::EnsureMode::Launch,
                    provider: provider.clone(),
                    tooling: corv::SessionLaunchConfig::default(),
                },
            )
            .await?
            .session_id;
            hades::user::dispatch_record_welcome_session(
                &domains.requests,
                hades::user::RecordWelcomeSessionInput {
                    provider: provider.clone(),
                    welcome_session_id: id,
                },
            )
            .await?;
            Ok::<_, YachError>((provider, id))
        });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| {
                if shell.welcome_generation != generation {
                    return;
                }
                shell.welcome_starting = false;
                match result {
                    Ok(Ok((provider, id))) if shell.welcome_provider.as_deref() == Some(provider.as_str()) => {
                        shell.welcome_session = Some(id);
                        shell.launch_step = LaunchStep::WelcomeChat;
                        shell.welcome_bridge_changed(cx);
                    }
                    Ok(Err(error)) => {
                        shell.first_touch_error = Some(error.to_string());
                        shell.welcome_provider = None;
                        shell.first_touch = FirstTouchScreen::Failed;
                    }
                    _ => {
                        shell.welcome_provider = None;
                        shell.first_touch = FirstTouchScreen::Failed;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn welcome_bridge_changed(&mut self, cx: &mut Context<Self>) {
        let (Some(id), Some(provider), Some(inputs), Some(domains)) = (
            self.welcome_session,
            self.welcome_provider.clone(),
            self.project_chat_inputs.clone(),
            self.runtime_services.domains.clone(),
        ) else {
            return;
        };
        if matches!(self.first_touch, FirstTouchScreen::Finished | FirstTouchScreen::Welcome) || self.welcome_recording
        {
            return;
        }
        // Corv broadcasts SessionReady only for a new session; a welcome session restored at
        // launch never repeats it, so a connection already recorded for this session stands.
        if self.welcome_connected == Some(id) {
            self.first_touch = FirstTouchScreen::Welcome;
            self.workspace = Workspace::Welcome;
            self.check_first_touch_completion(cx);
            cx.notify();
            return;
        }
        let Ok(snapshot) = inputs.bridge.snapshot() else {
            self.first_touch = FirstTouchScreen::Failed;
            cx.notify();
            return;
        };
        let Some(session) = snapshot.sessions.iter().find(|session| session.id == id) else {
            return;
        };
        if session.connection_failed() {
            self.first_touch_error = session.command_error.clone();
            self.welcome_provider = None;
            self.welcome_session = None;
            self.first_touch = FirstTouchScreen::Failed;
            cx.notify();
            return;
        }
        if !session.is_ready() || !session.ready_broadcast {
            return;
        }
        let generation = self.welcome_generation;
        self.welcome_recording = true;
        let task = domains.runtime.spawn(async move {
            hades::user::dispatch_record_provider_connected(
                &domains.requests,
                hades::user::RecordProviderConnectedInput {
                    provider,
                    welcome_session_id: id,
                },
            )
            .await
        });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| {
                if shell.welcome_generation != generation || shell.welcome_session != Some(id) {
                    return;
                }
                shell.welcome_recording = false;
                if matches!(result, Ok(Ok(_))) {
                    shell.first_touch = FirstTouchScreen::Welcome;
                    shell.workspace = Workspace::Welcome;
                    shell.check_first_touch_completion(cx);
                } else {
                    shell.welcome_provider = None;
                    shell.welcome_session = None;
                    shell.first_touch = FirstTouchScreen::Failed;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn retry_first_touch(&mut self, cx: &mut Context<Self>) {
        self.welcome_generation = self.welcome_generation.wrapping_add(1);
        self.first_touch_read_generation = self.first_touch_read_generation.wrapping_add(1);
        self.welcome_starting = false;
        self.welcome_recording = false;
        self.welcome_provider = None;
        self.welcome_session = None;
        self.welcome_bound = None;
        self.welcome_screen = None;
        self.first_touch = FirstTouchScreen::Checking;
        self.refresh_first_touch(cx);
        cx.notify();
    }

    /// Leave a failed connection for provider setup; pending attempts are invalidated by generation.
    pub(crate) fn return_to_provider_setup(&mut self, cx: &mut Context<Self>) {
        if self.runtime_services.domains.is_none() {
            return;
        }
        self.welcome_generation = self.welcome_generation.wrapping_add(1);
        self.first_touch_read_generation = self.first_touch_read_generation.wrapping_add(1);
        self.welcome_starting = false;
        self.welcome_recording = false;
        self.welcome_provider = None;
        self.welcome_session = None;
        self.welcome_bound = None;
        self.welcome_screen = None;
        self.welcome_connected = None;
        self.first_touch_error = None;
        self.install_provider_screen(None, cx);
        self.first_touch = FirstTouchScreen::Provider;
        cx.notify();
    }

    fn check_first_touch_completion(&mut self, cx: &mut Context<Self>) {
        if self.first_touch_checking {
            self.first_touch_dirty = true;
            return;
        }
        let (Some(domains), Some(inputs)) = (self.runtime_services.domains.clone(), self.project_chat_inputs.clone())
        else {
            return;
        };
        self.first_touch_checking = true;
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move { super::welcome_screen::complete_first_touch(&domains, &inputs).await });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| {
                shell.first_touch_checking = false;
                match result {
                    Ok(Ok(Some(project))) => {
                        shell.first_touch_error = None;
                        shell.pending_first_touch_project = Some(project);
                        shell.first_touch = FirstTouchScreen::Finished;
                        if let Some(domains) = shell.runtime_services.domains.clone() {
                            let roots = domains.roots.clone();
                            let requests = domains.requests.clone();
                            let task = domains
                                .runtime
                                .spawn(async move { ensure_my_day_task(&roots, &requests).await });
                            // A provisioned routine reaches the views through the store's project broadcast.
                            cx.spawn(async move |_, _| match task.await {
                                Ok(Ok(_)) => {}
                                Ok(Err(error)) => tracing::error!(?error, "My Day task provisioning failed"),
                                Err(error) => tracing::error!(?error, "My Day task provisioning task failed"),
                            })
                            .detach();
                        }
                    }
                    Ok(Ok(None)) => {
                        shell.first_touch_error = None;
                        if std::mem::take(&mut shell.first_touch_dirty)
                            && shell.first_touch == FirstTouchScreen::Welcome
                        {
                            shell.check_first_touch_completion(cx);
                        }
                    }
                    Ok(Err(error)) => {
                        shell.first_touch_error = Some(error.to_string());
                        shell.first_touch = FirstTouchScreen::Failed;
                    }
                    Err(_) => {
                        shell.first_touch_error = None;
                        shell.first_touch = FirstTouchScreen::Failed;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_provider_screen(&mut self, selected: Option<String>, cx: &mut Context<Self>) {
        if let Some(screen) = &self.provider_entity {
            screen.update(cx, |screen, cx| screen.set_selected_provider(selected, cx));
            return;
        }
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        let screen = cx.new(|cx| ProviderScreen::new(domains.runtime.clone(), domains.requests.clone(), selected, cx));
        let events = cx.subscribe(&screen, |shell, screen, event: &ProviderSelected, cx| {
            let Some(domains) = shell.runtime_services.domains.clone() else {
                return;
            };
            let selection_generation = shell.first_touch_read_generation;
            let choice = event.clone();
            screen.update(cx, |screen, cx| screen.set_saving(cx));
            let task = domains
                .runtime
                .spawn(async move { confirm_provider_choice(&domains.requests, choice).await });
            let screen = screen.clone();
            cx.spawn(async move |shell, cx| {
                let ProviderChoice { confirmed, failures } = task.await.unwrap_or(ProviderChoice {
                    confirmed: None,
                    failures: Vec::new(),
                });
                screen.update(cx, |screen, cx| {
                    if let Some(key) = confirmed.as_ref() {
                        screen.set_selected_provider(Some(key.clone()), cx);
                    }
                    screen.finish_choice(confirmed.is_some(), failures, cx);
                });
                if confirmed.is_some() {
                    let _ = shell.update(cx, |shell, cx| {
                        if shell.first_touch_read_generation != selection_generation {
                            return;
                        }
                        shell.first_touch = FirstTouchScreen::Checking;
                        shell.refresh_first_touch(cx);
                        cx.notify();
                    });
                }
            })
            .detach();
        });
        self.set_first_touch_surfaces(screen.clone().into(), self.welcome_screen.clone(), cx);
        self.provider_entity = Some(screen);
        self.provider_events = Some(events);
    }

    /// Install retained first-touch surfaces; their owners refresh progress after durable writes.
    pub(crate) fn set_first_touch_surfaces(
        &mut self,
        provider: AnyView,
        welcome: Option<AnyView>,
        cx: &mut Context<Self>,
    ) {
        self.provider_screen = Some(provider);
        self.welcome_screen = welcome;
        cx.notify();
    }
}
