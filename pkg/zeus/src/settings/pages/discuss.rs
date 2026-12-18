use std::{rc::Rc, sync::Arc};

use aves::bus::BusRpcContext;
use corv::{
    DiscussSessionInfo, DiscussSettings, ProviderRuntimeState, ProviderRuntimeStatus, RemoveProviderInput,
    StartProviderInput, StopProviderInput, dispatch_remove_provider, dispatch_start_provider, dispatch_stop_provider,
};
use gpui::prelude::*;
use gpui::{App, Context, Entity, Render, Subscription, Task, Window, div};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::ButtonVariants as _,
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use hades::utils::acp_registry::{self, Availability, Registry};
use hermes::{DiscussBridge, Store, shared};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use super::discuss_provider::{HarnessServices, ProviderEditEvent, ProviderEditor, discovered_provider};
use super::harness_rows::{HarnessRowProps, RowConfirm, render_harness_row, working_chats};
use super::types::{AreaView, hint, labeled};
use crate::components::{Button, layout, model_menu::OptionChoice, rail::RailRow};
use crate::labels::{discuss_settings as labels, harness_list as list, plugin_manage as plugin_labels};
use crate::settings::edit::read_section;

const SECTION: &str = "discuss";

#[derive(Clone, PartialEq)]
enum Choice {
    Catalog(String),
    Custom,
}
type CatalogSelect = SelectState<SearchableVec<OptionChoice<Choice>>>;
type RetryCallback = Rc<dyn Fn(&mut Window, &mut App)>;

struct DiscussArea {
    runtime: Handle,
    context: BusRpcContext,
    store: Store,
    bridge: DiscussBridge,
    services: HarnessServices,
    settings: Option<DiscussSettings>,
    load_error: bool,
    sessions: Option<Vec<DiscussSessionInfo>>,
    registry: Option<Arc<Registry>>,
    catalog: Option<(Entity<CatalogSelect>, Subscription)>,
    catalog_feedback: Option<&'static str>,
    adding: bool,
    expanded: Option<String>,
    confirm: Option<(String, RowConfirm)>,
    editor: Option<Entity<ProviderEditor>>,
    editor_subscription: Option<Subscription>,
    busy: bool,
    error: Option<String>,
    failed_start: Option<(String, String)>,
    plugins: Entity<super::plugins::PluginsSection>,
    _registry_watch: Task<()>,
    _bridge_watch: Task<()>,
    _sessions_watch: Option<Subscription>,
}

impl DiscussArea {
    fn new(
        domains: &crate::application::shell::services::DomainServices,
        bridge: &DiscussBridge,
        cx: &mut Context<Self>,
    ) -> Self {
        let runtime = domains.runtime.clone();
        let context = domains.requests.clone();
        let plugins = super::plugins::view(cx, &runtime, context.clone(), bridge.plugins());
        let mut area = Self {
            runtime,
            context,
            store: domains.store.clone(),
            bridge: bridge.clone(),
            services: HarnessServices {
                discuss: domains.discuss.clone(),
                provider_config: domains.provider_config.clone(),
            },
            settings: None,
            load_error: false,
            sessions: None,
            registry: None,
            catalog: None,
            catalog_feedback: None,
            adding: false,
            expanded: None,
            confirm: None,
            editor: None,
            editor_subscription: None,
            busy: false,
            error: None,
            failed_start: None,
            plugins,
            _registry_watch: crate::utils::bus_watch::follow_acp_registry(cx, |this: &mut Self, registry| {
                this.registry = Some(registry);
                this.catalog = None;
            }),
            _bridge_watch: crate::utils::bus_watch::watch_bridge_with(bridge, cx, |this: &mut Self, cx| {
                this.sync_editor(cx);
                cx.notify();
            }),
            _sessions_watch: crate::components::project_store::ProjectStore::watch_sessions(
                cx,
                |this: &mut Self, cx| this.load_sessions(cx),
            ),
        };
        area.load(cx);
        area.load_sessions(cx);
        area
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let context = self.context.clone();
        let task = self
            .runtime
            .spawn(async move { read_section::<DiscussSettings>(&context, SECTION).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(Ok(settings)) => {
                        this.settings = Some(settings);
                        this.load_error = false;
                        this.catalog = None;
                    }
                    _ => this.load_error = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_sessions(&mut self, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let task = self
            .runtime
            .spawn(async move { shared::sessions().ask(&store).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.sessions = result
                    .ok()
                    .and_then(Result::ok)
                    .map(|output| output.sessions.clone());
                cx.notify();
            });
        })
        .detach();
    }

    fn runtime_state(&self, name: &str) -> Option<ProviderRuntimeState> {
        self.bridge
            .installed_providers()?
            .into_iter()
            .find(|state| state.provider_name == name)
    }

    fn sync_editor(&mut self, cx: &mut Context<Self>) {
        let (Some(name), Some(editor)) = (&self.expanded, &self.editor) else {
            return;
        };
        let state = self.runtime_state(name);
        let running = state
            .as_ref()
            .is_some_and(|state| matches!(state.status, ProviderRuntimeStatus::Running));
        let failure = state
            .and_then(|state| state.last_failure.map(|failure| failure.message))
            .or_else(|| {
                self.failed_start
                    .as_ref()
                    .filter(|(id, _)| id == name)
                    .map(|(_, error)| error.clone())
            });
        let owner = cx.weak_entity();
        let name = name.clone();
        let retry: RetryCallback = Rc::new(move |_, cx| {
            let _ = owner.update(cx, |this, cx| this.set_running(name.clone(), true, cx));
        });
        editor.update(cx, |editor, cx| {
            editor.set_running(running, cx);
            editor.set_start_failure(failure, Some(retry), cx);
        });
    }

    fn open_editor(&mut self, name: String, value: Value, running: bool, cx: &mut Context<Self>) {
        let editor = crate::settings::build_provider_editor_with_services(
            cx,
            name,
            value,
            &self.runtime,
            self.context.clone(),
            self.services.clone(),
            running,
        );
        self.editor_subscription = Some(cx.subscribe(&editor, |this, _, event: &ProviderEditEvent, cx| {
            let ProviderEditEvent::Saved {
                provider_name,
                settings,
                ..
            } = event;
            this.settings = Some(settings.clone());
            if this.adding {
                this.adding = false;
                this.expanded = Some(provider_name.clone());
            }
            this.catalog = None;
            cx.notify();
        }));
        self.editor = Some(editor);
        self.sync_editor(cx);
    }

    fn expand(&mut self, name: String, cx: &mut Context<Self>) {
        if self.busy
            || self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.read(cx).is_saving())
        {
            return;
        }
        if self.expanded.as_ref() == Some(&name) {
            self.expanded = None;
            self.editor = None;
            self.editor_subscription = None;
        } else if let Some(value) = self
            .settings
            .as_ref()
            .and_then(|s| s.agents.get(&name))
            .and_then(|p| serde_json::to_value(p).ok())
        {
            self.adding = false;
            let running = self
                .runtime_state(&name)
                .is_some_and(|s| matches!(s.status, ProviderRuntimeStatus::Running));
            self.expanded = Some(name.clone());
            self.open_editor(name, value, running, cx);
        }
        cx.notify();
    }

