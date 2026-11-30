//! Recipient filtering and mention insertion for the composer.

use gpui::{Anchor, AnyElement, Context, Focusable as _, IntoElement, ParentElement as _, Window, div, prelude::*, px};
use gpui_kit::component::{ActiveTheme as _, popover::Popover};
use hermes::{MessageRecipient, MessageRecipientAddress};

use super::Composer;
use super::mentions::{mention_query, rank_matches};
use crate::application::code_text;
use crate::components::Button;
use crate::labels::chat as labels;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PickerKey {
    Choose,
    Dismiss,
    Submit,
    Ignore,
}

pub(super) fn picker_key(open: bool, key: &str) -> PickerKey {
    match (open, key) {
        (true, "enter") => PickerKey::Choose,
        (true, "escape") => PickerKey::Dismiss,
        (false, "enter") => PickerKey::Submit,
        _ => PickerKey::Ignore,
    }
}

pub(super) fn dismiss_mention(draft: String, caret: usize) -> (String, usize) {
    (draft, caret)
}

impl Composer {
    fn mention_rows(&self, cx: &Context<Self>) -> Option<Vec<MessageRecipient>> {
        if self.commands_open || self.read_only {
            return None;
        }
        let input = self.input.read(cx);
        let draft = input.value().to_string();
        let caret = input.cursor();
        if self.mention_dismissed.as_ref() == Some(&(draft.clone(), caret)) {
            return None;
        }
        let (_, query) = mention_query(&draft, caret)?;
        let recipients = &self.mention_recipients;
        if recipients.is_empty() {
            return None;
        }
        Some(
            matching_recipients(recipients, &query)
                .into_iter()
                .map(|i| recipients[i].clone())
                .collect(),
        )
    }

    pub(super) fn update_mention_recipients(&mut self, recipients: Vec<MessageRecipient>) {
        replace_recipients(&mut self.mention_recipients, &mut self.selected_mention, recipients);
    }

    pub(super) fn mention_is_open(&self, cx: &Context<Self>) -> bool {
        self.mention_rows(cx).is_some()
    }

    pub(super) fn move_mention_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.mention_rows(cx).map_or(0, |rows| rows.len());
        if count != 0 {
            let selected = self.selected_mention.min(count - 1);
            self.selected_mention = if down {
                (selected + 1).min(count - 1)
            } else {
                selected.saturating_sub(1)
            };
            self.mention_scroll.scroll_to_item(self.selected_mention);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn choose_mention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_mention_row(self.selected_mention, window, cx);
    }

    fn choose_mention_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(recipient) = self
            .mention_rows(cx)
            .and_then(|rows| rows.get(index.min(rows.len().saturating_sub(1))).cloned())
        {
            self.apply_mention(&recipient, window, cx);
        }
    }

    fn apply_mention(&mut self, recipient: &MessageRecipient, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let draft = input.value().to_string();
        let caret = input.cursor();
        let Some((range, _)) = mention_query(&draft, caret) else {
            return;
        };
        let Some((result, end)) = insert_mention(&draft, caret, recipient) else {
            return;
        };
        let text = result[range.start..end].to_owned();
        self.input.update(cx, |state, cx| {
            state.set_selected_range(range, cx);
            state.replace(text, window, cx);
        });
        self.mention_dismissed = Some((result, end));
        self.selected_mention = 0;
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn render_mention_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows = self.mention_rows(cx)?;
        let input = self.input.read(cx);
        let (caret, _) = input.cursor_layout()?;
        let bounds = input.input_bounds();
        let left = (caret.origin.x - bounds.origin.x).max(px(0.0));
        let top = (caret.origin.y - bounds.origin.y).max(px(0.0));
        let focus = input.focus_handle(cx);
        let weak = cx.weak_entity();
        let closed = weak.clone();
        let selected = self.selected_mention.min(rows.len().saturating_sub(1));
        let scroll = self.mention_scroll.clone();
        let popover = Popover::new("chat-mention-picker")
            .anchor(Anchor::BottomLeft)
            .open(true)
            .track_focus(&focus)
            .on_open_change(move |open, _, cx| {
                if !*open {
                    let _ = closed.update(cx, |this, cx| {
                        let input = this.input.read(cx);
                        this.mention_dismissed = Some(dismiss_mention(input.value().to_string(), input.cursor()));
                        cx.notify();
                    });
                }
            })
            .trigger(Button::new("chat-mention-anchor").accessibility_label(labels::MENTION_PICKER))
            .content(move |_, _, cx| {
                let theme = cx.theme();
                let (muted, selected_bg) = (theme.muted_foreground, theme.selection);
                let mut list = div()
                    .id("chat-mention-list")
                    .flex()
                    .flex_col()
                    .w(px(360.0))
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .track_scroll(&scroll);
                if rows.is_empty() {
                    list = list.child(
                        div()
                            .px_3()
                            .py_2()
                            .text_color(muted)
                            .child(labels::MENTION_NO_MATCHES),
                    );
                }
                for (index, recipient) in rows.iter().enumerate() {
                    let recipient = recipient.clone();
                    let click = weak.clone();
                    list = list.child(
                        div()
                            .id(("chat-mention-row", index))
                            .flex()
                            .flex_col()
                            .px_3()
                            .py_2()
                            .aria_label(labels::mention_recipient(
                                &recipient.label,
                                &recipient.identifier,
                                recipient.busy,
                            ))
                            .cursor_pointer()
                            .when(index == selected, |row| row.bg(selected_bg))
                            .hover(move |row| row.bg(selected_bg))
                            .child(recipient.label.clone())
                            .child(
                                div()
                                    .text_color(muted)
                                    .child(code_text(recipient.identifier.clone())),
                            )
                            .children(
                                recipient
                                    .busy
                                    .then(|| div().text_color(muted).child(labels::MENTION_BUSY)),
                            )
                            .on_click(move |_, window, cx| {
                                let _ = click.update(cx, |this, cx| this.choose_mention_row(index, window, cx));
                            }),
                    );
                }
                list.into_any_element()
            });
        Some(
            div()
                .absolute()
                .left(left)
                .top(top)
                .child(popover)
                .into_any_element(),
        )
    }
}

