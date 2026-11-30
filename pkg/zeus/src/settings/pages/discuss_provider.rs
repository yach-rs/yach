use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use agent_client_protocol::v1::schema::{EnvVariable, McpServer, McpServerStdio};
use gpui::prelude::*;
use gpui::{App, Context, Div, Entity, EventEmitter, IntoElement, Render, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputContentType, InputEvent, InputState, Textarea, TextareaState},
    switch::Switch,
};
use serde_json::{Value, json};
use tokio::{runtime::Handle, sync::oneshot};

use aves::{
    bus::BusRpcContext,
    config::{ConfigError, SaveConfigSectionInput, dispatch_save_config_section},
};
use corv::{
    AcpProvider, AddProviderInput, DiscoveryOutcome, DiscussSettings, ListProvidersInput, ProviderLaunch,
    ProviderRuntimeState, dispatch_add_provider, dispatch_list_providers,
};

use crate::settings::pages::types::{action, labeled};
use hades::utils::config::{load_provider_image_dirs, save_provider_image_dir};
use hades::utils::error::YachError;
use {
    crate::application::theme::mono_text, crate::application::theme::ticket_heading, crate::components::Button,
    crate::labels::discuss_settings as labels,
};

const SECTION: &str = "discuss";

/// A configured provider whose registration failed, with its typed cause for display.
pub(crate) struct ProviderFailure {
    pub(crate) provider_name: String,
    pub(crate) error: YachError,
}

/// Configured providers usable now, plus one failure for each provider that did not start.
pub(crate) struct ConfiguredProviders {
    pub(crate) available: Vec<String>,
    pub(crate) failures: Vec<ProviderFailure>,
}

/// A persisted discovery choice: `chosen` is set only after authoritative confirmation.
pub(crate) struct DiscoveryPersistence {
    pub(crate) chosen: Option<String>,
    pub(crate) failures: Vec<ProviderFailure>,
}

/// Registers each configured provider missing from the runtime and returns one failure per provider that did not start.
async fn register_missing(
    context: &BusRpcContext,
    agents: &HashMap<String, AcpProvider>,
    runtime: &[ProviderRuntimeState],
) -> Vec<ProviderFailure> {
    let mut failures = Vec::new();
    for (name, spec) in agents {
        if runtime
            .iter()
            .any(|provider| &provider.provider_name == name)
        {
            continue;
        }
        let input = AddProviderInput {
            provider_name: name.clone(),
            provider_spec: spec.clone(),
        };
        if let Err(error) = dispatch_add_provider(context, input).await {
            tracing::warn!(provider = %name, ?error, "configured provider could not be registered");
            failures.push(ProviderFailure {
                provider_name: name.clone(),
                error: error.into(),
            });
        }
    }
    failures
}

/// Loads configured providers. A failed registration affects only its own provider.
pub(crate) async fn configured_providers(context: &BusRpcContext) -> Result<ConfiguredProviders, YachError> {
    let settings = crate::settings::edit::read_section::<DiscussSettings>(context, SECTION).await?;
    let runtime = dispatch_list_providers(context, ListProvidersInput {}).await?;
    let failures = register_missing(context, &settings.agents, &runtime.providers).await;
    let confirmed = dispatch_list_providers(context, ListProvidersInput {}).await?;
    let mut available: Vec<String> = settings
        .agents
        .keys()
        .filter(|name| {
            confirmed
                .providers
                .iter()
                .any(|provider| &provider.provider_name == *name)
        })
        .cloned()
        .collect();
    available.sort();
    Ok(ConfiguredProviders { available, failures })
}

/// Builds the ACP stdio provider for a discovered launch through typed SDK constructors.
pub(super) fn discovered_provider(launch: &ProviderLaunch) -> AcpProvider {
    let env = launch
        .env
        .iter()
        .map(|variable| EnvVariable::new(variable.name.clone(), variable.value.clone()))
        .collect();
    let server = McpServerStdio::new(launch.name.clone(), launch.command.clone())
        .args(launch.args.clone())
        .env(env);
    AcpProvider::from(McpServer::Stdio(server))
}

