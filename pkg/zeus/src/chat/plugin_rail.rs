//! Session-scoped plugin spaces and their action lifecycle.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use corv::DiscussSessionId;
use gpui::{
    Anchor, AnyElement, Context, Div, IntoElement as _, ParentElement as _, Styled as _, Task, div,
    prelude::FluentBuilder as _,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, button::ButtonVariants as _, popover::Popover,
};
use hermes::DiscussBridge;
use hermes::plugins::Placeholder;
use tokio::sync::mpsc;

use super::{page::ChatPage, plugin_space::SpaceState};
use crate::commands::RuntimeCommand;
use crate::components::{Button, allowance::pace_colour, layout};
use crate::labels::plugin_chat as labels;

pub(super) type Action = (DiscussSessionId, String, String);

pub(super) struct PluginRail {
    open: HashSet<DiscussSessionId>,
    pub(super) spaces: RefCell<HashMap<DiscussSessionId, SpaceState>>,
    pub(super) errors: HashMap<DiscussSessionId, HashSet<String>>,
    command_errors: HashMap<(DiscussSessionId, String, String), String>,
    pub(super) actions: mpsc::UnboundedSender<Action>,
    _actions: Task<()>,
    _watch: Option<Task<()>>,
}

impl PluginRail {
    pub(super) fn new(bridge: &DiscussBridge, cx: &mut Context<ChatPage>) -> Self {
        let (actions, mut receiver) = mpsc::unbounded_channel::<Action>();
        let actions_task = cx.spawn(async move |weak, cx| {
            while let Some((session, plugin, action)) = receiver.recv().await {
                if weak
                    .update(cx, |page, cx| page.invoke_plugin_action(session, plugin, action, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let watch = bridge.plugins().map(|service| {
            let mut changes = service.subscribe();
            cx.spawn(async move |weak, cx| {
                while changes.changed().await.is_ok() {
                    if weak
                        .update(cx, |page, cx| {
                            page.plugin_rail
                                .open
                                .retain(|session| !service.session(*session).spaces.is_empty());
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        Self {
            open: HashSet::new(),
            spaces: RefCell::new(HashMap::new()),
            errors: HashMap::new(),
            command_errors: HashMap::new(),
            actions,
            _actions: actions_task,
            _watch: watch,
        }
    }

    pub(super) fn is_open(&self, session: DiscussSessionId) -> bool {
        self.open.contains(&session)
    }

    pub(super) fn open(&mut self, session: DiscussSessionId) {
        self.open.insert(session);
    }

    pub(super) fn close(&mut self, session: DiscussSessionId) {
        self.open.remove(&session);
    }

    pub(super) fn command_error(&self, session: DiscussSessionId, plugin: &str, command: &str) -> Option<&str> {
        self.command_errors
            .get(&(session, plugin.to_owned(), command.to_owned()))
            .map(String::as_str)
    }

    pub(super) fn set_command_error(
        &mut self,
        session: DiscussSessionId,
        plugin: String,
        command: String,
        message: String,
    ) {
        self.command_errors
            .insert((session, plugin, command), message);
    }

    pub(super) fn clear_command_error(&mut self, session: DiscussSessionId, plugin: &str, command: &str) {
        self.command_errors
            .remove(&(session, plugin.to_owned(), command.to_owned()));
    }
}

impl ChatPage {
    pub(super) fn render_plugin_body(&self, session: DiscussSessionId, cx: &mut Context<Self>) -> Option<Div> {
        if !self.plugin_rail.is_open(session) {
            return None;
        }
        let projection = self.bridge.plugins()?.session(session);
        if projection.spaces.is_empty() {
            return None;
        }
        let mut states = self.plugin_rail.spaces.borrow_mut();
        let state = states.entry(session).or_default();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut body = div().flex().flex_col().gap_2();
        for space in &projection.spaces {
            let plugin_id = &space.plugin_id;
            let plugin_commands: Vec<_> = projection
                .commands
                .iter()
                .filter(|item| &item.plugin_id == plugin_id)
                .cloned()
                .collect();
            let mut buttons: Vec<AnyElement> = Vec::new();
            if !plugin_commands.is_empty() {
                if let Some(error) = plugin_commands.iter().find_map(|item| {
                    self.plugin_rail
                        .command_error(session, plugin_id, &item.command.id)
                }) {
                    buttons.push(
                        Button::new(["chat-plugin-command-error", plugin_id].join(":"))
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::TriangleAlert).text_color(cx.theme().warning))
                            .accessibility_label(error.to_owned())
                            .tooltip(error.to_owned())
                            .into_any_element(),
                    );
                }
                let page = cx.weak_entity();
                let trigger_id = ["chat-plugin-commands-trigger", plugin_id].join(":");
                buttons.push(
                    Popover::new(["chat-plugin-commands", plugin_id].join(":"))
                        .anchor(Anchor::TopRight)
                        .overlay_closable(true)
                        .trigger(
                            Button::new(trigger_id)
                                .ghost()
                                .small()
                                .icon(IconName::Ellipsis)
                                .accessibility_label(labels::COMMANDS)
                                .tooltip(labels::COMMANDS),
                        )
                        .content(move |_, _, cx| {
                            let popover = cx.entity().downgrade();
                            let mut list = div()
                                .flex()
                                .flex_col()
                                .gap(gpui::px(2.0))
                                .min_w(gpui::px(200.0));
                            for item in &plugin_commands {
                                let page = page.clone();
                                let popover = popover.clone();
                                let plugin = item.plugin_id.clone();
                                let command = item.command.id.clone();
                                let row = layout::menu_item(
                                    ["chat-plugin-command", &plugin, &command].join(":"),
                                    item.command.label.clone(),
                                )
                                .when_some(item.command.icon_color, |row, color| {
                                    row.text_color(super::plugin_space::palette_tone(color).color(cx))
                                })
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                                    let _ = page.update(cx, |page, cx| {
                                        page.invoke_plugin_command(session, plugin.clone(), command.clone(), cx);
                                    });
                                });
                                list = list.child(row);
                            }
                            list
                        })
                        .into_any_element(),
                );
            }
            let actions = self.plugin_rail.actions.clone();
            body = body.child(super::plugin_space::render_space(
                space,
                state,
                buttons,
                move |plugin, action| {
                    let _ = actions.send((session, plugin.to_owned(), action.to_owned()));
                },
                |placeholder, cx| match placeholder {
                    Placeholder::Allowance { model } => {
                        let dot = div().flex_none().size(gpui::px(8.0)).rounded_full();
                        Some(
                            match self.model_allowance_tone(session, model, now_ms) {
                                Some(tone) => dot.bg(pace_colour(tone, cx)),
                                None => dot.border_1().border_color(cx.theme().muted_foreground),
                            }
                            .into_any_element(),
                        )
                    }
                },
                cx,
            ));
            if self
                .plugin_rail
                .errors
                .get(&session)
                .is_some_and(|errors| errors.contains(plugin_id))
            {
                body = body.child(
                    div()
                        .text_color(cx.theme().danger)
                        .child(labels::INVOKE_FAILED),
                );
            }
        }
        Some(body)
    }

    pub(super) fn invoke_plugin_command(
        &mut self,
        session: DiscussSessionId,
        plugin: String,
        command: String,
        cx: &mut Context<Self>,
    ) {
        let Some(service) = self.bridge.plugins() else { return };
        self.plugin_rail
            .clear_command_error(session, &plugin, &command);
        let plugin_id = plugin.clone();
        let command_id = command.clone();
        let task = self
            .runtime
            .spawn(async move { service.invoke_command(session, &plugin, &command_id).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                match result {
                    Ok(Ok(Some(outcome))) if page.session_id == Some(session) => {
                        cx.emit(super::page::ChatPageEvent::OpenPluginLayers { session, outcome });
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => {
                        page.plugin_rail
                            .set_command_error(session, plugin_id, command, error.to_string())
                    }
                    Err(_) => page.plugin_rail.set_command_error(
                        session,
                        plugin_id,
                        command,
                        crate::labels::plugin_chat::INVOKE_FAILED.into(),
                    ),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn plugin_runtime_commands(&self) -> (Option<DiscussSessionId>, Vec<RuntimeCommand>) {
        let session = self.session_id;
        let commands = session
            .and_then(|id| self.bridge.plugins().map(|service| service.session(id)))
            .map(|projection| {
                projection
                    .commands
                    .into_iter()
                    .map(|item| RuntimeCommand {
                        id: ["plugin", item.plugin_id.as_str(), item.command.id.as_str()].join(":"),
                        label: item.command.label,
                        slash: item.command.slash,
                        plugin_id: item.plugin_id,
                        command_id: item.command.id,
                    })
                    .collect()
            })
            .unwrap_or_default();
        (session, commands)
    }

    fn invoke_plugin_action(
        &mut self,
        session: DiscussSessionId,
        plugin: String,
        action: String,
        cx: &mut Context<Self>,
    ) {
        let Some(service) = self.bridge.plugins() else { return };
        if !service
            .session(session)
            .spaces
            .iter()
            .any(|space| space.plugin_id == plugin)
        {
            return;
        }
        if let Some(errors) = self.plugin_rail.errors.get_mut(&session) {
            errors.remove(&plugin);
        }
        let id = plugin.clone();
        let task = self
            .runtime
            .spawn(async move { service.invoke_action(session, &plugin, &action).await });
        cx.spawn(async move |weak, cx| {
            let failed = !matches!(task.await, Ok(Ok(())));
            let _ = weak.update(cx, |page, cx| {
                if failed {
                    page.plugin_rail
                        .errors
                        .entry(session)
                        .or_default()
                        .insert(id);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