fn replace_recipients(current: &mut Vec<MessageRecipient>, selected: &mut usize, next: Vec<MessageRecipient>) {
    *current = next;
    *selected = (*selected).min(current.len().saturating_sub(1));
}

pub(super) fn matching_recipients(recipients: &[MessageRecipient], query: &str) -> Vec<usize> {
    rank_matches(recipients, query, |recipient| {
        vec![recipient.label.clone(), recipient.identifier.clone()]
    })
}

pub(super) fn insert_mention(draft: &str, caret: usize, recipient: &MessageRecipient) -> Option<(String, usize)> {
    let (range, _) = mention_query(draft, caret)?;
    let mut mention = String::from("@");
    match &recipient.address {
        MessageRecipientAddress::ProjectSonya => mention.push_str("Sonya [destination=ProjectSonya]"),
        MessageRecipientAddress::Ticket { ticket_id } => {
            mention.push_str(&recipient.label);
            mention.push_str(" [ticketId=");
            mention.push_str(ticket_id);
            mention.push(']');
        }
    }
    let caret = range.start + mention.len();
    let mut result = draft.to_owned();
    result.replace_range(range, &mention);
    Some((result, caret))
}

#[cfg(test)]
mod tests {
    use super::*;
    use corv::DiscussSessionId;
    use gpui::TestAppContext;
    use hermes::DiscussBridge;

    fn ticket() -> MessageRecipient {
        MessageRecipient {
            address: MessageRecipientAddress::Ticket {
                ticket_id: "ticket-1".into(),
            },
            label: "PRD 1028".into(),
            identifier: "ticket-1".into(),
            busy: false,
        }
    }

    #[test]
    fn ranks_ticket_title_without_its_space() {
        assert_eq!(matching_recipients(&[ticket()], "PRD1028"), vec![0]);
    }

    #[test]
    fn replaces_only_the_token_and_positions_the_caret() {
        let (draft, caret) = insert_mention("ask @PRD now", 8, &ticket()).unwrap();
        assert_eq!(draft, "ask @PRD 1028 [ticketId=ticket-1] now");
        assert_eq!(&draft[caret..], " now");
    }

    #[test]
    fn inserts_sonya_destination() {
        let recipient = MessageRecipient {
            address: MessageRecipientAddress::ProjectSonya,
            label: "Sonya".into(),
            identifier: "ProjectSonya".into(),
            busy: false,
        };
        assert_eq!(
            insert_mention("@so", 3, &recipient).unwrap().0,
            "@Sonya [destination=ProjectSonya]"
        );
    }

    #[test]
    fn matching_is_case_insensitive_and_empty_query_lists_all() {
        let recipients = [
            ticket(),
            MessageRecipient {
                address: MessageRecipientAddress::ProjectSonya,
                label: "Sonya".into(),
                identifier: "ProjectSonya".into(),
                busy: true,
            },
        ];
        assert_eq!(matching_recipients(&recipients, "sonya"), vec![1]);
        assert_eq!(matching_recipients(&recipients, ""), vec![0, 1]);
        assert!(matching_recipients(&recipients, "unknown").is_empty());
    }

    #[test]
    fn insertion_requires_a_mention_at_the_caret() {
        assert!(insert_mention("ask someone", 11, &ticket()).is_none());
        assert!(insert_mention("ask @猫", 6, &ticket()).is_none());
    }

    #[test]
    fn recipient_updates_replace_rows_and_clamp_selection() {
        let mut rows = Vec::new();
        let mut selected = 4;
        replace_recipients(&mut rows, &mut selected, vec![ticket()]);
        assert_eq!(rows, vec![ticket()]);
        assert_eq!(selected, 0);
        replace_recipients(&mut rows, &mut selected, Vec::new());
        assert!(rows.is_empty());
        assert_eq!(selected, 0);
    }

