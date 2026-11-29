use std::{collections::HashMap, sync::Arc};

use aves::bus::BusRpcContext;
use corv::{
    DiscoveredProvider, DiscoveryOutcome, DiscussAuthState, GetProviderAuthStatusInput, ProviderAuthStatusOutput,
    dispatch_get_provider_auth_status,
};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _};
use serde_json::json;
use tokio::runtime::Handle;

use crate::application::theme::{page_heading, ticket_heading};
use crate::labels::first_touch as labels;
use crate::labels::providers as provider_labels;
use crate::labels::shortcuts;
use crate::settings::{ProviderFailure, configured_providers, persist_discovered_providers};
use hades::utils::acp_registry::{self, Availability, Launcher, Registry, WELL_KNOWN};
use hades::utils::error::YachError;
use {
    crate::components::Button, crate::components::Input, crate::components::InputEvent, crate::components::InputState,
    crate::components::ProviderIcon, crate::components::ProviderMark,
};

const CATALOGUE_COLUMNS: usize = 4;

/// The actual registry identity and launch specification selected by the user.
#[derive(Clone)]
pub(crate) enum ProviderSelected {
    Configured(String),
    Discovered(DiscoveredProvider, DiscoveryOutcome),
}

enum ConfiguredLoad {
    Loading,
    Failed,
    Ready(Vec<String>),
}

enum RegistryLoad {
    Loading,
    Unavailable,
    Ready(Arc<Registry>),
}

/// The confirmed first-touch provider, if any, with the per-provider failures that accompany it.
pub(crate) struct ProviderChoice {
    pub(crate) confirmed: Option<String>,
    pub(crate) failures: Vec<ProviderFailure>,
}

/// What one provider choice can do here, shown on its tile.
#[derive(Clone, Copy)]
enum ChoiceState {
    Ready,
    Launch(Launcher),
    MissingLauncher(Launcher),
    NotInstalled,
    Unknown,
}

/// One selectable provider: configured, from the registry, or both.
struct Choice {
    id: String,
    name: SharedString,
    icon: Option<Arc<[u8]>>,
    state: ChoiceState,
    install_page: Option<String>,
}

/// Retained first-touch provider chooser: well-known tiles above the searchable registry catalogue.
pub(crate) struct ProviderScreen {
    runtime: Handle,
    context: BusRpcContext,
    generation: u64,
    configured: ConfiguredLoad,
    registry: RegistryLoad,
    selected_provider: Option<String>,
    saving: bool,
    save_failed: bool,
    failures: Vec<ProviderFailure>,
    auth: HashMap<String, ProviderAuthStatusOutput>,
    search: Option<Entity<InputState>>,
    query: String,
    search_events: Option<Subscription>,
    editor: Option<Entity<crate::settings::ProviderEditor>>,
    editor_events: Option<Subscription>,
    _acp_registry: gpui::Task<()>,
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
            configured: ConfiguredLoad::Loading,
            registry: RegistryLoad::Loading,
            selected_provider,
            saving: false,
            save_failed: false,
            failures: Vec::new(),
            auth: HashMap::new(),
            search: None,
            query: String::new(),
            search_events: None,
            editor: None,
            editor_events: None,
            _acp_registry: crate::utils::bus_watch::follow_acp_registry(cx, |screen: &mut Self, registry| {
                screen.registry = RegistryLoad::Ready(registry);
            }),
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

