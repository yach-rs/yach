use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Context, Div, Entity, IntoElement, Render, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, WindowExt as _,
    button::ButtonVariants as _,
    input::{Input, InputContentType, InputState},
    switch::Switch,
};
use hades::utils::credentials::{CredentialOwner, MessagingCredentialsError};
use tokio::{runtime::Handle, task::JoinHandle};
use tyto::{
    EditHookSource, HookDiscovery, HookEndpoint, HookEventFilter, HookEventKind, HookProvider, HookSource,
    HookSourceSummary, HooksClearEndpointInput, HooksDisableSourceInput, HooksDiscoverSourcesInput,
    HooksEnableSourceInput, HooksListSourcesInput, HooksManagementService, HooksReadEndpointInput, HooksSecretService,
    HooksSetEndpointInput, NewHookSource, hooks_delivery_path,
};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::settings::pages::types::{action, form_actions, form_panel, hint, labeled};
use crate::{application::theme::ticket_heading, components::Button, labels::accounts as labels};

enum Load {
    Loading,
    Failed,
    Ready {
        sources: Vec<HookSource>,
        available: Option<Vec<HookSourceSummary>>,
        endpoint: Option<HookEndpoint>,
    },
}

struct SourceForm {
    id: Uuid,
    previous: Option<HookSource>,
    name: Entity<InputState>,
    repository: Entity<InputState>,
    secret: Entity<InputState>,
    enabled: bool,
}

enum Outcome {
    Saved,
    EndpointSaved,
    Warning(String),
    Uncertain(String),
    Failed(String),
}

/// Authoritative webhook inventory, source editor and listener settings.
pub(super) struct WebhookGroup {
    service: Arc<dyn HooksManagementService>,
    secrets: Arc<dyn HooksSecretService>,
    owner: Arc<CredentialOwner>,
    runtime: Handle,
    generation: u64,
    load: Load,
    open: bool,
    busy: bool,
    form: Option<SourceForm>,
    endpoint_input: Option<Entity<InputState>>,
    message: Option<(String, bool)>,
}

impl WebhookGroup {
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.load = Load::Loading;
        let service = Arc::clone(&self.service);
        let task = self.runtime.spawn(async move {
            let sources = service
                .list_sources(HooksListSourcesInput {})
                .await
                .map_err(|_| ())?;
            let endpoint = service
                .read_endpoint(HooksReadEndpointInput {})
                .await
                .map_err(|_| ())?;
            let available = match service.discover_sources(HooksDiscoverSourcesInput {}).await {
                Ok(output) => match output.discovery {
                    HookDiscovery::Available { sources } => Some(sources),
                    HookDiscovery::Unavailable => None,
                },
                Err(_) => None,
            };
            Ok::<_, ()>((sources.sources, endpoint.endpoint, available))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.load = match result {
                    Ok(Ok((sources, endpoint, available))) => Load::Ready {
                        sources,
                        endpoint,
                        available,
                    },
                    _ => Load::Failed,
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn start_form(&mut self, previous: Option<HookSource>, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut make = |value: &str, masked: bool, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(masked)
                    .default_value(value)
            })
        };
        let name = make(previous.as_ref().map_or("", |row| &row.display_name), false, cx);
        let repository = make(previous.as_ref().map_or("", |row| &row.repository), false, cx);
        let secret = make("", true, cx);
        self.form = Some(SourceForm {
            id: Uuid::new_v4(),
            previous,
            name,
            repository,
            secret,
            enabled: true,
        });
        self.message = None;
        cx.notify();
    }

