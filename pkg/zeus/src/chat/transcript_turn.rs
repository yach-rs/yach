//! One transcript turn: its speaker line, reply metrics, action buttons and message parts.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _};

use {
    crate::application::theme::code_text, crate::chat::fullscreen::open_web_link,
    crate::chat::transcript::LUCIDE_BOT_SVG, crate::chat::transcript::LUCIDE_WRENCH_SVG,
    crate::chat::transcript::PHOSPHOR_BRAIN_SVG, crate::chat::transcript::PHOSPHOR_STAR_SVG,
    crate::chat::transcript::TranscriptAction, crate::chat::transcript::TranscriptUiAction,
    crate::chat::transcript::TranscriptView, crate::chat::transcript::display_toggle_disabled,
    crate::chat::transcript::display_visible, crate::chat::transcript::element_key,
    crate::chat::transcript::is_delegation, crate::chat::transcript::markdown_view,
    crate::chat::transcript::plan_markdown, crate::chat::transcript::render_image, crate::chat::transcript::text_view,
    crate::chat::transcript_rows::ActivityKind, crate::chat::transcript_rows::Tone,
    crate::chat::transcript_rows::status_chip, crate::chat::view_model::MessagePart, crate::chat::view_model::Speaker,
    crate::chat::view_model::ToolIdentity, crate::chat::view_model::TranscriptProjection,
    crate::chat::view_model::Turn, crate::chat::view_model::TurnLifecycle, crate::chat::view_model::assistant_markdown,
    crate::chat::view_model::code_block_markdown, crate::chat::view_model::pretty_json,
    crate::chat::view_model::strip_section_markers, crate::chat::view_model::table_markdown, crate::components::Button,
    crate::components::Icon, crate::labels::chat as labels, crate::settings::store::AssistantReadingSettings,
};

