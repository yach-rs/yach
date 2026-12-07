//! Recipient filtering and mention insertion for the composer.

use gpui::{
    Anchor, AnyElement, App, Context, Entity, Focusable as _, IntoElement, ParentElement as _, RenderOnce,
    ScrollHandle, Subscription, Window, div, prelude::*, px,
};
use gpui_kit::component::{ActiveTheme as _, Selectable, Sizable as _, input::TextareaState, popover::Popover};
use hermes::{
    ChatWorkspaceFiles, MessageRecipient, MessageRecipientAddress, Store, WorkbookCandidate, file_reference_token,
    list_chat_workspace_files, workbook_candidates, workbook_reference_token,
};

use super::Composer;
use crate::application::shell::services::DomainServices;
use crate::chat::transcript::LUCIDE_BOT_SVG;
use crate::components::Icon;
use crate::components::project_store::ProjectStore;
use crate::components::task_workbooks::{stored_bundle, stored_workbooks};
use crate::labels::chat as labels;

mod matching;

use hermes::rank_mention_matches;
use matching::mention_query;

/// A caret anchor with no button chrome or focus stop.
#[derive(IntoElement)]
struct CaretAnchor(bool);

impl Selectable for CaretAnchor {
    fn selected(self, selected: bool) -> Self {
        Self(selected)
    }

    fn is_selected(&self) -> bool {
        self.0
    }
}

impl RenderOnce for CaretAnchor {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().id("chat-mention-anchor").size(px(1.0))
    }
}

/// Retained state and store subscriptions for the chat recipient picker.
pub(super) struct MentionPicker {
    dismissed: Option<(String, usize)>,
    selected: usize,
    recipients: Vec<MessageRecipient>,
    store: Option<Store>,
    pub(super) domains: Option<DomainServices>,
    files: ChatWorkspaceFiles,
    workbooks: Vec<WorkbookCandidate>,
    open_anchor: Option<usize>,
    generation: u64,
    scroll: ScrollHandle,
    _input_watch: Subscription,
    _sessions_watch: Option<Subscription>,
}

