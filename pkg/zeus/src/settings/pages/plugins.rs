//! Machine-local plugin registrations and their runtime state.

use std::{path::Path, rc::Rc};

use aves::bus::BusRpcContext;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, PathPromptOptions, Render, Window, div};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
    popover::Popover,
    switch::Switch,
    tooltip::Tooltip,
};
use hades::utils::config::{PluginRegistration, PluginSettings, load_plugin_settings, save_plugin_settings};
use hermes::plugins::{PluginState, PluginStatus};
use tokio::runtime::Handle;

use super::harness_rows::{render_adder_row, row_disclosure_button};
use super::plugin_panel::{PluginPanelProps, render_plugin_panel};
use crate::{components::Button, labels::plugin_manage as labels};

#[derive(Clone)]
enum Change {
    Add(PluginRegistration),
    Toggle(String, bool),
    Retry(String),
    Path(String, String),
    Remove(String),
    Move(String, String),
}

#[derive(Clone)]
struct PluginDrag {
    id: String,
    name: String,
}

impl Render for PluginDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(cx.theme().list_active)
            .px_3()
            .py_2()
            .child(self.name.clone())
    }
}

/// Retains the plugin list, pending changes, and the currently expanded draft.
pub(super) struct PluginsSection {
    runtime: Handle,
    context: BusRpcContext,
    service: Option<hermes::PluginService>,
    settings: Option<PluginSettings>,
    expanded: Option<String>,
    input: Option<Entity<InputState>>,
    adding: bool,
    confirming: Option<String>,
    busy: bool,
    error: Option<&'static str>,
    retry: Option<Change>,
}