    fn finish_operation(&mut self, task: JoinHandle<Outcome>, close_form: bool, cx: &mut Context<Self>) {
        self.busy = true;
        self.message = None;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        cx.spawn(async move |weak, cx| {
            let outcome = task
                .await
                .unwrap_or_else(|_| Outcome::Failed(labels::WEBHOOK_OPERATION_FAILED.to_owned()));
            let _ = weak.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.busy = false;
                match outcome {
                    Outcome::Saved => {
                        if close_form {
                            this.form = None;
                        }
                    }
                    Outcome::EndpointSaved => {
                        this.endpoint_input = None;
                    }
                    Outcome::Warning(message) => {
                        if close_form {
                            this.form = None;
                        }
                        this.message = Some((message, false));
                    }
                    Outcome::Uncertain(message) => {
                        if close_form {
                            this.form = None;
                        }
                        this.message = Some((message, true));
                    }
                    Outcome::Failed(message) => {
                        this.message = Some((message, true));
                    }
                }
                this.reload(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn save_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(form) = &self.form else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_owned();
        let repository = form.repository.read(cx).value().trim().to_owned();
        let secret = Zeroizing::new(form.secret.read(cx).value().to_string());
        if name.is_empty() || repository.is_empty() || (form.previous.is_none() && secret.is_empty()) {
            self.message = Some((labels::WEBHOOK_INVALID.to_owned(), true));
            cx.notify();
            return;
        }
        let id = form.id;
        let previous = form.previous.clone();
        let enabled = form.enabled;
        form.secret
            .update(cx, |input, cx| input.set_value("", window, cx));
        let owner = Arc::clone(&self.owner);
        let service = Arc::clone(&self.service);
        let secrets = Arc::clone(&self.secrets);
        let task = self.runtime.spawn(async move {
            let draft = if secret.is_empty() {
                None
            } else {
                match owner.begin_hook_draft(id, secret).await {
                    Ok(token) => Some(token),
                    Err(error) => return Outcome::Failed(error.to_string()),
                }
            };
            let filter = HookEventFilter {
                kinds: vec![HookEventKind::PullRequestOpened],
            };
            let result = match previous {
                Some(previous) => {
                    owner
                        .save_hook_edit(
                            service.as_ref(),
                            secrets.as_ref(),
                            &previous,
                            draft,
                            EditHookSource {
                                display_name: name,
                                provider: HookProvider::GitHub,
                                repository,
                                event_filter: filter,
                                secret_ref: String::new(),
                            },
                        )
                        .await
                }
                None => match draft {
                    Some(token) => {
                        owner
                            .save_hook_new(
                                service.as_ref(),
                                secrets.as_ref(),
                                token,
                                NewHookSource {
                                    display_name: name,
                                    provider: HookProvider::GitHub,
                                    repository,
                                    event_filter: filter,
                                    enabled,
                                    secret_ref: String::new(),
                                },
                            )
                            .await
                    }
                    None => return Outcome::Failed(labels::WEBHOOK_INVALID.to_owned()),
                },
            };
            match result {
                Ok(_) => Outcome::Saved,
                Err(error) => {
                    if let Some(token) = draft {
                        let _ = owner.cancel_hook_draft(token).await;
                    }
                    let message = error.to_string();
                    match error {
                        MessagingCredentialsError::HookSavedCleanup(_) => Outcome::Warning(message),
                        MessagingCredentialsError::HookPartial(_) => Outcome::Uncertain(message),
                        _ => Outcome::Failed(message),
                    }
                }
            }
        });
        self.finish_operation(task, true, cx);
    }

    fn set_enabled(&mut self, source: HookSource, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let service = Arc::clone(&self.service);
        let task = self.runtime.spawn(async move {
            let result = if source.enabled {
                service
                    .disable_source(HooksDisableSourceInput { id: source.id })
                    .await
            } else {
                service
                    .enable_source(HooksEnableSourceInput { id: source.id })
                    .await
            };
            if result.is_ok() {
                Outcome::Saved
            } else {
                Outcome::Failed(labels::WEBHOOK_OPERATION_FAILED.to_owned())
            }
        });
        self.finish_operation(task, false, cx);
    }

    fn confirm_delete(&mut self, source: HookSource, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let weak = weak.clone();
            let source = source.clone();
            alert
                .title(labels::WEBHOOK_DELETE_TITLE)
                .description(labels::WEBHOOK_DELETE_DESCRIPTION)
                .confirm()
                .ok_text(labels::WEBHOOK_DELETE)
                .cancel_text(labels::WEBHOOK_CANCEL)
                .on_ok(move |_, _, app| {
                    let _ = weak.update(app, |this, cx| this.delete_source(source.clone(), cx));
                    true
                })
        });
    }

    fn delete_source(&mut self, source: HookSource, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let close_form = self
            .form
            .as_ref()
            .and_then(|form| form.previous.as_ref())
            .is_some_and(|previous| previous.id == source.id);
        let owner = Arc::clone(&self.owner);
        let service = Arc::clone(&self.service);
        let secrets = Arc::clone(&self.secrets);
        let task = self.runtime.spawn(async move {
            match owner
                .delete_hook_source(service.as_ref(), secrets.as_ref(), &source)
                .await
            {
                Ok(()) => Outcome::Saved,
                Err(error @ MessagingCredentialsError::HookDeleteCleanup(_)) => Outcome::Warning(error.to_string()),
                Err(error) => Outcome::Failed(error.to_string()),
            }
        });
        self.finish_operation(task, close_form, cx);
    }

    fn edit_endpoint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let address = match &self.load {
            Load::Ready { endpoint, .. } => endpoint
                .as_ref()
                .map_or("", |endpoint| endpoint.address.as_str()),
            _ => "",
        };
        self.endpoint_input = Some(cx.new(|cx| InputState::new(window, cx).default_value(address)));
        self.message = None;
        cx.notify();
    }

