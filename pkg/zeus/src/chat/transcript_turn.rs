//! One transcript turn: its speaker line, reply metrics, action buttons and message parts.

use std::{borrow::Cow, sync::Arc};

use gpui::{
    AnyElement, App, AssetSource as _, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_kit::assets::{IconName, icon_assets};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _,
};
use hermes::split_session_message;

use {
    crate::application::theme::code_text,
    crate::chat::transcript::ItemRow,
    crate::chat::transcript::LUCIDE_BOT_SVG,
    crate::chat::transcript::PHOSPHOR_BRAIN_SVG,
    crate::chat::transcript::PHOSPHOR_STAR_SVG,
    crate::chat::transcript::TranscriptAction,
    crate::chat::transcript::TranscriptUiAction,
    crate::chat::transcript::TranscriptView,
    crate::chat::transcript::activity_rows,
    crate::chat::transcript::display_toggle_disabled,
    crate::chat::transcript::display_visible,
    crate::chat::transcript::element_key,
    crate::chat::transcript::is_delegation,
    crate::chat::transcript::markdown_view,
    crate::chat::transcript::part_hidden,
    crate::chat::transcript::plan_markdown,
    crate::chat::transcript::render_image,
    crate::chat::transcript_rows::ActivityKind,
    crate::chat::transcript_rows::Tone,
    crate::chat::transcript_rows::status_chip,
    crate::chat::view_model::MessagePart,
    crate::chat::view_model::Speaker,
    crate::chat::view_model::ToolIdentity,
    crate::chat::view_model::TranscriptProjection,
    crate::chat::view_model::Turn,
    crate::chat::view_model::TurnLifecycle,
    crate::chat::view_model::pretty_json,
    crate::chat::view_model::speakable_utterances,
    crate::chat::view_model::strip_section_markers,
    crate::chat::view_model::table_markdown,
    crate::components::Button,
    crate::components::Icon,
    crate::components::markdown::{code_block_markdown, open_web_link, preserve_line_breaks, text_view},
    crate::labels::chat as labels,
    crate::settings::store::AssistantLineBreaks,
};

/// Interprets the existing cross-session prefix for display, not authentication.
fn session_message(turn: &Turn) -> Option<(&str, Option<&str>, &str)> {
    if turn.speaker != Speaker::User {
        return None;
    }
    let MessagePart::Markdown(text) = &**turn.parts.first()? else {
        return None;
    };
    split_session_message(text)
}