    #[test]
    fn open_picker_routes_enter_to_choice_and_escape_to_dismissal() {
        assert_eq!(picker_key(true, "enter"), PickerKey::Choose);
        assert_ne!(picker_key(true, "enter"), PickerKey::Submit);
        assert_eq!(picker_key(true, "escape"), PickerKey::Dismiss);
        assert_eq!(picker_key(false, "enter"), PickerKey::Submit);
    }

    #[test]
    fn sonya_insertion_preserves_surrounding_text() {
        let recipient = MessageRecipient {
            address: MessageRecipientAddress::ProjectSonya,
            label: "Sonya".into(),
            identifier: "ProjectSonya".into(),
            busy: false,
        };
        let (draft, caret) = insert_mention("ask @so please", 7, &recipient).unwrap();
        assert_eq!(draft, "ask @Sonya [destination=ProjectSonya] please");
        assert_eq!(&draft[caret..], " please");
    }

    #[gpui::test]
    fn composer_mention_handlers_keep_the_draft_and_queue_safe(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let session = DiscussSessionId::new();
        let bridge = DiscussBridge::new(None, None);
        cx.update(gpui_kit::init);
        let (composer, visual) = cx.add_window_view({
            let bridge = bridge.clone();
            let handle = runtime.handle().clone();
            move |window, cx| Composer::new(session, bridge, handle, Vec::new(), Default::default(), window, cx)
        });

        visual.update_window_entity(&composer, |composer, window, cx| {
            composer
                .input
                .update(cx, |input, cx| input.replace("ask @", window, cx));
            composer.focus_input(window, cx);
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, _, cx| {
            assert!(!composer.mention_is_open(cx));
            composer.update_mention_recipients(vec![ticket()]);
            assert!(composer.mention_is_open(cx));
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let window = visual.windows()[0];
        visual.dispatch_keystroke(window, gpui::Keystroke::parse("enter").unwrap());
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, _, cx| {
            assert_eq!(
                composer.input.read(cx).value().as_ref(),
                "ask @PRD 1028 [ticketId=ticket-1]"
            );
        });
        assert!(bridge.read_turn_queue(session, |queue| queue.is_empty()));

        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.input.update(cx, |input, cx| {
                let len = input.value().len();
                input.set_selected_range(0..len, cx);
                input.replace("ask @", window, cx);
            });
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.update_mention_recipients(vec![ticket()]);
            composer.choose_mention_row(0, window, cx);
            assert_eq!(
                composer.input.read(cx).value().as_ref(),
                "ask @PRD 1028 [ticketId=ticket-1]"
            );
        });
        assert!(bridge.read_turn_queue(session, |queue| queue.is_empty()));

        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.input.update(cx, |input, cx| {
                let len = input.value().len();
                input.set_selected_range(0..len, cx);
                input.replace("ask @", window, cx);
            });
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.update_mention_recipients(vec![ticket()]);
            composer.focus_input(window, cx);
            cx.notify();
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.dispatch_keystroke(window, gpui::Keystroke::parse("escape").unwrap());
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, _, cx| {
            assert!(!composer.mention_is_open(cx));
            assert_eq!(composer.input.read(cx).value().as_ref(), "ask @");
        });

        visual.update_window_entity(&composer, |composer, window, cx| {
            composer
                .input
                .update(cx, |input, cx| input.replace("P", window, cx));
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, _, cx| {
            composer.update_mention_recipients(vec![ticket()]);
            assert_eq!(composer.mention_rows(cx).unwrap(), vec![ticket()]);
            composer.update_mention_recipients(Vec::new());
            assert!(!composer.mention_is_open(cx));
        });

        let mut alpha = ticket();
        alpha.label = "Alpha".into();
        alpha.identifier = "alpha".into();
        let mut beta = ticket();
        beta.label = "Beta".into();
        beta.identifier = "beta".into();
        let recipients = vec![alpha, beta, ticket()];
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.input.update(cx, |input, cx| {
                let len = input.value().len();
                input.set_selected_range(0..len, cx);
                input.replace("ask @", window, cx);
            });
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.update_mention_recipients(recipients.clone());
            composer.move_mention_selection(true, cx);
            composer.move_mention_selection(true, cx);
            assert_eq!(composer.selected_mention, 2);
            composer
                .input
                .update(cx, |input, cx| input.replace("PRD", window, cx));
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.update_mention_recipients(recipients);
            assert_eq!(composer.mention_rows(cx).unwrap(), vec![ticket()]);
            composer.focus_input(window, cx);
            cx.notify();
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.dispatch_keystroke(window, gpui::Keystroke::parse("enter").unwrap());
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, _, cx| {
            assert_eq!(
                composer.input.read(cx).value().as_ref(),
                "ask @PRD 1028 [ticketId=ticket-1]"
            );
        });
        assert!(bridge.read_turn_queue(session, |queue| queue.is_empty()));
    }
}
