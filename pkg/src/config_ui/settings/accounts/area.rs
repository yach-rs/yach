use std::sync::Arc;

use aves::bus::BusRpcContext;
use gpui::prelude::*;
use gpui::{AnyView, App, Context, Entity, IntoElement, Render, ScrollAnchor, Subscription, Window, div, px};
use gpui_kit::component::{ActiveTheme, button::ButtonVariants as _};
use tokio::{runtime::Handle, sync::oneshot};
use tyto::{
    ConnectionRecord, ConnectionTransport, ConnectionsOutput, ListConnectionsInput, ListenerType,
    MessagingRuntimeService, dispatch_list_connections,
};

use super::publishing::{PublishingCredentials, view as publishing_view};
use crate::{
    application_runtime::{CredentialOwner, CredentialSupplyFailureKind, CredentialSupplyState},
    application_ui::{components::Button, labels::accounts as labels, theme::ticket_heading},
    enclave::EnclaveCredentialService,
    publishing::PublishingSudoService,
    utils::error::YachError,
};

use super::super::types::{Area, action, hint};

pub(in crate::config_ui::settings) const AREA: Area = Area::Accounts;

pub(in crate::config_ui::settings) struct AccountsServices {
    pub(in crate::config_ui::settings) owner: Arc<CredentialOwner>,
    pub(in crate::config_ui::settings) service: Arc<dyn MessagingRuntimeService>,
    pub(in crate::config_ui::settings) enclave_credentials: Arc<dyn EnclaveCredentialService>,
    pub(in crate::config_ui::settings) publishing: Arc<dyn PublishingSudoService>,
}

enum LoadState {
    Loading,
    Failed(Arc<YachError>),
    Ready,
}

/// Retained connection overview. Connection data always comes from Tyto's authoritative list.
pub(in crate::config_ui::settings) struct AccountsArea {
    load: LoadState,
    connections: Vec<ConnectionRecord>,
    email_open: bool,
    chat_open: bool,
    runtime: Handle,
    context: BusRpcContext,
    owner: Arc<CredentialOwner>,
    service: Arc<dyn MessagingRuntimeService>,
    enclave_credentials: Arc<dyn EnclaveCredentialService>,
    publishing: Arc<dyn PublishingSudoService>,
    publishing_form: Option<Entity<PublishingCredentials>>,
    supply: CredentialSupplyState,
    load_generation: u64,
    email_form: Option<Entity<super::email::EmailSetup>>,
    chat_form: Option<Entity<super::chat::ChatConnectionForm>>,
    details: Option<Entity<super::details::ConnectionDetails>>,
    expanded_connection: Option<uuid::Uuid>,
    _form_subscriptions: Vec<Subscription>,
    group_anchors: [ScrollAnchor; 3],
}

impl AccountsArea {
    fn new(
        runtime: &Handle,
        context: BusRpcContext,
        services: AccountsServices,
        supply: CredentialSupplyState,
        group_anchors: [ScrollAnchor; 3],
        cx: &mut Context<Self>,
    ) -> Self {
        let mut area = Self {
            load: LoadState::Loading,
            connections: Vec::new(),
            email_open: false,
            chat_open: false,
            runtime: runtime.clone(),
            context,
            owner: services.owner,
            service: services.service,
            enclave_credentials: services.enclave_credentials,
            publishing: services.publishing,
            publishing_form: None,
            supply,
            load_generation: 0,
            email_form: None,
            chat_form: None,
            details: None,
            expanded_connection: None,
            _form_subscriptions: Vec::new(),
            group_anchors,
        };
        area.reload(cx);
        area
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        self.load = LoadState::Loading;
        let context = self.context.clone();
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = tx.send(dispatch_list_connections(&context, ListConnectionsInput {}).await);
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    if this.load_generation != generation {
                        return;
                    }
                    match result {
                        Ok(ConnectionsOutput { connections }) => {
                            this.connections = connections;
                            this.load = LoadState::Ready;
                        }
                        Err(error) => this.load = LoadState::Failed(Arc::new(error.into())),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn toggle(&mut self, email: bool, cx: &mut Context<Self>) {
        if email {
            self.email_open = !self.email_open;
        } else {
            self.chat_open = !self.chat_open;
        }
        cx.notify();
    }

    /// Expands the requested connection group before its anchor is scrolled into view.
    pub(in crate::config_ui::settings) fn expand_target(
        &mut self,
        target: GroupTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            GroupTarget::Email => self.email_open = true,
            GroupTarget::Chat => self.chat_open = true,
            GroupTarget::PublishingCredentials => self.open_publishing(window, cx),
        }
        let anchor = self.group_anchors[target.index()].clone();
        window.on_next_frame(move |window, _cx| {
            window.on_next_frame(move |window, cx| anchor.scroll_to(window, cx));
        });
        cx.notify();
    }

    fn open_publishing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.publishing_form.is_none() {
            self.publishing_form = Some(publishing_view(
                cx,
                window,
                self.runtime.clone(),
                self.context.clone(),
                Arc::clone(&self.enclave_credentials),
                Arc::clone(&self.publishing),
            ));
        }
        cx.notify();
    }

