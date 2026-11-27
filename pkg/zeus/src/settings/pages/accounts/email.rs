use std::sync::Arc;

use aves::{bus::BusRpcContext, utils::uuid::SpectaUuid};
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, IntoElement, Render, Subscription, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _,
    button::ButtonVariants as _,
    input::{Input, InputContentType, InputEvent, InputState},
    switch::Switch,
};
use tokio::{runtime::Handle, sync::oneshot};
use tyto::{
    ConnectionTransport, EmailConfig, ListenerType, MessagingCredentials as TytoCredentials, MessagingError,
    MessagingRuntimeService, NewConnection,
};
use zeroize::Zeroizing;

use hades::utils::credentials::{CredentialOwner, MessagingCredentialsError};

use {
    crate::application::theme::ticket_heading, crate::components::Button, crate::labels::accounts_email as labels,
    crate::settings::pages::types::action, crate::settings::pages::types::form_actions,
    crate::settings::pages::types::form_panel, crate::settings::pages::types::hint,
    crate::settings::pages::types::labeled,
};

use super::{
    draft::{DraftController, DraftIdentity},
    probe::{Capability, ProbeState, check_probe, proposed_transport},
    retention::{EMAIL_DEFAULT_SECONDS, RetentionInput, RetentionUnit},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Provider {
    Google,
    Microsoft,
    Other,
}

impl Provider {
    fn settings(self) -> (Option<&'static str>, Option<u16>, Option<&'static str>, Option<u16>) {
        match self {
            Self::Google => (Some("imap.gmail.com"), Some(993), Some("smtp.gmail.com"), Some(587)),
            Self::Microsoft => (
                Some("outlook.office365.com"),
                Some(993),
                Some("smtp.office365.com"),
                Some(587),
            ),
            Self::Other => (None, None, None, None),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Google => labels::GOOGLE,
            Self::Microsoft => labels::MICROSOFT,
            Self::Other => labels::OTHER,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ResultState {
    Idle,
    Checking,
    Passed,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Provider,
    Identity,
    Details,
}

/// Events emitted after persistence so the owning Accounts view can refresh and replace this form.
pub(super) enum EmailFormEvent {
    Saved,
    Cancelled,
}
impl EventEmitter<EmailFormEvent> for EmailSetup {}

/// Retained email setup draft; no persistent write occurs before explicit Save.
pub(super) struct EmailSetup {
    step: Step,
    provider: Provider,
    name: Entity<InputState>,
    address: Entity<InputState>,
    password: Entity<InputState>,
    imap_server: Entity<InputState>,
    imap_port: Entity<InputState>,
    smtp_server: Entity<InputState>,
    smtp_port: Entity<InputState>,
    retention: Entity<InputState>,
    reading: bool,
    sending: bool,
    reading_result: ResultState,
    sending_result: ResultState,
    reading_detail: Option<String>,
    sending_detail: Option<String>,
    draft: Option<DraftIdentity>,
    generation: u64,
    reading_generation: u64,
    sending_generation: u64,
    error: Option<&'static str>,
    controller: Arc<tokio::sync::Mutex<DraftController>>,
    runtime: Handle,
    _subscriptions: Vec<Subscription>,
}

impl EmailSetup {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        runtime: Handle,
        owner: Arc<CredentialOwner>,
        service: Arc<dyn MessagingRuntimeService>,
        context: BusRpcContext,
    ) -> Self {
        let mut make = |value: &str, masked: bool, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(masked)
                    .default_value(value)
            })
        };
        let (imap, imap_port, smtp, smtp_port) = Provider::Google.settings();
        let name = make("", false, cx);
        let address = make("", false, cx);
        let password = make("", true, cx);
        let imap_server = make(imap.unwrap_or_default(), false, cx);
        let imap_port = make(imap_port.unwrap_or_default().to_string().as_str(), false, cx);
        let smtp_server = make(smtp.unwrap_or_default(), false, cx);
        let smtp_port = make(smtp_port.unwrap_or_default().to_string().as_str(), false, cx);
        let retention = make(&EMAIL_DEFAULT_SECONDS.to_string(), false, cx);
        let mut subscriptions = Vec::new();
        for input in [&address, &password] {
            subscriptions.push(cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.invalidate_shared(cx);
                }
            }));
        }
        for input in [&imap_server, &imap_port] {
            subscriptions.push(cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.invalidate_capability(true, cx);
                }
            }));
        }
        for input in [&smtp_server, &smtp_port] {
            subscriptions.push(cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.invalidate_capability(false, cx);
                }
            }));
        }
        Self {
            step: Step::Provider,
            provider: Provider::Google,
            name,
            address,
            password,
            imap_server,
            imap_port,
            smtp_server,
            smtp_port,
            retention,
            reading: true,
            sending: true,
            reading_result: ResultState::Idle,
            sending_result: ResultState::Idle,
            reading_detail: None,
            sending_detail: None,
            draft: None,
            generation: 0,
            reading_generation: 0,
            sending_generation: 0,
            error: None,
            controller: Arc::new(tokio::sync::Mutex::new(DraftController::new(
                runtime.clone(),
                owner,
                service,
                context,
            ))),
            runtime,
            _subscriptions: subscriptions,
        }
    }

    fn invalidate_shared(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.reading_generation = self.reading_generation.wrapping_add(1);
        self.sending_generation = self.sending_generation.wrapping_add(1);
        self.cancel_draft();
        self.reading_result = ResultState::Idle;
        self.sending_result = ResultState::Idle;
        self.reading_detail = None;
        self.sending_detail = None;
        cx.notify();
    }

    fn invalidate_capability(&mut self, reading: bool, cx: &mut Context<Self>) {
        if reading {
            self.reading_generation = self.reading_generation.wrapping_add(1);
        } else {
            self.sending_generation = self.sending_generation.wrapping_add(1);
        }
        if reading {
            self.reading_result = ResultState::Idle;
            self.reading_detail = None;
        } else {
            self.sending_result = ResultState::Idle;
            self.sending_detail = None;
        }
        cx.notify();
    }

    fn cancel_draft(&mut self) {
        if let Some(identity) = self.draft.take() {
            let controller = Arc::clone(&self.controller);
            self.runtime.spawn(async move {
                controller.lock().await.cancel_and_wait(identity).await;
            });
        }
    }

    fn cancel_form(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.draft = None;
        let controller = Arc::clone(&self.controller);
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            controller.lock().await.cancel_current_and_wait().await;
            let _ = tx.send(());
        });
        cx.spawn(async move |weak, app| {
            let _ = rx.await;
            let _ = weak.update(app, |_, cx| cx.emit(EmailFormEvent::Cancelled));
        })
        .detach();
    }

    fn select_provider(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        self.provider = provider;
        let (imap, imap_port, smtp, smtp_port) = provider.settings();
        self.imap_server
            .update(cx, |state, cx| state.set_value(imap.unwrap_or_default(), window, cx));
        self.imap_port.update(cx, |state, cx| {
            state.set_value(imap_port.unwrap_or_default().to_string(), window, cx)
        });
        self.smtp_server
            .update(cx, |state, cx| state.set_value(smtp.unwrap_or_default(), window, cx));
        self.smtp_port.update(cx, |state, cx| {
            state.set_value(smtp_port.unwrap_or_default().to_string(), window, cx)
        });
        self.step = Step::Identity;
        self.error = None;
        cx.notify();
    }

    fn capability(&mut self, reading: bool, enabled: bool, cx: &mut Context<Self>) {
        if reading {
            self.reading = enabled;
            self.reading_result = ResultState::Idle;
            self.reading_detail = None;
            self.reading_generation = self.reading_generation.wrapping_add(1);
        } else {
            self.sending = enabled;
            self.sending_result = ResultState::Idle;
            self.sending_detail = None;
            self.sending_generation = self.sending_generation.wrapping_add(1);
        }
        self.generation = self.generation.wrapping_add(1);
        cx.notify();
    }

    fn details(&mut self, cx: &mut Context<Self>) {
        if !self.reading && !self.sending {
            self.error = Some(labels::EMPTY_CAPABILITY);
        } else {
            self.step = Step::Details;
            self.error = None;
        }
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.step = match self.step {
            Step::Details => Step::Identity,
            Step::Identity => Step::Provider,
            Step::Provider => Step::Provider,
        };
        self.error = None;
        cx.notify();
    }

    fn email_transport(&self, reading: bool, sending: bool, cx: &App) -> Result<ConnectionTransport, ()> {
        let imap_server = if reading {
            self.imap_server.read(cx).value().to_string()
        } else {
            String::new()
        };
        let imap_port = if reading {
            self.imap_port.read(cx).value().to_string()
        } else {
            String::new()
        };
        let smtp_server = if sending {
            self.smtp_server.read(cx).value().to_string()
        } else {
            String::new()
        };
        let smtp_port = if sending {
            self.smtp_port.read(cx).value().to_string()
        } else {
            String::new()
        };
        build_email_transport(reading, sending, &imap_server, &imap_port, &smtp_server, &smtp_port)
    }

    fn probe(&mut self, reading: bool, cx: &mut Context<Self>) {
        if self.reading_result == ResultState::Checking || self.sending_result == ResultState::Checking {
            return;
        }
        let Ok(transport) = self.email_transport(reading, !reading, cx) else {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        };
        let capability = if reading {
            Capability::EmailReading
        } else {
            Capability::EmailSending
        };
        let Ok(proposal) = proposed_transport(transport.clone(), capability) else {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        };
        let credentials = TytoCredentials::Email {
            username: Zeroizing::new(self.address.read(cx).value().trim().to_owned()),
            password: Zeroizing::new(self.password.read(cx).value().to_string()),
        };
        let generation = if reading {
            self.reading_generation = self.reading_generation.wrapping_add(1);
            self.reading_generation
        } else {
            self.sending_generation = self.sending_generation.wrapping_add(1);
            self.sending_generation
        };
        if reading {
            self.reading_result = ResultState::Checking;
            self.reading_detail = None;
        } else {
            self.sending_result = ResultState::Checking;
            self.sending_detail = None;
        }
        self.error = None;
        let existing = self.draft;
        let controller = Arc::clone(&self.controller);
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let identity = if let Some(identity) = existing {
                Ok(identity)
            } else {
                controller.lock().await.begin(credentials).await
            };
            let identity = match identity {
                Ok(identity) => identity,
                Err(error) => {
                    let _ = tx.send((None, reading, ProbeState::OperationFailure(error)));
                    return;
                }
            };
            let probe = controller.lock().await.next_probe(identity);
            let Some(probe) = probe else {
                let _ = tx.send((Some(identity), reading, ProbeState::Superseded));
                return;
            };
            let result = controller.lock().await.probe(probe, proposal).await;
            let _ = tx.send((Some(identity), reading, check_probe(result)));
        });
        cx.spawn(async move |weak, app| {
            if let Ok((identity, reading, state)) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    if (reading && this.reading_generation != generation)
                        || (!reading && this.sending_generation != generation)
                    {
                        return;
                    }
                    if let Some(identity) = identity {
                        this.draft = Some(identity);
                    }
                    let (result, detail) = match state {
                        ProbeState::Passed => (ResultState::Passed, None),
                        ProbeState::TypedFailure(MessagingError::ChannelConnectionFailed { .. }) => {
                            (ResultState::Failed, Some(labels::CONNECTION_FAILED.to_owned()))
                        }
                        ProbeState::TypedFailure(_) => (ResultState::Failed, Some(labels::FAILED.to_owned())),
                        ProbeState::OperationFailure(
                            MessagingCredentialsError::Storage(_)
                            | MessagingCredentialsError::Canonicalize(_)
                            | MessagingCredentialsError::Encode(_)
                            | MessagingCredentialsError::Decode(_)
                            | MessagingCredentialsError::Blocking(_),
                        ) => (ResultState::Failed, Some(labels::CREDENTIALS_UNAVAILABLE.to_owned())),
                        ProbeState::OperationFailure(MessagingCredentialsError::TestFailed(
                            MessagingError::ChannelConnectionFailed { .. },
                        )) => (ResultState::Failed, Some(labels::CONNECTION_FAILED.to_owned())),
                        ProbeState::OperationFailure(_) => {
                            (ResultState::Failed, Some(labels::OPERATION_FAILED.to_owned()))
                        }
                        _ => (ResultState::Idle, None),
                    };
                    if reading {
                        this.reading_result = result;
                        this.reading_detail = detail;
                    } else {
                        this.sending_result = result;
                        this.sending_detail = detail;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        let address = self.address.read(cx).value().trim().to_owned();
        let password = self.password.read(cx).value().to_string();
        let Ok(transport) = self.email_transport(self.reading, self.sending, cx) else {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        };
        let Ok(seconds) = self.retention.read(cx).value().parse::<u64>() else {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        };
        let Ok(retention) = (RetentionInput {
            amount: seconds,
            unit: RetentionUnit::Seconds,
        })
        .validate() else {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        };
        if name.is_empty() || address.is_empty() || password.is_empty() {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        }
        let credentials = TytoCredentials::Email {
            username: Zeroizing::new(address),
            password: Zeroizing::new(password),
        };
        let identity = self.draft;
        let input = NewConnection {
            display_name: name,
            provider: ListenerType::Email,
            credential_id: SpectaUuid(identity.map_or_else(uuid::Uuid::new_v4, |draft| draft.credential_id)),
            transport,
            enabled: self.reading,
            retention,
        };
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let controller = Arc::clone(&self.controller);
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let identity = match identity {
                Some(identity) => Ok(identity),
                None => controller.lock().await.begin(credentials).await,
            };
            let result = match identity {
                Ok(identity) => controller.lock().await.save_new(identity, input).await,
                Err(error) => Err(error),
            };
            let _ = tx.send(result);
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    if this.generation != generation {
                        return;
                    }
                    match result {
                        Ok(_) => {
                            this.draft = None;
                            cx.emit(EmailFormEvent::Saved);
                        }
                        Err(MessagingCredentialsError::SavePartial(_)) => this.error = Some(labels::SAVE_PARTIAL),
                        Err(MessagingCredentialsError::SaveFailed(_)) => this.error = Some(labels::SAVE_FAILED),
                        Err(_) => this.error = Some(labels::OPERATION_FAILED),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn result_view(&self, reading: bool, cx: &App) -> impl IntoElement {
        let (state, detail, title) = if reading {
            (self.reading_result, &self.reading_detail, labels::READING)
        } else {
            (self.sending_result, &self.sending_detail, labels::SENDING)
        };
        let status = match state {
            ResultState::Idle => {
                if reading {
                    labels::READING_UNRESOLVED
                } else {
                    labels::SENDING_UNRESOLVED
                }
            }
            ResultState::Checking => labels::CHECKING,
            ResultState::Passed => labels::PASSED,
            ResultState::Failed => labels::FAILED,
        };
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(title)
            .child(hint(status, cx));
        if let Some(detail) = detail {
            row = row.child(hint(detail.clone(), cx));
        }
        row
    }
}

impl Render for EmailSetup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cancel = Button::new("email-cancel")
            .outline()
            .label(labels::CANCEL)
            .on_click(cx.listener(|this, _, _, cx| this.cancel_form(cx)));
        let mut view = form_panel(cx).id("settings-email-add").child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(ticket_heading(labels::TITLE))
                        .child(hint(
                            labels::step_progress(labels::STEP_PROVIDER, labels::STEP_IDENTITY, labels::STEP_DETAILS),
                            cx,
                        )),
                )
                .child(cancel),
        );
        view = match self.step {
            Step::Provider => view.child(self.provider_step(cx)),
            Step::Identity => view.child(self.identity_step(cx)),
            Step::Details => view.child(self.details_step(cx)),
        };
        if let Some(error) = self.error {
            view = view.child(div().text_color(cx.theme().danger).child(error));
        }
        view
    }
}

