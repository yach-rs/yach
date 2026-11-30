use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Context, Div, Entity, IntoElement, Render, Subscription, Task, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use serde_json::{Value, json};
use tokio::{runtime::Handle, sync::oneshot};

use super::discuss_provider::{ProviderEditEvent, ProviderEditor, discovered_provider};
use aves::bus::BusRpcContext;
use corv::{
    DiscussSettings, ListProvidersInput, ProviderRuntimeState, ProviderRuntimeStatus, RemoveProviderInput,
    StartProviderInput, StopProviderInput, dispatch_list_providers, dispatch_remove_provider, dispatch_start_provider,
    dispatch_stop_provider,
};

use crate::components::{layout, model_menu::OptionChoice};
use crate::settings::{
    edit::read_section,
    pages::types::{AreaView, action, hint, labeled},
};
use hades::utils::acp_registry;
use hades::utils::error::YachError;
use {crate::components::Button, crate::components::ProviderMark, crate::labels::discuss_settings as labels};

const SECTION: &str = "discuss";

enum LoadState {
    Loading,
    Failed(Arc<YachError>),
    Ready,
}

#[derive(Clone, PartialEq)]
enum ProviderChoice {
    Catalog(String),
    Custom,
}

type CatalogSelect = SelectState<SearchableVec<OptionChoice<ProviderChoice>>>;

struct DiscussArea {
    load: LoadState,
    settings_cache: Option<DiscussSettings>,
    providers: Vec<ProviderRuntimeState>,
    provider_error: Option<Arc<YachError>>,
    provider_generation: u64,
    stopping: Option<String>,
    lifecycle_in_flight: bool,
    lifecycle_error: Option<(String, Arc<YachError>)>,
    removing: Option<String>,
    removal_in_flight: bool,
    removal_generation: u64,
    action_error: Option<Arc<YachError>>,
    warnings: Vec<String>,
    provider_editor: Option<Entity<ProviderEditor>>,
    editing_installed: Option<String>,
    registry: Option<Arc<acp_registry::Registry>>,
    catalog: Option<(Entity<CatalogSelect>, Subscription)>,
    catalog_feedback: Option<&'static str>,
    _provider_editor_subscription: Option<Subscription>,
    _acp_registry: Task<()>,
    runtime: Handle,
    context: BusRpcContext,
}

impl DiscussArea {
    fn new(runtime: &Handle, context: BusRpcContext, cx: &mut Context<Self>) -> Self {
        let mut area = Self {
            load: LoadState::Loading,
            settings_cache: None,
            providers: Vec::new(),
            provider_error: None,
            provider_generation: 0,
            stopping: None,
            lifecycle_in_flight: false,
            lifecycle_error: None,
            removing: None,
            removal_in_flight: false,
            removal_generation: 0,
            action_error: None,
            warnings: Vec::new(),
            provider_editor: None,
            editing_installed: None,
            registry: None,
            catalog: None,
            catalog_feedback: None,
            _provider_editor_subscription: None,
            _acp_registry: crate::utils::bus_watch::follow_acp_registry(cx, |this, registry| {
                this.registry = Some(registry);
                this.catalog = None;
            }),
            runtime: runtime.clone(),
            context,
        };
        area.load_settings(cx);
        area
    }

