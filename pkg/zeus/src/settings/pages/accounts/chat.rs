use std::sync::Arc;

use aves::bus::BusRpcContext;
use gpui::SharedString;
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, IntoElement, Render, Subscription, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _,
    button::ButtonVariants as _,
    input::{Input, InputContentType, InputEvent, InputState},
    select::{Select, SelectEvent, SelectItem, SelectState},
};
use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot},
};
use tyto::{
    ConnectionTransport, ListenerType, MessagingCredentials as TytoCredentials, MessagingRuntimeService, NewConnection,
    SlackConfig, TelegramConfig,
};
use zeroize::Zeroizing;

use hades::utils::credentials::{CredentialOwner, MessagingCredentialsError};

use {
    crate::application::theme::ticket_heading, crate::components::Button, crate::labels::accounts_chat as labels,
    crate::settings::pages::types::form_actions, crate::settings::pages::types::form_panel,
    crate::settings::pages::types::hint, crate::settings::pages::types::labeled,
};

const FIELD_WIDTH: f32 = 420.0;

type ProviderSelectState = SelectState<Vec<ProviderChoice>>;
type UnitSelectState = SelectState<Vec<UnitChoice>>;

use super::{
    draft::{DraftController, DraftIdentity},
    probe::{Capability, ProbeState, check_probe, proposed_transport},
    retention::{RetentionInput, RetentionUnit},
};

#[derive(Clone, Copy, PartialEq)]
enum Provider {
    Slack,
    Telegram,
}

#[derive(Clone)]
struct ProviderChoice(Provider);

impl SelectItem for ProviderChoice {
    type Value = Provider;

    fn title(&self) -> SharedString {
        match self.0 {
            Provider::Slack => labels::SLACK.into(),
            Provider::Telegram => labels::TELEGRAM.into(),
        }
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone)]
struct UnitChoice(RetentionUnit);

impl SelectItem for UnitChoice {
    type Value = RetentionUnit;