    fn choose(&mut self, choice: &Choice, cx: &mut Context<Self>) {
        if self.busy
            || self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.read(cx).is_saving())
        {
            return;
        }
        self.catalog_feedback = None;
        match choice {
            Choice::Custom => self.open_editor(
                String::new(),
                json!({"type":"stdio","name":"","command":"","args":[],"env":[],"application_mcp_enabled":false}),
                false,
                cx,
            ),
            Choice::Catalog(id) => {
                let launch = self
                    .registry
                    .as_ref()
                    .and_then(|r| r.agent(id))
                    .and_then(|entry| match &entry.availability {
                        Availability::Launchable { launch, .. } => Some(launch),
                        _ => None,
                    });
                if let Some(value) = launch.and_then(|launch| serde_json::to_value(discovered_provider(launch)).ok()) {
                    self.open_editor(id.clone(), value, false, cx);
                } else {
                    self.catalog_feedback = Some(labels::CATALOG_NOT_LAUNCHABLE);
                }
            }
        }
        cx.notify();
    }

    fn catalog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<CatalogSelect> {
        if let Some((select, _)) = &self.catalog {
            return select.clone();
        }
        let mut choices: Vec<_> = self
            .registry
            .iter()
            .flat_map(|r| r.agents())
            .filter(|entry| {
                !self
                    .settings
                    .as_ref()
                    .is_some_and(|s| s.agents.contains_key(&entry.id))
            })
            .map(|entry| OptionChoice {
                value: Choice::Catalog(entry.id.clone()),
                label: acp_registry::display_name(&entry.id)
                    .map(crate::labels::providers::provider_name)
                    .unwrap_or_else(|| entry.id.clone())
                    .into(),
            })
            .collect();
        choices.push(OptionChoice {
            value: Choice::Custom,
            label: labels::CUSTOM_PROVIDER.into(),
        });
        let select = cx.new(|cx| SelectState::new(SearchableVec::new(choices), None, window, cx).searchable(true));
        let subscription = cx.subscribe(&select, |this, _, event, cx| {
            if let SelectEvent::Confirm(Some(choice)) = event {
                this.choose(choice, cx);
            }
        });
        self.catalog = Some((select.clone(), subscription));
        select
    }

    fn set_running(&mut self, name: String, running: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !running && self.sessions.is_none() {
            self.error = Some(labels::PROVIDER_LIST_FAILED.to_owned());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        self.failed_start = None;
        let context = self.context.clone();
        let requested = name.clone();
        let task = self.runtime.spawn(async move {
            if running {
                dispatch_start_provider(&context, StartProviderInput { provider_name: name })
                    .await
                    .map(|_| ())
            } else {
                dispatch_stop_provider(&context, StopProviderInput { provider_name: name })
                    .await
                    .map(|_| ())
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                this.error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(error.to_string()),
                    Err(error) => Some(error.to_string()),
                };
                if running && let Some(error) = &this.error {
                    this.failed_start = Some((requested, error.clone()));
                }
                this.sync_editor(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, name: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let context = self.context.clone();
        let task = self.runtime.spawn(async move {
            dispatch_remove_provider(&context, RemoveProviderInput { provider_name: name }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(_)) => {
                        this.expanded = None;
                        this.editor = None;
                        this.editor_subscription = None;
                        this.load(cx);
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string()),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn row(
        &self,
        name: &str,
        value: &corv::AcpProvider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let name = name.to_owned();
        let state = self.runtime_state(&name);
        let command = serde_json::to_value(value)
            .ok()
            .and_then(|value| {
                value
                    .get("command")
                    .or_else(|| value.get("url"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        let owner = cx.weak_entity();
        let id = name.clone();
        let on_toggle = Rc::new(move |running, _: &mut Window, cx: &mut App| {
            let _ = owner.update(cx, |this, cx| this.set_running(id.clone(), running, cx));
        });
        let owner = cx.weak_entity();
        let id = name.clone();
        let on_retry = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = owner.update(cx, |this, cx| this.set_running(id.clone(), true, cx));
        });
        let owner = cx.weak_entity();
        let id = name.clone();
        let on_remove = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = owner.update(cx, |this, cx| this.remove(id.clone(), cx));
        });
        let owner = cx.weak_entity();
        let id = name.clone();
        let on_expand = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = owner.update(cx, |this, cx| this.expand(id.clone(), cx));
        });
        let owner = cx.weak_entity();
        let id = name.clone();
        let on_confirm = Rc::new(move |confirm: Option<RowConfirm>, _: &mut Window, cx: &mut App| {
            let _ = owner.update(cx, |this, cx| {
                this.confirm = confirm.map(|confirm| (id.clone(), confirm));
                cx.notify();
            });
        });
        let expanded = self.expanded.as_ref() == Some(&name);
        let panel = if expanded {
            self.editor.clone().map(|editor| {
                div()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(editor)
                    .into_any_element()
            })
        } else {
            None
        };
        render_harness_row(
            HarnessRowProps {
                name: name.clone(),
                command,
                state,
                working_chats: self
                    .sessions
                    .as_deref()
                    .map_or(0, |sessions| working_chats(sessions, &name)),
                expanded,
                confirm: self
                    .confirm
                    .as_ref()
                    .filter(|(id, _)| id == &name)
                    .map(|(_, confirm)| *confirm),
                on_toggle,
                on_retry,
                on_remove,
                on_expand,
                on_confirm,
            },
            panel,
            window,
            cx,
        )
        .into_any_element()
    }
}

impl Render for DiscussArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col();
        if self.load_error {
            body = body.child(labels::LOAD_FAILED).child(
                Button::new("harness-load-retry")
                    .text()
                    .label(labels::LOAD_RETRY)
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            );
        }
        if let Some(settings) = &self.settings {
            let mut names: Vec<_> = settings.agents.keys().collect();
            names.sort();
            for name in names {
                if let Some(value) = settings.agents.get(name) {
                    body = body.child(self.row(name, value, window, cx));
                }
            }
        } else if !self.load_error {
            body = body.child(labels::LOADING);
        }
        if let Some(error) = &self.error {
            body = body.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        if self.adding {
            let select = self.catalog(window, cx);
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(list::NEW_HARNESS)
                    .child(labeled(
                        labels::ADD_FROM_CATALOG,
                        Select::new(&select).placeholder(labels::SELECT_PROVIDER),
                        cx,
                    ))
                    .children(
                        self.registry
                            .is_none()
                            .then(|| hint(labels::CATALOG_UNAVAILABLE, cx)),
                    )
                    .children(self.catalog_feedback.map(|message| hint(message, cx)))
                    .children(self.editor.clone())
                    .child(
                        Button::new("harness-add-cancel")
                            .text()
                            .label(list::CANCEL)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.adding = false;
                                this.editor = None;
                                this.editor_subscription = None;
                                cx.notify();
                            })),
                    ),
            );
        } else {
            body = body.child(
                RailRow::new(
                    "harness-add",
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(IconName::Plus).small())
                        .child(list::ADD_HARNESS),
                )
                .opens()
                .render(cx)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.adding = true;
                    this.expanded = None;
                    this.editor = None;
                    this.editor_subscription = None;
                    cx.notify();
                })),
            );
        }
        layout::settings_page(
            [
                layout::settings_section(
                    list::HARNESSES_TITLE,
                    Some(list::HARNESSES_DESCRIPTION.into()),
                    body,
                    cx,
                ),
                layout::settings_section(
                    plugin_labels::PLUGINS_TITLE,
                    Some(plugin_labels::PLUGINS_DESCRIPTION.into()),
                    self.plugins.clone(),
                    cx,
                ),
            ],
            cx,
        )
    }
}

pub(in crate::settings) fn view(
    cx: &mut App,
    domains: &crate::application::shell::services::DomainServices,
    bridge: &DiscussBridge,
) -> AreaView {
    cx.new(|cx| DiscussArea::new(domains, bridge, cx)).into()
}