    fn load_settings(&mut self, cx: &mut Context<Self>) {
        self.load = LoadState::Loading;
        let context = self.context.clone();
        let runtime = self.runtime.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = tx.send(read_section::<DiscussSettings>(&context, SECTION).await);
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    match result {
                        Ok(settings) => {
                            this.settings_cache = Some(settings);
                            this.catalog = None;
                            this.load = LoadState::Ready;
                        }
                        Err(error) => this.load = LoadState::Failed(Arc::new(error)),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        self.refresh_providers(cx);
    }

    fn refresh_providers(&mut self, cx: &mut Context<Self>) {
        self.provider_generation = self.provider_generation.wrapping_add(1);
        let generation = self.provider_generation;
        let context = self.context.clone();
        let runtime = self.runtime.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = tx.send(dispatch_list_providers(&context, ListProvidersInput {}).await);
        });
        // Rows render with bundled marks at once; registry marks appear when the cached registry is read.
        let registry = runtime.spawn(acp_registry::load());
        cx.spawn(async move |weak, app| {
            if let Ok(Ok(registry)) = registry.await {
                let _ = weak.update(app, |this, cx| {
                    this.registry = Some(registry);
                    this.catalog = None;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.spawn(async move |weak, app| {
            if let Ok(result) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    if this.provider_generation != generation {
                        return;
                    }
                    match result {
                        Ok(output) => {
                            this.providers = output.providers;
                            this.provider_error = None;
                        }
                        Err(error) => this.provider_error = Some(Arc::new(error.into())),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn open_provider_editor(&mut self, name: String, value: Value, cx: &mut Context<Self>) {
        let editor = super::discuss_provider::view(cx, name, value, &self.runtime, self.context.clone());
        let subscription = cx.subscribe(&editor, |this, _, event: &ProviderEditEvent, cx| match event {
            ProviderEditEvent::Saved {
                settings, providers, ..
            } => {
                this.provider_generation = this.provider_generation.wrapping_add(1);
                this.settings_cache = Some(settings.clone());
                this.providers = providers.clone();
                this.provider_error = None;
                this.close_editor();
                cx.notify();
            }
        });
        self.provider_editor = Some(editor);
        self._provider_editor_subscription = Some(subscription);
    }

    fn close_editor(&mut self) {
        self.provider_editor = None;
        self._provider_editor_subscription = None;
        self.editing_installed = None;
        self.catalog = None;
        self.catalog_feedback = None;
    }

    fn choose_provider(&mut self, choice: &ProviderChoice, cx: &mut Context<Self>) {
        if self.editor_busy(cx) || self.lifecycle_in_flight || self.removal_in_flight {
            return;
        }
        self.provider_editor = None;
        self._provider_editor_subscription = None;
        self.editing_installed = None;
        self.catalog_feedback = None;
        match choice {
            ProviderChoice::Custom => self.open_provider_editor(
                String::new(),
                json!({"name":"","command":"","args":[],"env":[],"application_mcp_enabled":false}),
                cx,
            ),
            ProviderChoice::Catalog(id) => {
                let entry = self
                    .registry
                    .as_ref()
                    .and_then(|registry| registry.agent(id));
                let Some(acp_registry::Availability::Launchable { launch, .. }) =
                    entry.map(|entry| &entry.availability)
                else {
                    self.catalog_feedback = Some(labels::CATALOG_NOT_LAUNCHABLE);
                    cx.notify();
                    return;
                };
                match serde_json::to_value(discovered_provider(launch)) {
                    Ok(value) => self.open_provider_editor(id.clone(), value, cx),
                    Err(_) => self.catalog_feedback = Some(labels::PROVIDER_DEFINITION_INVALID),
                }
            }
        }
        cx.notify();
    }

    fn catalog_select(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<CatalogSelect> {
        if let Some((select, _)) = &self.catalog {
            return select.clone();
        }
        let mut choices: Vec<_> = self
            .registry
            .iter()
            .flat_map(|registry| registry.agents())
            .filter(|entry| {
                !self
                    .settings_cache
                    .as_ref()
                    .is_some_and(|settings| settings.agents.contains_key(&entry.id))
            })
            .map(|entry| OptionChoice {
                value: ProviderChoice::Catalog(entry.id.clone()),
                label: acp_registry::display_name(&entry.id)
                    .map(crate::labels::providers::provider_name)
                    .unwrap_or_else(|| entry.id.clone())
                    .into(),
            })
            .collect();
        choices.push(OptionChoice {
            value: ProviderChoice::Custom,
            label: labels::CUSTOM_PROVIDER.into(),
        });
        let select = cx.new(|cx| SelectState::new(SearchableVec::new(choices), None, window, cx).searchable(true));
        let subscription = cx.subscribe(&select, |this, _, event, cx| {
            if let SelectEvent::Confirm(Some(choice)) = event {
                this.choose_provider(choice, cx);
            }
        });
        self.catalog = Some((select.clone(), subscription));
        select
    }

    fn set_provider_running(&mut self, name: String, running: bool, cx: &mut Context<Self>) {
        if self.lifecycle_in_flight || self.removal_in_flight || self.provider_error.is_some() {
            return;
        }
        self.stopping = None;
        self.lifecycle_in_flight = true;
        self.lifecycle_error = None;
        self.provider_generation = self.provider_generation.wrapping_add(1);
        let generation = self.provider_generation;
        let context = self.context.clone();
        let provider_name = name.clone();
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let result = if running {
                dispatch_start_provider(&context, StartProviderInput { provider_name }).await
            } else {
                dispatch_stop_provider(&context, StopProviderInput { provider_name }).await
            };
            let providers = dispatch_list_providers(&context, ListProvidersInput {}).await;
            let _ = tx.send((result, providers));
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await;
            let _ = weak.update(app, |this, cx| {
                this.lifecycle_in_flight = false;
                match result {
                    Ok((result, providers)) => {
                        this.lifecycle_error = result.err().map(|error| (name, Arc::new(error.into())));
                        if this.provider_generation == generation {
                            match providers {
                                Ok(output) => {
                                    this.providers = output.providers;
                                    this.provider_error = None;
                                }
                                Err(error) => this.provider_error = Some(Arc::new(error.into())),
                            }
                        }
                    }
                    Err(_) => this.refresh_providers(cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove_provider(&mut self, name: String, cx: &mut Context<Self>) {
        if self.removal_in_flight || self.lifecycle_in_flight {
            return;
        }
        self.removal_in_flight = true;
        self.removal_generation = self.removal_generation.wrapping_add(1);
        let removal_generation = self.removal_generation;
        self.provider_generation = self.provider_generation.wrapping_add(1);
        let provider_generation = self.provider_generation;
        self.action_error = None;
        let context = self.context.clone();
        let runtime = self.runtime.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let removal = dispatch_remove_provider(&context, RemoveProviderInput { provider_name: name }).await;
            let section = read_section::<DiscussSettings>(&context, SECTION).await;
            let providers = dispatch_list_providers(&context, ListProvidersInput {}).await;
            let _ = tx.send((removal, section, providers));
        });
        cx.spawn(async move |weak, app| {
            if let Ok((removal, section, providers)) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    if this.removal_generation != removal_generation {
                        return;
                    }
                    this.removal_in_flight = false;
                    match removal {
                        Ok(output) => {
                            this.removing = None;
                            this.close_editor();
                            this.warnings = output
                                .warnings
                                .into_iter()
                                .map(|warning| labels::cleanup_warning(&warning.provider_name, &warning.message))
                                .collect();
                            this.action_error = None;
                        }
                        Err(error) => this.action_error = Some(Arc::new(error.into())),
                    }
                    if this.provider_generation == provider_generation {
                        match section {
                            Ok(settings) => this.settings_cache = Some(settings),
                            Err(error) if this.action_error.is_none() => this.action_error = Some(Arc::new(error)),
                            Err(_) => (),
                        }
                    }
                    if this.provider_generation == provider_generation {
                        match providers {
                            Ok(output) => {
                                this.providers = output.providers;
                                this.provider_error = None;
                            }
                            Err(error) => this.provider_error = Some(Arc::new(error.into())),
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl Render for DiscussArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.load {
            LoadState::Loading => return div().child(labels::LOADING),
            LoadState::Failed(error) => {
                return div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(labels::LOAD_FAILED)
                    .child(error.to_string())
                    .child(
                        Button::new("discuss-load-retry")
                            .label(labels::LOAD_RETRY)
                            .on_click(cx.listener(|this, _, _, cx| this.load_settings(cx))),
                    );
            }
            LoadState::Ready => (),
        }
        let installed = self.installed_providers(cx);
        let catalog = self.catalog_select(window, cx);
        let new_provider = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(labeled(
                labels::ADD_FROM_CATALOG,
                Select::new(&catalog)
                    .placeholder(labels::SELECT_PROVIDER)
                    .disabled(self.editor_busy(cx) || self.lifecycle_in_flight || self.removal_in_flight),
                cx,
            ))
            .children(
                self.registry
                    .is_none()
                    .then(|| hint(labels::CATALOG_UNAVAILABLE, cx)),
            )
            .children(self.catalog_feedback.map(|message| hint(message, cx)))
            .children(
                self.editing_installed
                    .is_none()
                    .then(|| self.editor_panel(cx))
                    .flatten(),
            );
        layout::settings_page(
            [
                layout::settings_section(labels::PROVIDERS, None, installed, cx),
                layout::settings_section(labels::NEW_PROVIDERS, None, new_provider, cx),
            ],
            cx,
        )
    }
}

impl DiscussArea {
    fn editor_busy(&self, cx: &App) -> bool {
        self.provider_editor
            .as_ref()
            .is_some_and(|editor| editor.read(cx).is_saving())
    }

    fn editor_panel(&self, cx: &Context<Self>) -> Option<Div> {
        Some(
            div()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_3()
                .child(self.provider_editor.clone()?)
                .child(action(
                    Button::new("discuss-provider-cancel")
                        .outline()
                        .label(labels::CANCEL)
                        .disabled(self.editor_busy(cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_editor();
                            cx.notify();
                        })),
                )),
        )
    }

    fn installed_providers(&self, cx: &Context<Self>) -> Div {
        let mut root = div().w_full().flex().flex_col().gap_2();
        if let Some(error) = &self.provider_error {
            root = root.child(
                div()
                    .child(labels::PROVIDER_LIST_FAILED)
                    .child(error.to_string())
                    .child(
                        Button::new("discuss-provider-list-retry")
                            .label(labels::LIST_RETRY)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_providers(cx))),
                    ),
            );
        }
        if self.providers.is_empty() && self.provider_error.is_none() {
            root = root.child(hint(labels::NO_PROVIDERS, cx));
        }
        for provider in &self.providers {
            let name = provider.provider_name.clone();
            let status = match provider.status {
                ProviderRuntimeStatus::Running => labels::RUNNING,
                ProviderRuntimeStatus::Starting => labels::STARTING,
                ProviderRuntimeStatus::AutoRestarting => labels::RESTARTING,
                ProviderRuntimeStatus::Stopped => labels::STOPPED,
            };
            let mut row = div().flex().flex_col().gap_2();
            let identity = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(ProviderMark::new(
                    acp_registry::icon(&name),
                    acp_registry::display_name(&name)
                        .map(crate::labels::providers::provider_name)
                        .unwrap_or_else(|| name.clone()),
                ))
                .child(crate::application::theme::mono_text(name.clone()))
                .child(hint(labels::provider_status(status), cx));
            let mut header = div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(identity);
            if let Some(failure) = &provider.last_failure {
                row = row.child(labels::provider_failure(&failure.message));
            }
            if let Some((failed_provider, error)) = &self.lifecycle_error
                && failed_provider == &name
            {
                row = row
                    .child(labels::PROVIDER_LIFECYCLE_FAILED)
                    .child(error.to_string());
            }
            if self.removing.as_deref() == Some(&provider.provider_name) {
                row = row.child(labels::CONFIRM_REMOVE);
                if self.removal_in_flight {
                    row = row.child(labels::PENDING);
                } else {
                    row = row
                        .child(
                            Button::new(labels::provider_control_id(&name, "cancel"))
                                .label(labels::CANCEL)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.removing = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new(labels::provider_control_id(&name, "confirm"))
                                .label(labels::REMOVE)
                                .on_click(cx.listener(move |this, _, _, cx| this.remove_provider(name.clone(), cx))),
                        );
                }
            } else if self.stopping.as_deref() == Some(name.as_str()) {
                row = row.child(labels::CONFIRM_STOP).child(
                    action(
                        Button::new(labels::provider_control_id(&name, "cancel-stop"))
                            .label(labels::CANCEL)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.stopping = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(labels::provider_control_id(&name, "confirm-stop"))
                            .label(labels::STOP_PROVIDER)
                            .disabled(self.provider_error.is_some() || self.removal_in_flight)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_provider_running(name.clone(), false, cx);
                            })),
                    ),
                );
            } else {
                let stopped = matches!(provider.status, ProviderRuntimeStatus::Stopped);
                let runtime_name = name.clone();
                let edit_name = name.clone();
                let remove_name = name.clone();
                let editing = self.editing_installed.as_deref() == Some(name.as_str());
                header = header.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new(labels::provider_control_id(&name, "edit"))
                                .outline()
                                .label(if editing {
                                    labels::CLOSE_PROVIDER
                                } else {
                                    labels::EDIT_PROVIDER
                                })
                                .disabled(self.lifecycle_in_flight || self.editor_busy(cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if editing {
                                        this.close_editor();
                                    } else if let Some(value) = this
                                        .settings_cache
                                        .as_ref()
                                        .and_then(|settings| settings.agents.get(&edit_name))
                                        .and_then(|provider| serde_json::to_value(provider).ok())
                                    {
                                        this.close_editor();
                                        this.editing_installed = Some(edit_name.clone());
                                        this.open_provider_editor(edit_name.clone(), value, cx);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new(labels::provider_control_id(&name, "runtime"))
                                .outline()
                                .label(if stopped { labels::START } else { labels::STOP })
                                .disabled(
                                    self.provider_error.is_some()
                                        || self.lifecycle_in_flight
                                        || self.removal_in_flight
                                        || self.editor_busy(cx),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if stopped {
                                        this.set_provider_running(runtime_name.clone(), true, cx);
                                    } else {
                                        this.removing = None;
                                        this.stopping = Some(runtime_name.clone());
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new(labels::provider_control_id(&name, "remove"))
                                .outline()
                                .label(labels::REMOVE_PROVIDER)
                                .disabled(self.lifecycle_in_flight || self.editor_busy(cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.stopping = None;
                                    this.removing = Some(remove_name.clone());
                                    cx.notify();
                                })),
                        ),
                );
            }
            root = root.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(header)
                    .child(row)
                    .children(
                        self.provider_editor
                            .as_ref()
                            .filter(|_| self.editing_installed.as_deref() == Some(provider.provider_name.as_str()))
                            .and_then(|_| self.editor_panel(cx)),
                    ),
            );
        }
        if let Some(error) = &self.action_error {
            root = root.child(
                div()
                    .child(labels::PROVIDER_REMOVE_FAILED)
                    .child(error.to_string())
                    .when_some(self.removing.clone(), |row, name| {
                        row.child(
                            Button::new(labels::provider_control_id(&name, "retry-remove"))
                                .label(labels::REMOVE_RETRY)
                                .on_click(cx.listener(move |this, _, _, cx| this.remove_provider(name.clone(), cx))),
                        )
                    }),
            );
        }
        for warning in &self.warnings {
            root = root.child(div().child(labels::REMOVAL_WARNINGS).child(warning.clone()));
        }
        root
    }
}

/// Builds the retained Discuss settings view.
pub(in crate::settings) fn view(cx: &mut App, runtime: &Handle, context: BusRpcContext) -> AreaView {
    cx.new(|cx| DiscussArea::new(runtime, context, cx)).into()
}
