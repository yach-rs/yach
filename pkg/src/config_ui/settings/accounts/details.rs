use std::sync::Arc;

use aves::bus::BusRpcContext;
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, IntoElement, Render, Subscription, Window, div, px};
use gpui_kit::component::{
    WindowExt as _,
    button::ButtonVariants as _,
    input::{Input, InputContentType, InputEvent, InputState},
};
use tokio::{runtime::Handle, sync::oneshot};
use tyto::{
    ConnectionRecord, ConnectionTransport, EditConnection, EmailConfig, ListenerType,
    MessagingCredentials as TytoCredentials, MessagingRuntimeService, SetConnectionEnabledInput, SlackConfig,
    TelegramConfig, dispatch_set_connection_enabled,
};
use zeroize::Zeroizing;

use crate::{
    application_runtime::{CredentialOwner, MessagingCredentialsError},
    application_ui::{components::Button, labels::accounts_details as labels},
};

use super::{
    draft::{DraftController, DraftIdentity},
    probe::{Capability, ProbeState, check_existing_probe, proposed_transport},
    retention::{RetentionInput, RetentionUnit},
};

/// The integration owner reloads its authoritative connection list after either event.
pub(super) enum DetailsEvent {
    Updated(ConnectionRecord),
    Removed,
    ReloadRequired,
}

impl EventEmitter<DetailsEvent> for ConnectionDetails {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Feedback {
    Idle,
    Testing,
    Passed,
    Failed,
}

/// Retained summary/edit surface; credentials are accepted only into masked fields and Tyto drafts.
pub(super) struct ConnectionDetails {
    connection: ConnectionRecord,
    editing: bool,
    saving: bool,
    removing: bool,
    reload_required: bool,
    name: Entity<InputState>,
    imap_server: Entity<InputState>,
    imap_port: Entity<InputState>,
    smtp_server: Entity<InputState>,
    smtp_port: Entity<InputState>,
    email_address: Entity<InputState>,
    email_password: Entity<InputState>,
    slack_app_token: Entity<InputState>,
    slack_bot_token: Entity<InputState>,
    slack_thread_ttl: Entity<InputState>,
    slack_auto_thread: bool,
    slack_unfurl_links: bool,
    telegram_api: Entity<InputState>,
    telegram_token: Entity<InputState>,
    retention: Entity<InputState>,
    retention_unit: RetentionUnit,
    feedback: Feedback,
    error: Option<&'static str>,
    draft: Option<DraftIdentity>,
    generation: u64,
    runtime: Handle,
    context: BusRpcContext,
    controller: Arc<tokio::sync::Mutex<DraftController>>,
    _subscriptions: Vec<Subscription>,
}

impl ConnectionDetails {
    fn cancel_draft(&self, identity: DraftIdentity) {
        let controller = Arc::clone(&self.controller);
        self.runtime.spawn(async move {
            controller.lock().await.cancel(identity);
        });
    }

