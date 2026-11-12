use aves::bus::BusRpcContext;
use corv::{DiscoveredProvider, DiscoveryOutcome, DiscoverySource, discover_providers};
use gpui::{
    Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui::{Entity, Subscription};
use serde_json::json;
use tokio::runtime::Handle;

use crate::application_ui::components::Button;
use crate::application_ui::labels::first_touch as labels;
use crate::application_ui::labels::shortcuts;
use crate::config_ui::{ProviderFailure, configured_providers, persist_discovered_providers};
use crate::utils::error::YachError;

/// The actual registry identity and launch specification selected by the user.
#[derive(Clone)]
pub(crate) enum ProviderSelected {
    Configured(String),
    Discovered(DiscoveredProvider, DiscoveryOutcome),
}

enum DiscoveryState {
    Loading,
    Failed,
    Configured(Vec<String>),
    Ready(DiscoveryOutcome),
}

/// The confirmed first-touch provider, if any, with the per-provider failures that accompany it.
pub(crate) struct ProviderChoice {
    pub(crate) confirmed: Option<String>,
    pub(crate) failures: Vec<ProviderFailure>,
}

/// Retained first-touch provider discovery and selection surface.
pub(crate) struct ProviderScreen {
    runtime: Handle,
    context: BusRpcContext,
    generation: u64,
    state: DiscoveryState,
    selected_provider: Option<String>,
    saving: bool,
    save_failed: bool,
    failures: Vec<ProviderFailure>,
    editor: Option<Entity<crate::config_ui::ProviderEditor>>,
    editor_events: Option<Subscription>,
}

impl EventEmitter<ProviderSelected> for ProviderScreen {}

impl ProviderScreen {
    pub(crate) fn new(
        runtime: Handle,
        context: BusRpcContext,
        selected_provider: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut screen = Self {
            runtime,
            context,
            generation: 0,
            state: DiscoveryState::Loading,
            selected_provider,
            saving: false,
            save_failed: false,
            failures: Vec::new(),
            editor: None,
            editor_events: None,
        };
        screen.discover(cx);
        screen
    }

    pub(crate) fn set_selected_provider(&mut self, selected: Option<String>, cx: &mut Context<Self>) {
        self.selected_provider = selected;
        cx.notify();
    }

    pub(crate) fn set_saving(&mut self, cx: &mut Context<Self>) {
        self.saving = true;
        cx.notify();
    }

    /// Ends a choice attempt, replacing the displayed failures with the attempt's own.
    pub(crate) fn finish_choice(&mut self, confirmed: bool, failures: Vec<ProviderFailure>, cx: &mut Context<Self>) {
        self.saving = false;
        self.save_failed = !confirmed;
        self.failures = failures;
        cx.notify();
    }

    fn discover(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.failures.clear();
        let generation = self.generation;
        self.state = DiscoveryState::Loading;
        let context = self.context.clone();
        let task = self
            .runtime
            .spawn(async move { discover_state(&context).await });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |screen, cx| {
                if screen.generation != generation {
                    return;
                }
                let (state, failures) = result
                    .ok()
                    .flatten()
                    .unwrap_or((DiscoveryState::Failed, Vec::new()));
                screen.state = state;
                screen.failures = failures;
                if matches!(&screen.state, DiscoveryState::Ready(outcome) if outcome.providers.is_empty()) {
                    screen.install_editor(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn install_editor(&mut self, cx: &mut Context<Self>) {
        if self.editor.is_some() {
            return;
        }
        let draft = json!({"type":"stdio","name":"","command":"","args":[],"env":[],"meta":null,"default_session_config":null,"application_mcp_enabled":false,"workspace_copy_sources":null});
        let editor =
            crate::config_ui::build_provider_editor(cx, String::new(), draft, &self.runtime, self.context.clone());
        let subscription = cx.subscribe(&editor, |_, _, event: &crate::config_ui::ProviderEditEvent, cx| {
            let crate::config_ui::ProviderEditEvent::Saved { provider_name, .. } = event;
            cx.emit(ProviderSelected::Configured(provider_name.clone()));
        });
        self.editor = Some(editor);
        self.editor_events = Some(subscription);
    }
}

/// Loads configured providers, or discovers candidates when none is configured.
async fn discover_state(context: &BusRpcContext) -> Option<(DiscoveryState, Vec<ProviderFailure>)> {
    let configured = configured_providers(context).await.ok()?;
    if !configured.available.is_empty() {
        crate::user::dispatch_record_existing_profile(context, crate::user::RecordExistingProfileInput {})
            .await
            .ok()?;
        return Some((DiscoveryState::Configured(configured.available), configured.failures));
    }
    let outcome = discover_providers().await;
    let failures = configured.failures;
    outcome
        .path_lookup_complete
        .then_some((DiscoveryState::Ready(outcome), failures))
}

/// Records the user's choice; only an authoritatively confirmed provider becomes the first-touch provider.
pub(crate) async fn confirm_provider_choice(context: &BusRpcContext, choice: ProviderSelected) -> ProviderChoice {
    let (key, mut failures) = match choice {
        ProviderSelected::Configured(key) => match configured_providers(context).await {
            Ok(configured) => {
                let chosen = configured.available.contains(&key).then(|| key.clone());
                (chosen, configured.failures)
            }
            Err(error) => (
                None,
                vec![ProviderFailure {
                    provider_name: key,
                    error,
                }],
            ),
        },
        ProviderSelected::Discovered(provider, outcome) => {
            match persist_discovered_providers(context, &outcome, &provider.id).await {
                Ok(persisted) => (persisted.chosen, persisted.failures),
                Err(error) => (
                    None,
                    vec![ProviderFailure {
                        provider_name: provider.id.clone(),
                        error,
                    }],
                ),
            }
        }
    };
    let Some(key) = key else {
        return ProviderChoice {
            confirmed: None,
            failures,
        };
    };
    let input = crate::user::SelectFirstTouchProviderInput { provider: key.clone() };
    if let Err(error) = crate::user::dispatch_select_first_touch_provider(context, input).await {
        failures.push(ProviderFailure {
            provider_name: key,
            error: YachError::from(error),
        });
        return ProviderChoice {
            confirmed: None,
            failures,
        };
    }
    ProviderChoice {
        confirmed: Some(key),
        failures,
    }
}

impl Render for ProviderScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(12.0))
            .p(px(48.0))
            .child(labels::PROVIDER_TITLE);
        for failure in &self.failures {
            content = content.child(labels::provider_failed(
                &failure.provider_name,
                &failure.error.to_string(),
            ));
        }

        match &self.state {
            DiscoveryState::Loading => content.child(labels::PROVIDER_DISCOVERING),
            DiscoveryState::Failed => content.child(labels::PROVIDER_DISCOVERY_FAILED).child(
                Button::new("provider-discovery-retry")
                    .label(shortcuts::RETRY)
                    .on_click(cx.listener(|this, _, _, cx| this.discover(cx))),
            ),
            DiscoveryState::Configured(providers) => {
                if self.saving {
                    return content.child(labels::PROVIDER_SAVING);
                }
                if self.save_failed {
                    content = content.child(labels::PROVIDER_SAVE_FAILED);
                }
                if let Some(selected) = &self.selected_provider {
                    content = content.child(
                        div()
                            .child(labels::PROVIDER_SELECTED)
                            .child(selected.clone()),
                    );
                }
                for (index, provider) in providers.iter().enumerate() {
                    let key = provider.clone();
                    content = content.child(
                        Button::new(("configured-provider", index))
                            .label(provider.clone())
                            .on_click(
                                cx.listener(move |_, _, _, cx| cx.emit(ProviderSelected::Configured(key.clone()))),
                            ),
                    );
                }
                content
            }
            DiscoveryState::Ready(outcome) => {
                if self.saving {
                    return content.child(labels::PROVIDER_SAVING);
                }
                if self.save_failed {
                    content = content.child(labels::PROVIDER_SAVE_FAILED);
                }
                if let Some(selected) = &self.selected_provider {
                    content = content.child(
                        div()
                            .child(labels::PROVIDER_SELECTED)
                            .child(selected.clone()),
                    );
                }
                if outcome.source == DiscoverySource::Bundled {
                    content = content.child(labels::PROVIDER_OFFLINE);
                }
                if outcome.providers.is_empty() {
                    return content
                        .child(labels::PROVIDER_NONE)
                        .when_some(self.editor.clone(), |content, editor| content.child(editor));
                }
                content = content.child(labels::PROVIDER_CANDIDATES);
                let mut list = div()
                    .id("discovered-providers")
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .overflow_y_scroll();
                for (index, provider) in outcome.providers.iter().enumerate() {
                    let selected = provider.clone();
                    let outcome = outcome.clone();
                    list = list.child(
                        Button::new(("discovered-provider", index))
                            .label(provider.launch.name.clone())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ProviderSelected::Discovered(selected.clone(), outcome.clone()))
                            })),
                    );
                }
                content.child(list)
            }
        }
    }
}
