use std::sync::Arc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, IntoElement, Render, Subscription, Window, div, px, rems};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    input::{Input, InputEvent, InputState},
};
use serde_json::{Map, Value, json};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use super::discuss_provider::{ProviderEditEvent, ProviderEditor};
use aves::{
    bus::BusRpcContext,
    config::{SaveConfigSectionInput, dispatch_save_config_section},
};
use corv::{
    DiscussSettings, ListProvidersInput, ProviderRuntimeState, ProviderRuntimeStatus, RemoveProviderInput,
    StartProviderInput, StopProviderInput, dispatch_list_providers, dispatch_remove_provider, dispatch_start_provider,
    dispatch_stop_provider,
};

use crate::settings::{
    edit::{
        ApplyBehavior, CommitTrigger, EditFeedback, EditSnapshot, InputValidity, LiveEditController, SaveFuture,
        read_section,
    },
    pages::types::{AreaView, action, hint, preference_row},
};
use hades::utils::acp_registry;
use hades::utils::error::YachError;
use {
    crate::application::theme::ticket_heading, crate::components::Button, crate::components::ProviderMark,
    crate::labels::discuss_settings as labels,
};

const SECTION: &str = "discuss";

enum LoadState {
    Loading,
    Failed(Arc<YachError>),
    Ready,
}

struct DiscussArea {
    load: LoadState,
    settings_cache: Option<DiscussSettings>,
    workspace: Option<Arc<LiveEditController<Option<String>>>>,
    workspace_state: Option<watch::Receiver<EditSnapshot<Option<String>>>>,
    workspace_input: Option<Entity<InputState>>,
    _workspace_subscription: Option<Subscription>,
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
    _provider_editor_subscription: Option<Subscription>,
    runtime: Handle,
    context: BusRpcContext,
}

impl DiscussArea {
    fn new(runtime: &Handle, context: BusRpcContext, cx: &mut Context<Self>) -> Self {
        let mut area = Self {
            load: LoadState::Loading,
            settings_cache: None,
            workspace: None,
            workspace_state: None,
            workspace_input: None,
            _workspace_subscription: None,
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
            _provider_editor_subscription: None,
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
                        Ok(settings) => this.start_editing(settings, cx),
                        Err(error) => this.load = LoadState::Failed(Arc::new(error)),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        self.refresh_providers(cx);
    }

    fn start_editing(&mut self, settings: DiscussSettings, cx: &mut Context<Self>) {
        self.settings_cache = Some(settings.clone());
        let workspace_context = self.context.clone();
        let workspace = Arc::new(LiveEditController::new(
            &self.runtime,
            settings
                .agents_workspace
                .map(|path| path.to_string_lossy().into_owned()),
            CommitTrigger::Blur,
            ApplyBehavior::Live,
            patch_saver::<Option<String>>(workspace_context, "agents_workspace", |value| {
                value.map_or(Value::Null, |path| json!(path))
            }),
        ));
        self.observe_edits(workspace.subscribe(), cx);
        self.workspace_state = Some(workspace.subscribe());
        self.workspace = Some(workspace);
        self.load = LoadState::Ready;
    }

    fn observe_edits<T: Clone + Send + Sync + 'static>(
        &self,
        mut state: watch::Receiver<EditSnapshot<T>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |weak, app| {
            while state.changed().await.is_ok() {
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();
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
            if registry.await.is_ok_and(|loaded| loaded.is_ok()) {
                let _ = weak.update(app, |_, cx| cx.notify());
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
                cx.notify();
            }
        });
        self.provider_editor = Some(editor);
        self._provider_editor_subscription = Some(subscription);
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

    fn workspace_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<InputState>> {
        if self.workspace_input.is_none() {
            let value = self
                .workspace_state
                .as_ref()?
                .borrow()
                .persisted
                .clone()
                .unwrap_or_default();
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(value, window, cx);
                state
            });
            let subscription = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur) {
                    if let Some(edit) = &this.workspace {
                        let value = input.read(cx).value().to_string();
                        edit.on_blur((!value.is_empty()).then_some(value));
                    }
                    cx.notify();
                }
            });
            self.workspace_input = Some(input.clone());
            self._workspace_subscription = Some(subscription);
        }
        self.workspace_input.clone()
    }

    fn render_edit_feedback<T: Clone>(
        snapshot: &EditSnapshot<T>,
        field: &'static str,
        retry: impl Fn(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = match snapshot.feedback {
            EditFeedback::Pending => Some(labels::PENDING),
            EditFeedback::Failed => None,
            EditFeedback::AwaitingRuntime | EditFeedback::SavedButNotReapplied => Some(labels::DISCUSS_SAVED),
            _ => None,
        };
        let mut row = div().text_size(rems(0.875));
        if let Some(text) = text {
            row = row.child(text);
        }
        if snapshot.validity == InputValidity::Invalid {
            row = row.child(labels::INVALID_SETTING);
        }
        if snapshot.feedback == EditFeedback::Failed {
            if let Some(error) = &snapshot.failure {
                row = row.child(error.to_string());
            }
            row = row.child(
                Button::new(labels::field_retry_id(field))
                    .label(labels::RETRY)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        retry(this);
                        cx.notify();
                    })),
            );
        }
        row.into_any_element()
    }
}