    fn new(
        connection: ConnectionRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
        runtime: Handle,
        context: BusRpcContext,
        owner: Arc<CredentialOwner>,
        service: Arc<dyn MessagingRuntimeService>,
    ) -> Self {
        let mut make = |value: &str, masked: bool, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(masked)
                    .default_value(value)
            })
        };
        let (imap, imap_port, smtp, smtp_port, telegram_api, slack_ttl, slack_thread, slack_unfurl) =
            match &connection.transport {
                ConnectionTransport::Email(config) => (
                    config.imap_server.as_deref().unwrap_or_default().to_owned(),
                    config
                        .imap_port
                        .map(|port| port.to_string())
                        .unwrap_or_default(),
                    config.smtp_server.as_deref().unwrap_or_default().to_owned(),
                    config
                        .smtp_port
                        .map(|port| port.to_string())
                        .unwrap_or_default(),
                    String::new(),
                    String::new(),
                    false,
                    false,
                ),
                ConnectionTransport::Telegram(config) => (
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    config.api_url.clone().unwrap_or_default(),
                    String::new(),
                    false,
                    false,
                ),
                ConnectionTransport::Slack(config) => (
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    config
                        .thread_ttl_hours
                        .map(|hours| hours.to_string())
                        .unwrap_or_default(),
                    config.auto_thread_reply.unwrap_or(false),
                    config.unfurl_links.unwrap_or(false),
                ),
            };
        let name = make(&connection.display_name, false, cx);
        let imap_server = make(&imap, false, cx);
        let imap_port = make(&imap_port, false, cx);
        let smtp_server = make(&smtp, false, cx);
        let smtp_port = make(&smtp_port, false, cx);
        let email_address = make("", false, cx);
        let email_password = make("", true, cx);
        let slack_app_token = make("", true, cx);
        let slack_bot_token = make("", true, cx);
        let slack_thread_ttl = make(&slack_ttl, false, cx);
        let telegram_api = make(&telegram_api, false, cx);
        let telegram_token = make("", true, cx);
        let retention = make(&connection.retention.seconds.to_string(), false, cx);
        let mut subscriptions = Vec::new();
        for (input, affects_probe) in [
            (&name, false),
            (&imap_server, true),
            (&imap_port, true),
            (&smtp_server, true),
            (&smtp_port, true),
            (&email_address, true),
            (&email_password, true),
            (&slack_app_token, true),
            (&slack_bot_token, true),
            (&slack_thread_ttl, true),
            (&telegram_api, true),
            (&telegram_token, true),
            (&retention, false),
        ] {
            subscriptions.push(cx.subscribe(input, move |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    if affects_probe {
                        this.generation = this.generation.wrapping_add(1);
                        if let Some(identity) = this.draft.take() {
                            let controller = Arc::clone(&this.controller);
                            this.runtime.spawn(async move {
                                controller.lock().await.cancel(identity);
                            });
                        }
                        this.feedback = Feedback::Idle;
                    }
                    cx.notify();
                }
            }));
        }
        Self {
            connection,
            editing: false,
            saving: false,
            removing: false,
            reload_required: false,
            name,
            imap_server,
            imap_port,
            smtp_server,
            smtp_port,
            email_address,
            email_password,
            slack_app_token,
            slack_bot_token,
            slack_thread_ttl,
            slack_auto_thread: slack_thread,
            slack_unfurl_links: slack_unfurl,
            telegram_api,
            telegram_token,
            retention,
            retention_unit: RetentionUnit::Seconds,
            feedback: Feedback::Idle,
            error: None,
            draft: None,
            generation: 0,
            runtime: runtime.clone(),
            context: context.clone(),
            controller: Arc::new(tokio::sync::Mutex::new(DraftController::new(
                runtime, owner, service, context,
            ))),
            _subscriptions: subscriptions,
        }
    }

    fn begin_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.connection.display_name.clone();
        let retention = self.connection.retention.seconds.to_string();
        let transport = self.connection.transport.clone();
        self.retention_unit = RetentionUnit::Seconds;
        self.name
            .update(cx, |state, cx| state.set_value(&name, window, cx));
        self.retention
            .update(cx, |state, cx| state.set_value(&retention, window, cx));
        match transport {
            ConnectionTransport::Email(config) => {
                set_input(
                    &self.imap_server,
                    config.imap_server.as_deref().unwrap_or_default(),
                    window,
                    cx,
                );
                set_input(
                    &self.imap_port,
                    config
                        .imap_port
                        .map(|port| port.to_string())
                        .as_deref()
                        .unwrap_or_default(),
                    window,
                    cx,
                );
                set_input(
                    &self.smtp_server,
                    config.smtp_server.as_deref().unwrap_or_default(),
                    window,
                    cx,
                );
                set_input(
                    &self.smtp_port,
                    config
                        .smtp_port
                        .map(|port| port.to_string())
                        .as_deref()
                        .unwrap_or_default(),
                    window,
                    cx,
                );
            }
            ConnectionTransport::Telegram(config) => set_input(
                &self.telegram_api,
                config.api_url.as_deref().unwrap_or_default(),
                window,
                cx,
            ),
            ConnectionTransport::Slack(config) => {
                set_input(
                    &self.slack_thread_ttl,
                    config
                        .thread_ttl_hours
                        .map(|hours| hours.to_string())
                        .as_deref()
                        .unwrap_or_default(),
                    window,
                    cx,
                );
                self.slack_auto_thread = config.auto_thread_reply.unwrap_or(false);
                self.slack_unfurl_links = config.unfurl_links.unwrap_or(false);
            }
        }
        for input in [
            &self.email_address,
            &self.email_password,
            &self.slack_app_token,
            &self.slack_bot_token,
            &self.telegram_token,
        ] {
            set_input(input, "", window, cx);
        }
        self.editing = true;
        self.error = None;
        cx.notify();
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(identity) = self.draft.take() {
            let controller = Arc::clone(&self.controller);
            self.runtime.spawn(async move {
                controller.lock().await.cancel(identity);
            });
        }
        for input in [
            &self.email_address,
            &self.email_password,
            &self.slack_app_token,
            &self.slack_bot_token,
            &self.telegram_token,
        ] {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.generation = self.generation.wrapping_add(1);
        self.editing = false;
        self.saving = false;
        self.feedback = Feedback::Idle;
        self.error = None;
        cx.notify();
    }

    fn transport(&self, cx: &App) -> Result<ConnectionTransport, ()> {
        match &self.connection.transport {
            ConnectionTransport::Email(_) => Ok(ConnectionTransport::Email(EmailConfig {
                imap_server: optional_text(&self.imap_server, cx),
                imap_port: optional_port(&self.imap_port, cx)?,
                smtp_server: optional_text(&self.smtp_server, cx),
                smtp_port: optional_port(&self.smtp_port, cx)?,
                username: None,
                password: None,
            })),
            ConnectionTransport::Slack(_) => {
                let ttl = self.slack_thread_ttl.read(cx).value().trim().to_owned();
                let thread_ttl_hours = if ttl.is_empty() {
                    None
                } else {
                    Some(ttl.parse::<u64>().map_err(|_| ())?)
                };
                Ok(ConnectionTransport::Slack(SlackConfig {
                    app_token: None,
                    bot_token: None,
                    auto_thread_reply: Some(self.slack_auto_thread),
                    thread_ttl_hours,
                    unfurl_links: Some(self.slack_unfurl_links),
                }))
            }
            ConnectionTransport::Telegram(_) => Ok(ConnectionTransport::Telegram(TelegramConfig {
                api_url: optional_text(&self.telegram_api, cx),
                token: None,
            })),
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        }
        let Ok(transport) = self.transport(cx) else {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        };
        let Ok(amount) = self.retention.read(cx).value().parse::<u64>() else {
            self.error = Some(labels::RETENTION_POSITIVE_ERROR);
            cx.notify();
            return;
        };
        let retention = match (RetentionInput {
            amount,
            unit: self.retention_unit,
        })
        .validate()
        {
            Ok(retention) => retention,
            Err(super::retention::RetentionError::Invalid) => {
                self.error = Some(labels::RETENTION_POSITIVE_ERROR);
                cx.notify();
                return;
            }
            Err(super::retention::RetentionError::Overflow) => {
                self.error = Some(labels::RETENTION_OVERFLOW_ERROR);
                cx.notify();
                return;
            }
            Err(super::retention::RetentionError::Expiry) => {
                self.error = Some(labels::RETENTION_EXPIRY_ERROR);
                cx.notify();
                return;
            }
        };
        let replacement = self.draft;
        if self.has_replacement_credentials(cx) && (replacement.is_none() || self.feedback != Feedback::Passed) {
            self.error = Some(labels::TEST_REQUIRED);
            cx.notify();
            return;
        }
        let input = EditConnection {
            id: self.connection.id,
            display_name: name,
            provider: self.connection.provider,
            credential_id: self.connection.credential_id,
            transport,
            retention,
        };
        let previous = self.connection.clone();
        let controller = Arc::clone(&self.controller);
        let (tx, rx) = oneshot::channel();
        self.saving = true;
        self.error = None;
        self.runtime.spawn(async move {
            let result = controller
                .lock()
                .await
                .save_edit(&previous, replacement, input)
                .await;
            let _ = tx.send(result);
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    this.saving = false;
                    match result {
                        Ok(connection) => {
                            this.connection = connection.clone();
                            this.draft = None;
                            this.editing = false;
                            this.error = None;
                            cx.emit(DetailsEvent::Updated(connection));
                        }
                        Err(MessagingCredentialsError::SavePartial(_)) => {
                            this.error = Some(labels::SAVE_PARTIAL);
                            this.reload_required = true;
                            cx.emit(DetailsEvent::ReloadRequired);
                        }
                        Err(_) => this.error = Some(labels::SAVE_FAILED),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn probe_existing(&mut self, capability: Capability, cx: &mut Context<Self>) {
        let proposed = match proposed_transport(self.connection.transport.clone(), capability) {
            Ok(transport) => transport,
            Err(_) => {
                self.error = Some(labels::TEST_FAILED);
                cx.notify();
                return;
            }
        };
        let connection = self.connection.clone();
        let controller = Arc::clone(&self.controller);
        let generation = self.generation;
        let (tx, rx) = oneshot::channel();
        self.feedback = Feedback::Testing;
        self.error = None;
        self.runtime.spawn(async move {
            let mut controller = controller.lock().await;
            let Some(identity) = controller.next_existing_probe(&connection) else {
                return;
            };
            let result = controller
                .probe_existing(identity, &connection, proposed)
                .await;
            let _ = tx.send((identity, check_existing_probe(result)));
        });
        cx.spawn(async move |weak, app| {
            if let Ok((_identity, result)) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    if this.generation != generation {
                        return;
                    }
                    this.feedback = match result {
                        ProbeState::Passed => Feedback::Passed,
                        ProbeState::TypedFailure(tyto::MessagingError::ChannelConnectionFailed { .. }) => {
                            this.error = Some(labels::CONNECTION_FAILED);
                            Feedback::Failed
                        }
                        ProbeState::TypedFailure(_) => Feedback::Failed,
                        ProbeState::OperationFailure(
                            MessagingCredentialsError::Storage(_)
                            | MessagingCredentialsError::Canonicalize(_)
                            | MessagingCredentialsError::Encode(_)
                            | MessagingCredentialsError::Decode(_)
                            | MessagingCredentialsError::Blocking(_),
                        ) => {
                            this.error = Some(labels::CREDENTIALS_UNAVAILABLE);
                            Feedback::Failed
                        }
                        ProbeState::OperationFailure(_) => Feedback::Failed,
                        _ => Feedback::Idle,
                    };
                    this.error = match this.feedback {
                        Feedback::Passed => Some(labels::TEST_PASSED),
                        Feedback::Failed => Some(this.error.unwrap_or(labels::TEST_FAILED)),
                        _ => None,
                    };
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn probe_replacement(&mut self, cx: &mut Context<Self>) {
        let email_address = Zeroizing::new(self.email_address.read(cx).value().trim().to_owned());
        let email_password = Zeroizing::new(self.email_password.read(cx).value().to_string());
        let slack_app = Zeroizing::new(self.slack_app_token.read(cx).value().to_string());
        let slack_bot = Zeroizing::new(self.slack_bot_token.read(cx).value().to_string());
        let telegram_token = Zeroizing::new(self.telegram_token.read(cx).value().to_string());
        let empty = match self.connection.provider {
            ListenerType::Email => email_password.trim().is_empty() || email_address.trim().is_empty(),
            ListenerType::Slack => slack_app.trim().is_empty() || slack_bot.trim().is_empty(),
            ListenerType::Telegram => telegram_token.trim().is_empty(),
        };
        if empty {
            self.error = Some(labels::SECRET_REQUIRED);
            cx.notify();
            return;
        }
        let credentials = match self.connection.provider {
            ListenerType::Email => TytoCredentials::Email {
                username: email_address,
                password: email_password,
            },
            ListenerType::Slack => TytoCredentials::Slack {
                app_token: slack_app,
                bot_token: slack_bot,
            },
            ListenerType::Telegram => TytoCredentials::Telegram { token: telegram_token },
        };
        let transport = match self.transport(cx) {
            Ok(value) => value,
            Err(_) => {
                self.error = Some(labels::INVALID);
                cx.notify();
                return;
            }
        };
        let capability = match &self.connection.transport {
            ConnectionTransport::Email(config) if config.imap_server.is_some() => Capability::EmailReading,
            ConnectionTransport::Email(_) => Capability::EmailSending,
            ConnectionTransport::Slack(_) | ConnectionTransport::Telegram(_) => Capability::Chat,
        };
        let Ok(transport) = proposed_transport(transport, capability) else {
            self.error = Some(labels::TEST_FAILED);
            cx.notify();
            return;
        };
        let generation = self.generation.wrapping_add(1);
        self.generation = generation;
        self.feedback = Feedback::Testing;
        self.error = None;
        let controller = Arc::clone(&self.controller);
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let mut draft = controller.lock().await;
            let result = match draft.begin(credentials).await {
                Ok(identity) => match draft.next_probe(identity) {
                    Some(probe) => (Some(identity), draft.probe(probe, transport).await),
                    None => (Some(identity), Err(MessagingCredentialsError::OperationUnavailable)),
                },
                Err(error) => (None, Err(error)),
            };
            let _ = tx.send(result);
        });
        cx.spawn(async move |weak, app| {
            if let Ok((identity, result)) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    if this.generation != generation {
                        if let Some(identity) = identity {
                            this.cancel_draft(identity);
                        }
                        return;
                    }
                    match (identity, result) {
                        (Some(identity), Ok(true)) => {
                            this.draft = Some(identity);
                            this.feedback = Feedback::Passed;
                        }
                        (Some(identity), Ok(false)) => {
                            this.draft = Some(identity);
                            this.feedback = Feedback::Failed;
                        }
                        (Some(identity), Err(error)) => {
                            this.draft = Some(identity);
                            this.feedback = Feedback::Failed;
                            this.error = Some(if matches!(error, MessagingCredentialsError::SavePartial(_)) {
                                labels::SAVE_PARTIAL
                            } else {
                                labels::TEST_FAILED
                            });
                        }
                        (None, Err(_)) => {
                            this.feedback = Feedback::Failed;
                            this.error = Some(labels::TEST_FAILED);
                        }
                        (None, Ok(_)) => (),
                    }
                    if this.feedback == Feedback::Passed {
                        this.error = Some(labels::TEST_PASSED);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn has_replacement_credentials(&self, cx: &App) -> bool {
        match self.connection.provider {
            ListenerType::Email => {
                !self.email_address.read(cx).value().trim().is_empty()
                    || !self.email_password.read(cx).value().trim().is_empty()
            }
            ListenerType::Slack => {
                !self.slack_app_token.read(cx).value().trim().is_empty()
                    || !self.slack_bot_token.read(cx).value().trim().is_empty()
            }
            ListenerType::Telegram => !self.telegram_token.read(cx).value().trim().is_empty(),
        }
    }

    fn change_enabled(&mut self, cx: &mut Context<Self>) {
        if self.removing {
            return;
        }
        let enabled = !self.connection.enabled;
        let input = SetConnectionEnabledInput {
            connection_id: self.connection.id,
            enabled,
        };
        let context = self.context.clone();
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = tx.send(dispatch_set_connection_enabled(&context, input).await);
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = rx.await {
                let _ = weak.update(app, |this, cx| match result {
                    Ok(_) => {
                        this.connection.enabled = enabled;
                        cx.emit(DetailsEvent::Updated(this.connection.clone()));
                    }
                    Err(_) => this.error = Some(labels::ENABLE_FAILED),
                });
            }
        })
        .detach();
    }

    fn confirm_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.removing {
            return;
        }
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let weak = weak.clone();
            alert
                .title(labels::REMOVE_TITLE)
                .description(labels::REMOVE_DESCRIPTION)
                .confirm()
                .ok_text(labels::CONFIRM_REMOVE)
                .cancel_text(labels::CANCEL_REMOVE)
                .on_ok(move |_, _, app| {
                    let _ = weak.update(app, |this, cx| this.delete_connection(cx));
                    true
                })
        });
        cx.notify();
    }

    fn delete_connection(&mut self, cx: &mut Context<Self>) {
        if self.removing {
            return;
        }
        self.removing = true;
        let connection = self.connection.clone();
        let controller = Arc::clone(&self.controller);
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let result = controller.lock().await.delete_connection(&connection).await;
            let _ = tx.send(result);
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    this.removing = false;
                    match result {
                        Ok(()) => cx.emit(DetailsEvent::Removed),
                        Err(_) => {
                            this.error = Some(labels::REMOVE_FAILED);
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn field(input: &Entity<InputState>, label: &'static str, masked: bool) -> impl IntoElement {
        let mut control = Input::new(input)
            .aria_label(label)
            .min_h(px(32.0))
            .rounded(px(2.0));
        if masked {
            control = control
                .content_type(InputContentType::Password)
                .mask_toggle();
        }
        div().child(label).child(control)
    }
}

impl Render for ConnectionDetails {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let provider = match self.connection.provider {
            ListenerType::Email => labels::EMAIL,
            ListenerType::Slack => labels::SLACK,
            ListenerType::Telegram => labels::TELEGRAM,
        };
        let mut content = div()
            .id("account-details")
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.connection.display_name.clone())
            .child(provider)
            .child(transport_summary(&self.connection.transport));
        if self.editing {
            content = content.child(Self::field(&self.name, labels::DISPLAY_NAME, false));
            match self.connection.provider {
                ListenerType::Email => {
                    content = content
                        .child(Self::field(&self.imap_server, labels::IMAP_SERVER, false))
                        .child(Self::field(&self.imap_port, labels::IMAP_PORT, false))
                        .child(Self::field(&self.smtp_server, labels::SMTP_SERVER, false))
                        .child(Self::field(&self.smtp_port, labels::SMTP_PORT, false))
                        .child(labels::SECRET_UNCHANGED)
                        .child(Self::field(&self.email_address, labels::EMAIL_ADDRESS, false))
                        .child(Self::field(&self.email_password, labels::EMAIL_PASSWORD, true));
                }
                ListenerType::Slack => {
                    content = content
                        .child(labels::SLACK_AUTO_THREAD)
                        .child(
                            Button::new("details-slack-threading")
                                .label(if self.slack_auto_thread {
                                    labels::ON
                                } else {
                                    labels::OFF
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.slack_auto_thread = !this.slack_auto_thread;
                                    cx.notify();
                                })),
                        )
                        .child(labels::SLACK_UNFURL)
                        .child(
                            Button::new("details-slack-unfurl")
                                .label(if self.slack_unfurl_links {
                                    labels::ON
                                } else {
                                    labels::OFF
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.slack_unfurl_links = !this.slack_unfurl_links;
                                    cx.notify();
                                })),
                        )
                        .child(Self::field(
                            &self.slack_thread_ttl,
                            labels::SLACK_THREAD_RETENTION,
                            false,
                        ))
                        .child(labels::SECRET_UNCHANGED)
                        .child(Self::field(&self.slack_app_token, labels::SLACK_APP_TOKEN, true))
                        .child(Self::field(&self.slack_bot_token, labels::SLACK_BOT_TOKEN, true))
                }
                ListenerType::Telegram => {
                    content = content
                        .child(Self::field(&self.telegram_api, labels::TELEGRAM_API, false))
                        .child(labels::SECRET_UNCHANGED)
                        .child(Self::field(&self.telegram_token, labels::TELEGRAM_TOKEN, true))
                }
            }
            content = content
                .child(labels::RETENTION)
                .child(
                    Input::new(&self.retention)
                        .aria_label(labels::RETENTION)
                        .min_h(px(32.0))
                        .rounded(px(2.0)),
                )
                .child(unit_button(
                    "details-unit-seconds",
                    labels::UNIT_SECONDS,
                    RetentionUnit::Seconds,
                    self.retention_unit,
                    cx,
                ))
                .child(unit_button(
                    "details-unit-minutes",
                    labels::UNIT_MINUTES,
                    RetentionUnit::Minutes,
                    self.retention_unit,
                    cx,
                ))
                .child(unit_button(
                    "details-unit-hours",
                    labels::UNIT_HOURS,
                    RetentionUnit::Hours,
                    self.retention_unit,
                    cx,
                ))
                .child(unit_button(
                    "details-unit-days",
                    labels::UNIT_DAYS,
                    RetentionUnit::Days,
                    self.retention_unit,
                    cx,
                ))
                .child(
                    Button::new("details-replacement-test")
                        .label(labels::PROBE_REPLACEMENT)
                        .on_click(cx.listener(|this, _, _, cx| this.probe_replacement(cx))),
                )
                .child(if self.reload_required {
                    Button::new("details-reload")
                        .label(labels::RELOAD)
                        .on_click(cx.listener(|_this, _, _, cx| {
                            cx.emit(DetailsEvent::ReloadRequired);
                        }))
                } else {
                    Button::new("details-save")
                        .label(if self.saving { labels::SAVING } else { labels::SAVE })
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                })
                .child(
                    Button::new("details-cancel")
                        .label(labels::CANCEL)
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_edit(window, cx))),
                );
        } else {
            let retention_display = if self.connection.provider == ListenerType::Email
                && self.connection.retention.seconds
                    == crate::config_ui::settings::accounts::retention::EMAIL_DEFAULT_SECONDS
            {
                labels::RETENTION_EMAIL_APPROXIMATE.to_owned()
            } else if self.connection.provider != ListenerType::Email
                && self.connection.retention.seconds
                    == crate::config_ui::settings::accounts::retention::CHAT_DEFAULT_SECONDS
            {
                labels::RETENTION_CHAT_DEFAULT.to_owned()
            } else {
                labels::retention(self.connection.retention.seconds)
            };
            content = content.child(retention_display)
                .child(Button::new("details-edit").label(labels::EDIT).on_click(cx.listener(|this, _, window, cx| this.begin_edit(window, cx))))
                .when(self.connection.provider != ListenerType::Email || matches!(&self.connection.transport, ConnectionTransport::Email(config) if config.imap_server.is_some()), |view| view.child(Button::new("details-listening").label(if self.connection.enabled { labels::DISABLE_LISTENING } else { labels::ENABLE_LISTENING }).on_click(cx.listener(|this, _, _, cx| this.change_enabled(cx)))));
            match self.connection.provider {
                ListenerType::Email => {
                    content = content
                        .child(
                            div()
                                .child(labels::LISTENING)
                                .child(if self.connection.enabled {
                                    labels::ENABLED
                                } else {
                                    labels::DISABLED
                                }),
                        )
                        .child(
                            div()
                                .child(labels::OUTBOUND)
                                .child(labels::SEPARATE_OUTBOUND),
                        );
                    if matches!(&self.connection.transport, ConnectionTransport::Email(config) if config.imap_server.is_some())
                    {
                        content = content.child(
                            Button::new("details-test-reading")
                                .label(labels::TEST_READING)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.probe_existing(Capability::EmailReading, cx)),
                                ),
                        );
                    }
                    if matches!(&self.connection.transport, ConnectionTransport::Email(config) if config.smtp_server.is_some())
                    {
                        content = content.child(
                            Button::new("details-test-sending")
                                .label(labels::TEST_SENDING)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.probe_existing(Capability::EmailSending, cx)),
                                ),
                        );
                    }
                }
                _ => {
                    content = content.child(
                        Button::new("details-test-chat")
                            .label(labels::TEST_CHAT)
                            .on_click(cx.listener(|this, _, _, cx| this.probe_existing(Capability::Chat, cx))),
                    )
                }
            }
            content = content.child(
                Button::new("details-remove")
                    .label(labels::REMOVE)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_removal(window, cx))),
            );
        }
        if self.feedback == Feedback::Testing {
            content = content.child(labels::TESTING);
        }
        if let Some(error) = self.error {
            content = content.child(error);
        }
        content
    }
}