    fn title(&self) -> SharedString {
        match self.0 {
            RetentionUnit::Seconds => labels::UNIT_SECONDS.into(),
            RetentionUnit::Minutes => labels::UNIT_MINUTES.into(),
            RetentionUnit::Hours => labels::UNIT_HOURS.into(),
            RetentionUnit::Days => labels::UNIT_DAYS.into(),
        }
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

impl Provider {
    fn listener(self) -> ListenerType {
        match self {
            Self::Slack => ListenerType::Slack,
            Self::Telegram => ListenerType::Telegram,
        }
    }
    fn transport(self) -> ConnectionTransport {
        match self {
            Self::Slack => ConnectionTransport::Slack(SlackConfig::default()),
            Self::Telegram => ConnectionTransport::Telegram(TelegramConfig::default()),
        }
    }
    fn credentials(self, app_token: String, bot_token: String) -> TytoCredentials {
        match self {
            Self::Slack => TytoCredentials::Slack {
                app_token: Zeroizing::new(app_token),
                bot_token: Zeroizing::new(bot_token),
            },
            Self::Telegram => TytoCredentials::Telegram {
                token: Zeroizing::new(bot_token),
            },
        }
    }
}

enum Feedback {
    Idle,
    Checking,
    Passed,
    Failed,
}
enum ProbeUpdate {
    Started(DraftIdentity),
    Complete(DraftIdentity, ProbeState),
}

/// Adaptive new-chat-connection form. Secrets live only in masked input state and Tyto's transient draft.
pub(super) struct ChatConnectionForm {
    provider: Provider,
    clear_tokens: bool,
    name: Entity<InputState>,
    app_token: Entity<InputState>,
    bot_token: Entity<InputState>,
    retention: Entity<InputState>,
    provider_select: Entity<ProviderSelectState>,
    unit_select: Entity<UnitSelectState>,
    unit: RetentionUnit,
    feedback: Feedback,
    error: Option<&'static str>,
    draft: Option<DraftIdentity>,
    generation: u64,
    controller: Arc<tokio::sync::Mutex<DraftController>>,
    owner: Arc<CredentialOwner>,
    context: BusRpcContext,
    runtime: Handle,
    _subscriptions: Vec<Subscription>,
}

pub(super) enum ChatFormEvent {
    Saved,
    Cancelled,
}
impl EventEmitter<ChatFormEvent> for ChatConnectionForm {}

impl ChatConnectionForm {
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
        let name = make("", false, cx);
        let app_token = make("", true, cx);
        let bot_token = make("", true, cx);
        let retention = make("1", false, cx);
        let provider_select = cx.new(|cx| {
            ProviderSelectState::new(
                vec![ProviderChoice(Provider::Slack), ProviderChoice(Provider::Telegram)],
                None,
                window,
                cx,
            )
        });
        provider_select.update(cx, |state, cx| state.set_selected_value(&Provider::Slack, window, cx));
        let unit_select = cx.new(|cx| {
            UnitSelectState::new(
                vec![
                    UnitChoice(RetentionUnit::Seconds),
                    UnitChoice(RetentionUnit::Minutes),
                    UnitChoice(RetentionUnit::Hours),
                    UnitChoice(RetentionUnit::Days),
                ],
                None,
                window,
                cx,
            )
        });
        unit_select.update(cx, |state, cx| {
            state.set_selected_value(&RetentionUnit::Days, window, cx)
        });
        let controller = Arc::new(tokio::sync::Mutex::new(DraftController::new(
            runtime.clone(),
            Arc::clone(&owner),
            Arc::clone(&service),
            context.clone(),
        )));
        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe(&provider_select, |this, _, event: &SelectEvent<_>, cx| {
            if let SelectEvent::Confirm(Some(value)) = event {
                let provider = *value;
                this.invalidate(cx);
                this.provider = provider;
                this.clear_tokens = true;
                cx.notify();
            }
        }));
        subscriptions.push(cx.subscribe(&unit_select, |this, _, event: &SelectEvent<_>, cx| {
            if let SelectEvent::Confirm(Some(value)) = event {
                this.unit = *value;
                cx.notify();
            }
        }));
        for input in [&app_token, &bot_token] {
            subscriptions.push(cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.invalidate(cx);
                }
            }));
        }
        Self {
            provider: Provider::Slack,
            clear_tokens: false,
            name,
            app_token,
            bot_token,
            retention,
            provider_select,
            unit_select,
            unit: RetentionUnit::Days,
            feedback: Feedback::Idle,
            error: None,
            draft: None,
            generation: 0,
            controller,
            owner,
            context,
            runtime,
            _subscriptions: subscriptions,
        }
    }

    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(identity) = self.draft.take() {
            self.cancel_draft(identity);
        }
        self.feedback = Feedback::Idle;
        cx.notify();
    }

    fn cancel_draft(&self, identity: DraftIdentity) {
        let controller = Arc::clone(&self.controller);
        self.runtime.spawn(async move {
            controller.lock().await.cancel_and_wait(identity).await;
        });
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
            let _ = weak.update(app, |_, cx| cx.emit(ChatFormEvent::Cancelled));
        })
        .detach();
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        self.feedback = Feedback::Checking;
        self.error = None;
        let provider = self.provider;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let app = self.app_token.read(cx).value().to_string();
        let bot = self.bot_token.read(cx).value().to_string();
        let credentials = provider.credentials(app, bot);
        let proposed = proposed_transport(provider.transport(), Capability::Chat)
            .expect(labels::EXPECT_CHAT_TRANSPORT_MATCHES_CHAT_CAPABILITY);
        let owner = Arc::clone(&self.owner);
        let context = self.context.clone();
        let controller_arc = Arc::clone(&self.controller);
        let (tx, mut rx) = mpsc::unbounded_channel();
        self.runtime.spawn(async move {
            let mut controller = controller_arc.lock().await;
            let identity = controller.begin(credentials).await.ok();
            let snapshot = identity.and_then(|identity| {
                controller.next_probe(identity).map(|probe| {
                    (
                        identity,
                        probe,
                        controller
                            .current_token(identity)
                            .expect(labels::EXPECT_CURRENT_PROBE_DRAFT_HAS_AN_OWNER_TOKEN),
                    )
                })
            });
            if let Some((identity, _, _)) = snapshot {
                let _ = tx.send(ProbeUpdate::Started(identity));
            }
            drop(controller);
            let result = if let Some((identity, probe, token)) = snapshot {
                let probe_result = owner.test_draft(&context, token, proposed).await;
                let current = controller_arc.lock().await.probe_is_current(probe);
                let state = if current {
                    check_probe(probe_result)
                } else {
                    ProbeState::Superseded
                };
                (identity, state)
            } else {
                let _ = tx.send(ProbeUpdate::Complete(
                    DraftIdentity {
                        credential_id: uuid::Uuid::nil(),
                        revision: 0,
                    },
                    ProbeState::OperationFailure(MessagingCredentialsError::OperationUnavailable),
                ));
                return;
            };
            let _ = tx.send(ProbeUpdate::Complete(result.0, result.1));
        });
        cx.spawn(async move |weak, app| {
            while let Some(update) = rx.recv().await {
                let _ = weak.update(app, |this, cx| {
                    if this.generation != generation {
                        return;
                    }
                    match update {
                        ProbeUpdate::Started(identity) => this.draft = Some(identity),
                        ProbeUpdate::Complete(identity, state) => {
                            if identity.credential_id != uuid::Uuid::nil() {
                                this.draft = Some(identity);
                            }
                            this.feedback = match state {
                                ProbeState::Passed => Feedback::Passed,
                                ProbeState::TypedFailure(tyto::MessagingError::ChannelConnectionFailed { .. }) => {
                                    this.error = Some(labels::CONNECTION_FAILED);
                                    Feedback::Failed
                                }
                                ProbeState::TypedFailure(_) => {
                                    this.error = Some(labels::FAILED);
                                    Feedback::Failed
                                }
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
                                ProbeState::OperationFailure(_) => {
                                    this.error = Some(labels::FAILED);
                                    Feedback::Failed
                                }
                                _ => Feedback::Idle,
                            };
                        }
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
        let Ok(amount) = self.retention.read(cx).value().parse::<u64>() else {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        };
        let Ok(retention) = (RetentionInput {
            amount,
            unit: self.unit,
        })
        .validate() else {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        };
        let Some(identity) = self.draft else {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        };
        if name.is_empty() {
            self.error = Some(labels::INVALID);
            cx.notify();
            return;
        }
        let input = NewConnection {
            display_name: name,
            provider: self.provider.listener(),
            credential_id: aves::utils::uuid::SpectaUuid(identity.credential_id),
            transport: self.provider.transport(),
            enabled: true,
            retention,
        };
        let controller = Arc::clone(&self.controller);
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let mut controller = controller.lock().await;
            let result = controller.save_new(identity, input).await;
            let _ = tx.send(result);
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = rx.await {
                let _ = weak.update(app, |this, cx| match result {
                    Ok(_) => {
                        this.draft = None;
                        cx.emit(ChatFormEvent::Saved);
                    }
                    Err(MessagingCredentialsError::SavePartial(_)) => this.error = Some(labels::SAVE_PARTIAL),
                    Err(_) => this.error = Some(labels::SAVE_FAILED),
                });
            }
        })
        .detach();
    }
}

impl Render for ChatConnectionForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.clear_tokens {
            self.app_token
                .update(cx, |state, cx| state.set_value("", _window, cx));
            self.bot_token
                .update(cx, |state, cx| state.set_value("", _window, cx));
            let provider = self.provider;
            self.provider_select
                .update(cx, |state, cx| state.set_selected_value(&provider, _window, cx));
            self.clear_tokens = false;
        }
        let app = Input::new(&self.app_token)
            .content_type(InputContentType::Password)
            .mask_toggle()
            .aria_label(labels::APP_TOKEN)
            .min_h(px(32.0))
            .rounded(px(2.0));
        let bot_label = if matches!(self.provider, Provider::Slack) {
            labels::BOT_TOKEN
        } else {
            labels::TELEGRAM_TOKEN
        };
        let mut view = form_panel(cx)
            .id("settings-chat-add")
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ticket_heading(labels::TITLE))
                    .child(
                        Button::new("chat-cancel")
                            .outline()
                            .label(labels::CANCEL)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_form(cx))),
                    ),
            )
            .child(labeled(
                labels::PROVIDER,
                div().w(px(FIELD_WIDTH)).child(
                    Select::new(&self.provider_select)
                        .id("chat-provider")
                        .accessibility_label(labels::PROVIDER)
                        .min_h(px(32.0))
                        .rounded(px(2.0))
                        .bg(cx.theme().muted)
                        .border_1()
                        .border_color(cx.theme().border)
                        .w_full(),
                ),
                cx,
            ))
            .child(hint(
                if matches!(self.provider, Provider::Slack) {
                    labels::SLACK_GUIDANCE
                } else {
                    labels::TELEGRAM_GUIDANCE
                },
                cx,
            ))
            .child(labeled(
                labels::NAME,
                Input::new(&self.name)
                    .aria_label(labels::NAME)
                    .min_h(px(32.0))
                    .rounded(px(2.0))
                    .w(px(FIELD_WIDTH)),
                cx,
            ));
        if matches!(self.provider, Provider::Slack) {
            view = view.child(labeled(labels::APP_TOKEN, app.w(px(FIELD_WIDTH)), cx));
        }
        view = view
            .child(labeled(
                bot_label,
                Input::new(&self.bot_token)
                    .content_type(InputContentType::Password)
                    .mask_toggle()
                    .aria_label(bot_label)
                    .min_h(px(32.0))
                    .rounded(px(2.0))
                    .w(px(FIELD_WIDTH)),
                cx,
            ))
            .child(labeled(
                labels::RETENTION,
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Input::new(&self.retention)
                            .aria_label(labels::RETENTION_AMOUNT)
                            .min_h(px(32.0))
                            .rounded(px(2.0))
                            .w(px(FIELD_WIDTH - 168.0)),
                    )
                    .child(
                        div().w(px(160.0)).child(
                            Select::new(&self.unit_select)
                                .id("chat-retention-unit")
                                .accessibility_label(labels::RETENTION_UNIT)
                                .min_h(px(32.0))
                                .rounded(px(2.0))
                                .bg(cx.theme().muted)
                                .border_1()
                                .border_color(cx.theme().border)
                                .w_full(),
                        ),
                    ),
                cx,
            ));
        match self.feedback {
            Feedback::Checking => view = view.child(hint(labels::CHECKING, cx)),
            Feedback::Passed => view = view.child(hint(labels::PASSED, cx)),
            Feedback::Failed => {
                view = view.child(div().text_color(cx.theme().danger).child(labels::FAILED));
            }
            Feedback::Idle => {}
        }
        if let Some(error) = self.error {
            view = view.child(div().text_color(cx.theme().danger).child(error));
        }
        view.child(
            form_actions()
                .child(
                    Button::new("chat-test")
                        .outline()
                        .label(match self.feedback {
                            Feedback::Checking => labels::CHECKING,
                            _ => labels::TEST,
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.test(cx))),
                )
                .child(
                    Button::new("chat-save")
                        .primary()
                        .label(labels::SAVE)
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                ),
        )
    }
}

/// Creates the inline form for the Accounts group's chat-add action.
pub(super) fn view(
    cx: &mut App,
    window: &mut Window,
    runtime: Handle,
    owner: Arc<CredentialOwner>,
    service: Arc<dyn MessagingRuntimeService>,
    context: BusRpcContext,
) -> Entity<ChatConnectionForm> {
    cx.new(|cx| ChatConnectionForm::new(window, cx, runtime, owner, service, context))
}
