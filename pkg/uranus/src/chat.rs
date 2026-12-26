//! The Chat screen: stage strip, transcript, queue, decision cards and the pickers. The
//! conversation's events and pending requests are the Discuss bridge's; its saved turns and
//! picker contents are answers the store holds.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::rc::Rc;
use std::sync::LazyLock;

use agent_client_protocol::v1::schema::{ContentBlock, ToolCallContent, ToolCallStatus};
use corv::{DiscussChatTurnRecord, DiscussSessionId, DiscussTranscriptCursor};
use hades::ticket::TicketId;
use hades::utils::ticket_link::YachLink;
use hermes::{ChatLive, ChatMark, PipeClient, Snapshot, Store};
use markdown::{ParseOptions, mdast::Node, to_mdast};
use regex::Regex;
use slint::{ComponentHandle, Model, ModelRc, SharedString, StyledText, VecModel};
use uuid::Uuid;

use crate::chat_pickers::Pickers;
use crate::chat_questions::{decision, retain_pending};
use crate::chat_speech::utterances_for_row;
use crate::chat_transcript::{LiveTurns, Part, Role, Segment, Status, Turn, TurnId, saved_turn, segments};
use crate::common::{
    Eligibility, HostStatus, Nested, Rows, cached, chat_mark, eligibility_reason, eligible, load_status, relative_time,
    status_reason,
};
use crate::file::{markdown_table_cells, markdown_table_model};
use crate::me::Preferences;
use crate::store;
use crate::{ChatPickerKind, MobileApp};

/// What a Chat tab's drill-in shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Detail {
    Task(Uuid),
    Review(Uuid),
    Run(Uuid),
}

/// The conversation the Chat screen has open, and what the user has done there.
pub(crate) struct OpenChat {
    pub(crate) session: DiscussSessionId,
    pub(crate) instance: Uuid,
    pub(crate) project: String,
    pub(crate) ticket: Option<TicketId>,
    /// The stage it was opened for; `None` follows the ticket's current stage.
    pub(crate) stage: Option<u32>,
    /// Earlier saved pages loaded on request, oldest first, and the cursor before them.
    pub(crate) earlier: Vec<DiscussChatTurnRecord>,
    pub(crate) earlier_cursor: Option<Option<DiscussTranscriptCursor>>,
    pub(crate) staged: Vec<StagedImage>,
    pub(crate) sending: bool,
    pub(crate) approving: bool,
    pub(crate) approved: Option<hermes::Approval>,
    /// The draft last submitted and not yet accepted: its text, staged images and identity.
    pub(crate) submission: Option<(String, Vec<String>, Uuid)>,
    pub(crate) submission_waiting: bool,
    /// How the last action on the conversation, and on its tabs, went.
    pub(crate) outcome: HostStatus,
    pub(crate) action_error: Option<String>,
    pub(crate) page_outcome: HostStatus,
    pub(crate) shown_subagents: HashSet<String>,
    live: LiveTurns,
}

pub(crate) struct StagedImage {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) image: corv::DiscussImageAttachment,
    pub(crate) thumbnail: Option<slint::Image>,
}

impl OpenChat {
    pub(crate) fn new(
        session: DiscussSessionId,
        project: String,
        ticket: Option<TicketId>,
        stage: Option<u32>,
    ) -> Self {
        Self {
            session,
            instance: Uuid::new_v4(),
            project,
            ticket,
            stage,
            earlier: Vec::new(),
            earlier_cursor: None,
            staged: Vec::new(),
            sending: false,
            approving: false,
            approved: None,
            submission: None,
            submission_waiting: false,
            outcome: HostStatus::Idle,
            action_error: None,
            page_outcome: HostStatus::Idle,
            shown_subagents: HashSet::new(),
            live: LiveTurns::default(),
        }
    }

    /// The ticket and stage the conversation belongs to, once the store holds the ticket.
    pub(crate) fn ticket_stage(&self, store: &Store) -> Option<(TicketId, u32)> {
        let ticket = self.ticket.clone()?;
        let stage = match self.stage {
            Some(stage) => stage,
            None => {
                store
                    .ticket(&ticket)?
                    .view
                    .ticket
                    .entries
                    .iter()
                    .find(|entry| entry.session_id == Some(self.session))?
                    .stage_number
            }
        };
        Some((ticket, stage))
    }

    /// The cursor before the oldest saved turn shown; `None` when nothing is earlier.
    pub(crate) fn before(&self, store: &Store) -> Option<DiscussTranscriptCursor> {
        match self.earlier_cursor {
            Some(cursor) => cursor,
            None => store::session_page(self.session, None).held(store)?.earlier,
        }
    }

    /// Every turn shown, oldest first: earlier pages, the latest saved page, then live turns.
    pub(crate) fn turns(&self, store: Option<&Store>) -> Vec<Turn> {
        let page = store.and_then(|store| store::session_page(self.session, None).held(store));
        self.earlier
            .iter()
            .chain(page.iter().flat_map(|page| &page.turns))
            .map(saved_turn)
            .chain(self.live.turns.iter().cloned())
            .collect()
    }

    /// The approval the conversation offers: it is its ticket's current stage and approval is due.
    pub(crate) fn approval(&self, store: &Store) -> Option<hermes::Approval> {
        let (ticket, stage) = self.ticket_stage(store)?;
        let detail = store.ticket(&ticket)?.detail?;
        let current = &detail.view.ticket;
        (current.current_stage == stage && current.current_interactive_session() == Some(self.session))
            .then(|| hermes::approval(&detail))?
    }
}

fn preference(preference: crate::MeDisplayChoice) -> crate::ChatDisplayPreference {
    match preference {
        crate::MeDisplayChoice::Default => crate::ChatDisplayPreference::Default,
        crate::MeDisplayChoice::AlwaysShow => crate::ChatDisplayPreference::AlwaysShow,
        crate::MeDisplayChoice::AlwaysHide => crate::ChatDisplayPreference::AlwaysHide,
    }
}