impl PluginsSection {
    fn load(&mut self, cx: &mut Context<Self>) {
        let context = self.context.clone();
        let task = self
            .runtime
            .spawn(async move { load_plugin_settings(&context).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(Ok(settings)) => {
                        this.settings = Some(settings);
                        this.error = None;
                    }
                    _ => this.error = Some(labels::LOAD_FAILED),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Change::Retry(id) = &change {
            let Some(service) = self.service.clone() else { return };
            let id = id.clone();
            self.busy = true;
            self.error = None;
            let task = self.runtime.spawn(async move { service.retry(&id).await });
            cx.spawn(async move |weak, cx| {
                let result = task.await;
                let _ = weak.update(cx, |this, cx| {
                    this.busy = false;
                    if !matches!(result, Ok(Ok(()))) {
                        this.error = Some(labels::SAVE_FAILED);
                        this.retry = Some(change);
                    } else {
                        this.retry = None;
                    }
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        let context = self.context.clone();
        let pending = change.clone();
        let task = self.runtime.spawn(async move {
            let mut settings = load_plugin_settings(&context).await?;
            match change {
                Change::Add(registration) => settings.plugins.push(registration),
                Change::Toggle(id, enabled) => {
                    if let Some(item) = settings.plugins.iter_mut().find(|item| item.id == id) {
                        item.enabled = enabled;
                    }
                }
                Change::Retry(_) => unreachable!(),
                Change::Path(id, path) => {
                    if let Some(item) = settings.plugins.iter_mut().find(|item| item.id == id) {
                        item.path = path;
                    }
                }
                Change::Remove(id) => settings.plugins.retain(|item| item.id != id),
                Change::Move(from, to) => {
                    if let (Some(a), Some(b)) = (
                        settings.plugins.iter().position(|item| item.id == from),
                        settings.plugins.iter().position(|item| item.id == to),
                    ) {
                        let item = settings.plugins.remove(a);
                        settings.plugins.insert(b, item);
                    }
                }
            }
            save_plugin_settings(&context, &settings).await?;
            Ok::<_, aves::config::ConfigError>(settings)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(settings)) => {
                        this.settings = Some(settings);
                        this.retry = None;
                        this.confirming = None;
                        if matches!(pending, Change::Add(_)) {
                            this.adding = false;
                            this.input = None;
                        }
                    }
                    _ => {
                        this.error = Some(labels::SAVE_FAILED);
                        this.retry = Some(pending);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open(&mut self, id: Option<String>, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.expanded = id;
        self.input = Some(cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(path, window, cx);
            input
        }));
        cx.notify();
    }

    fn pick(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.input.clone() else { return };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(labels::CHOOSE_FILE.into()),
        });
        cx.spawn_in(window, async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = weak.update_in(cx, |this, window, cx| {
                    if this.input.as_ref() == Some(&input) {
                        input.update(cx, |input, cx| {
                            input.set_value(path.to_string_lossy().into_owned(), window, cx)
                        });
                    }
                });
            }
        })
        .detach();
    }

    fn row(
        &self,
        status: PluginStatus,
        index: usize,
        count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = status.id.clone();
        let name = status.name.clone().unwrap_or_else(|| {
            Path::new(&status.path)
                .file_name()
                .map_or_else(|| status.path.clone(), |s| s.to_string_lossy().into_owned())
        });
        let (mark, state, color) = match &status.state {
            PluginState::Off => ("○", labels::OFF, cx.theme().muted_foreground),
            PluginState::Starting => ("●", labels::STARTING, cx.theme().accent),
            PluginState::Running => ("●", labels::RUNNING, cx.theme().accent),
            PluginState::Failed(_) | PluginState::Incompatible { .. } => ("×", labels::FAILED, cx.theme().danger),
        };
        let failure = match &status.state {
            PluginState::Failed(error) => Some(error.clone()),
            PluginState::Incompatible { plugin, .. } => Some(labels::protocol_error(*plugin)),
            _ => None,
        };
        let harnesses = if status.harnesses.is_empty() {
            labels::NOT_YET_KNOWN.to_owned()
        } else {
            status.harnesses.join(", ")
        };
        let owner = cx.weak_entity();
        let ids: Vec<_> = self
            .settings
            .as_ref()
            .map(|s| s.plugins.iter().map(|p| p.id.clone()).collect())
            .unwrap_or_default();
        let menu_id = id.clone();
        let menu = Popover::new(("plugin-menu", index))
            .trigger(
                Button::new(("plugin-menu-trigger", index))
                    .ghost()
                    .label("⋮")
                    .accessibility_label(labels::ACTIONS),
            )
            .content(move |_, _, _| {
                let mut menu = div().flex().flex_col();
                for (direction, target, label) in [
                    (0_usize, index.checked_sub(1), labels::MOVE_UP),
                    (1, (index + 1 < count).then_some(index + 1), labels::MOVE_DOWN),
                ] {
                    let owner = owner.clone();
                    let from = menu_id.clone();
                    let to = target.and_then(|i| ids.get(i)).cloned();
                    menu = menu.child(
                        Button::new(("plugin-move", direction))
                            .ghost()
                            .label(label)
                            .disabled(to.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(to) = &to {
                                    let _ = owner
                                        .update(cx, |this, cx| this.change(Change::Move(from.clone(), to.clone()), cx));
                                }
                            }),
                    );
                }
                let owner = owner.clone();
                let id = menu_id.clone();
                menu.child(
                    Button::new("plugin-remove-menu")
                        .ghost()
                        .label(labels::REMOVE)
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.confirming = Some(id.clone());
                                cx.notify();
                            });
                        }),
                )
            });
        let toggle_id = id.clone();
        let open_id = id.clone();
        let open_path = status.path.clone();
        let retry_id = id.clone();
        let failed = failure.is_some();
        let expanded = self.expanded.as_ref() == Some(&id) && !self.adding;
        let drag = PluginDrag {
            id: id.clone(),
            name: name.clone(),
        };
        let destination = id.clone();
        let open_row_id = id.clone();
        let open_row_path = status.path.clone();
        let mut row = div()
            .id(("plugin-drop", index))
            .on_drop(cx.listener(move |this, drag: &PluginDrag, _, cx| {
                this.change(Change::Move(drag.id.clone(), destination.clone()), cx)
            }))
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .id(("plugin-row", index))
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if expanded {
                            this.expanded = None;
                            this.input = None;
                            cx.notify();
                        } else {
                            this.adding = false;
                            this.open(Some(open_row_id.clone()), open_row_path.clone(), window, cx);
                        }
                    }))
                    .child(
                        div()
                            .id(("plugin-drag", index))
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                            .tooltip(|window, cx| Tooltip::new(labels::REORDER).build(window, cx))
                            .child("⋮⋮"),
                    )
                    .child(div().text_color(color).child(mark))
                    .child(div().text_color(cx.theme().accent).child("✣"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(name.clone())
                            .child(
                                div()
                                    .text_color(if failure.is_some() {
                                        cx.theme().danger
                                    } else {
                                        cx.theme().muted_foreground
                                    })
                                    .child(failure.unwrap_or_else(|| labels::supports(&harnesses, state))),
                            ),
                    )
                    .when(failed, |row| {
                        row.child(
                            Button::new(("plugin-row-retry", index))
                                .text()
                                .label(labels::RETRY)
                                .disabled(self.busy)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.change(Change::Retry(retry_id.clone()), cx)),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id(("plugin-toggle-slot", index))
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                Switch::new(("plugin-enabled", index))
                                    .checked(status.enabled)
                                    .on_change(cx.listener(move |this, checked, _, cx| {
                                        this.change(Change::Toggle(toggle_id.clone(), *checked), cx)
                                    })),
                            ),
                    )
                    .child(menu)
                    .child(
                        row_disclosure_button(("plugin-disclosure", index), expanded, labels::DETAILS).on_click(
                            cx.listener(move |this, _, window, cx| {
                                if expanded {
                                    this.expanded = None;
                                    this.input = None;
                                    cx.notify();
                                } else {
                                    this.adding = false;
                                    this.open(Some(open_id.clone()), open_path.clone(), window, cx);
                                }
                            }),
                        ),
                    ),
            );
        if self.confirming.as_ref() == Some(&id) {
            let remove_id = id.clone();
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(labels::remove_confirm(&name))
                    .child(
                        Button::new(("plugin-remove-cancel", index))
                            .label(labels::CANCEL)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirming = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(("plugin-remove-confirm", index))
                            .label(labels::REMOVE)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.change(Change::Remove(remove_id.clone()), cx)),
                            ),
                    ),
            );
        }
        if expanded && let Some(input) = &self.input {
            let owner = cx.weak_entity();
            let path_id = id.clone();
            let on_save_path = Rc::new(move |path, _: &mut Window, cx: &mut App| {
                let _ = owner.update(cx, |this, cx| this.change(Change::Path(path_id.clone(), path), cx));
            });
            let owner = cx.weak_entity();
            let on_cancel = Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = owner.update(cx, |this, cx| {
                    this.expanded = None;
                    this.input = None;
                    cx.notify();
                });
            });
            let owner = cx.weak_entity();
            let retry_id = id.clone();
            let on_toggle_retry = Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = owner.update(cx, |this, cx| this.change(Change::Retry(retry_id.clone()), cx));
            });
            row = row.child(
                div()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(render_plugin_panel(
                        PluginPanelProps {
                            status,
                            path_input: input.clone(),
                            on_toggle_retry,
                            on_save_path,
                            on_cancel,
                        },
                        window,
                        cx,
                    )),
            );
        }
        row.into_any_element()
    }
}