    /// Reads configured providers and the registry together; either may fail without hiding the other.
    fn discover(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.failures.clear();
        let generation = self.generation;
        self.configured = ConfiguredLoad::Loading;
        self.registry = RegistryLoad::Loading;
        let context = self.context.clone();
        let task = self.runtime.spawn(async move {
            let (configured, registry) = tokio::join!(read_configured(&context), acp_registry::load());
            let mut auth = HashMap::new();
            if let Some((providers, _)) = &configured {
                for provider in providers {
                    if let Ok(status) = dispatch_get_provider_auth_status(
                        &context,
                        GetProviderAuthStatusInput {
                            provider_name: provider.clone(),
                        },
                    )
                    .await
                    {
                        auth.insert(provider.clone(), status);
                    }
                }
            }
            (configured, registry, auth)
        });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |screen, cx| {
                if screen.generation != generation {
                    return;
                }
                let Ok((configured, registry, auth)) = result else {
                    screen.configured = ConfiguredLoad::Failed;
                    screen.registry = RegistryLoad::Unavailable;
                    cx.notify();
                    return;
                };
                screen.auth = auth;
                match configured {
                    Some((available, failures)) => {
                        screen.configured = ConfiguredLoad::Ready(available);
                        screen.failures = failures;
                    }
                    None => screen.configured = ConfiguredLoad::Failed,
                }
                screen.registry = registry.map_or(RegistryLoad::Unavailable, RegistryLoad::Ready);
                if matches!(&screen.configured, ConfiguredLoad::Ready(available) if available.is_empty())
                    && matches!(screen.registry, RegistryLoad::Unavailable)
                {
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
            crate::settings::build_provider_editor(cx, String::new(), draft, &self.runtime, self.context.clone());
        let subscription = cx.subscribe(&editor, |_, _, event: &crate::settings::ProviderEditEvent, cx| {
            let crate::settings::ProviderEditEvent::Saved { provider_name, .. } = event;
            cx.emit(ProviderSelected::Configured(provider_name.clone()));
        });
        self.editor = Some(editor);
        self.editor_events = Some(subscription);
    }

    /// Creates the retained search field once a window is available.
    fn search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(search) = &self.search {
            return search.clone();
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(provider_labels::SEARCH));
        self.search_events = Some(cx.subscribe(&search, |screen, search, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                screen.query = search.read(cx).value().to_string();
                cx.notify();
            }
        }));
        self.search = Some(search.clone());
        search
    }

    fn configured(&self) -> &[String] {
        match &self.configured {
            ConfiguredLoad::Ready(available) => available,
            ConfiguredLoad::Loading | ConfiguredLoad::Failed => &[],
        }
    }

    fn registry(&self) -> Option<&Registry> {
        match &self.registry {
            RegistryLoad::Ready(registry) => Some(registry),
            RegistryLoad::Loading | RegistryLoad::Unavailable => None,
        }
    }

    fn choice(&self, id: &str) -> Choice {
        let agent = self.registry().and_then(|registry| registry.agent(id));
        let state = if self.configured().iter().any(|key| key == id) {
            ChoiceState::Ready
        } else {
            match agent.map(|agent| &agent.availability) {
                Some(Availability::Launchable { launcher, .. }) => ChoiceState::Launch(*launcher),
                Some(Availability::MissingLauncher(launcher)) => ChoiceState::MissingLauncher(*launcher),
                Some(Availability::NeedsInstall) => ChoiceState::NotInstalled,
                None => ChoiceState::Unknown,
            }
        };
        Choice {
            id: id.to_owned(),
            name: acp_registry::display_name(id)
                .map(provider_labels::provider_name)
                .unwrap_or_else(|| id.to_owned())
                .into(),
            icon: agent
                .and_then(|agent| agent.icon.clone())
                .or_else(|| acp_registry::icon(id)),
            state,
            install_page: agent.and_then(|agent| agent.install_page.clone()),
        }
    }

    /// Every catalogue choice outside the well-known five that matches the search.
    fn catalogue(&self) -> Vec<Choice> {
        let query = self.query.trim().to_lowercase();
        let mut ids: Vec<String> = self
            .registry()
            .map(|registry| {
                registry
                    .agents()
                    .iter()
                    .map(|agent| agent.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for key in self.configured() {
            if !ids.contains(key) {
                ids.push(key.clone());
            }
        }
        let mut choices: Vec<Choice> = ids
            .iter()
            .filter(|id| !WELL_KNOWN.iter().any(|agent| agent.id == id.as_str()))
            .map(|id| self.choice(id))
            .filter(|choice| {
                query.is_empty()
                    || choice.name.to_lowercase().contains(&query)
                    || choice.id.to_lowercase().contains(&query)
            })
            .collect();
        choices.sort_by_key(|choice| choice.name.to_lowercase());
        choices
    }

    /// Click commits: configured providers and launchable entries are chosen; the rest open their install page.
    fn pick(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if self.configured().iter().any(|key| key == id) {
            cx.emit(ProviderSelected::Configured(id.to_owned()));
            return;
        }
        let Some(registry) = self.registry() else {
            return;
        };
        if let Some((provider, outcome)) = registry.discovery_for(id) {
            cx.emit(ProviderSelected::Discovered(provider, outcome));
        } else if let Some(page) = registry
            .agent(id)
            .and_then(|agent| agent.install_page.clone())
        {
            cx.open_url(&page);
        }
    }
}

/// Loads configured providers, recording that an existing profile was observed when any are present.
async fn read_configured(context: &BusRpcContext) -> Option<(Vec<String>, Vec<ProviderFailure>)> {
    let configured = configured_providers(context).await.ok()?;
    if !configured.available.is_empty() {
        hades::user::dispatch_record_existing_profile(context, hades::user::RecordExistingProfileInput {})
            .await
            .ok()?;
    }
    Some((configured.available, configured.failures))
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
    let input = hades::user::SelectFirstTouchProviderInput { provider: key.clone() };
    if let Err(error) = hades::user::dispatch_select_first_touch_provider(context, input).await {
        failures.push(ProviderFailure {
            provider_name: key,
            error: YachError::from(error),
        });
        return ProviderChoice {
            confirmed: None,
            failures,
        };
    }
    // The chosen harness also runs the built-in Just do it phase.
    let input = hades::workshop::SetJustDoItProviderInput { provider: key.clone() };
    if let Err(error) = hades::workshop::dispatch_set_just_do_it_provider(context, input).await {
        tracing::warn!(%error, "The Just do it phase set could not take the chosen harness");
    }
    ProviderChoice {
        confirmed: Some(key),
        failures,
    }
}

impl Render for ProviderScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .p(px(crate::components::layout::PAGE_GUTTER))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(page_heading(labels::PROVIDER_TITLE))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(provider_labels::CHOOSER_LEDE),
                    ),
            );
        let mut notices = div().flex().flex_col().gap(px(4.0));
        for failure in &self.failures {
            notices = notices.child(labels::provider_failed(
                &failure.provider_name,
                &failure.error.to_string(),
            ));
        }
        if self.save_failed {
            notices = notices.child(labels::PROVIDER_SAVE_FAILED);
        }
        if let Some(selected) = &self.selected_provider {
            notices = notices.child(
                div()
                    .child(labels::PROVIDER_SELECTED)
                    .child(selected.clone()),
            );
        }
        content = content.child(notices);

        match (&self.configured, &self.registry) {
            (ConfiguredLoad::Loading, _) | (_, RegistryLoad::Loading) => {
                return content.child(provider_labels::REGISTRY_LOADING);
            }
            (ConfiguredLoad::Failed, _) => {
                return content.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            div()
                                .text_color(cx.theme().danger)
                                .child(labels::PROVIDER_DISCOVERY_FAILED),
                        )
                        .child(
                            Button::new("provider-discovery-retry")
                                .outline()
                                .label(shortcuts::RETRY)
                                .on_click(cx.listener(|this, _, _, cx| this.discover(cx))),
                        ),
                );
            }
            (ConfiguredLoad::Ready(_), _) if self.saving => return content.child(labels::PROVIDER_SAVING),
            (ConfiguredLoad::Ready(available), RegistryLoad::Unavailable) => {
                let empty = available.is_empty();
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .child(provider_labels::REGISTRY_UNAVAILABLE)
                        .child(
                            Button::new("provider-registry-retry")
                                .outline()
                                .label(provider_labels::REGISTRY_RETRY)
                                .on_click(cx.listener(|this, _, _, cx| this.discover(cx))),
                        ),
                );
                if empty {
                    return content
                        .child(labels::PROVIDER_NONE)
                        .when_some(self.editor.clone(), |content, editor| content.child(editor));
                }
            }
            (ConfiguredLoad::Ready(_), RegistryLoad::Ready(_)) => {}
        }

        let tiles: Vec<AnyElement> = WELL_KNOWN
            .iter()
            .map(|agent| self.tile(self.choice(agent.id), cx))
            .collect();
        let dock = div().grid().grid_cols(5).gap(px(16.0)).children(tiles);
        content
            .child(dock)
            .child(self.catalogue_section(window, cx))
    }
}