fn patch_saver<T>(
    context: BusRpcContext,
    key: &'static str,
    encode: impl Fn(T) -> Value + Send + Sync + 'static,
) -> impl Fn(T) -> SaveFuture + Send + Sync + 'static
where
    T: Send + 'static,
{
    let encode = Arc::new(encode);
    move |value| {
        let context = context.clone();
        let encode = encode.clone();
        Box::pin(async move {
            dispatch_save_config_section(&context, single_field_patch(key, encode(value)))
                .await
                .map_err(YachError::from)?;
            Ok(())
        })
    }
}

fn single_field_patch(key: &str, value: Value) -> SaveConfigSectionInput {
    let mut fields = Map::new();
    fields.insert(key.to_owned(), value);
    SaveConfigSectionInput {
        section: SECTION.to_owned(),
        value: Value::Object(fields),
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
        let workspace = self.workspace_input(window, cx);
        let workspace_state = self
            .workspace_state
            .as_ref()
            .map(|state| state.borrow().clone());
        let mut root = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(ticket_heading(labels::PREFERENCES_GROUP))
            .children(workspace.map(|input| {
                preference_row(
                    labels::WORKSPACE,
                    Some(labels::PREFERENCES_NOT_LIVE),
                    Input::new(&input)
                        .aria_label(labels::WORKSPACE)
                        .w(px(320.0)),
                    cx,
                )
            }));
        if let Some(state) = workspace_state {
            root = root.child(Self::render_edit_feedback(
                &state,
                "agents-workspace",
                |this| {
                    if let Some(edit) = &this.workspace {
                        edit.retry()
                    }
                },
                cx,
            ));
        }
        root = root.child(div().flex().flex_row().items_center().justify_between().gap(px(16.0)).child(ticket_heading(labels::PROVIDERS)).child(Button::new("discuss-provider-add").label(labels::ADD_PROVIDER).on_click(cx.listener(|this, _, _, cx| {
            let value = json!({"type":"stdio","name":"","command":"","args":[],"env":[],"meta":null,"default_session_config":null,"application_mcp_enabled":false,"workspace_copy_sources":null});
            this.open_provider_editor(String::new(), value, cx);
            cx.notify();
        }))));
        if let Some(editor) = &self.provider_editor {
            let editor_view: AreaView = editor.clone().into();
            root = root.child(
                div()
                    .w_full()
                    .p(px(16.0))
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(editor_view),
            );
        }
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
            let mut row = div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(ProviderMark::new(
                    acp_registry::icon(&name),
                    acp_registry::display_name(&name)
                        .map(crate::labels::providers::provider_name)
                        .unwrap_or_else(|| name.clone()),
                ))
                .child(labels::provider_status(status));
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
                row = row.child(
                    action(
                        Button::new(labels::provider_control_id(&name, "runtime"))
                            .label(if stopped { labels::START } else { labels::STOP })
                            .disabled(
                                self.provider_error.is_some() || self.lifecycle_in_flight || self.removal_in_flight,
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
                        Button::new(labels::provider_control_id(&name, "edit"))
                            .label(labels::EDIT_PROVIDER)
                            .disabled(self.lifecycle_in_flight)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(value) = this
                                    .settings_cache
                                    .as_ref()
                                    .and_then(|settings| settings.agents.get(&edit_name))
                                    .and_then(|provider| serde_json::to_value(provider).ok())
                                {
                                    this.open_provider_editor(edit_name.clone(), value, cx);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(labels::provider_control_id(&name, "remove"))
                            .label(labels::REMOVE_PROVIDER)
                            .disabled(self.lifecycle_in_flight)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.stopping = None;
                                this.removing = Some(remove_name.clone());
                                cx.notify();
                            })),
                    ),
                );
            }
            root = root.child(row);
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
pub(super) fn view(cx: &mut App, runtime: &Handle, context: BusRpcContext) -> AreaView {
    cx.new(|cx| DiscussArea::new(runtime, context, cx)).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_patch_preserves_clear_and_path_values() {
        let cleared = single_field_patch("agents_workspace", Value::Null);
        assert_eq!(cleared.section, SECTION);
        assert_eq!(cleared.value, json!({"agents_workspace": null}));

        let path = single_field_patch("agents_workspace", json!("/home/user/workspace"));
        assert_eq!(path.value, json!({"agents_workspace": "/home/user/workspace"}));
    }
}