impl Render for PluginsSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col();
        let statuses = self
            .service
            .as_ref()
            .map(|service| service.statuses())
            .unwrap_or_default();
        if let Some(settings) = &self.settings {
            let count = settings.plugins.len();
            for (index, registration) in settings.plugins.iter().enumerate() {
                let status = statuses
                    .iter()
                    .find(|s| s.id == registration.id)
                    .cloned()
                    .unwrap_or_else(|| PluginStatus {
                        id: registration.id.clone(),
                        path: registration.path.clone(),
                        name: None,
                        enabled: registration.enabled,
                        state: PluginState::Off,
                        harnesses: Vec::new(),
                        commands: Vec::new(),
                        has_space: false,
                        attached: 0,
                    });
                body = body.child(self.row(status, index, count, window, cx));
            }
        }
        if self.adding
            && let Some(input) = &self.input
        {
            let input = input.clone();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(labels::NEW_PLUGIN)
                    .child(Input::new(&input).aria_label(labels::EXECUTABLE))
                    .child(
                        Button::new("plugin-choose")
                            .label(labels::CHOOSE_FILE)
                            .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx))),
                    )
                    .child(
                        Button::new("plugin-add-confirm")
                            .label(labels::ADD)
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let path = input.read(cx).value().trim().to_owned();
                                if !path.is_empty() {
                                    this.change(
                                        Change::Add(PluginRegistration {
                                            id: uuid::Uuid::new_v4().to_string(),
                                            path,
                                            enabled: false,
                                        }),
                                        cx,
                                    );
                                }
                            })),
                    )
                    .child(
                        Button::new("plugin-add-cancel")
                            .label(labels::CANCEL)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.adding = false;
                                this.input = None;
                                cx.notify();
                            })),
                    ),
            );
        } else {
            let owner = cx.weak_entity();
            let on_add = Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = owner.update(cx, |this, cx| {
                    this.adding = true;
                    this.open(None, String::new(), window, cx);
                });
            });
            body = body.child(render_adder_row(
                "plugin-add",
                "plugin-add-disclosure",
                labels::ADD_PLUGIN,
                on_add,
                cx,
            ));
        }
        if let Some(error) = self.error {
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .text_color(cx.theme().danger)
                    .child(error)
                    .child(
                        Button::new("plugin-retry")
                            .text()
                            .label(labels::RETRY)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(change) = this.retry.clone() {
                                    this.change(change, cx);
                                } else {
                                    this.load(cx);
                                }
                            })),
                    ),
            );
        }
        body
    }
}

/// Creates the retained plugin settings section.
pub(super) fn view(
    cx: &mut App,
    runtime: &Handle,
    context: BusRpcContext,
    service: Option<hermes::PluginService>,
) -> Entity<PluginsSection> {
    cx.new(|cx| {
        if let Some(service) = &service {
            let mut changes = service.subscribe();
            cx.spawn(async move |weak, cx| {
                while changes.changed().await.is_ok() {
                    if weak
                        .update(cx, |this: &mut PluginsSection, cx| this.load(cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        let mut this = PluginsSection {
            runtime: runtime.clone(),
            context,
            service,
            settings: None,
            expanded: None,
            input: None,
            adding: false,
            confirming: None,
            busy: false,
            error: None,
            retry: None,
        };
        this.load(cx);
        this
    })
}
