//! Retained mobile presentation of the host's session-scoped plugin contributions.

use std::collections::HashSet;
use std::rc::Rc;

use corv::DiscussSessionId;
use hermes::plugins::{CaptureOutcome, ChoiceLayer, PluginColor, SessionPlugins, SpaceNode, Tone};
use hermes::{Call, CallSuccess, PipeClient};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::chat::OpenChat;
use crate::common::{HostReason, HostStatus};
use crate::shell::{Interaction, SCREENS, call_status};
use crate::{MobileApp, PluginChoiceRow, PluginInk, PluginNodeRow};

struct Sheet {
    session: DiscussSessionId,
    plugin: String,
    command: String,
    generation: u64,
    layers: Vec<ChoiceLayer>,
    path: Vec<String>,
    pending: bool,
}

#[derive(Default)]
pub(crate) struct ChatPlugins {
    session: Option<DiscussSessionId>,
    projection: Option<SessionPlugins>,
    rows: Rc<VecModel<PluginNodeRow>>,
    choices: Rc<VecModel<PluginChoiceRow>>,
    collapsed: HashSet<(String, Vec<usize>)>,
    row_keys: Vec<(String, Vec<usize>)>,
    sheet: Option<Sheet>,
    live: bool,
}

impl ChatPlugins {
    pub(crate) fn show(&mut self, app: &MobileApp, chat: &OpenChat) {
        self.show_optional(app, Some(chat), None, false);
    }

    pub(crate) fn show_optional(
        &mut self,
        app: &MobileApp,
        chat: Option<&OpenChat>,
        client: Option<&PipeClient>,
        connected: bool,
    ) {
        let session = chat.map(|open| open.session);
        if self.session != session {
            self.session = session;
            self.projection = None;
            self.collapsed.clear();
            self.sheet = None;
        }
        self.live = connected && session.is_some_and(|id| client.is_some_and(|c| c.plugins_fresh(id)));
        if self.live
            && let Some(projection) = session.and_then(|id| client.and_then(|c| c.plugins(id)))
        {
            if self
                .projection
                .as_ref()
                .is_none_or(|old| old.revision != projection.revision)
            {
                self.projection = Some(projection);
                self.reset_sheet();
            } else {
                self.projection = Some(projection);
            }
        }
        self.render(app);
    }

    fn reset_sheet(&mut self) {
        let Some(sheet) = self.sheet.as_mut() else { return };
        let command = self.projection.as_ref().and_then(|projection| {
            projection
                .commands
                .iter()
                .find(|entry| entry.plugin_id == sheet.plugin && entry.command.id == sheet.command)
        });
        if let Some((layer, revision)) = command
            .and_then(|entry| entry.command.choice.clone())
            .zip(self.projection.as_ref().map(|p| p.revision))
        {
            sheet.generation = revision;
            sheet.layers = vec![layer];
            sheet.path.clear();
        } else {
            self.sheet = None;
        }
    }

    pub(crate) fn open_layers(&mut self, app: &MobileApp, session: DiscussSessionId, outcome: CaptureOutcome) {
        if self.session != Some(session) {
            return;
        }
        if let Some(layer) = outcome.layer {
            self.sheet = Some(Sheet {
                session,
                plugin: outcome.plugin_id,
                command: outcome.command_id,
                generation: outcome.generation,
                layers: vec![layer],
                path: Vec::new(),
                pending: false,
            });
            if self
                .projection
                .as_ref()
                .is_some_and(|p| p.revision != outcome.generation)
            {
                self.reset_sheet();
            }
        }
        self.render(app);
    }