    pub(super) fn credential_owner(&self) -> (&Arc<CredentialOwner>, &Arc<dyn MessagingRuntimeService>) {
        (&self.owner, &self.service)
    }

    fn contains_group(email: bool, provider: ListenerType) -> bool {
        if email {
            provider == ListenerType::Email
        } else {
            matches!(provider, ListenerType::Slack | ListenerType::Telegram)
        }
    }

    fn connection_row(&self, row: &ConnectionRecord, cx: &mut Context<Self>) -> impl IntoElement {
        let provider = match row.provider {
            ListenerType::Email => labels::PROVIDER_EMAIL,
            ListenerType::Slack => labels::PROVIDER_SLACK,
            ListenerType::Telegram => labels::PROVIDER_TELEGRAM,
        };
        let transport = match &row.transport {
            ConnectionTransport::Email(config) => config
                .imap_server
                .as_deref()
                .or(config.smtp_server.as_deref())
                .map(str::to_owned)
                .unwrap_or_else(|| labels::TRANSPORT_CONFIGURED.to_owned()),
            ConnectionTransport::Slack(_) => labels::TRANSPORT_SLACK.to_owned(),
            ConnectionTransport::Telegram(_) => labels::TRANSPORT_TELEGRAM.to_owned(),
        };
        let warning = match &self.supply {
            CredentialSupplyState::Partial { failures } => failures
                .iter()
                .find(|failure| failure.credential_id == row.credential_id.0)
                .map(|failure| match failure.kind {
                    CredentialSupplyFailureKind::Missing => labels::CREDENTIAL_MISSING,
                    CredentialSupplyFailureKind::Invalid => labels::CREDENTIAL_INVALID,
                    CredentialSupplyFailureKind::Rejected => labels::CREDENTIAL_REJECTED,
                }),
            CredentialSupplyState::Unavailable => Some(labels::CREDENTIALS_UNAVAILABLE),
            CredentialSupplyState::Supplied { .. } => None,
        };
        let mut status = div()
            .flex()
            .flex_col()
            .items_end()
            .child(div().text_sm().child(if row.enabled {
                labels::INBOUND_ENABLED
            } else {
                labels::INBOUND_DISABLED
            }))
            .child(
                div()
                    .text_sm()
                    .child(labels::retention(row.retention.seconds)),
            );
        if let Some(warning) = warning {
            status = status.child(div().text_sm().child(warning));
        }
        let connection = row.clone();
        div()
            .id(row.id.0.to_string())
            .flex()
            .justify_between()
            .items_center()
            .min_h(px(66.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(row.display_name.clone())
                    .child(div().text_sm().child(provider))
                    .child(div().text_sm().child(transport)),
            )
            .child(status)
            .on_click(cx.listener(move |this, _, window, cx| this.open_details(connection.clone(), window, cx)))
    }

    fn group_attention(&self, email: bool, count: usize) -> String {
        if matches!(&self.supply, CredentialSupplyState::Unavailable) {
            return labels::CREDENTIALS_UNAVAILABLE.to_owned();
        }
        if count == 0 {
            return labels::OPTIONAL_INTRO.to_owned();
        }
        let failures = match &self.supply {
            CredentialSupplyState::Partial { failures } => self
                .connections
                .iter()
                .filter(|row| Self::contains_group(email, row.provider))
                .filter(|row| {
                    failures
                        .iter()
                        .any(|failure| failure.credential_id == row.credential_id.0)
                })
                .count(),
            _ => 0,
        };
        if failures > 0 {
            labels::attention(failures)
        } else {
            labels::ATTENTION_NONE.to_owned()
        }
    }

    fn open_details(&mut self, row: ConnectionRecord, window: &mut Window, cx: &mut Context<Self>) {
        let (owner, service) = self.credential_owner();
        let details = super::details::view(
            cx,
            window,
            self.runtime.clone(),
            self.context.clone(),
            Arc::clone(owner),
            Arc::clone(service),
            row.clone(),
        );
        let subscription = cx.subscribe(
            &details,
            |this, _, event: &super::details::DetailsEvent, cx| match event {
                super::details::DetailsEvent::Updated(updated) => {
                    if let Some(row) = this.connections.iter_mut().find(|row| row.id == updated.id) {
                        *row = updated.clone();
                    }
                    cx.notify();
                }
                super::details::DetailsEvent::Removed => {
                    this.details = None;
                    this.expanded_connection = None;
                    this.reload(cx);
                }
                super::details::DetailsEvent::ReloadRequired => this.reload(cx),
            },
        );
        self.details = Some(details);
        self.expanded_connection = Some(row.id.0);
        self._form_subscriptions.push(subscription);
        cx.notify();
    }

    fn add_email(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (owner, service) = self.credential_owner();
        let form = super::email::view(
            cx,
            window,
            self.runtime.clone(),
            Arc::clone(owner),
            Arc::clone(service),
            self.context.clone(),
        );
        let subscription = cx.subscribe(&form, |this, _, event: &super::email::EmailFormEvent, cx| {
            this.email_form = None;
            if matches!(event, super::email::EmailFormEvent::Saved) {
                this.reload(cx);
            } else {
                cx.notify();
            }
        });
        self.email_form = Some(form);
        self._form_subscriptions.push(subscription);
        cx.notify();
    }

    fn add_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (owner, service) = self.credential_owner();
        let form = super::chat::view(
            cx,
            window,
            self.runtime.clone(),
            Arc::clone(owner),
            Arc::clone(service),
            self.context.clone(),
        );
        let subscription = cx.subscribe(&form, |this, _, event: &super::chat::ChatFormEvent, cx| {
            this.chat_form = None;
            if matches!(event, super::chat::ChatFormEvent::Saved) {
                this.reload(cx);
            } else {
                cx.notify();
            }
        });
        self.chat_form = Some(form);
        self._form_subscriptions.push(subscription);
        cx.notify();
    }