/// A group starts open when at least one of its members is visible by preference.
fn activity_default_open(parts: &[Part], preferences: &Preferences, active: bool) -> bool {
    parts.iter().any(|part| {
        let choice = match part {
            Part::Thought(_) => preferences.thinking,
            Part::Tool { delegation: true, .. } => preferences.subagents,
            Part::Tool { .. } => preferences.tool_calls,
            _ => return false,
        };
        match choice {
            crate::MeDisplayChoice::AlwaysShow => true,
            crate::MeDisplayChoice::Default => active,
            crate::MeDisplayChoice::AlwaysHide => false,
        }
    })
}

fn activity_peek(cache: &Nested<i32>, key: &str) -> ModelRc<i32> {
    let mut cache = cache.borrow_mut();
    cache.retain(|_, held| held.strong_count() != 0);
    let model = cache
        .get(key)
        .and_then(|held| held.upgrade())
        .unwrap_or_else(|| Rc::new(VecModel::from(vec![0])));
    cache.insert(key.to_owned(), Rc::downgrade(&model));
    ModelRc::from(model)
}

fn subagents_visible(turn: &Turn, preferences: &Preferences, shown: &HashSet<String>) -> bool {
    preferences.subagents == crate::MeDisplayChoice::AlwaysShow
        || (preferences.subagents == crate::MeDisplayChoice::Default && turn.status == Status::Streaming)
        || shown.contains(&turn.id.key())
}

fn indexed_segments(turn: &Turn, show_subagents: bool) -> impl Iterator<Item = (usize, Segment<'_>)> {
    segments(&turn.parts, show_subagents)
        .into_iter()
        .scan(0, |index, segment| {
            let start = *index;
            *index += match &segment {
                Segment::Activity(parts) => parts.len(),
                Segment::Other(_) => 1,
            };
            Some((start, segment))
        })
}

fn projection_keys(
    session: DiscussSessionId,
    turns: &[Turn],
    preferences: &Preferences,
    shown: &HashSet<String>,
) -> (HashSet<String>, HashSet<String>) {
    let mut rows = HashSet::new();
    let mut children = HashSet::new();
    for turn in turns {
        let key = [session.to_string(), turn.id.key()].join(":");
        for (index, _) in indexed_segments(turn, subagents_visible(turn, preferences, shown)) {
            children.insert([key.as_str(), &index.to_string()].join(":"));
        }
        rows.insert(key);
    }
    (rows, children)
}

fn prune_models<T>(cache: &Nested<T>, keys: &HashSet<String>) {
    cache.borrow_mut().retain(|key, _| keys.contains(key));
}

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[test]
    fn speakable_requires_completed_assistant_prose() {
        let mut turn = Turn {
            id: TurnId::Saved { position: 1 },
            role: Role::Assistant,
            status: Status::Complete,
            parts: vec![
                Part::Code("code".into()),
                Part::Thought("thinking".into()),
                Part::Text("`code`".into()),
            ],
            at_ms: None,
        };
        assert!(!speakable(&turn));
        turn.parts.push(Part::Text("Hello there.".into()));
        assert!(speakable(&turn));
        turn.status = Status::Streaming;
        assert!(!speakable(&turn));
        turn.status = Status::Complete;
        turn.role = Role::User;
        assert!(!speakable(&turn));
    }

    #[test]
    fn mixed_prose_keeps_ticket_links_as_rows() {
        let color = slint::Color::default();
        let blocks = chat_markdown("Before [Hello](yach://ticket/t-1/chat) after", color, color);
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[1].yach_link.as_str(), "yach://ticket/t-1/chat");
        assert_eq!(blocks[1].link_title.as_str(), "Hello");
        assert!(blocks[1].link_chat);
        assert!(!blocks[1].link_room);
    }

    #[test]
    fn expansion_follows_visibility_of_any_group_member() {
        let mut preferences = Preferences::default();
        preferences.thinking = crate::MeDisplayChoice::AlwaysHide;
        preferences.tool_calls = crate::MeDisplayChoice::AlwaysShow;
        let thought = Part::Thought("thinking".into());
        let tool = Part::Tool {
            id: "call".into(),
            title: "Read".into(),
            location: None,
            detail: None,
            status: None,
            delegation: false,
        };
        assert!(!activity_default_open(
            std::slice::from_ref(&thought),
            &preferences,
            true
        ));
        assert!(activity_default_open(&[thought.clone(), tool], &preferences, false));
        preferences.thinking = crate::MeDisplayChoice::Default;
        assert!(activity_default_open(
            std::slice::from_ref(&thought),
            &preferences,
            true
        ));
        assert!(!activity_default_open(&[thought], &preferences, false));
    }

    #[test]
    fn group_peek_survives_model_refresh() {
        let cache = Nested::default();
        let first = activity_peek(&cache, "turn:0");
        first.set_row_data(0, 1);
        let refreshed = activity_peek(&cache, "turn:0");
        assert_eq!(refreshed.row_data(0), Some(1));
        assert_eq!(activity_peek(&cache, "turn:1").row_data(0), Some(0));
    }

    #[test]
    fn pruning_drops_unprojected_keys_even_when_models_are_still_held() {
        let cache = Nested::default();
        let kept = activity_peek(&cache, "session:kept:0");
        let removed = activity_peek(&cache, "session:removed:0");
        kept.set_row_data(0, 1);
        removed.set_row_data(0, 2);
        prune_models(&cache, &HashSet::from(["session:kept:0".to_owned()]));
        assert_eq!(cache.borrow().len(), 1);
        assert_eq!(activity_peek(&cache, "session:kept:0").row_data(0), Some(1));
        assert_eq!(activity_peek(&cache, "session:removed:0").row_data(0), Some(0));
    }

    #[test]
    fn projection_keys_track_current_session_turns_and_segments() {
        let session: DiscussSessionId = "00000000-0000-4000-8000-000000000001".parse().unwrap();
        let turn = Turn {
            id: TurnId::Saved { position: 7 },
            role: Role::Assistant,
            status: Status::Complete,
            parts: vec![Part::Text("text".into()), Part::Thought("thought".into())],
            at_ms: None,
        };
        let (rows, children) = projection_keys(session, &[turn], &Preferences::default(), &HashSet::new());
        assert_eq!(
            rows,
            HashSet::from(["00000000-0000-4000-8000-000000000001:p:7".to_owned()])
        );
        assert_eq!(
            children,
            HashSet::from([
                "00000000-0000-4000-8000-000000000001:p:7:0".to_owned(),
                "00000000-0000-4000-8000-000000000001:p:7:1".to_owned(),
            ])
        );
        assert_eq!(
            projection_keys(session, &[], &Preferences::default(), &HashSet::new()),
            (HashSet::new(), HashSet::new())
        );
    }

    #[test]
    fn tool_projection_reads_one_part_directly() {
        let part = Part::Tool {
            id: "call".into(),
            title: "Read".into(),
            location: Some("src/main.rs".into()),
            detail: None,
            status: Some(ToolCallStatus::Completed),
            delegation: false,
        };
        let row = tool_line(&part).unwrap();
        assert_eq!(row.id.as_str(), "call");
        assert_eq!(row.title.as_str(), "Read");
        assert_eq!(row.location.as_str(), "src/main.rs");
        assert_eq!(row.mark, crate::StateMark::Passed);
        assert!(tool_line(&Part::Thought("thinking".into())).is_none());
    }
}