    fn save_endpoint(&mut self, clear: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let address = self
            .endpoint_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if !clear && address.is_empty() {
            self.message = Some((labels::WEBHOOK_ENDPOINT_FAILED.to_owned(), true));
            cx.notify();
            return;
        }
        let service = Arc::clone(&self.service);
        let task = self.runtime.spawn(async move {
            let result = if clear {
                service.clear_endpoint(HooksClearEndpointInput {}).await
            } else {
                service
                    .set_endpoint(HooksSetEndpointInput {
                        endpoint: HookEndpoint { address },
                    })
                    .await
            };
            if result.is_ok() {
                Outcome::EndpointSaved
            } else {
                Outcome::Failed(labels::WEBHOOK_ENDPOINT_FAILED.to_owned())
            }
        });
        self.finish_operation(task, false, cx);
    }
}

impl Render for WebhookGroup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = match &self.load {
            Load::Ready { sources, .. } => sources.len(),
            _ => 0,
        };
        let group = div()
            .id("accounts-webhooks")
            .w_full()
            .pb(px(8.0))
            .mb(px(8.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("accounts-webhooks-toggle")
                    .ghost()
                    .rounded(px(2.0))
                    .min_h(px(66.0))
                    .w_full()
                    .disabled(self.busy)
                    .accessibility_label(labels::webhook_group_accessibility(count, self.open))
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
                                    .child(ticket_heading(labels::WEBHOOKS))
                                    .child(hint(labels::webhook_count(count), cx)),
                            ),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open = !this.open;
                        cx.notify();
                    })),
            );
        if !self.open {
            return group;
        }
        group.child(self.render_body(cx))
    }
}