    fn group(&self, email: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, target, open) = if email {
            (labels::EMAIL, GroupTarget::Email, self.email_open)
        } else {
            (labels::CHAT, GroupTarget::Chat, self.chat_open)
        };
        let id = target.element_id();
        let connections: Vec<_> = self
            .connections
            .iter()
            .filter(|row| Self::contains_group(email, row.provider))
            .collect();
        let count = connections.len();
        let attention = self.group_attention(email, count);
        let rows: Vec<_> = connections
            .iter()
            .map(|row| self.connection_row(row, cx).into_any_element())
            .collect();
        let details = self.details.clone().filter(|_| {
            connections
                .iter()
                .any(|row| Some(row.id.0) == self.expanded_connection)
        });
        let form: Option<AnyView> = if email {
            self.email_form.clone().map(Into::into)
        } else {
            self.chat_form.clone().map(Into::into)
        };
        div()
            .id(id)
            .anchor_scroll(Some(self.group_anchors[target.index()].clone()))
            .w_full()
            .pb(px(8.0))
            .mb(px(8.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new(if email {
                    "accounts-email-toggle"
                } else {
                    "accounts-chat-toggle"
                })
                .ghost()
                .accessibility_label(labels::group_accessibility_label(title, count, &attention, open))
                .rounded(px(2.0))
                .min_h(px(66.0))
                .w_full()
                .child(
                    div()
                        .flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(16.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap(px(2.0))
                                .child(ticket_heading(title))
                                .child(hint(labels::connection_count(count), cx)),
                        )
                        .child(hint(attention, cx)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(email, cx))),
            )
            .when(open, |this| {
                this.child(
                    div()
                        .mt(px(12.0))
                        .mb(px(8.0))
                        .px(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .children(if rows.is_empty() {
                            vec![
                                hint(if email { labels::EMAIL_EMPTY } else { labels::CHAT_EMPTY }, cx)
                                    .into_any_element(),
                            ]
                        } else {
                            rows
                        })
                        .child(action(
                            Button::new(if email {
                                "accounts-add-email"
                            } else {
                                "accounts-add-chat"
                            })
                            .label(if email {
                                labels::ADD_EMAIL_CONNECTION
                            } else {
                                labels::ADD_CHAT_CONNECTION
                            })
                            .outline()
                            .min_h(px(32.0))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if email {
                                    this.add_email(window, cx)
                                } else {
                                    this.add_chat(window, cx)
                                }
                            })),
                        ))
                        .children(form)
                        .when_some(details, |view, details| view.child(details)),
                )
            })
    }
}