impl MentionPicker {
    pub(super) fn new(input: &Entity<TextareaState>, cx: &mut Context<Composer>) -> Self {
        let input_watch = cx.observe(input, |composer: &mut Composer, input, cx| {
            let input = input.read(cx);
            if composer
                .mentions
                .dismissed
                .as_ref()
                .is_some_and(|(draft, caret)| draft.as_str() != input.value().as_ref() || *caret != input.cursor())
            {
                composer.mentions.dismissed = None;
                composer.mentions.selected = 0;
            }
            composer.sync_mention_open(cx);
            cx.notify();
        });
        let sessions_watch = ProjectStore::watch_sessions(cx, |composer: &mut Composer, cx| {
            composer.refresh_mention_recipients();
            cx.notify();
        });
        Self {
            dismissed: None,
            selected: 0,
            recipients: Vec::new(),
            store: None,
            domains: None,
            files: ChatWorkspaceFiles::default(),
            workbooks: Vec::new(),
            open_anchor: None,
            generation: 0,
            scroll: ScrollHandle::new(),
            _input_watch: input_watch,
            _sessions_watch: sessions_watch,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MentionRow {
    Recipient(MessageRecipient),
    File { name: String, path: String },
    Workbook(WorkbookCandidate),
}

#[cfg(test)]
impl PartialEq<MessageRecipient> for MentionRow {
    fn eq(&self, other: &MessageRecipient) -> bool {
        matches!(self, Self::Recipient(value) if value == other)
    }
}

impl MentionRow {
    fn label(&self) -> &str {
        match self {
            Self::Recipient(r) => &r.label,
            Self::File { name, .. } => name,
            Self::Workbook(w) => &w.name,
        }
    }
    fn detail(&self) -> Option<&str> {
        match self {
            Self::Recipient(_) => None,
            Self::File { path, .. } => Some(path),
            Self::Workbook(w) => Some(if w.description.is_empty() {
                labels::MENTION_WORKBOOK_DETAIL
            } else {
                &w.description
            }),
        }
    }
    fn accessible_label(&self) -> String {
        match self {
            Self::Recipient(r) => r.label.clone(),
            Self::File { name, .. } => labels::mention_file_accessible(name),
            Self::Workbook(w) => labels::mention_workbook_accessible(&w.name),
        }
    }
    fn token(&self) -> String {
        match self {
            Self::Recipient(r) => recipient_token(r),
            Self::File { name, path } => file_reference_token(name, path),
            Self::Workbook(w) => workbook_reference_token(&w.name, w.id),
        }
    }
}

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

impl Composer {
    pub(super) fn reset_mention_open(&mut self, cx: &mut Context<Self>) {
        self.mentions.open_anchor = None;
        self.mentions.generation = self.mentions.generation.wrapping_add(1);
        self.mentions.files = ChatWorkspaceFiles::default();
        self.mentions.workbooks.clear();
        self.sync_mention_open(cx);
    }

    fn mention_matches(&self, cx: &Context<Self>) -> Option<(String, Vec<MentionRow>)> {
        if self.commands_open
            || self.read_only
            || (self.mentions.domains.is_none() && self.mentions.recipients.is_empty())
        {
            return None;
        }
        let input = self.input.read(cx);
        let draft = input.value().to_string();
        let caret = input.cursor();
        if self
            .mentions
            .dismissed
            .as_ref()
            .is_some_and(|(text, offset)| text == &draft && *offset == caret)
        {
            return None;
        }
        let (_, query) = mention_query(&draft, caret)?;
        let mut all: Vec<_> = self
            .mentions
            .recipients
            .iter()
            .cloned()
            .map(MentionRow::Recipient)
            .collect();
        all.extend(file_rows(&self.mentions.files));
        all.extend(
            self.mentions
                .workbooks
                .iter()
                .cloned()
                .map(MentionRow::Workbook),
        );
        let mut rows = matching_rows(&all, &query);
        // Rank against every candidate before limiting how many rows the picker renders.
        rows.truncate(100);
        Some((query, rows))
    }

    fn sync_mention_open(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let anchor = if self.commands_open
            || self.read_only
            || self
                .mentions
                .dismissed
                .as_ref()
                .is_some_and(|(text, caret)| text.as_str() == input.value().as_ref() && *caret == input.cursor())
        {
            None
        } else {
            mention_query(input.value().as_ref(), input.cursor()).map(|(range, _)| range.start)
        };
        if anchor == self.mentions.open_anchor {
            return;
        }
        self.mentions.generation = self.mentions.generation.wrapping_add(1);
        self.mentions.open_anchor = anchor;
        self.mentions.files = ChatWorkspaceFiles::default();
        self.mentions.workbooks.clear();
        let (Some(_), Some(domains)) = (anchor, self.mentions.domains.clone()) else {
            return;
        };
        let generation = self.mentions.generation;
        let session = self.session_id;
        let ticket = self.ticket_id.clone();
        let project = self.project_id.clone();
        let stage = self.stage_number;
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            let files = list_chat_workspace_files(
                domains.ticket.as_ref(),
                &domains.store,
                session,
                project.as_ref().map(|p| p.0.as_str()),
                ticket.as_ref(),
                stage,
            )
            .await;
            let books = if let Some(project) = project.as_ref() {
                let (bundle, workbooks) = tokio::join!(
                    async {
                        match ticket.as_ref() {
                            Some(id) => stored_bundle(&domains.store, id).await,
                            None => None,
                        }
                    },
                    stored_workbooks(&domains.store, &project.0),
                );
                let tickets = domains
                    .store
                    .tickets()
                    .and_then(Result::ok)
                    .unwrap_or_default();
                let ticket = tickets
                    .iter()
                    .find(|item| Some(&item.view.ticket.id) == ticket.as_ref())
                    .map(|item| &item.view.ticket);
                workbook_candidates(
                    &project.0,
                    ticket,
                    stage,
                    bundle.as_ref(),
                    &workbooks.unwrap_or_default(),
                )
            } else {
                Vec::new()
            };
            (files, books)
        });
        cx.spawn(async move |weak, cx| {
            let Ok((files, books)) = task.await else { return };
            let _ = weak.update(cx, |this, cx| {
                if !load_is_current(
                    this.session_id,
                    this.mentions.generation,
                    this.mentions.open_anchor,
                    session,
                    generation,
                    anchor,
                ) {
                    return;
                }
                this.mentions.files = files;
                this.mentions.workbooks = books;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn set_mention_store(&mut self, store: Option<Store>) {
        self.mentions.store = store;
        self.refresh_mention_recipients();
    }

    fn refresh_mention_recipients(&mut self) {
        let recipients = self
            .mentions
            .store
            .as_ref()
            .map(|store| store.messageable_recipients(self.session_id))
            .unwrap_or_default();
        self.update_mention_recipients(recipients);
    }

    fn update_mention_recipients(&mut self, recipients: Vec<MessageRecipient>) {
        replace_recipients(&mut self.mentions.recipients, &mut self.mentions.selected, recipients);
    }

    pub(super) fn dismiss_mentions(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        self.mentions.dismissed = Some((input.value().to_string(), input.cursor()));
        self.sync_mention_open(cx);
    }

    pub(super) fn mention_is_open(&self, cx: &Context<Self>) -> bool {
        self.mention_matches(cx).is_some()
    }

    pub(super) fn move_mention_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.mention_matches(cx).map_or(0, |(_, rows)| rows.len());
        if count != 0 {
            let selected = self.mentions.selected.min(count - 1);
            self.mentions.selected = if down {
                (selected + 1).min(count - 1)
            } else {
                selected.saturating_sub(1)
            };
            self.mentions.scroll.scroll_to_item(self.mentions.selected);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn choose_mention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_mention_row(self.mentions.selected, window, cx);
    }

    fn choose_mention_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(recipient) = self
            .mention_matches(cx)
            .and_then(|(_, rows)| rows.get(index.min(rows.len().saturating_sub(1))).cloned())
        {
            self.apply_mention(&recipient, window, cx);
        }
    }

    fn apply_mention(&mut self, recipient: &MentionRow, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let draft = input.value().to_string();
        let caret = input.cursor();
        let Some((range, _)) = mention_query(&draft, caret) else {
            return;
        };
        let Some((result, end)) = insert_mention(&draft, caret, &recipient.token()) else {
            return;
        };
        let text = result[range.start..end].to_owned();
        self.input.update(cx, |state, cx| {
            state.set_selected_range(range, cx);
            state.replace(text, window, cx);
        });
        self.mentions.dismissed = Some((result, end));
        self.sync_mention_open(cx);
        self.mentions.selected = 0;
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn render_mention_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (query, rows) = self.mention_matches(cx)?;
        let input = self.input.read(cx);
        let (caret, _) = input.cursor_layout()?;
        let bounds = input.input_bounds();
        let left = (caret.origin.x - bounds.origin.x).max(px(0.0));
        let top = (caret.origin.y - bounds.origin.y).max(px(0.0));
        let focus = input.focus_handle(cx);
        let weak = cx.weak_entity();
        let closed = weak.clone();
        let selected = self.mentions.selected.min(rows.len().saturating_sub(1));
        let scroll = self.mentions.scroll.clone();
        let popover = Popover::new("chat-mention-picker")
            .anchor(Anchor::BottomLeft)
            .open(true)
            .track_focus(&focus)
            .on_open_change(move |open, _, cx| {
                if !*open {
                    let _ = closed.update(cx, |this, cx| {
                        this.dismiss_mentions(cx);
                        cx.notify();
                    });
                }
            })
            .trigger(CaretAnchor(false))
            .content(move |_, _, cx| {
                let theme = cx.theme();
                let selected_bg = theme.selection;
                let mut list = div()
                    .id("chat-mention-list")
                    .aria_label(labels::MENTION_PICKER)
                    .flex()
                    .flex_col()
                    .w(px(360.0))
                    .text_xs()
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .track_scroll(&scroll);
                if rows.is_empty() {
                    let hint = if query.is_empty() {
                        labels::MENTION_SEARCH_HINT
                    } else {
                        labels::MENTION_NO_MATCHES
                    };
                    list = list.child(
                        div()
                            .px_3()
                            .py_1()
                            .text_color(theme.muted_foreground)
                            .child(hint),
                    );
                }
                for (index, recipient) in rows.iter().enumerate() {
                    let recipient = recipient.clone();
                    let click = weak.clone();
                    list = list.child(
                        div()
                            .id(("chat-mention-row", index))
                            .flex()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .min_w_0()
                            .px_3()
                            .py_1()
                            .aria_label(recipient.accessible_label())
                            .cursor_pointer()
                            .when(index == selected, |row| row.bg(selected_bg))
                            .hover(move |row| row.bg(selected_bg))
                            .child(
                                div().flex_none().child(
                                    (match &recipient {
                                        MentionRow::Recipient(_) => Icon::default().data(LUCIDE_BOT_SVG),
                                        MentionRow::File { .. } => Icon::new(gpui_kit::component::IconName::File),
                                        MentionRow::Workbook(_) => Icon::new(gpui_kit::component::IconName::BookOpen),
                                    })
                                    .with_size(px(12.0))
                                    .text_color(theme.muted_foreground),
                                ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().truncate().child(recipient.label().to_owned()))
                                    .children(recipient.detail().filter(|s| !s.is_empty()).map(|detail| {
                                        div()
                                            .truncate()
                                            .text_color(theme.muted_foreground)
                                            .child(detail.to_owned())
                                    })),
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

fn load_is_current(
    current_session: corv::DiscussSessionId,
    current_generation: u64,
    current_anchor: Option<usize>,
    session: corv::DiscussSessionId,
    generation: u64,
    anchor: Option<usize>,
) -> bool {
    anchor.is_some() && current_session == session && current_generation == generation && current_anchor == anchor
}

fn matching_rows(rows: &[MentionRow], query: &str) -> Vec<MentionRow> {
    let mut matches = rank_mention_matches(rows, query, |row| {
        [
            Some(row.label()),
            match row {
                MentionRow::File { path, .. } => Some(path.as_str()),
                _ => None,
            },
        ]
    });
    matches.sort_by_key(|&index| match &rows[index] {
        MentionRow::Recipient(_) => 0,
        MentionRow::Workbook(_) => 1,
        MentionRow::File { .. } => 2,
    });
    matches
        .into_iter()
        .map(|index| rows[index].clone())
        .collect()
}

fn file_rows(files: &ChatWorkspaceFiles) -> Vec<MentionRow> {
    files
        .paths
        .iter()
        .filter_map(|path| {
            Some(MentionRow::File {
                name: path.file_name()?.to_str()?.to_owned(),
                path: path.to_str()?.to_owned(),
            })
        })
        .collect()
}

fn replace_recipients(current: &mut Vec<MessageRecipient>, selected: &mut usize, next: Vec<MessageRecipient>) {
    *current = next;
    *selected = (*selected).min(current.len().saturating_sub(1));
}

#[cfg(test)]
pub(super) fn matching_recipients(recipients: &[MessageRecipient], query: &str) -> Vec<usize> {
    if query.is_empty() {
        return Vec::new();
    }
    rank_mention_matches(recipients, query, |recipient| [Some(recipient.label.as_str())])
}

fn recipient_token(recipient: &MessageRecipient) -> String {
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
    mention
}

fn insert_mention(draft: &str, caret: usize, mention: &str) -> Option<(String, usize)> {
    let (range, _) = mention_query(draft, caret)?;
    let caret = range.start + mention.len();
    let mut result = draft.to_owned();
    result.replace_range(range, mention);
    Some((result, caret))
}

#[cfg(test)]
mod tests {
    use super::*;
    use corv::DiscussSessionId;
    use gpui::TestAppContext;
    use hermes::DiscussBridge;

    #[test]
    fn merged_rows_rank_and_references_insert_without_sending() {
        let book = WorkbookCandidate {
            id: "00000000-0000-4000-8000-000000000001".parse().unwrap(),
            name: "Plan".into(),
            description: "Notes".into(),
        };
        let sonya = MessageRecipient {
            address: MessageRecipientAddress::ProjectSonya,
            label: "Sonya".into(),
            identifier: "ProjectSonya".into(),
            busy: false,
        };
        let rows = vec![
            MentionRow::Recipient(ticket()),
            MentionRow::Recipient(sonya),
            MentionRow::File {
                name: "plan.rs".into(),
                path: "src/plan.rs".into(),
            },
            MentionRow::Workbook(book),
        ];
        let matches = matching_rows(&rows, "plan");
        assert_eq!(matches.len(), 2);
        assert_eq!(
            matches[0].token(),
            "@Plan [workbookId=00000000-0000-4000-8000-000000000001]"
        );
        assert_eq!(
            insert_mention("see @pl", 7, &matches[1].token()).unwrap().0,
            "see @plan.rs [path=src/plan.rs]"
        );
        assert_eq!(matching_rows(&rows, "src/").len(), 1);
        assert_eq!(
            matching_rows(&rows, ""),
            [rows[0].clone(), rows[1].clone(), rows[3].clone(), rows[2].clone()]
        );
    }

    #[test]
    fn reference_rows_expose_kind_and_workbook_fallback() {
        let file = MentionRow::File {
            name: "a.rs".into(),
            path: "src/a.rs".into(),
        };
        let book = MentionRow::Workbook(WorkbookCandidate {
            id: "00000000-0000-4000-8000-000000000001".parse().unwrap(),
            name: "Plan".into(),
            description: String::new(),
        });
        assert_eq!(file.accessible_label(), "File: a.rs");
        assert_eq!(book.accessible_label(), "Workbook: Plan");
        assert_eq!(book.detail(), Some("Whole workbook"));
        assert_eq!(MentionRow::Recipient(ticket()).accessible_label(), "PRD 1028");
    }

    #[test]
    fn closed_or_reopened_picker_rejects_stale_loads() {
        let session = DiscussSessionId::new();
        assert!(load_is_current(session, 4, Some(2), session, 4, Some(2)));
        assert!(!load_is_current(session, 5, None, session, 4, Some(2)));
        assert!(!load_is_current(session, 6, Some(2), session, 4, Some(2)));
        assert!(!load_is_current(
            DiscussSessionId::new(),
            4,
            Some(2),
            session,
            4,
            Some(2)
        ));
    }

    #[test]
    fn absent_workspace_is_empty_and_partial_listing_remains_filterable() {
        assert!(file_rows(&ChatWorkspaceFiles::default()).is_empty());
        assert!(workbook_candidates("project", None, None, None, &[]).is_empty());
        let partial = ChatWorkspaceFiles {
            paths: vec!["src/one.rs".into(), "src/two.rs".into()],
            truncated: true,
        };
        let rows = file_rows(&partial);
        assert!(partial.truncated);
        assert_eq!(matching_rows(&rows, "two")[0].token(), "@two.rs [path=src/two.rs]");
    }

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
    fn matches_sessions_before_workbooks_before_files() {
        let rows = [
            MentionRow::File {
                name: "1028".into(),
                path: "docs/1028".into(),
            },
            MentionRow::Workbook(WorkbookCandidate {
                id: "00000000-0000-4000-8000-000000000001".parse().unwrap(),
                name: "1028 Workbook".into(),
                description: String::new(),
            }),
            MentionRow::Recipient(ticket()),
        ];
        assert_eq!(
            matching_rows(&rows, "1028"),
            [rows[2].clone(), rows[1].clone(), rows[0].clone()]
        );
    }

    #[test]
    fn ranks_ticket_title_without_its_space() {
        assert_eq!(matching_recipients(&[ticket()], "PRD1028"), vec![0]);
    }

    #[test]
    fn replaces_only_the_token_and_positions_the_caret() {
        let (draft, caret) = insert_mention("ask @PRD now", 8, &recipient_token(&ticket())).unwrap();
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
            insert_mention("@so", 3, &recipient_token(&recipient))
                .unwrap()
                .0,
            "@Sonya [destination=ProjectSonya]"
        );
    }

    #[test]
    fn matching_requires_a_query_and_searches_visible_labels_only() {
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
        assert!(matching_recipients(&recipients, "").is_empty());
        assert!(matching_recipients(&recipients, "ticket-1").is_empty());
        assert!(matching_recipients(&recipients, "unknown").is_empty());
    }

    #[test]
    fn insertion_requires_a_mention_at_the_caret() {
        assert!(insert_mention("ask someone", 11, &recipient_token(&ticket())).is_none());
        assert!(insert_mention("ask @猫", 6, &recipient_token(&ticket())).is_none());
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
        let (draft, caret) = insert_mention("ask @so please", 7, &recipient_token(&recipient)).unwrap();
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
            assert_eq!(composer.mention_matches(cx).unwrap().1, vec![ticket()]);
        });
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let window = visual.windows()[0];
        visual.dispatch_keystroke(window, gpui::Keystroke::parse("enter").unwrap());
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, window, cx| {
            assert!(!composer.mention_is_open(cx));
            assert_eq!(
                composer.input.read(cx).value().as_ref(),
                "ask @PRD 1028 [ticketId=ticket-1]"
            );
            composer.input.update(cx, |input, cx| {
                let len = input.value().len();
                input.set_selected_range(0..len, cx);
                input.replace("ask @pr", window, cx);
            });
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, _, _| {
            composer.update_mention_recipients(vec![ticket()])
        });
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
                input.replace("ask @pr", window, cx);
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
                input.replace("ask @p", window, cx);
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
            assert_eq!(composer.input.read(cx).value().as_ref(), "ask @p");
        });

        visual.update_window_entity(&composer, |composer, window, cx| {
            composer
                .input
                .update(cx, |input, cx| input.replace("r", window, cx));
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, _, cx| {
            composer.update_mention_recipients(vec![ticket()]);
            assert_eq!(composer.mention_matches(cx).unwrap().1, vec![ticket()]);
            composer.update_mention_recipients(Vec::new());
            assert!(!composer.mention_is_open(cx));
        });

        let mut alpha = ticket();
        alpha.label = "Plan Alpha".into();
        alpha.identifier = "alpha".into();
        let mut beta = ticket();
        beta.label = "Plan Beta".into();
        beta.identifier = "beta".into();
        let recipients = vec![alpha, beta, ticket()];
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.input.update(cx, |input, cx| {
                let len = input.value().len();
                input.set_selected_range(0..len, cx);
                input.replace("ask @p", window, cx);
            });
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.update_mention_recipients(recipients.clone());
            composer.move_mention_selection(true, cx);
            composer.move_mention_selection(true, cx);
            assert_eq!(composer.mentions.selected, 2);
            composer
                .input
                .update(cx, |input, cx| input.replace("RD", window, cx));
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.update_mention_recipients(recipients);
            assert_eq!(composer.mention_matches(cx).unwrap().1, vec![ticket()]);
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