impl TranscriptView<'_> {
    /// Builds the speaker line and its live or terminal reply metrics.
    pub(super) fn turn_header(&self, turn: &Turn, projection: Option<&TranscriptProjection>, cx: &mut App) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let active = turn.lifecycle == TurnLifecycle::Streaming;
        let assistant = turn.speaker == Speaker::Assistant;
        let message = session_message(turn);
        let name = if assistant {
            turn.author.as_deref().map_or_else(
                || self.assistant_name.to_owned(),
                |author| labels::agent_label(author, author),
            )
        } else if let Some((agent, ticket, _)) = message {
            match ticket {
                Some(ticket) => labels::ticket_message_sender(agent, ticket),
                None => labels::PROJECT_SONYA_SENDER.to_owned(),
            }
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
        // The header gives way before the actions: its metrics truncate rather than run under the buttons.
        let mut head = div()
            .flex()
            .flex_1()
            .items_center()
            .gap_2()
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            );
        if let Some(time) = turn
            .at_ms
            .map(labels::turn_time)
            .filter(|time| !time.is_empty())
        {
            head = head.child(
                div()
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(time),
            );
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
                head = head.child(
                    div()
                        .id(element_key("turn-metrics", &turn.identity, 0))
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .tooltip({
                            let metrics = metrics.clone();
                            move |window, cx| Tooltip::new(metrics.clone()).build(window, cx)
                        })
                        .child(metrics),
                );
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
            line = line.child(
                div()
                    .flex_none()
                    .child(self.action_cluster(turn, active, projection)),
            );
        } else if turn.speaker == Speaker::User && message.is_none() && !self.controls.read_only {
            let text: String = turn
                .parts
                .iter()
                .filter_map(|part| match &**part {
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
        if turn.speaker == Speaker::User && session_message(turn).is_none() {
            body = body.px(px(12.0)).py(px(8.0)).bg(popover).rounded(px(4.0));
        }
        if turn.speaker == Speaker::Assistant {
            for part in activity_rows(turn, self.controls, self.settings, self.subagents) {
                match part {
                    ItemRow::Group(start, end) => body = body.child(self.activity_group(turn, start, end)),
                    ItemRow::Part(index) => body = body.child(self.render_part(turn, index, &turn.parts[index], cx)),
                    _ => {}
                }
            }
            row = row.child(body);
            return row
                .children(self.turn_tail(turn, can_retry, cx))
                .into_any_element();
        }
        // Other speakers retain their original rendering.
        let (mut rendered_any, mut rule_due) = (false, false);
        for (index, part) in turn.parts.iter().enumerate() {
            if self.part_hidden(turn, part) {
                rule_due |= rendered_any;
                continue;
            }
            if rule_due {
                body = body.child(div().w_full().h(px(1.0)).my_1().bg(theme_border));
                rule_due = false;
            }
            rendered_any = true;
            body = body.child(self.render_part(turn, index, part, cx));
        }
        row = row.child(body);
        row.children(self.turn_tail(turn, can_retry, cx))
            .into_any_element()
    }

    /// Whether the reader's settings and toggles hide this part of the turn.
    pub(super) fn part_hidden(&self, turn: &Turn, part: &MessagePart) -> bool {
        part_hidden(self.controls, self.settings, self.subagents, turn, part)
    }

    /// One part of a turn: its text, image, link or tool row.
    pub(super) fn render_part(&self, turn: &Turn, index: usize, part: &MessagePart, cx: &mut App) -> AnyElement {
        let assistant_settings = (turn.speaker == Speaker::Assistant).then_some(self.settings);
        match part {
            MessagePart::Thought(text) => self.thought_row(turn, index, text, cx),
            MessagePart::Markdown(text) => {
                let text = if index == 0 {
                    session_message(turn).map_or(text.as_str(), |(_, _, body)| body)
                } else {
                    text.as_str()
                };
                self.markdown(turn, index, text, self.settings.line_breaks)
            }
            MessagePart::Code { language, source } => self.markdown(
                turn,
                index,
                &code_block_markdown(language.as_deref(), source),
                AssistantLineBreaks::Standard,
            ),
            MessagePart::Table { headers, rows } => self.markdown(
                turn,
                index,
                &table_markdown(headers, rows),
                AssistantLineBreaks::Standard,
            ),
            MessagePart::Image { mime_type, data, uri } => render_image(
                &turn.identity,
                index,
                mime_type.as_deref(),
                data.as_deref(),
                uri.as_deref(),
                self.on_action,
                self.part_width(turn),
            )
            .into_any_element(),
            MessagePart::Audio { .. } => div()
                .text_size(px(12.0))
                .child(labels::VOICE_MESSAGE)
                .into_any_element(),
            MessagePart::ResourceLink { name, uri } => {
                let target: gpui::SharedString = uri.clone().into();
                div()
                    .id(element_key("chat-resource", &turn.identity, index))
                    .flex()
                    .gap_2()
                    .child(name.clone())
                    .child(code_text(uri.clone()))
                    .on_click(move |event, window, cx| open_web_link(&target, event, window, cx))
                    .into_any_element()
            }
            MessagePart::Uninterpreted(value) => pretty_json(value)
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
            MessagePart::Plan(entries) => {
                self.markdown(turn, index, &plan_markdown(entries), AssistantLineBreaks::Standard)
            }
            MessagePart::ToolCall(tool) => {
                let identity = ToolIdentity {
                    turn: turn.identity.clone(),
                    part_index: index,
                };
                let expanded = self.controls.tool_expanded(&identity);
                let selected = self.controls.selected_tool() == Some(&identity);
                self.tool_row(tool, identity, expanded, selected, cx)
            }
        }
    }

    /// The line under a turn that failed or was stopped.
    pub(super) fn turn_tail(&self, turn: &Turn, can_retry: bool, cx: &App) -> Option<AnyElement> {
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
                Some(error_block(labels::turn_failure(reason), retry, cx).into_any_element())
            }
            TurnLifecycle::Stopped(reason) => {
                let muted = cx.theme().muted_foreground;
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(div().size(px(8.0)).flex_shrink_0().bg(muted))
                        .child(labels::turn_stopped(reason, turn.ended_at_ms))
                        .into_any_element(),
                )
            }
            TurnLifecycle::Streaming | TurnLifecycle::Complete => None,
        }
    }

    /// The width a part of this turn has; a user turn's parts sit inside its padded block.
    fn part_width(&self, turn: &Turn) -> Option<gpui::Pixels> {
        self.column_width.map(|width| {
            if turn.speaker == Speaker::User {
                (width - px(24.0)).max(px(0.0))
            } else {
                width
            }
        })
    }

    /// Right-aligned icon buttons on an assistant speaker line.
    fn action_cluster(&self, turn: &Turn, active: bool, projection: Option<&TranscriptProjection>) -> Div {
        let identity = turn.identity.clone();
        let mut cluster = div().flex().items_center().gap_2().flex_shrink_0();
        if turn
            .parts
            .iter()
            .any(|part| matches!(&**part, MessagePart::ToolCall(tool) if is_delegation(tool, self.subagents)))
        {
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
        let eligible = projection.map_or_else(
            || speakable_utterances(turn).is_some(),
            |projection| projection.turn_utterances(&identity).is_some(),
        );
        let speaking = self.speaking == Some(&identity);
        if let Some(label) = read_aloud_label(self.speech_available, eligible, speaking) {
            let on_action = Arc::clone(self.on_action);
            let spoken = identity.clone();
            let icon = if speaking {
                Icon::new(IconName::Square)
            } else {
                SpeechIcons
                    .load(IconName::Volume2.path().as_ref())
                    .ok()
                    .flatten()
                    .map_or_else(|| Icon::new(IconName::Play), |data| Icon::default().data(&data))
            };
            cluster = cluster.child(
                Button::new(element_key("chat-read-aloud", &identity, 0))
                    .outline()
                    .icon(icon)
                    .accessibility_label(label)
                    .tooltip(label)
                    .on_click(move |_, _, app| on_action(TranscriptUiAction::ReadAloud(spoken.clone()), app)),
            );
        }
        cluster.child(
            Button::new(element_key("chat-copy", &identity, 0))
                .outline()
                .icon(IconName::Copy)
                .tooltip(labels::COPY_MARKDOWN)
                .on_click({
                    let on_action = Arc::clone(self.on_action);
                    let copied = identity.clone();
                    move |_, _, app| on_action(TranscriptUiAction::CopyMarkdown(copied.clone()), app)
                }),
        )
    }

    fn thought_row(&self, turn: &Turn, index: usize, text: &str, cx: &App) -> AnyElement {
        let identity = ToolIdentity {
            turn: turn.identity.clone(),
            part_index: index,
        };
        let expanded = self.controls.tool_expanded(&identity);
        let on_action = Arc::clone(self.on_action);
        let details = Button::new(element_key("chat-thought-details", &turn.identity, index))
            .text()
            .icon(if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .label(labels::DETAILS_BUTTON)
            .accessibility_label(if expanded {
                labels::COLLAPSE_THOUGHT
            } else {
                labels::EXPAND_THOUGHT
            })
            .on_click(move |_, _, app| {
                on_action(
                    TranscriptUiAction::Action(TranscriptAction::ToggleThought(identity.clone())),
                    app,
                );
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .min_w_0()
                    .min_h(px(36.0))
                    .px(px(12.0))
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(px(2.0))
                    .child(
                        Icon::default()
                            .data(PHOSPHOR_BRAIN_SVG)
                            .small()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.0))
                            .child(labels::thought_preview(text)),
                    )
                    .child(details),
            )
            .children(expanded.then(|| self.markdown(turn, index, text, self.settings.line_breaks)))
            .into_any_element()
    }

    fn markdown(&self, turn: &Turn, part_index: usize, markdown: &str, line_breaks: AssistantLineBreaks) -> AnyElement {
        let markdown = if turn.speaker == Speaker::Assistant {
            strip_section_markers(markdown)
        } else {
            markdown.into()
        };
        let markdown = render_line_breaks(&markdown, line_breaks);
        let settings = (turn.speaker == Speaker::Assistant).then_some(self.settings);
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
                self.part_width(turn),
            ))
            .into_any_element()
    }
}