/// Merges discovery into persisted providers. `chosen` is set only after authoritative confirmation.
pub(crate) async fn persist_discovered_providers(
    context: &BusRpcContext,
    outcome: &DiscoveryOutcome,
    chosen_id: &str,
) -> Result<DiscoveryPersistence, YachError> {
    let incomplete = DiscoveryPersistence {
        chosen: None,
        failures: Vec::new(),
    };
    if !outcome.path_lookup_complete
        || !outcome
            .providers
            .iter()
            .any(|provider| provider.id == chosen_id)
    {
        return Ok(incomplete);
    }

    let mut settings = crate::settings::edit::read_section::<DiscussSettings>(context, SECTION).await?;
    for provider in &outcome.providers {
        if !settings.agents.contains_key(&provider.id) {
            settings
                .agents
                .insert(provider.id.clone(), discovered_provider(&provider.launch));
        }
    }
    let expected = serde_json::to_value(&settings.agents).map_err(ConfigError::from)?;
    dispatch_save_config_section(
        context,
        SaveConfigSectionInput {
            section: SECTION.to_owned(),
            value: json!({ "agents": expected }),
        },
    )
    .await?;

    let saved = crate::settings::edit::read_section::<DiscussSettings>(context, SECTION).await?;
    if serde_json::to_value(&saved.agents).map_err(ConfigError::from)? != expected {
        return Ok(incomplete);
    }
    let runtime = dispatch_list_providers(context, ListProvidersInput {}).await?;
    let failures = register_missing(context, &saved.agents, &runtime.providers).await;
    let confirmed = crate::settings::edit::read_section::<DiscussSettings>(context, SECTION).await?;
    let runtime = dispatch_list_providers(context, ListProvidersInput {}).await?;
    let confirmed_chosen = serde_json::to_value(&confirmed.agents).map_err(ConfigError::from)? == expected
        && runtime
            .providers
            .iter()
            .any(|provider| provider.provider_name == chosen_id);
    Ok(DiscoveryPersistence {
        chosen: confirmed_chosen.then(|| chosen_id.to_owned()),
        failures,
    })
}

pub(crate) struct ProviderEditor {
    provider_name: String,
    is_new: bool,
    draft: Value,
    default_config_text: String,
    sources_text: String,
    field_error: Option<String>,
    submit_error: Option<Arc<YachError>>,
    confirmation_error: bool,
    refresh_error: Option<Arc<YachError>>,
    pending_confirmation: Option<Value>,
    saving: bool,
    runtime: Handle,
    context: BusRpcContext,
    inputs: Vec<(String, Entity<InputState>)>,
    custom_args: Option<Entity<TextareaState>>,
    custom_env: Vec<(Entity<InputState>, Entity<InputState>)>,
    /// Yach's own image folder for this provider; `None` until it has loaded.
    image_dir: Option<String>,
    _subscriptions: Vec<gpui::Subscription>,
}

pub(crate) enum ProviderEditEvent {
    Saved {
        provider_name: String,
        settings: DiscussSettings,
        providers: Vec<corv::ProviderRuntimeState>,
    },
}

impl EventEmitter<ProviderEditEvent> for ProviderEditor {}

impl ProviderEditor {
    pub(super) fn is_saving(&self) -> bool {
        self.saving
    }

    fn new(name: String, value: Value, runtime: &Handle, context: BusRpcContext) -> Self {
        let default_config_text = value
            .get("default_session_config")
            .cloned()
            .unwrap_or(Value::Null)
            .to_string();
        let sources_text = value
            .get("workspace_copy_sources")
            .cloned()
            .unwrap_or(Value::Null)
            .to_string();
        let is_new = name.is_empty();
        Self {
            provider_name: name,
            is_new,
            draft: value,
            default_config_text,
            sources_text,
            field_error: None,
            submit_error: None,
            confirmation_error: false,
            refresh_error: None,
            pending_confirmation: None,
            saving: false,
            runtime: runtime.clone(),
            context,
            inputs: Vec::new(),
            custom_args: None,
            custom_env: Vec::new(),
            image_dir: None,
            _subscriptions: Vec::new(),
        }
    }