/// Constructs the retained inline details surface used by the Accounts row expansion.
pub(super) fn view(
    cx: &mut App,
    window: &mut Window,
    runtime: Handle,
    context: BusRpcContext,
    owner: Arc<CredentialOwner>,
    service: Arc<dyn MessagingRuntimeService>,
    connection: ConnectionRecord,
) -> Entity<ConnectionDetails> {
    cx.new(|cx| ConnectionDetails::new(connection, window, cx, runtime, context, owner, service))
}

fn optional_text(input: &Entity<InputState>, cx: &App) -> Option<String> {
    let value = input.read(cx).value().trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn set_input(input: &Entity<InputState>, value: &str, window: &mut Window, cx: &mut Context<ConnectionDetails>) {
    input.update(cx, |state, cx| state.set_value(value, window, cx));
}

fn optional_port(input: &Entity<InputState>, cx: &App) -> Result<Option<u16>, ()> {
    let value = input.read(cx).value().trim().to_owned();
    if value.is_empty() {
        Ok(None)
    } else {
        value.parse::<u16>().map(Some).map_err(|_| ())
    }
}

fn transport_summary(transport: &ConnectionTransport) -> String {
    match transport {
        ConnectionTransport::Email(config) => {
            labels::email_endpoints(config.imap_server.as_deref(), config.smtp_server.as_deref())
        }
        ConnectionTransport::Slack(_) => labels::SLACK_TRANSPORT.to_owned(),
        ConnectionTransport::Telegram(config) => config
            .api_url
            .clone()
            .unwrap_or_else(|| labels::TELEGRAM_TRANSPORT.to_owned()),
    }
}

fn unit_button(
    id: &'static str,
    text: &'static str,
    unit: RetentionUnit,
    selected: RetentionUnit,
    cx: &mut Context<ConnectionDetails>,
) -> impl IntoElement {
    Button::new(id)
        .label(text)
        .when(unit == selected, |button| button.primary())
        .on_click(cx.listener(move |this, _, _, cx| {
            this.retention_unit = unit;
            cx.notify();
        }))
}
