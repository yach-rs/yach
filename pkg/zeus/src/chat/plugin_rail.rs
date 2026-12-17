//! Session-scoped plugin spaces and their action lifecycle.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use corv::DiscussSessionId;
use gpui::{Context, Task};
use hermes::DiscussBridge;
use tokio::sync::mpsc;

use super::{page::ChatPage, plugin_space::SpaceState};
use crate::commands::RuntimeCommand;

pub(super) type Action = (DiscussSessionId, String, String);

pub(super) struct PluginRail {
    open: HashMap<DiscussSessionId, HashSet<String>>,
    pub(super) spaces: RefCell<HashMap<DiscussSessionId, SpaceState>>,
    pub(super) errors: HashMap<DiscussSessionId, HashSet<String>>,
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
                            page.plugin_rail.open.retain(|session, open| {
                                let current = service.session(*session);
                                open.retain(|id| current.spaces.iter().any(|space| &space.plugin_id == id));
                                !open.is_empty()
                            });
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
            open: HashMap::new(),
            spaces: RefCell::new(HashMap::new()),
            errors: HashMap::new(),
            actions,
            _actions: actions_task,
            _watch: watch,
        }
    }

    pub(super) fn is_open(&self, session: DiscussSessionId, plugin: &str) -> bool {
        self.open
            .get(&session)
            .is_some_and(|open| open.contains(plugin))
    }

    pub(super) fn toggle(&mut self, session: DiscussSessionId, plugin: String) {
        let open = self.open.entry(session).or_default();
        if !open.remove(&plugin) {
            open.insert(plugin);
        }
    }

    pub(super) fn close(&mut self, session: DiscussSessionId) {
        self.open.remove(&session);
    }
}

impl ChatPage {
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