    /// Reads this provider's image folder from Yach's chat-provider settings.
    fn load_image_dir(&mut self, cx: &mut Context<Self>) {
        let context = self.context.clone();
        let task = self
            .runtime
            .spawn(async move { load_provider_image_dirs(&context).await });
        cx.spawn(async move |weak, cx| {
            let dirs = task.await.ok().and_then(Result::ok).unwrap_or_default();
            let _ = weak.update(cx, |this, cx| {
                this.image_dir = Some(
                    dirs.get(&this.provider_name)
                        .map(|dir| dir.display().to_string())
                        .unwrap_or_default(),
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn input(&mut self, key: &str, value: String, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((_, input)) = self.inputs.iter().find(|(name, _)| name == key) {
            return input.clone();
        }
        let masked = matches!(key, "env" | "headers");
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).masked(masked);
            state.set_value(value, window, cx);
            state
        });
        let field = key.to_owned();
        let subscription = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                match field.as_str() {
                    "default_session_config" => this.default_config_text = value,
                    "workspace_copy_sources" => this.sources_text = value,
                    "providerName" => this.provider_name = value,
                    "provider_image_dir" => this.image_dir = Some(value),
                    "name" | "command" | "url" | "serverId" => this.draft[&field] = Value::String(value),
                    _ => {
                        if let Some(slot) = this.draft.get_mut(&field) {
                            *slot = Value::String(value);
                        }
                    }
                }
                cx.notify();
            }
        });
        self.inputs.push((key.to_owned(), input.clone()));
        self._subscriptions.push(subscription);
        input
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !can_submit(self.saving, self.pending_confirmation.is_some()) {
            return;
        }
        let mut fields: Vec<_> = self
            .inputs
            .iter()
            .filter(|(key, _)| matches!(key.as_str(), "args" | "env" | "headers" | "application_mcp_enabled"))
            .map(|(key, input)| (key.as_str(), input.read(cx).value().to_string()))
            .collect();
        if let Some(args) = &self.custom_args {
            if self.draft["command"]
                .as_str()
                .is_none_or(|command| command.trim().is_empty())
            {
                self.field_error = Some(labels::PROVIDER_COMMAND_REQUIRED.to_owned());
                cx.notify();
                return;
            }
            let args = args.read(cx).value().to_string();
            fields.push((
                "args",
                json!(
                    args.lines()
                        .filter(|line| !line.is_empty())
                        .collect::<Vec<_>>()
                )
                .to_string(),
            ));
            let mut env = Vec::new();
            for (name, value) in &self.custom_env {
                let name = name.read(cx).value();
                let value = value.read(cx).value();
                if name.trim().is_empty() {
                    if value.is_empty() {
                        continue;
                    }
                    self.field_error = Some(labels::PROVIDER_ENV_NAME_REQUIRED.to_owned());
                    cx.notify();
                    return;
                }
                env.push(json!({"name": name.trim(), "value": value.as_str()}));
            }
            fields.push(("env", json!(env).to_string()));
        }
        let (provider, expected) = match assemble_provider(
            &self.provider_name,
            &self.draft,
            &self.default_config_text,
            &self.sources_text,
            fields,
        ) {
            Ok(assembled) => assembled,
            Err(error) => {
                self.field_error = Some(error.label().to_owned());
                cx.notify();
                return;
            }
        };
        self.saving = true;
        self.field_error = None;
        self.submit_error = None;
        self.confirmation_error = false;
        self.refresh_error = None;
        let name = self.provider_name.clone();
        let context = self.context.clone();
        let runtime = self.runtime.clone();
        let image_dir = self
            .image_dir
            .as_deref()
            .map(str::trim)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from);
        let image_dir_known = self.image_dir.is_some();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let result = dispatch_add_provider(
                &context,
                AddProviderInput {
                    provider_name: name.clone(),
                    provider_spec: provider,
                },
            )
            .await;
            // The image folder is Yach's setting, saved beside the provider rather than inside its spec.
            if result.is_ok()
                && image_dir_known
                && let Err(error) = save_provider_image_dir(&context, &name, image_dir).await
            {
                tracing::warn!(%error, "Provider image folder could not be saved");
            }
            let section = crate::settings::edit::read_section::<DiscussSettings>(&context, SECTION).await;
            let providers = corv::dispatch_list_providers(&context, corv::ListProvidersInput {}).await;
            let _ = tx.send((result, section, providers, expected));
        });
        cx.spawn(async move |weak, app| {
            if let Ok((result, section, providers, expected)) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    this.saving = false;
                    match result {
                        Err(error) => this.submit_error = Some(Arc::new(error.into())),
                        Ok(_) => {
                            this.pending_confirmation = Some(expected.clone());
                            match (section, providers) {
                                (Ok(settings), Ok(list)) => {
                                    this.confirm_authoritative(settings, list.providers, expected, cx)
                                }
                                (Err(error), _) => {
                                    this.confirmation_error = true;
                                    this.refresh_error = Some(Arc::new(error));
                                }
                                (_, Err(error)) => {
                                    this.confirmation_error = true;
                                    this.refresh_error = Some(Arc::new(error.into()));
                                }
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn confirm_authoritative(
        &mut self,
        settings: DiscussSettings,
        providers: Vec<corv::ProviderRuntimeState>,
        expected: Value,
        cx: &mut Context<Self>,
    ) {
        let matches = settings
            .agents
            .get(&self.provider_name)
            .is_some_and(|saved| serde_json::to_value(saved).ok().as_ref() == Some(&expected))
            && providers
                .iter()
                .any(|provider| provider.provider_name == self.provider_name);
        if matches {
            self.draft = expected;
            self.pending_confirmation = None;
            self.confirmation_error = false;
            self.refresh_error = None;
            self.submit_error = None;
            cx.emit(ProviderEditEvent::Saved {
                provider_name: self.provider_name.clone(),
                settings,
                providers,
            });
        } else {
            self.confirmation_error = true;
        }
        cx.notify();
    }

    fn refresh_authoritative(&mut self, cx: &mut Context<Self>) {
        if self.saving || self.pending_confirmation.is_none() {
            return;
        }
        let Some(expected) = self.pending_confirmation.clone() else {
            return;
        };
        self.saving = true;
        self.refresh_error = None;
        let provider_name = self.provider_name.clone();
        let context = self.context.clone();
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let section = crate::settings::edit::read_section::<DiscussSettings>(&context, SECTION).await;
            let providers = corv::dispatch_list_providers(&context, corv::ListProvidersInput {}).await;
            let _ = tx.send((provider_name, section, providers, expected));
        });
        cx.spawn(async move |weak, app| {
            if let Ok((provider_name, section, providers, expected)) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    this.saving = false;
                    if provider_name != this.provider_name {
                        return;
                    }
                    match (section, providers) {
                        (Ok(settings), Ok(list)) => this.confirm_authoritative(settings, list.providers, expected, cx),
                        (Err(error), _) => {
                            this.confirmation_error = true;
                            this.refresh_error = Some(Arc::new(error));
                            cx.notify();
                        }
                        (_, Err(error)) => {
                            this.confirmation_error = true;
                            this.refresh_error = Some(Arc::new(error.into()));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
    }
}

#[derive(Clone, Copy, Debug)]
enum AssemblyError {
    Identifier,
    DefaultConfig,
    Sources,
    Field,
    Definition,
}

impl AssemblyError {
    fn label(self) -> &'static str {
        match self {
            Self::Identifier => labels::PROVIDER_IDENTIFIER_REQUIRED,
            Self::DefaultConfig => labels::DEFAULT_CONFIG_INVALID,
            Self::Sources => labels::SOURCES_INVALID,
            Self::Field => labels::PROVIDER_FIELD_INVALID,
            Self::Definition => labels::PROVIDER_DEFINITION_INVALID,
        }
    }
}

fn assemble_provider<'a>(
    name: &str,
    draft: &Value,
    default_config_text: &str,
    sources_text: &str,
    fields: impl IntoIterator<Item = (&'a str, String)>,
) -> Result<(AcpProvider, Value), AssemblyError> {
    if name.trim().is_empty() {
        return Err(AssemblyError::Identifier);
    }
    let default_config =
        serde_json::from_str::<Value>(default_config_text).map_err(|_| AssemblyError::DefaultConfig)?;
    let sources = serde_json::from_str::<Value>(sources_text).map_err(|_| AssemblyError::Sources)?;
    if !sources.is_null()
        && !sources
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_string))
    {
        return Err(AssemblyError::Sources);
    }
    let mut edited = draft.clone();
    for (key, text) in fields {
        let value = serde_json::from_str::<Value>(&text).map_err(|_| AssemblyError::Field)?;
        match key {
            "application_mcp_enabled" if value.is_boolean() => edited[key] = value,
            "args" | "env" | "headers" if value.is_array() => edited[key] = value,
            "args" | "env" | "headers" | "application_mcp_enabled" => return Err(AssemblyError::Field),
            _ => continue,
        }
    }
    edited["default_session_config"] = default_config;
    if sources.is_null() {
        if let Some(object) = edited.as_object_mut() {
            object.remove("workspace_copy_sources");
        }
    } else {
        edited["workspace_copy_sources"] = sources;
    }
    let provider = serde_json::from_value::<AcpProvider>(edited).map_err(|_| AssemblyError::Definition)?;
    let expected = serde_json::to_value(&provider).map_err(|_| AssemblyError::Definition)?;
    Ok((provider, expected))
}

fn can_submit(saving: bool, pending_confirmation: bool) -> bool {
    !saving && !pending_confirmation
}

impl Render for ProviderEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let identifier = self
            .is_new
            .then(|| self.input("providerName", self.provider_name.clone(), window, cx));
        let kind = self.draft["type"].as_str().unwrap_or_default();
        let is_stdio = kind == "stdio" || (kind.is_empty() && self.draft.get("command").is_some());
        let is_acp = kind == "acp";
        let name = self.input(
            "name",
            self.draft["name"].as_str().unwrap_or_default().to_owned(),
            window,
            cx,
        );
        let command = is_stdio.then(|| {
            self.input(
                "command",
                self.draft["command"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                window,
                cx,
            )
        });
        let structured = is_stdio && self.is_new;
        let args = (is_stdio && !structured).then(|| self.input("args", self.draft["args"].to_string(), window, cx));
        let env = (is_stdio && !structured).then(|| self.input("env", self.draft["env"].to_string(), window, cx));
        let url = (!is_stdio && !is_acp).then(|| {
            self.input(
                "url",
                self.draft["url"].as_str().unwrap_or_default().to_owned(),
                window,
                cx,
            )
        });
        let headers =
            (!is_stdio && !is_acp).then(|| self.input("headers", self.draft["headers"].to_string(), window, cx));
        let server_id = is_acp.then(|| {
            self.input(
                "serverId",
                self.draft["serverId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                window,
                cx,
            )
        });
        let tools_enabled = self.draft["application_mcp_enabled"]
            .as_bool()
            .unwrap_or(false);
        let id = self.provider_name.clone();
        let mut root = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(ticket_heading(labels::PROVIDER_EDIT));
        let identifier_view = identifier.map_or_else(
            || labeled(labels::PROVIDER_IDENTIFIER, mono_text(self.provider_name.clone()), cx),
            |input| field(labels::PROVIDER_IDENTIFIER, Input::new(&input), cx),
        );
        root = root.child(identifier_view);
        if structured {
            root = root
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(field(labels::SERVER_NAME, Input::new(&name), cx)),
                        )
                        .children(command.as_ref().map(|input| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(field(labels::COMMAND, Input::new(input), cx))
                        })),
                )
                .child(self.custom_launch_fields(window, cx));
        }
        let mut fields = Vec::new();
        if !structured {
            fields.push((labels::SERVER_NAME, name, false));
        }
        if let Some(input) = command.filter(|_| !structured) {
            fields.push((labels::COMMAND, input, false));
        }
        if let Some(input) = args {
            fields.push((labels::ARGUMENTS, input, false));
        }
        if let Some(input) = env {
            fields.push((labels::ENVIRONMENT, input, true));
        }
        if let Some(input) = url {
            fields.push((labels::URL, input, false));
        }
        if let Some(input) = headers {
            fields.push((labels::HEADERS, input, true));
        }
        if let Some(input) = server_id {
            fields.push((labels::SERVER_ID, input, false));
        }
        if let Some(dir) = self.image_dir.clone() {
            let input = self.input("provider_image_dir", dir, window, cx);
            fields.push((labels::PROVIDER_IMAGE_DIR, input, false));
        }
        for (label, input, secret) in fields {
            let control = if secret {
                Input::new(&input)
                    .content_type(InputContentType::Password)
                    .mask_toggle()
            } else {
                Input::new(&input)
            };
            root = root.child(field(label, control, cx));
        }
        let session_config = self.json_input(window, cx);
        let copy_sources = self.sources_input(window, cx);
        root = root
            .child(field(labels::DEFAULT_SESSION_CONFIG, Input::new(&session_config), cx))
            .child(field(labels::WORKSPACE_COPY_SOURCES, Input::new(&copy_sources), cx))
            .child(
                Switch::new("provider-application-tools")
                    .label(labels::TOOLS_ACCESS)
                    .checked(tools_enabled)
                    .disabled(self.saving)
                    .on_change(cx.listener(|editor, enabled: &bool, _, cx| {
                        editor.draft["application_mcp_enabled"] = Value::Bool(*enabled);
                        cx.notify();
                    })),
            );
        if let Some(error) = &self.field_error {
            root = root.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        if let Some(error) = &self.submit_error {
            root = root.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::PROVIDER_SAVE_FAILED)
                    .child(error.to_string()),
            );
        }
        if self.confirmation_error {
            root = root
                .child(
                    div()
                        .child(labels::PROVIDER_CONFIRMATION_FAILED)
                        .when_some(self.refresh_error.as_ref(), |row, error| row.child(error.to_string())),
                )
                .child(action(
                    Button::new(labels::provider_control_id(&id, "refresh"))
                        .outline()
                        .label(labels::PROVIDER_REFRESH_RETRY)
                        .on_click(cx.listener(|this, _, _, cx| this.refresh_authoritative(cx))),
                ));
        }
        root.child(
            action(
                Button::new(labels::provider_control_id(&id, "save"))
                    .primary()
                    .label(if self.saving {
                        labels::PENDING
                    } else {
                        if self.is_new {
                            labels::ADD_PROVIDER
                        } else {
                            labels::SAVE_PROVIDER
                        }
                    })
                    .disabled(self.saving || self.pending_confirmation.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .pt(px(4.0)),
        )
    }
}

/// One provider field: its label above a full-width input.
fn field(label: &'static str, control: Input, cx: &App) -> Div {
    labeled(label, control.aria_label(label).w_full(), cx)
}

impl ProviderEditor {
    fn custom_launch_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let args = self
            .custom_args
            .get_or_insert_with(|| cx.new(|cx| TextareaState::new(window, cx).rows(3)));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labeled(labels::ARGUMENTS_LINES, Textarea::new(args), cx))
            .child(labels::ENVIRONMENT_ROWS)
            .children(
                self.custom_env
                    .iter()
                    .enumerate()
                    .map(|(index, (name, value))| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(name).aria_label(labels::ENV_NAME)),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(value)
                                        .aria_label(labels::ENV_VALUE)
                                        .content_type(InputContentType::Password)
                                        .mask_toggle(),
                                ),
                            )
                            .child(
                                Button::new(("provider-env-remove", index))
                                    .outline()
                                    .label(labels::REMOVE)
                                    .on_click(cx.listener(move |editor, _, _, cx| {
                                        if index < editor.custom_env.len() {
                                            editor.custom_env.remove(index);
                                            cx.notify();
                                        }
                                    })),
                            )
                    }),
            )
            .child(
                div().flex().child(
                    Button::new("provider-env-add")
                        .outline()
                        .label(labels::ADD_ENV)
                        .on_click(cx.listener(|editor, _, window, cx| {
                            let name = cx.new(|cx| InputState::new(window, cx).placeholder(labels::ENV_NAME));
                            let value = cx.new(|cx| {
                                InputState::new(window, cx)
                                    .placeholder(labels::ENV_VALUE)
                                    .masked(true)
                            });
                            editor.custom_env.push((name, value));
                            cx.notify();
                        })),
                ),
            )
    }

    fn json_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        self.input("default_session_config", self.default_config_text.clone(), window, cx)
    }
    fn sources_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        self.input("workspace_copy_sources", self.sources_text.clone(), window, cx)
    }
}

