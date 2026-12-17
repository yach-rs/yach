use std::{collections::HashSet, sync::Arc};

use agent_client_protocol::v1::schema::{EnvVariable, HttpHeader, McpServer, McpServerHttp, McpServerStdio};
use aves::bus::BusRpcContext;
use corv::{
    AssignMcpInput, CreateCustomMcpInput, CustomMcpEntry, CustomMcpScope, DiscussStreamingService, ListCustomMcpsInput,
    SensitiveMcpDescriptor, UnassignMcpInput, discuss_operation_descriptors_with_root_error, dispatch_list_custom_mcps,
};
use gpui::{Context, Entity, IntoElement, Render, SharedString, Subscription, Window, div, prelude::*};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputContentType, InputEvent, InputState, Textarea, TextareaState},
    switch::Switch,
};
use serde_json::json;
use tokio::runtime::Handle;

use crate::{components::Button, labels::harness_panel as labels, settings::pages::types::labeled};
use hades::utils::error::YachError;

#[derive(Clone)]
enum Retry {
    Load,
    Create,
    Assignment(String, bool),
}

pub(super) struct CustomMcps {
    provider: String,
    runtime: Handle,
    context: BusRpcContext,
    service: Option<Arc<dyn DiscussStreamingService>>,
    entries: Vec<CustomMcpEntry>,
    assigned: HashSet<String>,
    loading: bool,
    busy: bool,
    expanded: bool,
    adding: bool,
    http: bool,
    name: Entity<InputState>,
    endpoint: Entity<InputState>,
    args: Entity<TextareaState>,
    pairs: Vec<(Entity<InputState>, Entity<InputState>)>,
    error: Option<(&'static str, Retry)>,
    _name_subscription: Subscription,
}

impl CustomMcps {
    pub(super) fn new<Parent: 'static>(
        provider_name: String,
        runtime: &Handle,
        context: BusRpcContext,
        service: Option<Arc<dyn DiscussStreamingService>>,
        window: &mut Window,
        cx: &mut Context<Parent>,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let name = cx.new(|cx| InputState::new(window, cx));
            let endpoint = cx.new(|cx| InputState::new(window, cx));
            let args = cx.new(|cx| TextareaState::new(window, cx).rows(3));
            let subscription = cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            let mut this = Self {
                provider: provider_name,
                runtime: runtime.clone(),
                context,
                service,
                entries: Vec::new(),
                assigned: HashSet::new(),
                loading: false,
                busy: false,
                expanded: false,
                adding: false,
                http: false,
                name,
                endpoint,
                args,
                pairs: Vec::new(),
                error: None,
                _name_subscription: subscription,
            };
            this.load(cx);
            this
        })
    }

    pub(super) fn summary(&self) -> SharedString {
        labels::mcp_summary(self.assigned.len()).into()
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.busy {
            return;
        }
        self.loading = true;
        if !matches!(self.error.as_ref(), Some((_, Retry::Assignment(_, _)))) {
            self.error = None;
        }
        let context = self.context.clone();
        let provider = self.provider.clone();
        let task = self.runtime.spawn(async move {
            let entries = dispatch_list_custom_mcps(&context, ListCustomMcpsInput {})
                .await
                .map_err(|_| ())?
                .entries;
            // This query's generated dispatcher is not re-exported by the pinned Corv crate.
            let op = discuss_operation_descriptors_with_root_error::<YachError>()
                .into_iter()
                .find(|op| op.qualified_operation == "discuss.listProviderMcpAssignments")
                .ok_or(())?;
            let reply = (op.dispatch)(context, json!({"providerName": provider}))
                .await
                .map_err(|_| ())?;
            let names = reply
                .get("mcpNames")
                .or_else(|| reply.get("mcp_names"))
                .cloned()
                .ok_or(())?;
            let names = serde_json::from_value::<HashSet<String>>(names).map_err(|_| ())?;
            Ok::<_, ()>((entries, names))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok((entries, names))) => {
                        this.entries = entries;
                        this.assigned = names;
                    }
                    _ if this.error.is_none() => this.error = Some((labels::MCP_LOAD_FAILED, Retry::Load)),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn assign(&mut self, name: String, enabled: bool, cx: &mut Context<Self>) {
        if self.busy || self.loading {
            return;
        }
        let Some(service) = self.service.clone() else {
            self.error = Some((labels::MCP_ASSIGN_FAILED, Retry::Assignment(name, enabled)));
            cx.notify();
            return;
        };
        self.busy = true;
        self.error = None;
        let provider = self.provider.clone();
        let target = name.clone();
        let task = self.runtime.spawn(async move {
            if enabled {
                service
                    .assign_mcp(AssignMcpInput {
                        scope_kind: CustomMcpScope::Provider,
                        scope_id: provider,
                        mcp_name: target,
                    })
                    .await
            } else {
                service
                    .unassign_mcp(UnassignMcpInput {
                        scope_kind: CustomMcpScope::Provider,
                        scope_id: provider,
                        mcp_name: target,
                    })
                    .await
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                if matches!(result, Ok(Ok(_))) {
                    if enabled {
                        this.assigned.insert(name);
                    } else {
                        this.assigned.remove(&name);
                    }
                    this.adding = false;
                    this.load(cx);
                } else {
                    let label = if enabled {
                        labels::MCP_ASSIGN_FAILED
                    } else {
                        labels::MCP_UNASSIGN_FAILED
                    };
                    this.error = Some((label, Retry::Assignment(name, enabled)));
                    this.load(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.loading {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let endpoint = self.endpoint.read(cx).value().to_string();
        let pairs: Vec<(String, String)> = self
            .pairs
            .iter()
            .map(|(key, value)| (key.read(cx).value().to_string(), value.read(cx).value().to_string()))
            .collect();
        let args = self.args.read(cx).value().to_string();
        let descriptor = custom_descriptor(self.http, name.clone(), endpoint, &args, pairs);
        let Some(service) = self.service.clone() else {
            self.error = Some((labels::MCP_CREATE_FAILED, Retry::Create));
            cx.notify();
            return;
        };
        self.busy = true;
        self.error = None;
        let target = name.clone();
        let task = self.runtime.spawn(async move {
            service
                .create_custom_mcp(CreateCustomMcpInput {
                    name: target,
                    descriptor: SensitiveMcpDescriptor(descriptor),
                })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                if matches!(result, Ok(Ok(_))) {
                    this.assign(name, true, cx);
                } else {
                    this.error = Some((labels::MCP_CREATE_FAILED, Retry::Create));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        match self.error.as_ref().map(|(_, retry)| retry.clone()) {
            Some(Retry::Load) => self.load(cx),
            Some(Retry::Create) => self.create(cx),
            Some(Retry::Assignment(name, enabled)) => self.assign(name, enabled, cx),
            None => {}
        }
    }
}

fn custom_descriptor(
    http: bool,
    name: String,
    endpoint: String,
    args: &str,
    pairs: Vec<(String, String)>,
) -> McpServer {
    if http {
        let headers = pairs
            .into_iter()
            .map(|(name, value)| HttpHeader::new(name, value))
            .collect();
        McpServer::Http(McpServerHttp::new(name, endpoint).headers(headers))
    } else {
        let env = pairs
            .into_iter()
            .map(|(name, value)| EnvVariable::new(name, value))
            .collect();
        let args = args
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        McpServer::Stdio(McpServerStdio::new(name, endpoint).args(args).env(env))
    }
}

#[cfg(test)]
mod tests {
    use agent_client_protocol::v1::schema::McpServer;

    use super::custom_descriptor;

    #[test]
    fn stdio_descriptor_preserves_fields() {
        let descriptor = custom_descriptor(
            false,
            "tools".into(),
            "bin/server".into(),
            "--one\n\n two ",
            vec![("KEY".into(), "value".into())],
        );
        let McpServer::Stdio(server) = descriptor else {
            panic!("expected stdio")
        };
        assert_eq!(server.name, "tools");
        assert_eq!(server.command, std::path::PathBuf::from("bin/server"));
        assert_eq!(server.args, ["--one", " two "]);
        assert_eq!(server.env.len(), 1);
        assert_eq!(server.env[0].name, "KEY");
        assert_eq!(server.env[0].value, "value");
    }

    #[test]
    fn http_descriptor_preserves_fields() {
        let descriptor = custom_descriptor(
            true,
            "remote".into(),
            "https://example.test/mcp".into(),
            "ignored",
            vec![("Authorization".into(), "value".into())],
        );
        let McpServer::Http(server) = descriptor else {
            panic!("expected http")
        };
        assert_eq!(server.name, "remote");
        assert_eq!(server.url, "https://example.test/mcp");
        assert_eq!(server.headers.len(), 1);
        assert_eq!(server.headers[0].name, "Authorization");
        assert_eq!(server.headers[0].value, "value");
    }
}

impl Render for CustomMcps {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let disabled = self.busy || self.loading;
        let assignment_failed = matches!(self.error.as_ref(), Some((_, Retry::Assignment(_, _))));
        let mut root = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Button::new("mcp-expand")
                    .ghost()
                    .label(labels::CUSTOM_MCP)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.expanded = !this.expanded;
                        cx.notify();
                    })),
            )
            .child(self.summary());
        if !self.expanded {
            return root;
        }
        if self.loading {
            root = root.child(labels::MCP_LOADING);
        }
        if !self.loading && self.entries.is_empty() && self.error.is_none() {
            root = root.child(labels::MCP_EMPTY);
        }
        for (index, entry) in self.entries.iter().enumerate() {
            let name = entry.name.clone();
            let detail = match &entry.descriptor.0 {
                McpServer::Stdio(server) => server.command.to_string_lossy().into_owned(),
                McpServer::Http(_) => labels::MCP_HTTP.to_owned(),
                _ => entry.transport_kind.clone(),
            };
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().flex().flex_col().child(name.clone()).child(detail))
                    .child(
                        Switch::new(("mcp-assignment", index))
                            .checked(self.assigned.contains(&name))
                            .disabled(disabled || assignment_failed)
                            .on_change(
                                cx.listener(move |this, enabled: &bool, _, cx| this.assign(name.clone(), *enabled, cx)),
                            ),
                    ),
            );
        }
        if let Some((label, _)) = self.error.as_ref() {
            root = root
                .child(div().text_color(cx.theme().danger).child(*label))
                .child(
                    Button::new("mcp-retry")
                        .outline()
                        .label(labels::RETRY)
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                );
        }
        if !self.adding {
            return root.child(
                Button::new("mcp-add-open")
                    .outline()
                    .label(labels::ADD_SERVER)
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.adding = true;
                        cx.notify();
                    })),
            );
        }
        root = root
            .child(labeled(labels::NAME, Input::new(&self.name), cx))
            .child(labels::TRANSPORT)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("mcp-stdio")
                            .outline()
                            .label(labels::MCP_STDIO)
                            .disabled(disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.http = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("mcp-http")
                            .outline()
                            .label(labels::MCP_HTTP)
                            .disabled(disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.http = true;
                                cx.notify();
                            })),
                    ),
            )
            .child(labeled(
                if self.http { labels::URL } else { labels::COMMAND },
                Input::new(&self.endpoint),
                cx,
            ));
        if !self.http {
            root = root.child(labeled(labels::MCP_ARGUMENT_LINES, Textarea::new(&self.args), cx));
        }
        root = root.child(if self.http {
            labels::HEADERS
        } else {
            labels::ENVIRONMENT
        });
        for (index, (key, value)) in self.pairs.iter().enumerate() {
            root = root.child(
                div()
                    .flex()
                    .gap_2()
                    .child(Input::new(key).aria_label(labels::MCP_KEY))
                    .child(
                        Input::new(value)
                            .aria_label(labels::MCP_VALUE)
                            .content_type(InputContentType::Password)
                            .mask_toggle(),
                    )
                    .child(
                        Button::new(("mcp-remove-pair", index))
                            .outline()
                            .label(labels::MCP_REMOVE_ROW)
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if index < this.pairs.len() {
                                    this.pairs.remove(index);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        root.child(
            Button::new("mcp-add-pair")
                .outline()
                .label(labels::MCP_ADD_ROW)
                .disabled(disabled)
                .on_click(cx.listener(|this, _, window, cx| {
                    let key = cx.new(|cx| InputState::new(window, cx));
                    let value = cx.new(|cx| InputState::new(window, cx).masked(true));
                    this.pairs.push((key, value));
                    cx.notify();
                })),
        )
        .child(
            Button::new("mcp-create")
                .primary()
                .label(labels::ADD)
                .disabled(disabled || self.name.read(cx).value().trim().is_empty() || assignment_failed)
                .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
        )
        .child(
            Button::new("mcp-cancel")
                .ghost()
                .label(labels::CANCEL)
                .disabled(disabled || assignment_failed)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.adding = false;
                    cx.notify();
                })),
        )
    }
}
