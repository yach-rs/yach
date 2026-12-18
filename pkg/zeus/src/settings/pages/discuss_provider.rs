use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use agent_client_protocol::v1::schema::{EnvVariable, McpServer, McpServerStdio};
use gpui::prelude::*;
use gpui::{App, Context, Div, Entity, EventEmitter, IntoElement, PathPromptOptions, Render, Window, div};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName,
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

mod defaults;
mod managed;
mod mcp;

use crate::application::theme::{mono_text, section_heading};
use crate::labels::harness_panel as panel;
use defaults::SessionDefaults;
use managed::ManagedConfig;
use mcp::CustomMcps;

use crate::settings::pages::types::labeled;
use hades::utils::config::{load_provider_image_dirs, save_provider_image_dir};
use hades::utils::error::YachError;
use {crate::components::Button, crate::labels::discuss_settings as labels};

const SECTION: &str = "discuss";
type RetryCallback = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub(crate) struct HarnessServices {
    pub discuss: Option<Arc<dyn corv::DiscussStreamingService>>,
    pub provider_config: Option<Arc<dyn corv::DiscussProviderConfigSudoService>>,
}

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
    image_error: Option<String>,
    image_retry_dir: Option<Option<PathBuf>>,
    managed_error: bool,
    services: HarnessServices,
    running: bool,
    defaults: Option<Entity<SessionDefaults>>,
    managed: Option<Entity<ManagedConfig>>,
    mcps: Option<Entity<CustomMcps>>,
    launch_open: bool,
    image_open: bool,
    start_failure: Option<String>,
    start_retry: Option<RetryCallback>,
    _subscriptions: Vec<gpui::Subscription>,
}

pub(crate) enum ProviderEditEvent {
    Saved {
        provider_name: String,
        settings: DiscussSettings,
    },
}

impl EventEmitter<ProviderEditEvent> for ProviderEditor {}