icon_assets!(SpeechIcons, [Volume2]);

fn read_aloud_label(available: bool, eligible: bool, speaking: bool) -> Option<&'static str> {
    (available && eligible).then_some(if speaking {
        labels::READ_ALOUD_STOP
    } else {
        labels::READ_ALOUD
    })
}

/// Make soft breaks visible in the display copy, using Markdown text spans to leave syntax intact.
fn render_line_breaks(source: &str, mode: AssistantLineBreaks) -> Cow<'_, str> {
    match mode {
        AssistantLineBreaks::Standard => Cow::Borrowed(source),
        AssistantLineBreaks::Preserve => preserve_line_breaks(source),
    }
}

#[cfg(test)]
mod tests {
    use super::{AssistantLineBreaks, labels, read_aloud_label, render_line_breaks, split_session_message};

    #[test]
    fn read_aloud_control_requires_speech_and_eligible_reply() {
        assert_eq!(read_aloud_label(true, true, false), Some(labels::READ_ALOUD));
        assert_eq!(read_aloud_label(true, true, true), Some(labels::READ_ALOUD_STOP));
        assert_eq!(read_aloud_label(false, true, false), None);
        assert_eq!(read_aloud_label(true, false, true), None);
    }

    #[test]
    fn resolves_sonya_and_ticket_headers_without_changing_message_text() {
        assert_eq!(
            split_session_message("[Message from chief-of-staff · project Sonya]\n  Hello\n\n**Next**"),
            Some(("chief-of-staff", None, "  Hello\n\n**Next**"))
        );
        assert_eq!(
            split_session_message("[Message from Builder · ticket \"Fix [Chat]\"]\nHello"),
            Some(("Builder", Some("Fix [Chat]"), "Hello"))
        );
    }