pub(crate) fn view(
    cx: &mut App,
    name: String,
    value: Value,
    runtime: &Handle,
    context: BusRpcContext,
) -> Entity<ProviderEditor> {
    cx.new(|cx| {
        let mut editor = ProviderEditor::new(name, value, runtime, context);
        editor.load_image_dir(cx);
        editor
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn provider_fixture() -> Value {
        json!({
            "type": "acp",
            "serverId": "server-1",
            "name": "Original server",
            "default_session_config": {
                "model": "careful",
                "options": {"reasoning": "high", "temperature": 0.2}
            },
            "workspace_copy_sources": ["notes"],
            "application_mcp_enabled": true
        })
    }

    #[test]
    fn one_field_edit_preserves_provider_metadata_and_nested_configuration() {
        let mut draft = provider_fixture();
        draft["name"] = json!("Edited name");

        let (_, assembled) = assemble_provider(
            "provider-id",
            &draft,
            r#"{"model":"careful","options":{"reasoning":"high","temperature":0.2}}"#,
            r#"["notes"]"#,
            std::iter::empty(),
        )
        .expect("valid production provider fixture");

        assert_eq!(assembled["name"], "Edited name");
        assert_eq!(assembled["serverId"], "server-1");
        assert_eq!(
            assembled["default_session_config"],
            json!({
                "model": "careful",
                "options": {"reasoning": "high", "temperature": 0.2}
            })
        );
        assert_eq!(assembled["workspace_copy_sources"], json!(["notes"]));
        assert_eq!(assembled["application_mcp_enabled"], true);
    }

    #[test]
    fn application_mcp_choice_is_applied_without_changing_other_provider_fields() {
        let draft = provider_fixture();
        let (_, assembled) = assemble_provider(
            "provider-id",
            &draft,
            r#"{"model":"careful","options":{"reasoning":"high","temperature":0.2}}"#,
            r#"["notes"]"#,
            [("application_mcp_enabled", "false".to_owned())],
        )
        .expect("valid provider with tools disabled");

        let (_, mut expected) = assemble_provider(
            "provider-id",
            &draft,
            r#"{"model":"careful","options":{"reasoning":"high","temperature":0.2}}"#,
            r#"["notes"]"#,
            std::iter::empty(),
        )
        .expect("valid original provider");
        expected["application_mcp_enabled"] = json!(false);
        assert_eq!(assembled, expected);
    }

    #[test]
    fn invalid_provider_draft_cannot_be_assembled() {
        let mut draft = provider_fixture();
        draft["type"] = json!("not-a-provider-transport");

        assert!(matches!(
            assemble_provider("provider-id", &draft, "{}", "null", std::iter::empty()),
            Err(AssemblyError::Definition)
        ));
    }

    #[test]
    fn pending_failed_confirmation_blocks_blind_resubmission() {
        assert!(!can_submit(false, true));
        assert!(can_submit(false, false));
        assert!(!can_submit(true, false));
    }
}