impl ProviderEditor {
    fn render_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.defaults.is_none() {
            self.defaults = Some(SessionDefaults::new(
                self.provider_name.clone(),
                self.draft
                    .get("default_session_config")
                    .cloned()
                    .unwrap_or(Value::Null),
                self.running,
                &self.runtime,
                self.context.clone(),
                window,
                cx,
            ));
        }
        if self.managed.is_none() {
            self.managed = Some(ManagedConfig::new(
                self.provider_name.clone(),
                &self.runtime,
                self.context.clone(),
                self.services.provider_config.clone(),
                window,
                cx,
            ));
        }
        if self.mcps.is_none() {
            self.mcps = Some(CustomMcps::new(
                self.provider_name.clone(),
                &self.runtime,
                self.context.clone(),
                self.services.discuss.clone(),
                window,
                cx,
            ));
        }
        let kind = self.draft["type"].as_str().unwrap_or_default();
        let stdio = kind == "stdio" || (kind.is_empty() && self.draft.get("command").is_some());
        let http = kind == "http" || kind == "sse";
        let mut root = div().w_full().flex().flex_col().gap_2();
        if let Some(error) = &self.start_failure {
            let mut line = div().text_color(cx.theme().danger).child(error.clone());
            if let Some(retry) = self.start_retry.clone() {
                line = line.child(
                    Button::new("harness-start-retry")
                        .outline()
                        .label(panel::RETRY)
                        .on_click(move |_, window, cx| retry(window, cx)),
                );
            }
            root = root.child(line);
        }
        if self.is_new {
            let name = self.input("providerName", self.provider_name.clone(), window, cx);
            root = root.child(field(labels::PROVIDER_IDENTIFIER, Input::new(&name), cx));
        }
        let tools = Switch::new("provider-application-tools")
            .accessibility_label(panel::YACH_TOOLS)
            .checked(
                self.draft
                    .get("application_mcp_enabled")
                    .or_else(|| self.draft.get("sluice_mcp_enabled"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            )
            .disabled(self.saving)
            .on_change(cx.listener(|this, enabled: &bool, _, cx| {
                if let Some(object) = this.draft.as_object_mut() {
                    object.remove("sluice_mcp_enabled");
                }
                this.draft["application_mcp_enabled"] = Value::Bool(*enabled);
                cx.notify();
            }));
        root = root.children(self.defaults.clone()).child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_3()
                .child(tools)
                .child(
                    div().flex().flex_col().child(panel::YACH_TOOLS).child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(panel::YACH_TOOLS_HINT),
                    ),
                ),
        );
        let command_text = self.draft[if stdio { "command" } else { "url" }]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let arguments = self.draft["args"]
            .as_array()
            .map(|args| {
                args.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let count = self.draft[if stdio { "env" } else { "headers" }]
            .as_array()
            .map_or(0, Vec::len);
        root = root.child(
            disclosure(
                "launch-toggle",
                panel::LAUNCH_COMMAND,
                Some(mono_text(panel::launch_summary(&command_text, &arguments, count))),
                self.launch_open,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.launch_open = !this.launch_open;
                cx.notify();
            })),
        );
        if self.launch_open {
            if stdio {
                let command = self.input("command", command_text, window, cx);
                root = root
                    .child(field(panel::COMMAND, Input::new(&command), cx))
                    .child(self.custom_launch_fields(window, cx));
            } else if http {
                let url = self.input("url", command_text, window, cx);
                root = root
                    .child(field(panel::URL, Input::new(&url), cx))
                    .child(self.custom_launch_fields(window, cx));
            }
        }
        self.render_panel_tail(root, window, cx)
    }

    pub(super) fn is_saving(&self) -> bool {
        self.saving
    }

    fn new(
        name: String,
        value: Value,
        runtime: &Handle,
        context: BusRpcContext,
        services: HarnessServices,
        running: bool,
    ) -> Self {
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
            image_error: None,
            image_retry_dir: None,
            managed_error: false,
            services,
            running,
            defaults: None,
            managed: None,
            mcps: None,
            launch_open: false,
            image_open: false,
            start_failure: None,
            start_retry: None,
            _subscriptions: Vec::new(),
        }
    }

    pub(crate) fn set_running(&mut self, running: bool, cx: &mut Context<Self>) {
        self.running = running;
        if let Some(defaults) = &self.defaults {
            defaults.update(cx, |defaults, cx| defaults.set_running(running, cx));
        }
        cx.notify();
    }

    pub(crate) fn set_start_failure(
        &mut self,
        failure: Option<String>,
        on_retry: Option<RetryCallback>,
        cx: &mut Context<Self>,
    ) {
        self.start_failure = failure;
        self.start_retry = on_retry;
        cx.notify();
    }

    /// Reads this provider's image folder from Yach's chat-provider settings.
    fn load_image_dir(&mut self, cx: &mut Context<Self>) {
        let context = self.context.clone();
        let task = self
            .runtime
            .spawn(async move { load_provider_image_dirs(&context).await });
        cx.spawn(async move |weak, cx| {
            let dirs = task.await;
            let _ = weak.update(cx, |this, cx| {
                match dirs {
                    Ok(Ok(dirs)) => {
                        this.image_dir = Some(
                            dirs.get(&this.provider_name)
                                .map(|dir| dir.display().to_string())
                                .unwrap_or_default(),
                        )
                    }
                    Ok(Err(error)) => this.image_error = Some(error.to_string()),
                    Err(error) => this.image_error = Some(error.to_string()),
                }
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
            let http = matches!(self.draft["type"].as_str(), Some("http" | "sse"));
            if !http
                && self.draft["command"]
                    .as_str()
                    .is_none_or(|command| command.trim().is_empty())
            {
                self.field_error = Some(labels::PROVIDER_COMMAND_REQUIRED.to_owned());
                cx.notify();
                return;
            }
            let args = args.read(cx).value().to_string();
            if !http {
                fields.push((
                    "args",
                    json!(
                        args.lines()
                            .filter(|line| !line.is_empty())
                            .collect::<Vec<_>>()
                    )
                    .to_string(),
                ));
            }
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
            fields.push((if http { "headers" } else { "env" }, json!(env).to_string()));
        }
        let defaults = self
            .defaults
            .as_ref()
            .filter(|defaults| defaults.read(cx).dirty())
            .map(|defaults| defaults.read(cx).pending_value().to_string())
            .unwrap_or_else(|| self.default_config_text.clone());
        let (provider, expected) =
            match assemble_provider(&self.provider_name, &self.draft, &defaults, &self.sources_text, fields) {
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
        self.image_error = None;
        self.managed_error = false;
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
        self.image_retry_dir = image_dir_known.then(|| image_dir.clone());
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
            let image_result = if image_dir_known {
                save_provider_image_dir(&context, &name, image_dir)
                    .await
                    .map_err(|error| error.to_string())
            } else {
                Ok(())
            };
            let section = crate::settings::edit::read_section::<DiscussSettings>(&context, SECTION).await;
            let providers = corv::dispatch_list_providers(&context, corv::ListProvidersInput {}).await;
            let _ = tx.send((result, image_result, section, providers, expected));
        });
        cx.spawn(async move |weak, app| {
            if let Ok((result, image_result, section, providers, expected)) = rx.await {
                let managed_task = weak
                    .update(app, |this, cx| {
                        this.image_error = image_result.err();
                        this.managed
                            .as_ref()
                            .filter(|managed| managed.read(cx).dirty(cx))
                            .map(|managed| managed.update(cx, |managed, cx| managed.commit(cx)))
                    })
                    .ok()
                    .flatten();
                let managed_failed = match managed_task {
                    Some(task) => task.await.is_err(),
                    None => false,
                };
                let _ = weak.update(app, |this, cx| {
                    this.saving = false;
                    this.managed_error = managed_failed;
                    if this.image_error.is_none() {
                        this.load_image_dir(cx);
                    }
                    if !managed_failed {
                        this.managed = None;
                    }
                    if result.is_ok()
                        && let Ok(settings) = &section
                        && let Some(value) = settings
                            .agents
                            .get(&this.provider_name)
                            .and_then(|value| serde_json::to_value(value).ok())
                    {
                        this.default_config_text = value
                            .get("default_session_config")
                            .cloned()
                            .unwrap_or(Value::Null)
                            .to_string();
                        this.sources_text = value
                            .get("workspace_copy_sources")
                            .cloned()
                            .unwrap_or(Value::Null)
                            .to_string();
                        this.draft = value;
                        this.inputs.clear();
                        this.custom_args = None;
                        this.custom_env.clear();
                        this.defaults = None;
                    }
                    match result {
                        Err(error) => this.submit_error = Some(Arc::new(error.into())),
                        Ok(_) => {
                            this.pending_confirmation = Some(expected.clone());
                            match (section, providers) {
                                (Ok(settings), Ok(list)) if this.image_error.is_none() && !managed_failed => {
                                    this.confirm_authoritative(settings, list.providers, expected, cx)
                                }
                                (Ok(settings), Ok(_)) => {
                                    if let Some(saved) = settings.agents.get(&this.provider_name)
                                        && let Ok(value) = serde_json::to_value(saved)
                                    {
                                        this.draft = value;
                                    }
                                    this.pending_confirmation = None;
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
    // Workspace copy sources are no longer edited in this panel. Preserve the
    // original representation rather than rewriting it from a display field.
    let provider = serde_json::from_value::<AcpProvider>(edited).map_err(|_| AssemblyError::Definition)?;
    let expected = serde_json::to_value(&provider).map_err(|_| AssemblyError::Definition)?;
    Ok((provider, expected))
}

fn can_submit(saving: bool, pending_confirmation: bool) -> bool {
    !saving && !pending_confirmation
}

impl Render for ProviderEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_panel(window, cx)
    }
}

/// One provider field: its label above a full-width input.
fn field(label: &'static str, control: Input, cx: &App) -> Div {
    labeled(label, control.aria_label(label).w_full(), cx)
}

/// A harness detail section: left-aligned title and summary, with one full-width disclosure control.
fn disclosure(
    id: &'static str,
    title: &'static str,
    summary: Option<impl IntoElement>,
    open: bool,
    cx: &App,
) -> Button {
    Button::new(id)
        .ghost()
        .w_full()
        .h_auto()
        .px_0()
        .py_2()
        .rounded_none()
        .border_t_1()
        .border_color(cx.theme().border)
        .accessibility_label(title)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(section_heading(title))
                        .children(summary.map(|text| {
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(text)
                        })),
                )
                .child(Icon::new(if open {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })),
        )
}

impl ProviderEditor {
    fn render_panel_tail(&mut self, mut root: Div, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        let image_path = self.image_dir.clone().filter(|path| !path.is_empty());
        let toggle = disclosure(
            "image-toggle",
            panel::IMAGE_FOLDER,
            (!self.image_open).then(|| {
                mono_text(
                    image_path
                        .clone()
                        .unwrap_or_else(|| panel::NOT_SET.to_owned()),
                )
            }),
            self.image_open,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.image_open = !this.image_open;
            cx.notify();
        }));
        root = root.child(toggle);
        if self.image_open {
            let choose = Button::new("image-choose")
                .outline()
                .label(panel::CHOOSE)
                .on_click(cx.listener(|_, _, window, cx| {
                    let receiver = cx.prompt_for_paths(PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: Some(panel::CHOOSE.into()),
                    });
                    cx.spawn_in(window, async move |weak, cx| {
                        if let Ok(Ok(Some(paths))) = receiver.await
                            && let Some(path) = paths.into_iter().next()
                        {
                            let _ = weak.update_in(cx, |this, _, cx| {
                                this.image_dir = Some(path.to_string_lossy().into_owned());
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }));
            let clear = Button::new("image-clear")
                .outline()
                .label(panel::CLEAR)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.image_dir = Some(String::new());
                    cx.notify();
                }));
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded_sm()
                            .px_2()
                            .py_1()
                            .child(mono_text(image_path.unwrap_or_else(|| panel::NOT_SET.to_owned()))),
                    )
                    .child(choose)
                    .child(clear),
            );
        }
        if let Some(error) = &self.image_error {
            let retry = Button::new("image-retry")
                .outline()
                .label(panel::RETRY)
                .on_click(cx.listener(|this, _, _, cx| this.retry_image(cx)));
            root = root.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(panel::IMAGE_SAVE_FAILED)
                    .child(error.clone())
                    .child(retry),
            );
        }
        root = root
            .children(self.managed.clone())
            .children(self.mcps.clone());
        if let Some(error) = &self.field_error {
            root = root.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        if let Some(error) = &self.submit_error {
            let retry = Button::new("spec-retry")
                .outline()
                .label(panel::RETRY)
                .on_click(cx.listener(|this, _, _, cx| this.save(cx)));
            root = root.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::PROVIDER_SAVE_FAILED)
                    .child(error.to_string())
                    .child(retry),
            );
        }
        if self.confirmation_error {
            let retry = Button::new("confirm-retry")
                .outline()
                .label(panel::RETRY)
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.pending_confirmation.is_some() {
                        this.refresh_authoritative(cx);
                    } else {
                        this.restore(cx);
                    }
                }));
            root = root.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::PROVIDER_CONFIRMATION_FAILED)
                    .child(retry),
            );
        }
        let cancel = Button::new("harness-cancel")
            .outline()
            .label(panel::CANCEL)
            .disabled(self.saving)
            .on_click(cx.listener(|this, _, _, cx| this.restore(cx)));
        let save = Button::new("harness-save")
            .primary()
            .label(panel::SAVE)
            .disabled(self.saving || self.pending_confirmation.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.save(cx)));
        root.child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_3()
                .child(cancel)
                .child(save),
        )
    }

    fn restore(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        let context = self.context.clone();
        let task = self.runtime.spawn(async move {
            let settings = crate::settings::edit::read_section::<DiscussSettings>(&context, SECTION).await;
            let dirs = load_provider_image_dirs(&context).await;
            (settings, dirs)
        });
        cx.spawn(async move |weak, cx| {
            if let Ok((settings, dirs)) = task.await {
                let _ = weak.update(cx, |this, cx| {
                    this.saving = false;
                    match (settings, dirs) {
                        (Ok(settings), Ok(dirs)) => {
                            if let Some(value) = settings
                                .agents
                                .get(&this.provider_name)
                                .and_then(|value| serde_json::to_value(value).ok())
                            {
                                this.default_config_text = value
                                    .get("default_session_config")
                                    .cloned()
                                    .unwrap_or(Value::Null)
                                    .to_string();
                                this.sources_text = value
                                    .get("workspace_copy_sources")
                                    .cloned()
                                    .unwrap_or(Value::Null)
                                    .to_string();
                                this.draft = value;
                            }
                            this.image_dir = Some(
                                dirs.get(&this.provider_name)
                                    .map(|path| path.display().to_string())
                                    .unwrap_or_default(),
                            );
                            this.inputs.clear();
                            this.custom_args = None;
                            this.custom_env.clear();
                            this.defaults = None;
                            this.managed = None;
                            this.mcps = None;
                            this.field_error = None;
                            this.submit_error = None;
                            this.image_error = None;
                            this.pending_confirmation = None;
                            this.confirmation_error = false;
                        }
                        _ => this.confirmation_error = true,
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn retry_image(&mut self, cx: &mut Context<Self>) {
        let dir = self.image_retry_dir.clone().flatten();
        let context = self.context.clone();
        let name = self.provider_name.clone();
        let task = self
            .runtime
            .spawn(async move { save_provider_image_dir(&context, &name, dir).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.image_error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(error.to_string()),
                    Err(error) => Some(error.to_string()),
                };
                this.load_image_dir(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn custom_launch_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.custom_args.is_none() {
            let args = self.draft["args"]
                .as_array()
                .map(|args| {
                    args.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            self.custom_args = Some(cx.new(|cx| {
                let mut state = TextareaState::new(window, cx).rows(3);
                state.set_value(args, window, cx);
                state
            }));
            let key = if matches!(self.draft["type"].as_str(), Some("http" | "sse")) {
                "headers"
            } else {
                "env"
            };
            if let Some(entries) = self.draft[key].as_array() {
                for entry in entries {
                    let key = entry["name"].as_str().unwrap_or_default().to_owned();
                    let secret = entry["value"].as_str().unwrap_or_default().to_owned();
                    let name = cx.new(|cx| {
                        let mut input = InputState::new(window, cx);
                        input.set_value(key, window, cx);
                        input
                    });
                    let value = cx.new(|cx| {
                        let mut input = InputState::new(window, cx).masked(true);
                        input.set_value(secret, window, cx);
                        input
                    });
                    self.custom_env.push((name, value));
                }
            }
        }
        let args = self
            .custom_args
            .get_or_insert_with(|| cx.new(|cx| TextareaState::new(window, cx).rows(3)));
        let http = matches!(self.draft["type"].as_str(), Some("http" | "sse"));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children((!http).then(|| labeled(panel::ARGUMENTS, Textarea::new(args), cx)))
            .children((!http).then_some(labels::ARGUMENTS_LINES))
            .child(if http { panel::HEADERS } else { labels::ENVIRONMENT_ROWS })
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
                        .label(if http { labels::ADD_ENV } else { panel::ADD_VARIABLE })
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
}

pub(crate) fn view(
    cx: &mut App,
    name: String,
    value: Value,
    runtime: &Handle,
    context: BusRpcContext,
) -> Entity<ProviderEditor> {
    view_with_services(
        cx,
        name,
        value,
        runtime,
        context,
        HarnessServices {
            discuss: None,
            provider_config: None,
        },
        false,
    )
}

pub(crate) fn view_with_services(
    cx: &mut App,
    name: String,
    value: Value,
    runtime: &Handle,
    context: BusRpcContext,
    services: HarnessServices,
    running: bool,
) -> Entity<ProviderEditor> {
    cx.new(|cx| {
        let mut editor = ProviderEditor::new(name, value, runtime, context, services, running);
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
    fn save_preserves_existing_workspace_copy_sources() {
        let draft = provider_fixture();
        let (_, assembled) = assemble_provider(
            "provider-id",
            &draft,
            r#"{"model":"careful","options":{"reasoning":"high","temperature":0.2}}"#,
            r#"["notes"]"#,
            std::iter::empty(),
        )
        .expect("valid provider");
        assert_eq!(assembled["workspace_copy_sources"], draft["workspace_copy_sources"]);
        assert_eq!(assembled["name"], draft["name"]);
    }

    #[test]
    fn pending_failed_confirmation_blocks_blind_resubmission() {
        assert!(!can_submit(false, true));
        assert!(can_submit(false, false));
        assert!(!can_submit(true, false));
    }
}