impl ProviderScreen {
    /// One well-known provider: large mark, name, and what choosing it will do here.
    fn tile(&self, choice: Choice, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let unavailable = choice.state.unavailable();
        let state = state_line(choice.state, choice.install_page.is_some(), cx);
        let auth = self.auth_line(&choice.id, cx);
        let id = choice.id.clone();
        Button::new(SharedString::from(provider_labels::agent_control_id(
            "first-touch",
            &choice.id,
        )))
        .outline()
        .h(px(148.0))
        .w_full()
        .disabled(self.saving)
        .when(unavailable, |tile| tile.border_dashed().text_color(muted))
        .accessibility_label(choice.name.clone())
        .child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .justify_between()
                .items_start()
                .p(px(20.0))
                .child(ProviderIcon::new(choice.icon).large())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(4.0))
                        .child(ticket_heading(choice.name))
                        .child(state)
                        .child(auth),
                ),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.pick(&id, cx)))
        .into_any_element()
    }

    fn auth_line(&self, id: &str, cx: &Context<Self>) -> AnyElement {
        let status = self.auth.get(id);
        let (label, color) = match status.map(|status| &status.status) {
            Some(DiscussAuthState::Authenticated) => (provider_labels::AUTH_SIGNED_IN, cx.theme().success),
            Some(DiscussAuthState::Unauthenticated) => (provider_labels::AUTH_SIGN_IN_NEEDED, cx.theme().yellow),
            Some(DiscussAuthState::NotRequired) => (provider_labels::AUTH_NOT_REQUIRED, cx.theme().muted_foreground),
            _ => (provider_labels::AUTH_UNKNOWN, cx.theme().muted_foreground),
        };
        let mut line = div().flex().gap(px(6.0)).text_color(color).child(label);
        if let Some(status) = status {
            for account in status.accounts.iter().filter(|account| account.active) {
                line = line
                    .child(provider_labels::STATE_SEPARATOR)
                    .child(account.label.clone());
            }
        }
        line.into_any_element()
    }

    /// The rest of the registry, searchable, in letter-grouped columns that scroll inside the page.
    fn catalogue_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let search = self.search_input(window, cx);
        let choices = self.catalogue();
        let count = choices.len();
        let muted = cx.theme().muted_foreground;
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .pb(px(12.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(ticket_heading(provider_labels::ALL_AGENTS))
                    .child(
                        div()
                            .text_color(muted)
                            .child(provider_labels::all_agents_count(count)),
                    ),
            )
            .child(
                div()
                    .w(px(320.0))
                    .max_w_full()
                    .child(Input::new(&search).aria_label(provider_labels::SEARCH)),
            );
        let body = if choices.is_empty() {
            div()
                .text_color(muted)
                .child(provider_labels::NO_MATCHES)
                .into_any_element()
        } else {
            let columns: Vec<AnyElement> = columns(choices, CATALOGUE_COLUMNS)
                .into_iter()
                .map(|column| self.catalogue_column(column, cx))
                .collect();
            div()
                .flex()
                .items_start()
                .gap(px(24.0))
                .children(columns)
                .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(head)
            .child(
                div()
                    .id("provider-catalogue")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
            .into_any_element()
    }

    fn catalogue_column(&self, column: Vec<CatalogueRow>, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mut list = div().flex_1().min_w_0().flex().flex_col();
        for row in column {
            list = match row {
                CatalogueRow::Letter(letter) => list.child(
                    div()
                        .pt(px(8.0))
                        .pb(px(2.0))
                        .px(px(8.0))
                        .text_color(muted)
                        .child(letter),
                ),
                CatalogueRow::Agent(choice) => {
                    let id = choice.id.clone();
                    list.child(
                        Button::new(SharedString::from(provider_labels::agent_control_id(
                            "catalogue",
                            &choice.id,
                        )))
                        .ghost()
                        .w_full()
                        .h(px(32.0))
                        .disabled(self.saving)
                        .when(choice.state.unavailable(), |row| row.text_color(muted))
                        .tooltip(state_text(choice.state))
                        .child(
                            div()
                                .w_full()
                                .child(ProviderMark::new(choice.icon, choice.name))
                                .child(self.auth_line(&choice.id, cx)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.pick(&id, cx))),
                    )
                }
            };
        }
        list.into_any_element()
    }
}

impl ChoiceState {
    /// Choosing it cannot start the provider here; the choice opens its install page instead.
    fn unavailable(self) -> bool {
        matches!(self, Self::MissingLauncher(_) | Self::NotInstalled | Self::Unknown)
    }
}

enum CatalogueRow {
    Letter(SharedString),
    Agent(Choice),
}

/// Groups choices under letter heads and splits them into columns read top to bottom, then left to right.
fn columns(choices: Vec<Choice>, count: usize) -> Vec<Vec<CatalogueRow>> {
    let mut rows = Vec::with_capacity(choices.len() * 2);
    let mut letter: Option<String> = None;
    for choice in choices {
        let first: Option<String> = choice
            .name
            .chars()
            .next()
            .map(|first| first.to_uppercase().collect());
        if first != letter {
            letter = first.clone();
            rows.push(CatalogueRow::Letter(first.unwrap_or_default().into()));
        }
        rows.push(CatalogueRow::Agent(choice));
    }
    let per_column = rows.len().div_ceil(count).max(1);
    let mut columns: Vec<Vec<CatalogueRow>> = Vec::with_capacity(count);
    for row in rows {
        match columns.last_mut() {
            // A letter head never ends a column; it moves with the entry it introduces.
            Some(column) if column.len() < per_column || matches!(column.last(), Some(CatalogueRow::Letter(_))) => {
                column.push(row)
            }
            _ => columns.push(vec![row]),
        }
    }
    columns
}

fn state_text(state: ChoiceState) -> &'static str {
    match state {
        ChoiceState::Ready => provider_labels::STATE_READY,
        ChoiceState::Launch(Launcher::Npx) => provider_labels::STATE_NPX,
        ChoiceState::Launch(Launcher::Uvx) => provider_labels::STATE_UVX,
        ChoiceState::MissingLauncher(Launcher::Npx) => provider_labels::STATE_NEEDS_NPX,
        ChoiceState::MissingLauncher(Launcher::Uvx) => provider_labels::STATE_NEEDS_UVX,
        ChoiceState::NotInstalled => provider_labels::STATE_NOT_INSTALLED,
        ChoiceState::Unknown => provider_labels::STATE_UNKNOWN,
    }
}

/// The tile's state: a filled point when ready, an open point when launchable, a dashed point otherwise.
fn state_line(state: ChoiceState, has_install_page: bool, cx: &Context<ProviderScreen>) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let point = div()
        .size(px(8.0))
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(muted);
    let point = match state {
        ChoiceState::Ready => point.bg(muted),
        ChoiceState::Launch(_) => point,
        ChoiceState::MissingLauncher(_) | ChoiceState::NotInstalled | ChoiceState::Unknown => point.border_dashed(),
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_color(muted)
        .child(point)
        .child(state_text(state))
        .when(matches!(state, ChoiceState::NotInstalled) && has_install_page, |line| {
            line.child(provider_labels::STATE_SEPARATOR).child(
                div()
                    .text_color(cx.theme().link)
                    .child(provider_labels::HOW_TO_INSTALL),
            )
        })
        .into_any_element()
}