    fn render(&mut self, app: &MobileApp) {
        let mut rows = Vec::new();
        self.row_keys.clear();
        if let Some(projection) = &self.projection {
            for space in &projection.spaces {
                flatten(
                    &space.nodes,
                    &space.plugin_id,
                    &mut Vec::new(),
                    &self.collapsed,
                    &mut rows,
                    &mut self.row_keys,
                );
            }
        }
        self.rows.set_vec(rows);
        app.set_plugin_rows(ModelRc::from(self.rows.clone()));
        app.set_plugins_available(
            self.projection
                .as_ref()
                .is_some_and(|p| !p.spaces.is_empty()),
        );
        app.set_plugins_disconnected(!self.live);
        app.set_plugin_sheet_open(self.sheet.is_some());
        let layer = self.sheet.as_ref().and_then(|sheet| sheet.layers.last());
        self.choices.set_vec(
            layer
                .map(|layer| {
                    layer
                        .options
                        .iter()
                        .map(|option| PluginChoiceRow {
                            id: option.id.clone().into(),
                            label: option.label.clone().into(),
                            detail: option.detail.clone().unwrap_or_default().into(),
                            marked: option.marked,
                            has_next: option.next.is_some(),
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        );
        app.set_plugin_sheet_rows(ModelRc::from(self.choices.clone()));
        app.set_plugin_sheet_title(
            layer
                .map(|layer| layer.title.clone())
                .unwrap_or_default()
                .into(),
        );
        app.set_plugin_sheet_can_back(
            self.sheet
                .as_ref()
                .is_some_and(|sheet| !sheet.path.is_empty()),
        );
        app.set_plugin_sheet_disabled(!self.live || self.sheet.as_ref().is_some_and(|sheet| sheet.pending));
    }
}

fn palette_ink(color: PluginColor) -> PluginInk {
    match color {
        PluginColor::Cyan => PluginInk::Cyan,
        PluginColor::Violet => PluginInk::Violet,
        PluginColor::Yellow => PluginInk::Yellow,
        PluginColor::Blue => PluginInk::Blue,
        PluginColor::Orange => PluginInk::Orange,
        PluginColor::Magenta => PluginInk::Magenta,
        PluginColor::Red => PluginInk::Red,
        PluginColor::Sky => PluginInk::Sky,
        PluginColor::Text => PluginInk::Text,
        PluginColor::Muted => PluginInk::Muted,
        PluginColor::Green => PluginInk::Green,
    }
}

fn flatten(
    nodes: &[SpaceNode],
    plugin: &str,
    path: &mut Vec<usize>,
    collapsed: &HashSet<(String, Vec<usize>)>,
    rows: &mut Vec<PluginNodeRow>,
    keys: &mut Vec<(String, Vec<usize>)>,
) {
    for (index, node) in nodes.iter().enumerate() {
        path.push(index);
        let key = (plugin.to_owned(), path.clone());
        let mut row = PluginNodeRow {
            plugin_id: plugin.into(),
            depth: i32::try_from(path.len() - 1).unwrap_or(i32::MAX),
            ..Default::default()
        };
        match node {
            SpaceNode::Section {
                title,
                color,
                icon_color,
                collapsible,
                collapsed: default,
                children,
            } => {
                row.kind = "section".into();
                row.label = title.clone().into();
                row.ink = color.map_or(PluginInk::Inherit, palette_ink);
                row.icon_ink = icon_color.map_or(PluginInk::Inherit, palette_ink);
                row.collapsible = *collapsible;
                row.collapsed = *default ^ collapsed.contains(&key);
                let hidden = row.collapsed && *collapsible;
                rows.push(row);
                keys.push(key);
                if !hidden {
                    flatten(children, plugin, path, collapsed, rows, keys);
                }
            }
            SpaceNode::Text { text, tone, color } => {
                row.kind = "text".into();
                row.label = text.clone().into();
                row.ink = color.map_or(
                    match tone {
                        Tone::Normal => PluginInk::Inherit,
                        Tone::Muted => PluginInk::Muted,
                        Tone::Error => PluginInk::Error,
                    },
                    palette_ink,
                );
                rows.push(row);
                keys.push(key);
            }
            SpaceNode::Row {
                label,
                detail,
                color,
                detail_color,
            } => {
                row.kind = "row".into();
                row.label = label.clone().into();
                row.detail = detail.clone().unwrap_or_default().into();
                row.ink = color.map_or(PluginInk::Inherit, palette_ink);
                row.detail_ink = detail_color.map_or(PluginInk::Inherit, palette_ink);
                rows.push(row);
                keys.push(key);
            }
            SpaceNode::Action { id, label, color } => {
                row.kind = "action".into();
                row.label = label.clone().into();
                row.action_id = id.clone().into();
                row.ink = color.map_or(PluginInk::Inherit, palette_ink);
                rows.push(row);
                keys.push(key);
            }
        }
        path.pop();
    }
}

pub(crate) fn bind(app: &MobileApp, interaction: &Interaction) {
    let weak = app.as_weak();
    app.on_plugin_toggle_section(move |plugin, index| {
        let Some(app) = weak.upgrade() else { return };
        SCREENS.with(|screens| {
            let mut screens = screens.borrow_mut();
            let state = &mut screens.chat_plugins;
            if !state.live {
                return;
            }
            let Some(key) = usize::try_from(index)
                .ok()
                .and_then(|index| state.row_keys.get(index))
                .cloned()
                .filter(|key| key.0 == plugin.as_str())
            else {
                return;
            };
            if !state.collapsed.remove(&key) {
                state.collapsed.insert(key);
            }
            state.render(&app);
        });
    });
    let (this, weak) = (interaction.clone(), app.as_weak());
    app.on_plugin_action(move |plugin, action| {
        let Some(app) = weak.upgrade() else { return };
        let session = SCREENS.with(|screens| {
            let screens = screens.borrow();
            screens
                .chat_plugins
                .live
                .then_some(screens.chat_plugins.session)
                .flatten()
        });
        if let Some(session) = session {
            this.call(&app.as_weak(), false, |_| {
                Some(Call::InvokePluginAction {
                    session,
                    plugin_id: plugin.to_string(),
                    action_id: action.to_string(),
                })
            });
        }
    });
    let weak = app.as_weak();
    app.on_plugin_back(move || {
        if let Some(app) = weak.upgrade() {
            SCREENS.with(|screens| {
                let mut screens = screens.borrow_mut();
                let state = &mut screens.chat_plugins;
                if state.live
                    && let Some(sheet) = &mut state.sheet
                    && !sheet.pending
                    && !sheet.path.is_empty()
                {
                    sheet.path.pop();
                    sheet.layers.pop();
                    state.render(&app);
                }
            });
        }
    });
    let weak = app.as_weak();
    app.on_plugin_sheet_close(move || {
        if let Some(app) = weak.upgrade() {
            SCREENS.with(|screens| {
                let mut screens = screens.borrow_mut();
                screens.chat_plugins.sheet = None;
                screens.chat_plugins.render(&app);
            });
        }
    });
    let (this, weak) = (interaction.clone(), app.as_weak());
    app.on_plugin_choose(move |id| {
        let (Some(app), Some(client)) = (weak.upgrade(), this.client()) else {
            return;
        };
        let request = SCREENS.with(|screens| {
            let mut screens = screens.borrow_mut();
            let state = &mut screens.chat_plugins;
            if !state.live {
                return None;
            }
            let sheet = state.sheet.as_mut()?;
            if sheet.pending || !client.plugins_fresh(sheet.session) {
                return None;
            }
            if client
                .plugins(sheet.session)
                .is_none_or(|p| p.revision != sheet.generation)
            {
                state.projection = client.plugins(sheet.session);
                state.reset_sheet();
                state.render(&app);
                return None;
            }
            let option = sheet
                .layers
                .last()?
                .options
                .iter()
                .find(|option| option.id == id.as_str())?
                .clone();
            sheet.path.push(option.id);
            if let Some(next) = option.next {
                sheet.layers.push(next);
                state.render(&app);
                return None;
            }
            sheet.pending = true;
            let call = Call::ChoosePluginOption {
                session: sheet.session,
                plugin_id: sheet.plugin.clone(),
                command_id: sheet.command.clone(),
                path: sheet.path.clone(),
                generation: sheet.generation,
            };
            let session = sheet.session;
            state.render(&app);
            Some((session, call))
        });
        if let Some((session, call)) = request {
            let weak = app.as_weak();
            this.runtime.spawn(async move {
                let result = client.request(call).await;
                let _ = weak.upgrade_in_event_loop(move |app| {
                    SCREENS.with(|screens| {
                        let mut screens = screens.borrow_mut();
                        if screens
                            .chat
                            .open
                            .as_ref()
                            .is_none_or(|open| open.session != session)
                        {
                            return;
                        }
                        let status = match result {
                            Ok(CallSuccess::PluginDone) => call_status(Ok(())),
                            Ok(_) => HostStatus::ErrorWithRetry(HostReason::HostError),
                            Err(error) => call_status(Err(error)),
                        };
                        if status == HostStatus::Populated {
                            screens.chat_plugins.sheet = None;
                        } else {
                            screens.chat_plugins.projection = client.plugins(session);
                            if let Some(sheet) = screens.chat_plugins.sheet.as_mut() {
                                sheet.pending = false;
                            }
                            screens.chat_plugins.reset_sheet();
                        }
                        if let Some(open) = screens.chat.open.as_mut() {
                            open.outcome = status;
                        }
                        screens.reshow(&app);
                    });
                });
            });
        }
    });
}
