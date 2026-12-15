use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use aves::bus::BusRpcContext;
use corv::{DiscussConfigOption, DiscussSessionId, NewSessionInput, discuss_operation_descriptors_with_root_error};
use gpui::{Context, Entity, PathPromptOptions, Render, Subscription, WeakEntity, Window, div, prelude::*, px};
use gpui_kit::component::{
    Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use hades::project::ProjectMachineKind;
use hades::ticket::{
    CreateJustDoItInput, LaunchCurrentStageInput, NewChatChoice, NewChatLaunch, dispatch_create_just_do_it,
    dispatch_launch_current_stage,
};
use hades::utils::{acp_registry, error::YachError};
use hermes::{DiscussBridge, Store};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::runtime::Handle;
use uuid::Uuid;

use super::{ChatPage, OptionChoice};
use crate::application::shell::services::stored_discuss_query;
use crate::components::{Button, WindowExt as _};
use crate::labels::chat as labels;

type Choices = SearchableVec<OptionChoice>;

struct Picker {
    state: Entity<SelectState<Choices>>,
    _events: Subscription,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogTeam {
    leader_id: String,
    name: Option<String>,
    installed: bool,
    definition_available: bool,
    provider_name: Option<String>,
}

#[derive(Deserialize)]
struct TeamCatalog {
    entries: Vec<CatalogTeam>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderConfig {
    options_discovered: bool,
    options: Vec<DiscussConfigOption>,
    defaults: BTreeMap<String, String>,
    agent_config_option_id: Option<String>,
}

#[derive(Deserialize)]
struct ProviderConfigReply {
    config: ProviderConfig,
}

type PendingOptions = (u64, String, tokio::task::JoinHandle<Result<ProviderConfig, ()>>);

#[derive(Clone)]
enum Location {
    Project(String),
    Directory(PathBuf),
}

struct NewChat {
    page: WeakEntity<ChatPage>,
    store: Store,
    bridge: DiscussBridge,
    bus: BusRpcContext,
    runtime: Handle,
    name: Entity<InputState>,
    team: Option<Picker>,
    provider: Picker,
    project: Picker,
    installed: Vec<CatalogTeam>,
    options: Vec<(String, Picker)>,
    launch: Option<NewChatLaunch>,
    location: Option<Location>,
    custom_provider: bool,
    selected_provider: Option<String>,
    pending_options: Option<PendingOptions>,
    generation: u64,
    loading_options: bool,
    busy: bool,
    directory_pending: bool,
    catalog_error: bool,
    options_error: bool,
    launch_error: Option<String>,
    creation_key: String,
}

impl ChatPage {
    pub(super) fn open_new_chat_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let Some(domains) = &self.workshop_domains else { return };
        let store = domains.store.clone();
        let providers = self.bridge.installed_providers().unwrap_or_default();
        let page = cx.weak_entity();
        let body = cx.new(|cx| {
            NewChat::new(
                page,
                store,
                self,
                providers.into_iter().map(|p| p.provider_name),
                window,
                cx,
            )
        });
        let weak = body.downgrade();
        window.open_dialog(cx, move |dialog, window, _| {
            let weak = weak.clone();
            dialog
                .centered()
                .width((window.viewport_size().width - px(48.0)).min(px(560.0)))
                .title(labels::NEW_CHAT)
                .close_button(false)
                .overlay_closable(false)
                .on_cancel(move |_, _, cx| weak.upgrade().is_none_or(|body| !body.read(cx).busy))
                .child(body.clone())
        });
    }
}

impl NewChat {
    fn new(
        page: WeakEntity<ChatPage>,
        store: Store,
        chat: &ChatPage,
        providers: impl Iterator<Item = String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let providers = providers
            .map(|value| OptionChoice {
                label: provider_name(&value).into(),
                value,
            })
            .collect();
        let provider = picker(providers, None, window, cx, |this, value, cx| {
            this.load_options(value, cx)
        });
        let projects = store
            .projects()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| {
                !p.archived
                    && p.machine_kind == ProjectMachineKind::UserRepository
                    && p.local_binding
                        .as_ref()
                        .is_some_and(|binding| binding.root.is_some())
            })
            .map(|p| OptionChoice {
                value: p.id.clone(),
                label: p.name.clone().into(),
            })
            .collect();
        let project = picker(projects, None, window, cx, |this, value, cx| {
            this.location = Some(Location::Project(value));
            this.clear_launch_error(cx);
        });
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(labels::NEW_CHAT_NAME));
        let source = store.clone();
        let read = chat.runtime.spawn(async move {
            serde_json::from_value::<TeamCatalog>(stored_discuss_query(&source, "listTeamCatalog").await?)
                .map_err(|_| ())
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = read.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.load_teams(result.ok().and_then(Result::ok), window, cx)
            });
        })
        .detach();
        Self {
            page,
            store,
            name,
            provider,
            project,
            bridge: chat.bridge.clone(),
            bus: chat.bus.clone(),
            runtime: chat.runtime.clone(),
            team: None,
            installed: Vec::new(),
            options: Vec::new(),
            launch: None,
            location: None,
            custom_provider: false,
            generation: 0,
            selected_provider: None,
            pending_options: None,
            loading_options: false,
            busy: false,
            directory_pending: false,
            catalog_error: false,
            options_error: false,
            launch_error: None,
            creation_key: Uuid::new_v4().to_string(),
        }
    }

    fn load_teams(&mut self, catalog: Option<TeamCatalog>, window: &mut Window, cx: &mut Context<Self>) {
        self.catalog_error = catalog.is_none();
        self.installed = catalog
            .into_iter()
            .flat_map(|reply| reply.entries)
            .filter(|team| team.installed && team.definition_available && team.provider_name.is_some())
            .collect();
        let mut choices: Vec<_> = self
            .installed
            .iter()
            .map(|team| {
                let leader = team.name.as_deref().unwrap_or(&team.leader_id);
                let provider = team
                    .provider_name
                    .as_deref()
                    .map(provider_name)
                    .unwrap_or_default();
                OptionChoice {
                    value: team.leader_id.clone(),
                    label: [leader, " · ", &provider].concat().into(),
                }
            })
            .collect();
        choices.push(OptionChoice {
            value: String::new(),
            label: labels::NEW_CHAT_CUSTOM_PROVIDER.into(),
        });
        self.team = Some(picker(choices, None, window, cx, |this, value, cx| {
            this.generation = this.generation.wrapping_add(1);
            this.custom_provider = value.is_empty();
            this.loading_options = false;
            this.options_error = false;
            this.options.clear();
            this.launch = this
                .installed
                .iter()
                .find(|team| team.leader_id == value)
                .and_then(|team| {
                    Some(NewChatLaunch {
                        provider: team.provider_name.clone()?,
                        choice: NewChatChoice::Team(value),
                    })
                });
            if this.custom_provider
                && let Some(provider) = this.selected_provider.clone()
            {
                this.load_options(provider, cx);
            }
            this.clear_launch_error(cx);
        }));
        cx.notify();
    }

    fn load_options(&mut self, provider: String, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.selected_provider = Some(provider.clone());
        let generation = self.generation;
        self.loading_options = true;
        self.options_error = false;
        self.options.clear();
        self.launch = None;
        self.clear_launch_error(cx);
        let bus = self.bus.clone();
        let read = self.runtime.spawn({
            let provider = provider.clone();
            async move { provider_config(bus, &provider).await }
        });
        self.pending_options = Some((generation, provider, read));
    }

    fn accept_options(
        &mut self,
        provider: String,
        config: ProviderConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.options = config
            .options
            .into_iter()
            .filter(|option| {
                !option.options.is_empty() && config.agent_config_option_id.as_deref() != Some(option.id.as_str())
            })
            .map(|option| {
                let current = config.defaults.get(&option.id).unwrap_or(&option.value);
                let choices = option
                    .options
                    .into_iter()
                    .map(|choice| OptionChoice {
                        value: choice.value,
                        label: choice.label.into(),
                    })
                    .collect();
                let id = option.id;
                let select = picker(choices, Some(current), window, cx, move |this, value, cx| {
                    if let Some(NewChatLaunch {
                        choice: NewChatChoice::Provider(overrides),
                        ..
                    }) = &mut this.launch
                    {
                        overrides.insert(id.clone(), value);
                        this.clear_launch_error(cx);
                    }
                });
                (option.name, select)
            })
            .collect();
        self.launch = Some(NewChatLaunch {
            provider,
            choice: NewChatChoice::Provider(BTreeMap::new()),
        });
    }

    fn choose_directory(&mut self, cx: &mut Context<Self>) {
        self.directory_pending = true;
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(labels::NEW_CHAT_DIRECTORY.into()),
        });
        cx.spawn(async move |weak, cx| {
            let result = paths.await;
            let _ = weak.update(cx, |this, cx| {
                this.directory_pending = false;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            this.location = Some(Location::Directory(path));
                            this.clear_launch_error(cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => this.launch_error = Some(labels::NEW_CHAT_DIRECTORY_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn clear_launch_error(&mut self, cx: &mut Context<Self>) {
        self.launch_error = None;
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(launch), Some(location)) = (self.launch.clone(), self.location.clone()) else {
            return;
        };
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() || self.busy || self.directory_pending {
            return;
        }
        self.busy = true;
        self.launch_error = None;
        let (bus, store, bridge, key) = (
            self.bus.clone(),
            self.store.clone(),
            self.bridge.clone(),
            self.creation_key.clone(),
        );
        let task = self.runtime.spawn(async move {
            match location {
                Location::Project(project) => start_project(&bus, &store, project, key, name, launch).await,
                Location::Directory(path) => {
                    let id = DiscussSessionId::new();
                    let setup = launch.session_setup();
                    bridge
                        .dispatch_new_session_request(
                            &bus,
                            NewSessionInput {
                                requires_mcp_isolation: true,
                                launch_config: None,
                                discuss_session_id: id,
                                agent_key: launch.provider,
                                session_name: Some(name),
                                session_cwd: Some(path),
                                application_mcp_enabled: None,
                                setup: Some(setup),
                            },
                        )
                        .await
                        .map(|_| id)
                        .map_err(|error| error.to_string())
                }
            }
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err(labels::NEW_CHAT_FAILED.to_owned()));
            let _ = weak.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(id) => {
                        window.close_dialog(cx);
                        let _ = this
                            .page
                            .update(cx, |page, cx| page.open_existing_session(id, window, cx));
                    }
                    Err(error) => this.launch_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for NewChat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((generation, provider, task)) = self.pending_options.take() {
            cx.spawn_in(window, async move |weak, cx| {
                let result = task.await;
                let _ = weak.update_in(cx, |this, window, cx| {
                    if this.generation != generation {
                        return;
                    }
                    this.loading_options = false;
                    if let Ok(Ok(config)) = result {
                        this.accept_options(provider, config, window, cx);
                    } else {
                        this.options_error = true;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        let mut form = div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .min_w_0()
            .child(labels::NEW_CHAT_CHOOSE)
            .children(self.team.as_ref().map(|team| {
                Select::new(&team.state)
                    .placeholder(labels::NEW_CHAT_CHOOSE)
                    .disabled(self.busy)
            }))
            .when(self.team.is_none(), |form| form.child(labels::NEW_CHAT_LOADING))
            .when(self.catalog_error, |form| form.child(labels::NEW_CHAT_CATALOG_FAILED))
            .when(self.custom_provider, |form| {
                form.child(
                    Select::new(&self.provider.state)
                        .placeholder(labels::NEW_CHAT_PROVIDER)
                        .disabled(self.busy),
                )
            })
            .when(self.loading_options, |form| form.child(labels::NEW_CHAT_LOADING))
            .when(self.options_error, |form| form.child(labels::NEW_CHAT_OPTIONS_FAILED));
        if self.launch.is_some() {
            form = form.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(labels::NEW_CHAT_SETTINGS)
                    .child(Input::new(&self.name).disabled(self.busy))
                    .child(
                        Select::new(&self.project.state)
                            .placeholder(labels::NEW_CHAT_PROJECT)
                            .disabled(self.busy || self.directory_pending),
                    )
                    .child(
                        Button::new("new-chat-directory")
                            .outline()
                            .label(labels::NEW_CHAT_DIRECTORY)
                            .disabled(self.busy || self.directory_pending)
                            .on_click(cx.listener(|this, _, _, cx| this.choose_directory(cx))),
                    )
                    .children(match &self.location {
                        Some(Location::Directory(path)) => Some(path.display().to_string()),
                        _ => None,
                    })
                    .children(self.options.iter().map(|(name, option)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(name.clone())
                            .child(Select::new(&option.state).disabled(self.busy))
                    })),
            );
        }
        form.children(self.launch_error.clone()).child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("new-chat-cancel")
                        .ghost()
                        .label(labels::NEW_CHAT_CANCEL)
                        .disabled(self.busy)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("new-chat-start")
                        .primary()
                        .label(if self.busy {
                            labels::NEW_CHAT_STARTING
                        } else {
                            labels::NEW_CHAT_START
                        })
                        .disabled(
                            self.busy || self.directory_pending || self.launch.is_none() || self.location.is_none(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                ),
        )
    }
}

fn picker(
    choices: Vec<OptionChoice>,
    current: Option<&str>,
    window: &mut Window,
    cx: &mut Context<NewChat>,
    select: impl Fn(&mut NewChat, String, &mut Context<NewChat>) + 'static,
) -> Picker {
    let state = cx.new(|cx| SelectState::new(SearchableVec::new(choices), None, window, cx).searchable(true));
    if let Some(value) = current {
        state.update(cx, |state, cx| state.set_selected_value(&value.to_owned(), window, cx));
    }
    let events = cx.subscribe(&state, move |this, _, event: &SelectEvent<Choices>, cx| {
        if let SelectEvent::Confirm(Some(value)) = event {
            select(this, value.clone(), cx);
        }
    });
    Picker { state, _events: events }
}

fn provider_name(provider: &str) -> String {
    acp_registry::display_name(provider)
        .map(crate::labels::providers::provider_name)
        .unwrap_or_else(|| provider.to_owned())
}

async fn provider_config(bus: BusRpcContext, provider: &str) -> Result<ProviderConfig, ()> {
    let request = json!({"providerName": provider});
    let read = |value: Value| {
        serde_json::from_value::<ProviderConfigReply>(value)
            .map(|reply| reply.config)
            .map_err(|_| ())
    };
    let config = read(provider_call(bus.clone(), "discuss.getProviderConfig", request.clone()).await?)?;
    if config.options_discovered {
        return Ok(config);
    }
    provider_call(bus.clone(), "discuss.refreshProviderConfig", request.clone()).await?;
    read(provider_call(bus, "discuss.getProviderConfig", request).await?)
}

async fn provider_call(bus: BusRpcContext, operation: &str, input: Value) -> Result<Value, ()> {
    let descriptor = discuss_operation_descriptors_with_root_error::<YachError>()
        .into_iter()
        .find(|descriptor| descriptor.qualified_operation == operation)
        .ok_or(())?;
    (descriptor.dispatch)(bus, input).await.map_err(|_| ())
}

async fn start_project(
    bus: &BusRpcContext,
    store: &Store,
    project_id: String,
    creation_key: String,
    title: String,
    chat: NewChatLaunch,
) -> Result<DiscussSessionId, String> {
    let ticket_id = dispatch_create_just_do_it(
        bus,
        CreateJustDoItInput {
            project_id,
            title,
            creation_key: Some(creation_key),
            work_instruction: None,
            chat: Some(chat),
        },
    )
    .await
    .map_err(|error| error.to_string())?
    .ticket
    .id;
    let mut changes = store.subscribe();
    dispatch_launch_current_stage(
        bus,
        LaunchCurrentStageInput {
            ticket_id: ticket_id.clone(),
        },
    )
    .await
    .map_err(|error| error.to_string())?;
    let detail = store
        .fresh_ticket_detail(&ticket_id)
        .await
        .map_err(|error| error.to_string())?;
    if let Some(id) = detail.view.ticket.current_interactive_session() {
        return Ok(id);
    }
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Some(id) = store
                .ticket(&ticket_id)
                .and_then(|ticket| ticket.view.ticket.current_interactive_session())
            {
                return Some(id);
            }
            if matches!(
                changes.recv().await,
                Err(tokio::sync::broadcast::error::RecvError::Closed)
            ) {
                return None;
            }
        }
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(|| labels::NEW_CHAT_WAIT_FAILED.to_owned())
}