impl Render for AccountsArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connections = match &self.load {
            LoadState::Loading => div().child(labels::LOADING).into_any_element(),
            LoadState::Failed(error) => div()
                .flex()
                .flex_col()
                .child(labels::LOAD_FAILED)
                .child(error.to_string())
                .child(
                    Button::new("accounts-retry")
                        .label(labels::RETRY)
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
                .into_any_element(),
            LoadState::Ready => div()
                .child(self.group(true, cx))
                .child(self.group(false, cx))
                .into_any_element(),
        };
        div()
            .id("settings-area-accounts-content")
            .w_full()
            .text_color(cx.theme().foreground)
            .child(connections)
            .child(
                div()
                    .id(GroupTarget::PublishingCredentials.element_id())
                    .anchor_scroll(Some(
                        self.group_anchors[GroupTarget::PublishingCredentials.index()].clone(),
                    ))
                    .child(
                        Button::new("accounts-publishing-open")
                            .ghost()
                            .rounded(px(2.0))
                            .min_h(px(66.0))
                            .w_full()
                            .child(
                                div()
                                    .flex()
                                    .w_full()
                                    .items_center()
                                    .child(ticket_heading(labels::PUBLISHING_CREDENTIALS)),
                            )
                            .on_click(cx.listener(|this, _, window, cx| this.open_publishing(window, cx))),
                    )
                    .children(
                        self.publishing_form
                            .clone()
                            .map(|form| div().px(px(8.0)).pb(px(8.0)).child(form)),
                    ),
            )
            .into_any_element()
    }
}

/// Stable group target used by page-local jump links.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::config_ui::settings) enum GroupTarget {
    Email,
    Chat,
    PublishingCredentials,
}

impl GroupTarget {
    /// Stable non-translatable target identity for the sheet's child anchor.
    pub(super) const fn element_id(self) -> &'static str {
        match self {
            Self::Email => "accounts-email",
            Self::Chat => "accounts-chat",
            Self::PublishingCredentials => "accounts-publishing-credentials",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Email => 0,
            Self::Chat => 1,
            Self::PublishingCredentials => 2,
        }
    }
}

/// Constructs the retained Accounts area using the existing Tokio runtime and bus context.
pub(in crate::config_ui::settings) fn view(
    cx: &mut App,
    runtime: &Handle,
    context: BusRpcContext,
    services: AccountsServices,
    supply: CredentialSupplyState,
    group_anchors: [ScrollAnchor; 3],
) -> Entity<AccountsArea> {
    cx.new(|cx| AccountsArea::new(runtime, context, services, supply, group_anchors, cx))
}
