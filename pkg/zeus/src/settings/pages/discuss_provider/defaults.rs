use std::collections::BTreeMap;

use aves::bus::BusRpcContext;
use gpui::{Context, Entity, Render, Subscription, Window, div, prelude::*};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::application::shell::services::{ProviderConfig, provider_config};
use crate::application::theme::section_heading;
use crate::components::{Button, model_menu::OptionChoice};
use crate::labels::harness_panel as labels;

type Choices = SearchableVec<OptionChoice>;

struct Picker {
    label: &'static str,
    state: Entity<SelectState<Choices>>,
    _events: Subscription,
}

/// Editable session defaults, independent of the harness runtime lifecycle.
pub(super) struct SessionDefaults {
    provider: String,
    runtime: Handle,
    bus: BusRpcContext,
    running: bool,
    original: Value,
    selected: BTreeMap<String, String>,
    changed: bool,
    config: Option<ProviderConfig>,
    pending: Option<ProviderConfig>,
    pickers: Vec<Picker>,
    generation: u64,
    loading: bool,
    failed: bool,
}

impl SessionDefaults {
    pub(super) fn new<Parent: 'static>(
        provider_name: String,
        current: Value,
        running: bool,
        runtime: &Handle,
        context: BusRpcContext,
        _window: &mut Window,
        cx: &mut Context<Parent>,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let selected = current
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_owned())))
                .collect();
            let mut this = Self {
                provider: provider_name,
                runtime: runtime.clone(),
                bus: context,
                running,
                original: current,
                selected,
                changed: false,
                config: None,
                pending: None,
                pickers: Vec::new(),
                generation: 0,
                loading: false,
                failed: false,
            };
            this.load(false, cx);
            this
        })
    }

    pub(super) fn set_running(&mut self, running: bool, cx: &mut Context<Self>) {
        if self.running != running {
            self.running = running;
            if running {
                self.load(false, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn dirty(&self) -> bool {
        self.changed && self.pending_value() != self.original
    }

    pub(super) fn pending_value(&self) -> Value {
        if !self.changed {
            return self.original.clone();
        }
        json!(self.selected)
    }

    fn load(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.loading = true;
        self.failed = false;
        let bus = self.bus.clone();
        let provider = self.provider.clone();
        let task = self
            .runtime
            .spawn(async move { provider_config(bus, &provider, refresh, false).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(Ok(config)) => this.pending = Some(config),
                    _ => this.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = &self.config else { return };
        let options = config.options.clone();
        let agent = config.agent_config_option_id.clone();
        let defaults = config.defaults.clone();
        self.pickers = options
            .into_iter()
            .filter_map(|option| {
                if option.options.is_empty() || agent.as_deref() == Some(option.id.as_str()) {
                    return None;
                }
                let is = |key: &str| option.category == key || option.id == key;
                let label = if is("model") {
                    labels::MODEL
                } else if is("thought_level") || is("model_config") || is("effort") {
                    labels::REASONING_EFFORT
                } else if is("mode") {
                    labels::MODE
                } else {
                    return None;
                };
                let choices: Vec<_> = option
                    .options
                    .into_iter()
                    .map(|choice| OptionChoice {
                        value: choice.value,
                        label: choice.label.into(),
                    })
                    .collect();
                let state =
                    cx.new(|cx| SelectState::new(SearchableVec::new(choices), None, window, cx).searchable(true));
                let current = self
                    .selected
                    .get(&option.id)
                    .or_else(|| (!self.changed).then(|| defaults.get(&option.id)).flatten())
                    .unwrap_or(&option.value);
                state.update(cx, |state, cx| state.set_selected_value(current, window, cx));
                let id = option.id;
                let events = cx.subscribe(&state, move |this, _, event: &SelectEvent<Choices>, cx| {
                    if this.running
                        && let SelectEvent::Confirm(Some(value)) = event
                    {
                        this.selected.insert(id.clone(), value.clone());
                        this.changed = true;
                        cx.notify();
                    }
                });
                Some(Picker {
                    label,
                    state,
                    _events: events,
                })
            })
            .collect();
    }
}

impl Render for SessionDefaults {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(config) = self.pending.take() {
            self.config = Some(config);
            self.rebuild(window, cx);
        }
        let discovered = self
            .config
            .as_ref()
            .is_some_and(|config| config.options_discovered);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(section_heading(labels::SESSION_DEFAULTS))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(labels::SESSION_DEFAULTS_HINT),
                            ),
                    )
                    .child(
                        Button::new("session-defaults-reset")
                            .outline()
                            .label(labels::RESET)
                            .disabled(!self.running)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if !this.running {
                                    return;
                                }
                                this.selected.clear();
                                this.changed = true;
                                this.rebuild(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .when(!discovered && !self.loading, |view| view.child(labels::START_TO_LOAD))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .children(self.pickers.iter().map(|picker| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(picker.label)
                            .child(Select::new(&picker.state).disabled(!self.running))
                    })),
            )
            .when(self.failed, |view| {
                view.child(crate::labels::chat::NEW_CHAT_OPTIONS_FAILED)
            })
            .when(self.running, |view| {
                view.child(
                    Button::new("session-defaults-refresh")
                        .outline()
                        .label(labels::RETRY)
                        .disabled(self.loading)
                        .on_click(cx.listener(|this, _, _, cx| this.load(true, cx))),
                )
            })
    }
}