impl WebhookGroup {
    fn render_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .mt(px(12.0))
            .mb(px(8.0))
            .px(px(8.0))
            .flex()
            .flex_col()
            .gap(px(12.0));
        match &self.load {
            Load::Loading => body = body.child(hint(labels::WEBHOOK_LOADING, cx)),
            Load::Failed => {
                body = body.child(hint(labels::WEBHOOK_LOAD_FAILED, cx)).child(
                    Button::new("webhook-retry")
                        .label(labels::RETRY)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
            }
            Load::Ready {
                sources,
                available,
                endpoint,
            } => {
                let status = if endpoint.is_none() {
                    labels::WEBHOOK_NOT_RUNNING
                } else if available.is_none() {
                    labels::WEBHOOK_CONFIGURED_UNAVAILABLE
                } else {
                    labels::WEBHOOK_LISTENER_CONFIGURED
                };
                body = body.child(hint(status, cx));
                if let Some(endpoint) = endpoint {
                    body = body.child(hint(endpoint.address.clone(), cx));
                }
                if let Some(input) = &self.endpoint_input {
                    body = body
                        .child(labeled(
                            labels::WEBHOOK_ENDPOINT,
                            Input::new(input)
                                .aria_label(labels::WEBHOOK_ENDPOINT)
                                .disabled(self.busy),
                            cx,
                        ))
                        .child(
                            Button::new("webhook-endpoint-save")
                                .label(labels::WEBHOOK_SAVE)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| this.save_endpoint(false, cx))),
                        )
                        .child(
                            Button::new("webhook-endpoint-cancel")
                                .label(labels::WEBHOOK_CANCEL)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.endpoint_input = None;
                                    cx.notify();
                                })),
                        );
                } else {
                    body = body.child(
                        Button::new("webhook-endpoint-edit")
                            .outline()
                            .label(labels::WEBHOOK_EDIT_ENDPOINT)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.edit_endpoint(window, cx))),
                    );
                }
                if endpoint.is_some() {
                    body = body.child(
                        Button::new("webhook-endpoint-clear")
                            .label(labels::WEBHOOK_CLEAR)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.save_endpoint(true, cx))),
                    );
                }
                if sources.is_empty() {
                    body = body.child(hint(labels::WEBHOOK_EMPTY, cx));
                }
                for (index, source) in sources.iter().enumerate() {
                    let status = available
                        .as_ref()
                        .and_then(|rows| rows.iter().find(|row| row.id == source.id))
                        .is_some_and(|row| row.available);
                    let edit = source.clone();
                    let toggle = source.clone();
                    let delete = source.clone();
                    body = body.child(
                        div()
                            .id(source.id.0.to_string())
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
                                    .child(source.display_name.clone())
                                    .child(div().text_sm().child(labels::WEBHOOK_GITHUB))
                                    .child(div().text_sm().child(source.repository.clone()))
                                    .child(hint(labels::WEBHOOK_CALLBACK, cx))
                                    .child(hint(hooks_delivery_path(source.id), cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .child(hint(
                                        if status {
                                            labels::WEBHOOK_AVAILABLE
                                        } else {
                                            labels::WEBHOOK_UNAVAILABLE
                                        },
                                        cx,
                                    ))
                                    .child(
                                        Button::new(("webhook-edit", index))
                                            .label(labels::WEBHOOK_EDIT)
                                            .disabled(self.busy)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.start_form(Some(edit.clone()), window, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new(("webhook-enable", index))
                                            .label(if source.enabled {
                                                labels::WEBHOOK_DISABLE
                                            } else {
                                                labels::WEBHOOK_ENABLE
                                            })
                                            .disabled(self.busy)
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| this.set_enabled(toggle.clone(), cx)),
                                            ),
                                    )
                                    .child(
                                        Button::new(("webhook-delete", index))
                                            .label(labels::WEBHOOK_DELETE)
                                            .disabled(self.busy)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.confirm_delete(delete.clone(), window, cx)
                                            })),
                                    ),
                            ),
                    );
                }
                body = body.child(action(
                    Button::new("webhook-add")
                        .label(labels::WEBHOOK_ADD)
                        .outline()
                        .min_h(px(32.0))
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.start_form(None, window, cx))),
                ));
            }
        }
        self.render_form_and_message(body, cx)
    }

    fn render_form_and_message(&self, mut body: Div, cx: &mut Context<Self>) -> Div {
        if let Some(form) = &self.form {
            let mut panel = form_panel(cx)
                .child(labeled(
                    labels::WEBHOOK_NAME,
                    Input::new(&form.name)
                        .aria_label(labels::WEBHOOK_NAME)
                        .disabled(self.busy),
                    cx,
                ))
                .child(labeled(
                    labels::WEBHOOK_PROVIDER,
                    div().child(labels::WEBHOOK_GITHUB),
                    cx,
                ))
                .child(labeled(
                    labels::WEBHOOK_REPOSITORY,
                    Input::new(&form.repository)
                        .aria_label(labels::WEBHOOK_REPOSITORY)
                        .disabled(self.busy),
                    cx,
                ))
                .child(labeled(
                    labels::WEBHOOK_EVENT,
                    div().child(labels::WEBHOOK_PULL_REQUEST),
                    cx,
                ))
                .child(labeled(
                    labels::WEBHOOK_SECRET,
                    Input::new(&form.secret)
                        .content_type(InputContentType::Password)
                        .aria_label(labels::WEBHOOK_SECRET)
                        .disabled(self.busy),
                    cx,
                ))
                .child(hint(labels::WEBHOOK_JSON, cx));
            if form.previous.is_some() {
                panel = panel.child(hint(labels::WEBHOOK_SECRET_UNCHANGED, cx));
            } else {
                panel = panel.child(
                    Switch::new("webhook-enabled")
                        .checked(form.enabled)
                        .label(labels::WEBHOOK_ENABLED)
                        .accessibility_label(labels::WEBHOOK_ENABLED)
                        .disabled(self.busy)
                        .on_change(cx.listener(|this, value: &bool, _, cx| {
                            if let Some(form) = &mut this.form {
                                form.enabled = *value;
                            }
                            cx.notify();
                        })),
                );
            }
            body = body.child(
                panel.child(
                    form_actions()
                        .child(
                            Button::new("webhook-cancel")
                                .outline()
                                .label(labels::WEBHOOK_CANCEL)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.form = None;
                                    this.message = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("webhook-save")
                                .primary()
                                .label(labels::WEBHOOK_SAVE)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| this.save_source(window, cx))),
                        ),
                ),
            );
        }
        if let Some((message, error)) = &self.message {
            body = body.child(
                div()
                    .when(*error, |view| view.text_color(cx.theme().danger))
                    .child(message.clone()),
            );
        }
        body
    }
}

pub(super) fn view(
    cx: &mut App,
    runtime: Handle,
    owner: Arc<CredentialOwner>,
    service: Arc<dyn HooksManagementService>,
    secrets: Arc<dyn HooksSecretService>,
) -> Entity<WebhookGroup> {
    cx.new(|cx| {
        let mut group = WebhookGroup {
            service,
            secrets,
            owner,
            runtime,
            generation: 0,
            load: Load::Loading,
            open: false,
            busy: false,
            form: None,
            endpoint_input: None,
            message: None,
        };
        group.reload(cx);
        group
    })
}