impl TranscriptView<'_> {
    /// Builds the speaker line and its live or terminal reply metrics.
    fn turn_header(&self, turn: &Turn, projection: Option<&TranscriptProjection>, cx: &mut App) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let active = turn.lifecycle == TurnLifecycle::Streaming;
        let assistant = turn.speaker == Speaker::Assistant;
        let name = if assistant {
            self.assistant_name.to_owned()
        } else {
            turn.persisted_role
                .as_deref()
                .map(labels::saved_turn_role)
                .unwrap_or(match turn.speaker {
                    Speaker::User => labels::saved_turn_role("user"),
                    _ => labels::saved_turn_role("notification"),
                })
                .to_owned()
        };
        let mut head = div().flex().items_center().gap_2().min_w_0().child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .child(name),
        );
        if let Some(time) = turn
            .at_ms
            .map(labels::turn_time)
            .filter(|time| !time.is_empty())
        {
            head = head.child(div().text_size(px(12.0)).text_color(muted).child(time));
        }
        if assistant {
            head = head.children(match &turn.lifecycle {
                TurnLifecycle::Streaming if self.turn_active => Some(status_chip(
                    Tone::Active,
                    labels::TURN_WORKING,
                    element_key("turn-status", &turn.identity, 0),
                    self.activity,
                    cx,
                )),
                TurnLifecycle::Streaming => None,
                TurnLifecycle::Complete => Some(status_chip(
                    Tone::Passed,
                    labels::TURN_COMPLETED,
                    element_key("turn-status", &turn.identity, 0),
                    self.activity,
                    cx,
                )),
                TurnLifecycle::Failed(_) => Some(status_chip(
                    Tone::Failed,
                    labels::TURN_FAILED,
                    element_key("turn-status", &turn.identity, 0),
                    self.activity,
                    cx,
                )),
                TurnLifecycle::Stopped(_) => None,
            });
            let start = projection.and_then(|p| p.turn_start(&turn.identity));
            if active
                && self.turn_active
                && let Some(activity) = self.activity
            {
                head = head.child(activity.slot(
                    element_key("turn-elapsed", &turn.identity, 0),
                    ActivityKind::Elapsed(start),
                ));
            } else {
                let usage = projection.and_then(|p| p.turn_usage(&turn.identity));
                let elapsed = usage
                    .filter(|_| !matches!(turn.lifecycle, TurnLifecycle::Stopped(_)))
                    .and_then(|usage| usage.end_to_end_ms)
                    .filter(|ms| *ms > 0);
                let rate = usage
                    .filter(|usage| {
                        turn.lifecycle == TurnLifecycle::Complete
                            && !usage.incomplete
                            && usage.output_tokens.is_some_and(|count| count > 0)
                    })
                    .and_then(|usage| usage.tokens_per_second());
                let metrics = if active && self.turn_active {
                    labels::reply_live_elapsed(start.map(|start| start.elapsed()))
                } else {
                    labels::reply_terminal_metrics(elapsed, projection.and_then(|p| p.turn_ttft(&turn.identity)), rate)
                };
                head = head.child(div().text_size(px(12.0)).text_color(muted).child(metrics));
            }
        }
        let mut line = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .w_full()
            .min_w_0()
            .child(head);
        if assistant {
            line = line.child(self.action_cluster(turn, active));
        } else if turn.speaker == Speaker::User && !self.controls.read_only {
            let text: String = turn
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Markdown(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            if !text.is_empty() {
                let identity = turn.identity.clone();
                let on_action = Arc::clone(self.on_action);
                line = line.child(
                    Button::new(element_key("chat-save-response", &identity, 0))
                        .outline()
                        .icon(Icon::default().data(PHOSPHOR_STAR_SVG))
                        .tooltip(labels::SAVE_AS_RESPONSE)
                        .accessibility_label(labels::SAVE_AS_RESPONSE)
                        .on_click(move |_, _, app| {
                            on_action(TranscriptUiAction::SaveResponse(identity.clone(), text.clone()), app)
                        }),
                );
            }
        }
        line
    }

    pub(super) fn render_turn(
        &self,
        turn: &Turn,
        can_retry: bool,
        projection: Option<&TranscriptProjection>,
        cx: &mut App,
    ) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let popover = theme.popover;
        let theme_border = theme.border;
        let active = turn.lifecycle == TurnLifecycle::Streaming;
        let assistant = turn.speaker == Speaker::Assistant;
        let line = self.turn_header(turn, projection, cx);
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w_full()
            .min_w_0()
            .child(line);
        for note in [
            turn.unreadable.then_some(labels::UNREADABLE_SAVED_TURN),
            turn.has_hidden_structured_content
                .then_some(labels::STRUCTURED_TURN_CONTENT),
        ]
        .into_iter()
        .flatten()
        {
            row = row.child(div().text_size(px(12.0)).text_color(muted).child(note));
        }

        let mut body = div().flex().flex_col().gap_2().w_full().min_w_0();
        if turn.speaker == Speaker::User {
            body = body.px(px(12.0)).py(px(8.0)).bg(popover).rounded(px(4.0));
        }
        let thoughts_visible = display_visible(
            self.settings.thinking,
            active,
            self.controls.thoughts_toggled(&turn.identity),
        );
        let assistant_settings = assistant.then_some(self.settings);
        let column_width = self.column_width.map(|width| {
            if turn.speaker == Speaker::User {
                (width - px(24.0)).max(px(0.0))
            } else {
                width
            }
        });
        // Hidden tool calls and thinking between two pieces of output leave a rule in their place.
        let (mut rendered_any, mut rule_due) = (false, false);
        for (index, part) in turn.parts.iter().enumerate() {
            let hidden = match part {
                MessagePart::Thought(_) => !thoughts_visible,
                MessagePart::ToolCall(tool) => {
                    !self
                        .controls
                        .row_visible(turn, is_delegation(tool, self.subagents), self.settings)
                }
                _ => false,
            };
            if hidden {
                rule_due |= rendered_any;
                continue;
            }
            if rule_due {
                body = body.child(div().w_full().h(px(1.0)).my_1().bg(theme_border));
                rule_due = false;
            }
            rendered_any = true;
            body = match part {
                MessagePart::Markdown(text) => body.child(self.markdown(turn, index, text, assistant_settings)),
                MessagePart::Code { language, source } => body.child(self.markdown(
                    turn,
                    index,
                    &code_block_markdown(language.as_deref(), source),
                    assistant_settings,
                )),
                MessagePart::Table { headers, rows } => {
                    body.child(self.markdown(turn, index, &table_markdown(headers, rows), assistant_settings))
                }
                MessagePart::Image { mime_type, data, uri } => body.child(render_image(
                    &turn.identity,
                    index,
                    mime_type.as_deref(),
                    data.as_deref(),
                    uri.as_deref(),
                    self.on_action,
                    column_width,
                )),
                MessagePart::ResourceLink { name, uri } => {
                    let target: gpui::SharedString = uri.clone().into();
                    body.child(
                        div()
                            .id(element_key("chat-resource", &turn.identity, index))
                            .flex()
                            .gap_2()
                            .child(name.clone())
                            .child(code_text(uri.clone()))
                            .on_click(move |event, window, cx| open_web_link(&target, event, window, cx)),
                    )
                }
                MessagePart::Uninterpreted(value) => body.child(
                    pretty_json(value)
                        .map(|text| {
                            text_view(
                                element_key("chat-structured", &turn.identity, index),
                                code_block_markdown(None, &text),
                                assistant_settings,
                            )
                        })
                        .unwrap_or_else(|| {
                            div()
                                .child(labels::STRUCTURED_TURN_CONTENT)
                                .into_any_element()
                        }),
                ),
                MessagePart::Thought(text) => body.child(self.markdown(turn, index, text, assistant_settings)),
                MessagePart::Plan(entries) => {
                    body.child(self.markdown(turn, index, &plan_markdown(entries), assistant_settings))
                }
                MessagePart::ToolCall(tool) => {
                    let identity = ToolIdentity {
                        turn: turn.identity.clone(),
                        part_index: index,
                    };
                    let expanded = self.controls.tool_expanded(&identity);
                    let selected = self.controls.selected_tool() == Some(&identity);
                    body.child(self.tool_row(tool, identity, expanded, selected, cx))
                }
            };
        }
        row = row.child(body);
        match &turn.lifecycle {
            TurnLifecycle::Failed(reason) => {
                let retry = can_retry.then(|| {
                    let on_action = Arc::clone(self.on_action);
                    let identity = turn.identity.clone();
                    Button::new(element_key("chat-retry", &turn.identity, 0))
                        .outline()
                        .small()
                        .label(labels::RETRY_MESSAGE)
                        .on_click(move |_, _, app| on_action(TranscriptUiAction::RetryMessage(identity.clone()), app))
                });
                row = row.child(error_block(labels::turn_failure(reason), retry, cx));
            }
            TurnLifecycle::Stopped(reason) => {
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(div().size(px(8.0)).flex_shrink_0().bg(muted))
                        .child(labels::turn_stopped(reason, turn.ended_at_ms)),
                );
            }
            TurnLifecycle::Streaming | TurnLifecycle::Complete => {}
        }
        row.into_any_element()
    }

    /// Right-aligned icon buttons on an assistant speaker line.
    fn action_cluster(&self, turn: &Turn, active: bool) -> Div {
        let identity = turn.identity.clone();
        let markdown = assistant_markdown(turn);
        let mut cluster = div().flex().items_center().gap_2().flex_shrink_0();
        let (mut plain_tools, mut delegations) = (false, false);
        for part in &turn.parts {
            if let MessagePart::ToolCall(tool) = part {
                if is_delegation(tool, self.subagents) {
                    delegations = true;
                } else {
                    plain_tools = true;
                }
            }
        }
        if plain_tools {
            let visible = display_visible(self.settings.tool_calls, active, self.controls.tools_toggled(&identity));
            let on_action = Arc::clone(self.on_action);
            let toggle = identity.clone();
            cluster = cluster.child(
                Button::new(element_key("chat-tools", &identity, 0))
                    .outline()
                    .icon(Icon::default().data(LUCIDE_WRENCH_SVG))
                    .tooltip(if visible {
                        labels::HIDE_TOOL_CALLS
                    } else {
                        labels::SHOW_TOOL_CALLS
                    })
                    .selected(visible)
                    .disabled(display_toggle_disabled(self.settings.tool_calls, active))
                    .on_click(move |_, _, app| {
                        on_action(
                            TranscriptUiAction::Action(TranscriptAction::ToggleTools(toggle.clone())),
                            app,
                        )
                    }),
            );
        }
        if delegations {
            let visible = display_visible(
                self.settings.subagents,
                active,
                self.controls.subagents_toggled(&identity),
            );
            let on_action = Arc::clone(self.on_action);
            let toggle = identity.clone();
            cluster = cluster.child(
                Button::new(element_key("chat-subagents", &identity, 0))
                    .outline()
                    .icon(Icon::default().data(LUCIDE_BOT_SVG))
                    .tooltip(if visible {
                        labels::HIDE_SUBAGENTS
                    } else {
                        labels::SHOW_SUBAGENTS
                    })
                    .selected(visible)
                    .disabled(display_toggle_disabled(self.settings.subagents, active))
                    .on_click(move |_, _, app| {
                        on_action(
                            TranscriptUiAction::Action(TranscriptAction::ToggleSubagents(toggle.clone())),
                            app,
                        )
                    }),
            );
        }
        if turn
            .parts
            .iter()
            .any(|part| matches!(part, MessagePart::Thought(_)))
        {
            let visible = display_visible(
                self.settings.thinking,
                active,
                self.controls.thoughts_toggled(&identity),
            );
            let on_action = Arc::clone(self.on_action);
            let toggle = identity.clone();
            cluster = cluster.child(
                Button::new(element_key("chat-thoughts", &identity, 0))
                    .outline()
                    .icon(Icon::default().data(PHOSPHOR_BRAIN_SVG))
                    .tooltip(if visible {
                        labels::HIDE_THINKING
                    } else {
                        labels::SHOW_THINKING
                    })
                    .selected(visible)
                    .disabled(display_toggle_disabled(self.settings.thinking, active))
                    .on_click(move |_, _, app| {
                        on_action(
                            TranscriptUiAction::Action(TranscriptAction::ToggleThoughts(toggle.clone())),
                            app,
                        )
                    }),
            );
        }
        cluster.child(
            Button::new(element_key("chat-copy", &identity, 0))
                .outline()
                .icon(IconName::Copy)
                .tooltip(labels::COPY_MARKDOWN)
                .on_click(move |_, _, app| app.write_to_clipboard(gpui::ClipboardItem::new_string(markdown.clone()))),
        )
    }

    fn markdown(
        &self,
        turn: &Turn,
        part_index: usize,
        markdown: &str,
        settings: Option<&AssistantReadingSettings>,
    ) -> AnyElement {
        let markdown = if turn.speaker == Speaker::Assistant {
            strip_section_markers(markdown)
        } else {
            markdown.into()
        };
        div()
            .w_full()
            .min_w_0()
            .child(markdown_view(
                turn,
                part_index,
                &markdown,
                self.on_action,
                settings,
                self.image_dir,
                self.column_width.map(|width| {
                    if turn.speaker == Speaker::User {
                        (width - px(24.0)).max(px(0.0))
                    } else {
                        width
                    }
                }),
            ))
            .into_any_element()
    }
}

/// Inset block with a danger edge for failures that belong to one turn.
pub(super) fn error_block(text: String, action: Option<Button>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .w_full()
        .min_w_0()
        .bg(theme.muted)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .w(px(2.0))
                .flex_shrink_0()
                .self_stretch()
                .bg(theme.danger),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .flex_1()
                .min_w_0()
                .px(px(12.0))
                .py(px(8.0))
                .child(div().min_w_0().flex_1().child(text))
                .children(action),
        )
}