impl EmailSetup {
    fn provider_step(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(labels::PROVIDER_PROMPT)
            .child(
                div()
                    .w_full()
                    .max_w(px(320.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        Button::new("email-provider-google")
                            .outline()
                            .w_full()
                            .label(Provider::Google.label())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.select_provider(Provider::Google, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("email-provider-microsoft")
                            .outline()
                            .w_full()
                            .label(Provider::Microsoft.label())
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.select_provider(Provider::Microsoft, window, cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("email-provider-other")
                            .outline()
                            .w_full()
                            .label(Provider::Other.label())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.select_provider(Provider::Other, window, cx)),
                            ),
                    ),
            )
    }

    fn identity_step(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.provider.label())
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(24.0))
                    .child(Self::identity_field(labels::NAME, &self.name, cx))
                    .child(Self::identity_field(labels::ADDRESS, &self.address, cx)),
            )
            .child(hint(labels::USE_FOR, cx).mt(px(4.0)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Switch::new("email-reading-capability")
                            .checked(self.reading)
                            .label(labels::READING)
                            .accessibility_label(labels::READING)
                            .on_change(cx.listener(|this, value: &bool, _, cx| this.capability(true, *value, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Switch::new("email-sending-capability")
                            .checked(self.sending)
                            .label(labels::SENDING)
                            .accessibility_label(labels::SENDING)
                            .on_change(cx.listener(|this, value: &bool, _, cx| this.capability(false, *value, cx))),
                    ),
            )
            .child(
                form_actions()
                    .child(
                        Button::new("email-back-provider")
                            .outline()
                            .label(labels::BACK)
                            .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                    )
                    .child(
                        Button::new("email-next-details")
                            .primary()
                            .label(labels::REVIEW)
                            .on_click(cx.listener(|this, _, _, cx| this.details(cx))),
                    ),
            )
    }

    fn identity_field(label: &'static str, input: &Entity<InputState>, cx: &App) -> impl IntoElement {
        div().flex_1().min_w(px(240.0)).child(labeled(
            label,
            Input::new(input)
                .aria_label(label)
                .min_h(px(32.0))
                .rounded(px(2.0)),
            cx,
        ))
    }

    fn details_step(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut view = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.provider.label())
            .child(labeled(
                labels::PASSWORD,
                Input::new(&self.password)
                    .content_type(InputContentType::Password)
                    .mask_toggle()
                    .aria_label(labels::PASSWORD)
                    .min_h(px(32.0))
                    .rounded(px(2.0)),
                cx,
            ));
        if self.reading {
            view = view
                .child(Self::server_fields(
                    (labels::IMAP_SERVER, &self.imap_server),
                    (labels::IMAP_PORT, &self.imap_port),
                    cx,
                ))
                .child(self.result_view(true, cx))
                .child(action(
                    Button::new("email-test-reading")
                        .outline()
                        .label(if self.reading_result == ResultState::Failed {
                            labels::RETRY
                        } else {
                            labels::CHECK_READING
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.probe(true, cx))),
                ));
        }
        if self.sending {
            view = view
                .child(Self::server_fields(
                    (labels::SMTP_SERVER, &self.smtp_server),
                    (labels::SMTP_PORT, &self.smtp_port),
                    cx,
                ))
                .child(self.result_view(false, cx))
                .child(action(
                    Button::new("email-test-sending")
                        .outline()
                        .label(if self.sending_result == ResultState::Failed {
                            labels::RETRY
                        } else {
                            labels::CHECK_SENDING
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.probe(false, cx))),
                ));
        }
        view.child(hint(labels::PRE_SAVE, cx))
            .child(labeled(
                labels::RETENTION,
                Input::new(&self.retention)
                    .aria_label(labels::RETENTION)
                    .min_h(px(32.0))
                    .rounded(px(2.0))
                    .w(px(160.0)),
                cx,
            ))
            .child(hint(labels::RETENTION_HINT, cx))
            .child(
                form_actions()
                    .child(
                        Button::new("email-back-identity")
                            .outline()
                            .label(labels::BACK)
                            .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                    )
                    .child(
                        Button::new("email-save")
                            .primary()
                            .label(labels::SAVE)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
    }

    /// A server host beside its port, on one aligned row.
    fn server_fields(
        server: (&'static str, &Entity<InputState>),
        port: (&'static str, &Entity<InputState>),
        cx: &App,
    ) -> impl IntoElement {
        let field = |(label, input): (&'static str, &Entity<InputState>)| {
            labeled(
                label,
                Input::new(input)
                    .aria_label(label)
                    .min_h(px(32.0))
                    .rounded(px(2.0)),
                cx,
            )
        };
        div()
            .w_full()
            .flex()
            .flex_row()
            .gap(px(24.0))
            .child(div().flex_1().child(field(server)))
            .child(div().w(px(160.0)).child(field(port)))
    }
}

fn parse_optional_port(value: &str) -> Result<Option<u16>, ()> {
    let value = value.trim();
    if value.is_empty() {
        Ok(None)
    } else {
        value.parse::<u16>().map(Some).map_err(|_| ())
    }
}

fn build_email_transport(
    reading: bool,
    sending: bool,
    imap_server: &str,
    imap_port: &str,
    smtp_server: &str,
    smtp_port: &str,
) -> Result<ConnectionTransport, ()> {
    let imap_server = reading
        .then(|| imap_server.trim().to_owned())
        .filter(|value| !value.is_empty());
    let smtp_server = sending
        .then(|| smtp_server.trim().to_owned())
        .filter(|value| !value.is_empty());
    let imap_port = if reading { parse_optional_port(imap_port)? } else { None };
    let smtp_port = if sending { parse_optional_port(smtp_port)? } else { None };
    if (reading && imap_server.is_none()) || (sending && smtp_server.is_none()) || (!reading && !sending) {
        return Err(());
    }
    Ok(ConnectionTransport::Email(EmailConfig {
        imap_server,
        imap_port,
        smtp_server,
        smtp_port,
        username: None,
        password: None,
    }))
}

/// Factory contract for the integration owner: pass existing runtime services and mount the returned entity inline.
pub(super) fn view(
    cx: &mut App,
    window: &mut Window,
    runtime: Handle,
    owner: Arc<CredentialOwner>,
    service: Arc<dyn MessagingRuntimeService>,
    context: BusRpcContext,
) -> Entity<EmailSetup> {
    cx.new(|cx| EmailSetup::new(window, cx, runtime, owner, service, context))
}

#[cfg(test)]
mod tests {
    use super::{Capability, build_email_transport, proposed_transport};
    use tyto::ConnectionTransport;

    #[test]
    fn reading_only_ignores_invalid_sending_fields() {
        let transport = build_email_transport(true, false, "imap.example", "993", "", "invalid")
            .expect("reading transport should not validate hidden sending fields");
        let ConnectionTransport::Email(config) = proposed_transport(transport, Capability::EmailReading).unwrap()
        else {
            panic!("expected email transport");
        };
        assert_eq!(config.imap_server.as_deref(), Some("imap.example"));
        assert_eq!(config.imap_port, Some(993));
        assert_eq!(config.smtp_server, None);
    }

    #[test]
    fn sending_only_ignores_unfinished_reading_fields() {
        let transport = build_email_transport(false, true, "", "invalid", "smtp.example", "587")
            .expect("sending transport should not validate hidden reading fields");
        let ConnectionTransport::Email(config) = proposed_transport(transport, Capability::EmailSending).unwrap()
        else {
            panic!("expected email transport");
        };
        assert_eq!(config.smtp_server.as_deref(), Some("smtp.example"));
        assert_eq!(config.smtp_port, Some(587));
        assert_eq!(config.imap_server, None);
    }

    #[test]
    fn both_capabilities_validate_and_preserve_both_transports() {
        let transport = build_email_transport(true, true, "imap.example", "993", "smtp.example", "587").unwrap();
        let ConnectionTransport::Email(config) = transport else {
            panic!("expected email transport");
        };
        assert_eq!(config.imap_server.as_deref(), Some("imap.example"));
        assert_eq!(config.smtp_server.as_deref(), Some("smtp.example"));
        assert!(build_email_transport(true, true, "imap.example", "993", "smtp.example", "invalid").is_err());
    }
}