    #[test]
    fn ignores_inexact_or_embedded_cross_session_headers() {
        assert!(split_session_message("[Message from Sonya]\nHello").is_none());
        assert!(split_session_message("[Message from Sonya · project Sonya]").is_none());
        assert!(split_session_message("Example:\n[Message from Sonya · project Sonya]\nHello").is_none());
    }

    #[test]
    fn standard_keeps_markdown_source_unchanged() {
        let source = "first\nsecond\n\nnext paragraph";
        assert_eq!(render_line_breaks(source, AssistantLineBreaks::Standard), source);
    }

    #[test]
    fn preserve_visibly_breaks_prose_inside_nested_markdown() {
        let source = "> **café\r\n> second**\r\n\r\nnext paragraph\r\nlast line";
        assert_eq!(
            render_line_breaks(source, AssistantLineBreaks::Preserve),
            "> **café  \r\n> second**\r\n\r\nnext paragraph  \r\nlast line",
        );
    }

    #[test]
    fn preserve_leaves_code_tables_and_existing_hard_breaks_alone() {
        let unchanged = "first  \nsecond\\\nthird\n\n`inline\ncode`\n\n```text\nfenced\ncode\n```\n\n| one | two |\n| --- | --- |\n| a | b |";
        assert_eq!(render_line_breaks(unchanged, AssistantLineBreaks::Preserve), unchanged);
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