type MarkdownCache = HashMap<TurnId, (String, [slint::Color; 2], ModelRc<crate::ChatMarkdownBlock>)>;

static REPLY_MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A\s*§\d+§[ \t]+").expect("valid chat marker pattern"));

fn speakable(turn: &Turn) -> bool {
    if turn.role != Role::Assistant || turn.status != Status::Complete {
        return false;
    }
    let prose: Vec<_> = turn
        .parts
        .iter()
        .filter_map(|part| match part {
            Part::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    !utterances_for_row(&prose).is_empty()
}

fn turn_row(app: &MobileApp, turn: &Turn, connected: bool, agent: &str, cache: &mut MarkdownCache) -> crate::ChatTurn {
    let labels = app.global::<crate::MobileLabels>();
    let text = turn
        .parts
        .iter()
        .filter_map(|part| match part {
            Part::Text(text) | Part::Code(text) | Part::Resource(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let relay = match (turn.role, turn.parts.first()) {
        (Role::User, Some(Part::Text(first))) if hermes::split_session_message(first).is_some() => {
            hermes::split_session_message(&text)
        }
        _ => None,
    };
    let text = if turn.role == Role::Assistant {
        REPLY_MARKER.replace(&text, "")
    } else {
        relay.map_or(text.as_str(), |(_, _, body)| body).into()
    };
    let theme = app.global::<crate::MobileTheme>();
    let colors = [theme.get_warning(), theme.get_highlight_string()];
    let entry = cache.entry(turn.id.clone()).or_default();
    if entry.0.as_str() != text.as_ref() || entry.1 != colors {
        *entry = (
            text.to_string(),
            colors,
            ModelRc::new(VecModel::from(chat_markdown(&text, colors[0], colors[1]))),
        );
    }
    let markdown = entry.2.clone();
    crate::ChatTurn {
        id: turn.id.key().into(),
        kind: match turn.role {
            Role::User if relay.is_some() => crate::ChatTurnKind::Peer,
            Role::User => crate::ChatTurnKind::User,
            Role::Assistant => crate::ChatTurnKind::Agent,
            Role::Other => crate::ChatTurnKind::Thinking,
        },
        author: match turn.role {
            Role::User => match relay {
                Some((sender, Some(ticket), _)) => [sender, " · ", ticket].concat().into(),
                Some((_, None, _)) => labels.get_chat_project_sonya_sender(),
                None => labels.get_chat_you(),
            },
            Role::Assistant if !agent.is_empty() => agent.into(),
            _ => labels.get_chat_agent(),
        },
        time: turn
            .at_ms
            .map(|time| relative_time(app, time))
            .unwrap_or_default(),
        text: if markdown.row_count() == 0 {
            crate::file::chat_prose(&text).into()
        } else {
            text.as_ref().into()
        },
        markdown,
        copy_text: text.as_ref().into(),
        can_save: connected && relay.is_none() && turn.prompt_text().is_some(),
        speakable: speakable(turn),
        active: turn.status == Status::Streaming,
        status: match &turn.status {
            Status::Stopped(message) | Status::Failed(message) => message.clone().into(),
            _ => Default::default(),
        },
        ..Default::default()
    }
}

/// Preserve Markdown blocks so the transcript can space prose and highlight fenced code separately.
pub(crate) fn chat_markdown(source: &str, strong: slint::Color, code: slint::Color) -> Vec<crate::ChatMarkdownBlock> {
    let Ok(Node::Root(root)) = to_mdast(source, &ParseOptions::gfm()) else {
        return Vec::new();
    };
    let slice = |node: &Node| {
        let position = node.position()?;
        source.get(position.start.offset..position.end.offset)
    };
    let definitions = root
        .children
        .iter()
        .filter(|node| matches!(node, Node::Definition(_)))
        .filter_map(slice)
        .collect::<Vec<_>>()
        .join("\n");
    let palette = [strong, code].map(|color| {
        let mut tag = String::new();
        let _ = write!(
            tag,
            "<font color='#{:02x}{:02x}{:02x}'>",
            color.red(),
            color.green(),
            color.blue()
        );
        tag
    });
    let styled = |node: &Node| {
        let mut text = slice(node)?.to_owned();
        let offset = node.position()?.start.offset;
        let mut styles = Vec::new();
        inline_styles(node, &mut styles);
        for (offset_in_source, style) in styles.into_iter().rev() {
            let offset = offset_in_source - offset;
            if style == Some(2) {
                text.remove(offset);
                continue;
            }
            let tag = style.map_or("</font>", |index| palette[index].as_str());
            text.insert_str(offset, tag);
        }
        Some(text)
    };
    let prose = |part: &str| {
        let markdown = [part, "\n\n", &definitions].concat();
        StyledText::from_markdown(&markdown).unwrap_or_else(|_| StyledText::from_plain_text(part))
    };
    let children_text = |nodes: &[Node]| {
        nodes
            .iter()
            .filter_map(styled)
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let mut blocks = Vec::new();
    for node in &root.children {
        match node {
            Node::Definition(_) => {}
            Node::Paragraph(paragraph)
                if paragraph
                    .children
                    .iter()
                    .any(|child| matches!(child, Node::Link(link) if link.url.parse::<YachLink>().is_ok())) =>
            {
                let mut pending = String::new();
                for child in &paragraph.children {
                    if let Node::Link(link) = child
                        && let Ok(destination) = link.url.parse::<YachLink>()
                    {
                        if !pending.trim().is_empty() {
                            blocks.push(crate::ChatMarkdownBlock {
                                prose: prose(&pending),
                                ..Default::default()
                            });
                        }
                        pending.clear();
                        let title = link.children.iter().filter_map(slice).collect::<String>();
                        blocks.push(crate::ChatMarkdownBlock {
                            yach_link: link.url.as_str().into(),
                            link_title: title.into(),
                            link_secondary: link.url.as_str().into(),
                            link_chat: matches!(&destination, YachLink::TicketConversation(_)),
                            link_room: matches!(&destination, YachLink::WorkshopRoom(_)),
                            ..Default::default()
                        });
                    } else if let Some(text) = styled(child) {
                        pending.push_str(&text);
                    }
                }
                if !pending.trim().is_empty() {
                    blocks.push(crate::ChatMarkdownBlock {
                        prose: prose(&pending),
                        ..Default::default()
                    });
                }
            }
            Node::Code(code) => blocks.push(chat_code(code)),
            Node::Table(table) => {
                let rows = markdown_table_cells(table, |nodes| {
                    prose(&nodes.iter().filter_map(styled).collect::<String>())
                });
                blocks.push(crate::ChatMarkdownBlock {
                    table: markdown_table_model(rows),
                    ..Default::default()
                });
            }
            Node::Heading(heading) => {
                let part = heading
                    .children
                    .iter()
                    .filter_map(styled)
                    .collect::<String>();
                blocks.push(crate::ChatMarkdownBlock {
                    heading: i32::from(heading.depth),
                    prose: prose(&part),
                    ..Default::default()
                });
            }
            Node::Blockquote(quote) => blocks.push(crate::ChatMarkdownBlock {
                quote: true,
                prose: prose(&children_text(&quote.children)),
                ..Default::default()
            }),
            Node::List(list) => {
                for (index, item) in list.children.iter().enumerate() {
                    let Node::ListItem(item) = item else { continue };
                    blocks.push(crate::ChatMarkdownBlock {
                        marker: if list.ordered {
                            [(list.start.unwrap_or(1) as usize + index).to_string(), ".".to_owned()]
                                .concat()
                                .into()
                        } else {
                            "•".into()
                        },
                        prose: prose(&children_text(&item.children)),
                        ..Default::default()
                    });
                }
            }
            _ => {
                if let Some(part) = styled(node) {
                    blocks.push(crate::ChatMarkdownBlock {
                        prose: prose(&part),
                        ..Default::default()
                    });
                }
            }
        }
    }
    blocks
}

fn inline_styles(node: &Node, styles: &mut Vec<(usize, Option<usize>)>) {
    // Mobile shows a Markdown image as a link rather than loading it in the transcript.
    if let Node::Image(_) | Node::ImageReference(_) = node {
        if let Some(position) = node.position() {
            styles.push((position.start.offset, Some(2)));
        }
        return;
    }
    let index = match node {
        Node::Strong(_) => Some(0),
        Node::InlineCode(_) => Some(1),
        _ => None,
    };
    let span = index.zip(node.position());
    if let Some((index, position)) = span {
        styles.push((position.start.offset, Some(index)));
    }
    for child in node.children().into_iter().flatten() {
        inline_styles(child, styles);
    }
    if let Some((_, position)) = span {
        styles.push((position.end.offset, None));
    }
}

/// Resolve link presentation from the same ticket facts used by navigation.
fn resolve_link_rows(blocks: &mut [crate::ChatMarkdownBlock], store: Option<&Store>) {
    for block in blocks {
        let Ok(destination) = block.yach_link.as_str().parse::<YachLink>() else {
            continue;
        };
        let (ticket, chat) = match destination {
            YachLink::Ticket(ticket) => (ticket, false),
            YachLink::TicketConversation(ticket) => (ticket, true),
            YachLink::WorkshopRoom(_) => continue,
        };
        let Some(held) = store.and_then(|store| store.ticket(&ticket)) else {
            continue;
        };
        let ticket = &held.view.ticket;
        block.link_title = ticket.title.as_str().into();
        block.link_secondary = held.view.project_name.as_str().into();
        if chat {
            block.link_unavailable = ticket.current_interactive_session().is_none()
                || !ticket.entries.iter().any(|entry| {
                    entry.stage_number == ticket.current_stage
                        && matches!(entry.session_state, Some(hades::ticket::InteractiveSessionState::Ready))
                });
        }
    }
}

fn chat_code(code: &markdown::mdast::Code) -> crate::ChatMarkdownBlock {
    let extension = match code.lang.as_deref().unwrap_or_default() {
        "rust" => "rs",
        "python" => "py",
        "javascript" => "js",
        "typescript" => "ts",
        "shell" => "sh",
        language => language,
    };
    let name = ["snippet.", extension].concat();
    let lines = match crate::file_highlight::highlight(&name, &code.value) {
        Ok(lines) => lines
            .into_iter()
            .map(|line| {
                let spans: Vec<_> = line
                    .spans
                    .iter()
                    .map(|span| crate::FileSpan {
                        text: line.text[span.start..span.end].into(),
                        highlight: crate::file::highlight_class(span.class),
                    })
                    .collect();
                crate::FileLine {
                    spans: ModelRc::new(VecModel::from(spans)),
                    ..Default::default()
                }
            })
            .collect::<Vec<_>>(),
        Err(_) => code
            .value
            .split('\n')
            .map(|line| crate::FileLine {
                spans: ModelRc::new(VecModel::from(vec![crate::FileSpan {
                    text: line.into(),
                    ..Default::default()
                }])),
                ..Default::default()
            })
            .collect(),
    };
    crate::ChatMarkdownBlock {
        code: true,
        language: code.lang.as_deref().unwrap_or_default().into(),
        code_text: code.value.as_str().into(),
        lines: ModelRc::new(VecModel::from(lines)),
        ..Default::default()
    }
}

fn tool_line(part: &Part) -> Option<crate::ChatToolLine> {
    match part {
        Part::Tool {
            id,
            title,
            location,
            detail,
            status,
            ..
        } => Some(crate::ChatToolLine {
            id: id.as_str().into(),
            title: activity_preview(title),
            location: activity_preview(location.as_deref().unwrap_or_default()),
            mark: match status {
                Some(ToolCallStatus::Pending) => crate::StateMark::Waiting,
                Some(ToolCallStatus::InProgress) => crate::StateMark::Active,
                Some(ToolCallStatus::Completed) => crate::StateMark::Passed,
                Some(ToolCallStatus::Failed) => crate::StateMark::Failed,
                _ => crate::StateMark::None,
            },
            ..tool_details(detail.as_deref())
        }),
        _ => None,
    }
}

fn activity_preview(text: &str) -> SharedString {
    text.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

struct SegmentModels<'a> {
    members: &'a Nested<crate::ChatActivityMember>,
    markdown: &'a Nested<crate::ChatMarkdownBlock>,
    peeks: &'a Nested<i32>,
}

fn segment_rows(
    app: &MobileApp,
    turn: &Turn,
    session: DiscussSessionId,
    preferences: &Preferences,
    show_subagents: bool,
    models: &SegmentModels<'_>,
) -> Vec<crate::ChatSegment> {
    let labels = app.global::<crate::MobileLabels>();
    let theme = app.global::<crate::MobileTheme>();
    let mut first_reply = turn.role == Role::Assistant;
    indexed_segments(turn, show_subagents)
        .map(|(index, segment)| {
            let key = [session.to_string(), turn.id.key(), index.to_string()].join(":");
            let (parts, activity, standalone) = match segment {
                Segment::Activity(parts) => (parts, true, false),
                Segment::Other(part @ Part::Tool { delegation: true, .. }) => (std::slice::from_ref(part), false, true),
                Segment::Other(part) => {
                    if matches!(part, Part::Audio) {
                        return crate::ChatSegment {
                            kind: "voice-message".into(),
                            ..Default::default()
                        };
                    }
                    let raw = match part {
                        Part::Text(text) | Part::Code(text) | Part::Resource(text) => text.as_str(),
                        _ => "",
                    };
                    let text = if first_reply && matches!(part, Part::Text(_)) && !raw.trim().is_empty() {
                        first_reply = false;
                        REPLY_MARKER.replace(raw, "").into_owned()
                    } else if index == 0 && turn.role == Role::User {
                        hermes::split_session_message(raw)
                            .map_or(raw, |(_, _, body)| body)
                            .to_owned()
                    } else {
                        raw.to_owned()
                    };
                    let mut blocks = chat_markdown(&text, theme.get_warning(), theme.get_highlight_string());
                    let store = crate::shell::host_store();
                    resolve_link_rows(&mut blocks, store.as_ref());
                    let markdown = cached(models.markdown, &key, blocks);
                    return crate::ChatSegment {
                        text: text.into(),
                        markdown,
                        ..Default::default()
                    };
                }
            };
            let thoughts = parts
                .iter()
                .filter(|part| matches!(part, Part::Thought(_)))
                .count();
            let tools = parts
                .iter()
                .filter(|part| matches!(part, Part::Tool { delegation: false, .. }))
                .count();
            let subagents = parts
                .iter()
                .filter(|part| matches!(part, Part::Tool { delegation: true, .. }))
                .count();
            let mut summary = Vec::new();
            if thoughts > 0 {
                let word = if thoughts == 1 {
                    labels.get_chat_activity_thought()
                } else {
                    labels.get_chat_activity_thoughts()
                };
                summary.push([thoughts.to_string(), word.to_string()].join(" "));
            }
            if tools > 0 && !standalone {
                let word = if tools == 1 {
                    labels.get_chat_activity_tool()
                } else {
                    labels.get_chat_activity_tools()
                };
                summary.push([tools.to_string(), word.to_string()].join(" "));
            }
            if subagents > 0 && !standalone {
                let word = if subagents == 1 {
                    labels.get_chat_activity_subagent()
                } else {
                    labels.get_chat_activity_subagents()
                };
                summary.push([subagents.to_string(), word.to_string()].join(" "));
            }
            let members = parts
                .iter()
                .filter_map(|part| match part {
                    Part::Thought(text) => Some(crate::ChatActivityMember {
                        thought: text.as_str().into(),
                        thought_preview: activity_preview(text),
                        is_thought: true,
                        ..Default::default()
                    }),
                    Part::Tool { delegation, .. } => {
                        let tool = tool_line(part)?;
                        Some(crate::ChatActivityMember {
                            tool,
                            delegation: *delegation,
                            ..Default::default()
                        })
                    }
                    _ => None,
                })
                .collect();
            let peek = activity_peek(models.peeks, &key);
            crate::ChatSegment {
                activity,
                standalone,
                summary: summary
                    .join(labels.get_chat_activity_separator().as_str())
                    .into(),
                default_open: activity_default_open(parts, preferences, turn.status == Status::Streaming),
                peek,
                members: cached(models.members, &key, members),
                ..Default::default()
            }
        })
        .collect()
}

fn tool_details(detail: Option<&str>) -> crate::ChatToolLine {
    let Some(detail) = detail else {
        return crate::ChatToolLine::default();
    };
    let Ok(fields) = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(detail) else {
        return crate::ChatToolLine {
            content: detail.into(),
            ..Default::default()
        };
    };
    let text = |value: &serde_json::Value| match value.as_str() {
        Some(text) => text.to_owned(),
        None => serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()),
    };
    let content = fields
        .get("content")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| match serde_json::from_value::<ToolCallContent>(item.clone()) {
                    Ok(ToolCallContent::Content(block)) => match block.content {
                        ContentBlock::Text(content) => content.text,
                        _ => text(item),
                    },
                    _ => text(item),
                })
                .collect::<Vec<_>>()
                .join("\n\n")
        });
    crate::ChatToolLine {
        input: fields.get("rawInput").map(text).unwrap_or_default().into(),
        output: fields.get("rawOutput").map(text).unwrap_or_default().into(),
        content: content
            .or_else(|| fields.get("content").map(text))
            .unwrap_or_default()
            .into(),
        ..Default::default()
    }
}

/// The Chat screen's open conversation, open picker and retained row models.
#[derive(Default)]
pub(crate) struct Chat {
    pub(crate) open: Option<OpenChat>,
    pub(crate) picker_kind: ChatPickerKind,
    pub(crate) picker_search: String,
    pub(crate) picker_generation: u64,
    pub(crate) picker_files: hermes::ChatWorkspaceFiles,
    decisions: Rows<String, crate::ChatDecision>,
    picker_items: Rc<VecModel<crate::ChatChoice>>,
    turns: Rows<TurnId, crate::ChatTurn>,
    markdown: MarkdownCache,
    segments: Nested<crate::ChatSegment>,
    segment_members: Nested<crate::ChatActivityMember>,
    segment_markdown: Nested<crate::ChatMarkdownBlock>,
    segment_peeks: Nested<i32>,
    queue: Rows<u64, crate::ChatQueueItem>,
    attachments: Rows<String, crate::ChatAttachment>,
    decision_options: Nested<crate::ChatChoice>,
}

impl Chat {
    fn clear(&mut self, app: &MobileApp) {
        self.turns.set(Vec::new());
        self.markdown.clear();
        self.segments.borrow_mut().clear();
        self.segment_members.borrow_mut().clear();
        self.segment_markdown.borrow_mut().clear();
        self.segment_peeks.borrow_mut().clear();
        self.queue.set(Vec::new());
        self.attachments.set(Vec::new());
        self.picker_items.set_vec(Vec::new());
        self.decisions.set(Vec::new());
        app.set_chat_model(crate::ChatViewModel::default());
    }

    pub(crate) fn show(
        &mut self,
        app: &MobileApp,
        snapshot: &Snapshot,
        preferences: &Preferences,
        store: Option<&Store>,
        client: Option<&PipeClient>,
    ) {
        let Some(open) = self.open.as_mut() else {
            self.clear(app);
            return;
        };
        let connected = snapshot.connection == hermes::ConnectionPhase::ConnectedProof;
        let read_only = open.ticket.is_some()
            && !store.is_some_and(|store| {
                open.ticket_stage(store).is_some_and(|(ticket, stage)| {
                    store.ticket(&ticket).is_some_and(|held| {
                        held.view.ticket.current_stage == stage
                            && held.view.ticket.current_interactive_session() == Some(open.session)
                    })
                })
            });
        let session = open.session;
        let live: ChatLive = client
            .map(|client| client.chat_live(session))
            .unwrap_or_default();
        if let Some((_, _, id)) = open.submission.as_ref()
            && live.accepted_submissions.contains(id)
        {
            crate::chat_actions::accept_submission(app, open, *id);
        }
        let bridge = client.and_then(PipeClient::bridge);
        let (pending, retained_events) = bridge
            .and_then(|bridge| {
                bridge
                    .read_session(session, |held| {
                        open.live.follow(held);
                        // The transcript can arrive before the signal snapshot carrying pending requests.
                        if connected && live.queue.is_some() {
                            retain_pending(session, &held.pending);
                        }
                        (held.pending.clone(), !held.events.is_empty())
                    })
                    .ok()
                    .flatten()
            })
            .unwrap_or_default();
        let page = store::session_page(session, None);
        let saved = store.and_then(|store| page.held(store));
        let pickers = Pickers::held(store, session);
        let responses = store.and_then(Store::saved_responses);
        let mark = match (&live.mark, &saved) {
            _ if !pending.is_empty() => ChatMark::NeedsDecision,
            (Some(mark), _) => *mark,
            (None, Some(saved)) if saved.session.active_turn => ChatMark::Working,
            _ => ChatMark::Unknown,
        };
        // The host has reported the session's state, so it is live there.
        let ready = match mark {
            ChatMark::Unknown | ChatMark::NoChat => Eligibility::NotReady,
            _ => Eligibility::Eligible,
        };
        let running = matches!(mark, ChatMark::Working);
        let enabled = !read_only && eligible(&ready, connected);
        let (state, state_reason, subagent_count) = chat_mark(&mark);
        let project = store
            .and_then(Store::projects)
            .and_then(Result::ok)
            .and_then(|projects| {
                projects
                    .into_iter()
                    .find(|project| project.id == open.project)
            });
        let earlier = store
            .and_then(|store| open.before(store))
            .and_then(|cursor| serde_json::to_string(&cursor).ok());
        let transcript_status = match (&saved, live.refused) {
            _ if !connected => crate::LoadStatus::Unavailable,
            (_, Some(_)) => crate::LoadStatus::ErrorWithRetry,
            (None, _) if retained_events || !open.live.turns.is_empty() => crate::LoadStatus::Populated,
            (None, _) if live.transcript_ready && store.is_some_and(|store| page.failed(store)) => {
                crate::LoadStatus::ErrorWithRetry
            }
            (None, None) => crate::LoadStatus::Loading,
            (Some(_), None) => crate::LoadStatus::Populated,
        };
        let reconnect_visible = matches!(
            transcript_status,
            crate::LoadStatus::Unavailable | crate::LoadStatus::ErrorWithRetry
        );
        let mut view = crate::ChatViewModel {
            session_id: session.to_string().into(),
            read_only,
            project_id: open.project.clone().into(),
            ticket_id: open
                .ticket
                .as_ref()
                .map_or("", |ticket| ticket.0.as_str())
                .into(),
            project: project
                .map(|project| project.name)
                .unwrap_or_default()
                .into(),
            state,
            state_reason,
            subagent_count,
            transcript_status,
            tool_preference: preference(preferences.tool_calls),
            subagent_preference: preference(preferences.subagents),
            thinking_preference: preference(preferences.thinking),
            earlier_cursor: earlier.unwrap_or_default().into(),
            queue_failed: live.refused.is_some(),
            agent: pickers
                .option(ChatPickerKind::Agent)
                .map(|option| option.value.clone())
                .or_else(|| {
                    let session = &saved.as_ref()?.session;
                    Some(
                        session
                            .team_leader_id
                            .clone()
                            .unwrap_or_else(|| session.agent_name.clone()),
                    )
                })
                .unwrap_or_default()
                .into(),
            model: pickers
                .option(ChatPickerKind::Model)
                .map(|option| {
                    option
                        .options
                        .iter()
                        .find(|choice| choice.value == option.value)
                        .map_or(option.value.as_str(), |choice| choice.label.as_str())
                })
                .unwrap_or_default()
                .into(),
            mode: pickers.mode_label().unwrap_or_default().into(),
            effort: pickers
                .effort()
                .map(|option| {
                    option
                        .options
                        .iter()
                        .find(|choice| choice.value == option.value)
                        .map_or(option.value.as_str(), |choice| choice.label.as_str())
                })
                .unwrap_or_default()
                .into(),
            picker_status: match &pickers.options {
                _ if self.picker_kind == ChatPickerKind::Mode && pickers.modes.is_some() => {
                    crate::LoadStatus::Populated
                }
                Some(_) => crate::LoadStatus::Populated,
                None if store.is_some_and(|store| store::config_options(session).failed(store)) => {
                    crate::LoadStatus::ErrorWithRetry
                }
                None => crate::LoadStatus::Loading,
            },
            turn_running: running,
            reconnect_visible,
            send_enabled: enabled && !open.sending && transcript_status == crate::LoadStatus::Populated,
            sending: open.sending,
            attachments: self.attachments.set(
                open.staged
                    .iter()
                    .map(|staged| {
                        (
                            staged.id.clone(),
                            crate::ChatAttachment {
                                id: staged.id.clone().into(),
                                name: staged.name.clone().into(),
                                has_thumbnail: staged.thumbnail.is_some(),
                                thumbnail: staged.thumbnail.clone().unwrap_or_default(),
                            },
                        )
                    })
                    .collect(),
            ),
            attach_enabled: enabled && !open.sending,
            agent_enabled: enabled && pickers.option(ChatPickerKind::Agent).is_some(),
            model_enabled: enabled && pickers.option(ChatPickerKind::Model).is_some(),
            mode_enabled: enabled && pickers.has_mode_choices(),
            command_enabled: enabled,
            effort_enabled: enabled
                && pickers
                    .effort()
                    .is_some_and(|option| !option.options.is_empty()),
            cancel_enabled: !read_only && connected && running,
            rename_enabled: !read_only && connected,
            reset_enabled: !read_only && connected,
            action_status: load_status(&open.outcome),
            submission_waiting: open.submission_waiting,
            action_error: open
                .action_error
                .clone()
                .map(Into::into)
                .unwrap_or_else(|| app.global::<crate::MobileLabels>().get_common_error()),
            action_reason: status_reason(&open.outcome).1,
            ..Default::default()
        };
        if let Some(ticket) = &open.ticket
            && let Some(held) = store.and_then(|store| store.ticket(ticket))
        {
            let approve = match store.and_then(|store| open.approval(store)) {
                Some(_) => Eligibility::Eligible,
                None => Eligibility::NotReady,
            };
            view.project_id = held.view.ticket.project_id.0.clone().into();
            view.project = held.view.project_name.clone().into();
            view.ticket = held.view.ticket.title.clone().into();
            view.ticket_context = true;
            view.approve_enabled = !read_only
                && eligible(&approve, connected)
                && !open.approving
                && open.approved.is_none()
                && !matches!(open.outcome, HostStatus::OutcomeUnknown);
            view.approve_reason = eligibility_reason(app, &approve, connected);
        }
        let decisions = pending
            .iter()
            .filter_map(|event| decision(&self.decision_options, event, session, connected))
            .map(|request| (request.id.to_string(), request))
            .collect::<Vec<_>>();
        view.has_question = decisions.iter().any(|(_, request)| !request.permission);
        view.decisions = self.decisions.set(decisions);
        // Saved and live turns cannot be matched, so the first live turn after saved ones is
        // marked: what was saved since the conversation connected may repeat below it.
        let mut saved_above = false;
        let turns = open.turns(store);
        let (row_keys, child_keys) = projection_keys(session, &turns, preferences, &open.shown_subagents);
        prune_models(&self.segments, &row_keys);
        prune_models(&self.segment_members, &child_keys);
        prune_models(&self.segment_markdown, &child_keys);
        prune_models(&self.segment_peeks, &child_keys);
        let current: HashSet<_> = turns.iter().map(|turn| &turn.id).collect();
        self.markdown.retain(|id, _| current.contains(id));
        let segment_models = SegmentModels {
            members: &self.segment_members,
            markdown: &self.segment_markdown,
            peeks: &self.segment_peeks,
        };
        view.turns = self.turns.set(
            turns
                .iter()
                .map(|turn| {
                    let mut row = turn_row(app, turn, connected, view.agent.as_str(), &mut self.markdown);
                    row.has_subagents = turn
                        .parts
                        .iter()
                        .any(|part| matches!(part, Part::Tool { delegation: true, .. }));
                    row.show_subagents = subagents_visible(turn, preferences, &open.shown_subagents);
                    row.segments = cached(
                        &self.segments,
                        &[session.to_string(), turn.id.key()].join(":"),
                        segment_rows(app, turn, session, preferences, row.show_subagents, &segment_models),
                    );
                    let saved = matches!(turn.id, TurnId::Saved { .. });
                    row.boundary = saved_above && !saved;
                    saved_above = saved;
                    (turn.id.clone(), row)
                })
                // A short target after the final message also works when that message is taller than the viewport.
                .chain([(TurnId::End, crate::ChatTurn::default())])
                .collect(),
        );
        view.queue = self.queue.set(
            live.queue
                .iter()
                .flatten()
                .map(|row| {
                    let item = crate::ChatQueueItem {
                        id: row.id.to_string().into(),
                        text: row.text.clone().into(),
                        claimed: row.claimed,
                    };
                    (row.id, item)
                })
                .collect(),
        );
        let search = &self.picker_search;
        if self.picker_kind == ChatPickerKind::Command {
            view.picker_status = match &responses {
                _ if !open.live.commands.is_empty() => crate::LoadStatus::Populated,
                Some(Ok(_)) => crate::LoadStatus::Populated,
                Some(Err(())) => crate::LoadStatus::ErrorWithRetry,
                None => crate::LoadStatus::Loading,
            };
        }
        let mut choices = if self.picker_kind == ChatPickerKind::Mention {
            view.picker_status = if live.queue.is_some() {
                crate::LoadStatus::Populated
            } else {
                crate::LoadStatus::Loading
            };
            let books = store
                .map(|store| {
                    let scope = open.ticket_stage(store);
                    let held = scope.as_ref().and_then(|(ticket, _)| store.ticket(ticket));
                    let bundle = scope
                        .as_ref()
                        .and_then(|(ticket, _)| store::bundle(ticket).held(store));
                    let catalog = store::workbooks(&open.project).held(store);
                    hermes::workbook_candidates(
                        &open.project,
                        held.as_ref().map(|held| &held.view.ticket),
                        scope.map(|(_, stage)| stage),
                        bundle.as_ref().map(|output| &output.bundle),
                        catalog
                            .as_ref()
                            .map_or(&[], |output| output.workbooks.as_slice()),
                    )
                })
                .unwrap_or_default();
            view.picker_files_truncated = self.picker_files.truncated;
            mention_choices(&live.recipients, &self.picker_files, &books, search, enabled, app)
        } else if self.picker_kind == ChatPickerKind::Effort {
            pickers
                .effort()
                .into_iter()
                .flat_map(|option| {
                    option
                        .options
                        .iter()
                        .filter(move |value| value.label.to_lowercase().contains(search))
                        .map(move |value| crate::ChatChoice {
                            option_id: option.id.clone().into(),
                            id: value.value.clone().into(),
                            label: value.label.clone().into(),
                            enabled,
                            ..Default::default()
                        })
                })
                .collect()
        } else {
            pickers
                .choices(self.picker_kind, &open.live.commands)
                .into_iter()
                .filter(|(_, label, detail)| {
                    label.to_lowercase().contains(search) || detail.to_lowercase().contains(search)
                })
                .map(|(id, label, detail)| crate::ChatChoice {
                    draft: if self.picker_kind == ChatPickerKind::Command {
                        ["/", id.as_str(), " "].concat().into()
                    } else {
                        Default::default()
                    },
                    id: id.into(),
                    label: label.into(),
                    detail: detail.into(),
                    enabled: connected,
                    ..Default::default()
                })
                .collect::<Vec<_>>()
        };
        if self.picker_kind == ChatPickerKind::Command
            && let Some(Ok(responses)) = responses
        {
            choices.extend(responses.iter().filter_map(|response| {
                let detail = response.description.as_deref().unwrap_or_default();
                (response.name.to_lowercase().contains(search)
                    || detail.to_lowercase().contains(search)
                    || response.message.to_lowercase().contains(search))
                .then(|| crate::ChatChoice {
                    id: response.id.to_string().into(),
                    label: response.name.as_str().into(),
                    detail: detail.into(),
                    draft: response.message.as_str().into(),
                    enabled: connected,
                    ..Default::default()
                })
            }));
        }
        self.picker_items.set_vec(choices);
        view.picker_items = ModelRc::from(self.picker_items.clone());
        crate::chat_voice_bind::project_voice(app, session, view.agent.as_str(), &live);
        app.set_chat_model(view);
    }
}

fn mention_choices(
    recipients: &[hermes::MessageRecipient],
    files: &hermes::ChatWorkspaceFiles,
    books: &[hermes::WorkbookCandidate],
    query: &str,
    enabled: bool,
    app: &MobileApp,
) -> Vec<crate::ChatChoice> {
    let labels = app.global::<crate::MobileLabels>();
    let mut choices: Vec<crate::ChatChoice> = recipients
        .iter()
        .map(|recipient| {
            let draft = match &recipient.address {
                hermes::MessageRecipientAddress::ProjectSonya => "@Sonya [destination=ProjectSonya]".to_owned(),
                hermes::MessageRecipientAddress::Ticket { ticket_id } => {
                    ["@", recipient.label.as_str(), " [ticketId=", ticket_id.as_str(), "]"].concat()
                }
            };
            crate::ChatChoice {
                id: recipient.identifier.as_str().into(),
                label: recipient.label.as_str().into(),
                draft: draft.into(),
                enabled,
                ..Default::default()
            }
        })
        .collect();
    let session_count = choices.len();
    choices.extend(files.paths.iter().filter_map(|path| {
        let path = path.to_str()?;
        let name = path.rsplit('/').next()?;
        Some(crate::ChatChoice {
            id: path.into(),
            label: name.into(),
            detail: path.into(),
            kind: labels.get_chat_picker_file(),
            draft: hermes::file_reference_token(name, path).into(),
            enabled,
            ..Default::default()
        })
    }));
    let first_book = choices.len();
    choices.extend(books.iter().map(|book| crate::ChatChoice {
        id: book.id.to_string().into(),
        label: book.name.as_str().into(),
        detail: book.description.as_str().into(),
        kind: labels.get_chat_picker_workbook(),
        draft: hermes::workbook_reference_token(&book.name, book.id).into(),
        enabled,
        ..Default::default()
    }));
    matching_choices(choices, query, session_count, first_book)
}

fn matching_choices(
    choices: Vec<crate::ChatChoice>,
    query: &str,
    session_count: usize,
    first_book: usize,
) -> Vec<crate::ChatChoice> {
    let mut matches = hermes::rank_mention_matches(&choices, query, |choice| {
        [
            Some(choice.label.as_str()),
            Some(choice.id.as_str()),
            Some(choice.detail.as_str()),
        ]
    });
    matches.sort_by_key(|&index| {
        if index < session_count {
            0
        } else if index >= first_book {
            1
        } else {
            2
        }
    });
    matches
        .into_iter()
        .map(|index| choices[index].clone())
        .collect()
}

#[cfg(test)]
mod mention_tests {
    use super::*;

    #[test]
    fn merged_choices_match_names_and_details_with_stable_ranking() {
        let choices = vec![
            crate::ChatChoice {
                label: "Session".into(),
                id: "abc".into(),
                ..Default::default()
            },
            crate::ChatChoice {
                label: "main.rs".into(),
                detail: "src/main.rs".into(),
                ..Default::default()
            },
            crate::ChatChoice {
                label: "Main plan".into(),
                kind: "Workbook".into(),
                ..Default::default()
            },
        ];
        let result = matching_choices(choices, "main", 1, 2);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].label.as_str(), "Main plan");
        assert_eq!(result[1].label.as_str(), "main.rs");
        let partial = vec![crate::ChatChoice {
            label: "one.rs".into(),
            detail: "src/one.rs".into(),
            ..Default::default()
        }];
        assert_eq!(matching_choices(partial.clone(), "src", 0, 1).len(), 1);
        assert!(matching_choices(partial, "missing", 0, 1).is_empty());
    }
}
