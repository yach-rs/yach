use std::collections::HashMap;
use std::rc::Rc;

use aves::machine::MachineStatus;
use corv::{DiscussSessionId, ListSessionsInput, dispatch_list_sessions};
use gpui::{
    App, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, tooltip::Tooltip};

use crate::application::theme::mono_text;
use crate::chat::{ChatPage, SessionConnection, ShownSession};
use crate::components::layout::PAGE_PADDING;
use crate::components::machine_row::{stored_machine_status, stored_root_state};
use crate::labels::{status_bar as labels, tickets_ui as ticket_labels};
use crate::utils::bus_watch::watch_bridge_with;
use hades::enclave::RootStatus;
use hades::project::ProjectMachineKind;
use hades::ticket::{EntryStatus, SequenceDefinition, TicketState};
use hermes::{DiscussBridge, SessionSnapshot};
use {
    crate::components::marks::MARK_LEGEND_ORDER, crate::components::marks::MarkState,
    crate::components::marks::entry_mark_state, crate::components::marks::legend_entry,
    crate::components::masthead::Masthead,
};

use super::services::DomainServices;
use crate::components::project_store::ProjectStore;
use hermes::{GlobalUnit, Scope, StoredTicket};

/// Eleven 12px cells with 2px gaps occupy 152px, matching the reference strip.
const MAX_STAGE_CELLS: usize = 11;

// Phosphor Icons (git-branch, regular), Copyright (c) 2023 Phosphor Icons, MIT License.
const GIT_BRANCH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M232,64a32,32,0,1,0-40,31v17a8,8,0,0,1-8,8H96a23.84,23.84,0,0,0-8,1.38V95a32,32,0,1,0-16,0v66a32,32,0,1,0,16,0V144a8,8,0,0,1,8-8h88a24,24,0,0,0,24-24V95A32.06,32.06,0,0,0,232,64ZM64,64A16,16,0,1,1,80,80,16,16,0,0,1,64,64ZM96,192a16,16,0,1,1-16-16A16,16,0,0,1,96,192ZM200,80a16,16,0,1,1,16-16A16,16,0,0,1,200,80Z"/></svg>"#;

/// An independently read group is never represented by a guessed value.
enum Fact<T> {
    Available(T),
    Unavailable,
}

struct StageCell {
    project: String,
    ticket: String,
    stage: String,
    state: MarkState,
}

impl StageCell {
    fn accessible_name(&self) -> String {
        let state = match self.state {
            MarkState::Upcoming => labels::UPCOMING,
            MarkState::Running => labels::CURRENT,
            MarkState::DecisionDue => labels::DECISION,
            MarkState::ApprovalDue => labels::APPROVAL,
            MarkState::Landed => labels::COMPLETED,
            MarkState::Waiting => ticket_labels::WAITING,
            MarkState::Failed => ticket_labels::FAILED,
            MarkState::CancelledNeverStarted => ticket_labels::NEVER_STARTED,
            MarkState::Warning => labels::CURRENT,
            MarkState::Unavailable => labels::STAGES_UNAVAILABLE,
        };
        labels::cell_accessible_name(&self.project, &self.ticket, &self.stage, state)
    }
}

/// What one agent session is doing now, as the Discuss bridge holds it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AgentActivity {
    /// A permission or a question waits for the user.
    NeedsYou,
    /// A turn is in progress.
    Working,
    /// The session's own agent is done; this many of its subagents still work.
    Subagents(usize),
}

/// Opens a session in Chat; supplied by the shell, which owns the Chat page.
type OpenSession = Rc<dyn Fn(DiscussSessionId, &mut Window, &mut App)>;

struct MachineFacts {
    name: String,
    running: usize,
    peers: usize,
}

#[derive(Clone, Copy)]
enum IdentityFact {
    Unlocked,
    Locked,
    Plaintext,
    Rootless,
}

struct StatusFacts {
    stages: Fact<Vec<StageCell>>,
    /// Session names for the agents group's tooltip.
    names: Fact<HashMap<DiscussSessionId, String>>,
    machines: Fact<MachineFacts>,
    identity: Fact<IdentityFact>,
}

impl Default for StatusFacts {
    fn default() -> Self {
        Self {
            stages: Fact::Unavailable,
            names: Fact::Unavailable,
            machines: Fact::Unavailable,
            identity: Fact::Unavailable,
        }
    }
}

/// Retained cross-workspace status facts; presentation is supplied by the shell.
pub(crate) struct StatusBar {
    domains: Option<DomainServices>,
    bridge: DiscussBridge,
    facts: StatusFacts,
    reading: bool,
    dirty: bool,
    generation: u64,
    /// Last seen bridge activity digest; streamed content alone does not change it.
    activity: Option<u64>,
    /// Every session that needs the user, is working or has subagents working, in creation order.
    agents: Result<Vec<(DiscussSessionId, AgentActivity)>, ()>,
    open_session: Option<OpenSession>,
    /// The project the current page is about; its path and branch lead the right-hand groups.
    project: Option<String>,
    /// The open Chat page, whose shown session's harness and ID join the right-hand groups.
    chat: Option<Entity<ChatPage>>,
    /// What the bar last read of the Chat page's shown session.
    shown_session: Option<ShownSession>,
    _chat_watch: Option<Subscription>,
    _identity_watch: Option<Subscription>,
    _sessions_watch: Option<Subscription>,
    _builds_watch: Option<Subscription>,
    _project_watch: Option<Subscription>,
    _tickets_watch: Option<Subscription>,
    _machine_watches: [Option<Subscription>; 2],
    _bridge_watch: Task<()>,
}

impl StatusBar {
    pub(crate) fn new(domains: Option<DomainServices>, bridge: DiscussBridge, cx: &mut Context<Self>) -> Self {
        // The agents group's session names come from the store's chat sessions.
        let sessions_watch = ProjectStore::watch_sessions(cx, |view: &mut Self, cx| view.refresh(cx));
        let bridge_watch = watch_bridge_with(&bridge, cx, |view: &mut Self, cx| view.bridge_changed(cx));
        let project_watch =
            ProjectStore::global(cx).map(|store| cx.observe(&store, |view: &mut Self, _, cx| view.refresh(cx)));
        // The stage cells come from the store's tickets, so any ticket change is taken from it.
        let tickets_watch = ProjectStore::watch_tickets(cx, |view: &mut Self, cx| view.refresh(cx));
        let mut view = Self {
            domains,
            bridge,
            facts: StatusFacts::default(),
            reading: false,
            dirty: false,
            generation: 0,
            activity: None,
            agents: Ok(Vec::new()),
            open_session: None,
            project: None,
            chat: None,
            shown_session: None,
            _chat_watch: None,
            _identity_watch: None,
            _sessions_watch: sessions_watch,
            _builds_watch: ProjectStore::watch_global(GlobalUnit::RunningBuilds, cx, |_, cx| cx.notify()),
            _project_watch: project_watch,
            _tickets_watch: tickets_watch,
            // The machine and identity groups come from the store's machine and enclave units.
            _machine_watches: [
                ProjectStore::watch_global(GlobalUnit::Machine, cx, |view: &mut Self, cx| view.refresh(cx)),
                ProjectStore::watch_global(GlobalUnit::Enclave, cx, |view: &mut Self, cx| view.refresh(cx)),
            ],
            _bridge_watch: bridge_watch,
        };
        view.take_agents();
        view.refresh(cx);
        view
    }

    /// Lets a click on the agents group open a session in Chat.
    pub(crate) fn on_open_session(&mut self, open: impl Fn(DiscussSessionId, &mut Window, &mut App) + 'static) {
        self.open_session = Some(Rc::new(open));
    }

    /// Takes what each session is doing from the bridge.
    fn take_agents(&mut self) {
        self.agents = self
            .bridge
            .read_snapshot(|snapshot| agent_activity(&snapshot.sessions))
            .map_err(|_| ());
    }

    /// Shows the current page's project, or none; watches its identity so a branch change redraws.
    pub(crate) fn show_project(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        if self.project == project {
            return;
        }
        self._identity_watch = project
            .as_deref()
            .and_then(|id| ProjectStore::global(cx)?.read(cx).identity(id))
            .map(|identity| cx.observe(&identity, |_, _, cx| cx.notify()));
        self.project = project;
        cx.notify();
    }

    /// Shows the Chat page's open session while Chat is the current workspace, or none.
    pub(crate) fn show_chat(&mut self, chat: Option<Entity<ChatPage>>, cx: &mut Context<Self>) {
        if self.chat.as_ref().map(Entity::entity_id) == chat.as_ref().map(Entity::entity_id) {
            return;
        }
        // Chat changes on every streamed chunk; redraw only when what the bar shows of it changed.
        self.shown_session = chat.as_ref().and_then(|chat| chat.read(cx).shown_session());
        self._chat_watch = chat.as_ref().map(|chat| {
            cx.observe(chat, |bar, chat, cx| {
                let shown = chat.read(cx).shown_session();
                if bar.shown_session != shown {
                    bar.shown_session = shown;
                    cx.notify();
                }
            })
        });
        self.chat = chat;
        cx.notify();
    }

    fn project_location(&self, cx: &App) -> Option<(String, String)> {
        let id = self.project.as_deref()?;
        let identity: Entity<Masthead> = ProjectStore::global(cx)?.read(cx).identity(id)?;
        identity.read(cx).location()
    }

    fn visible_cells(cells: &[StageCell]) -> &[StageCell] {
        &cells[..cells.len().min(MAX_STAGE_CELLS)]
    }

    fn strip_summary(cells: &[StageCell]) -> String {
        labels::strip_summary(
            &cells
                .iter()
                .map(StageCell::accessible_name)
                .collect::<Vec<_>>(),
        )
    }

    /// Updates the agents group when a session starts, stops or changes activity, never per streamed chunk.
    fn bridge_changed(&mut self, cx: &mut Context<Self>) {
        let activity = self.bridge.activity().ok();
        if activity != self.activity {
            self.activity = activity;
            self.take_agents();
            cx.notify();
        }
    }

    /// The agents group: a count per activity, each opening the oldest such session; idle when none.
    fn agents_group(&self, cx: &App) -> Stateful<Div> {
        let entries = match &self.agents {
            Ok(entries) if !entries.is_empty() => entries,
            Ok(_) => return labelled_group("status-agents", labels::AGENTS_IDLE, idle_dot(cx), cx),
            Err(()) => {
                return labelled_group(
                    "status-agents",
                    labels::AGENTS_UNAVAILABLE,
                    dot(MarkState::Unavailable, cx),
                    cx,
                );
            }
        };
        let names = match &self.facts.names {
            Fact::Available(names) => Some(names),
            Fact::Unavailable => None,
        };
        let lines = entries
            .iter()
            .map(|(id, activity)| {
                let name = names
                    .and_then(|names| names.get(id))
                    .cloned()
                    .unwrap_or_else(|| labels::unnamed_session(&id.to_string()));
                labels::agent_line(&name, &activity_text(*activity))
            })
            .collect::<Vec<_>>();
        let theme = cx.theme();
        let kinds = [
            ("status-agents-needs-you", theme.yellow, AgentActivity::NeedsYou),
            ("status-agents-working", theme.cyan, AgentActivity::Working),
            ("status-agents-subagents", theme.magenta, AgentActivity::Subagents(0)),
        ];
        let mut group = group("status-agents", labels::agent_summary(&lines)).flex_shrink_1();
        for (id, color, kind) in kinds {
            let matching = entries
                .iter()
                .filter(|(_, activity)| same_kind(*activity, kind))
                .collect::<Vec<_>>();
            let Some((first, _)) = matching.first() else {
                continue;
            };
            let text = match kind {
                AgentActivity::NeedsYou => labels::needs_you(matching.len()),
                AgentActivity::Working => labels::working(matching.len()),
                AgentActivity::Subagents(_) => labels::subagents(
                    matching
                        .iter()
                        .map(|(_, activity)| match activity {
                            AgentActivity::Subagents(count) => *count,
                            _ => 0,
                        })
                        .sum(),
                ),
            };
            let open = self.open_session.clone();
            let session = *first;
            group = group.child(
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_none()
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        if let Some(open) = &open {
                            open(session, window, cx);
                        }
                    })
                    .child(div().size(px(8.0)).rounded_full().flex_none().bg(color))
                    .child(div().text_color(cx.theme().foreground).child(text)),
            );
        }
        group
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.reading {
            self.dirty = true;
            return;
        }
        let Some(domains) = self.domains.clone() else {
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        self.reading = true;
        let generation = self.generation;
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move { read_facts(&domains).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.reading = false;
                if view.generation == generation {
                    view.facts = result.unwrap_or_default();
                    cx.notify();
                }
                if std::mem::take(&mut view.dirty) {
                    view.refresh(cx);
                }
            });
        })
        .detach();
    }
}

fn dot(state: MarkState, cx: &App) -> Div {
    if state == MarkState::Unavailable {
        return div()
            .size(px(8.0))
            .border_1()
            .border_dashed()
            .border_color(state.color(cx))
            .flex_none();
    }
    state.mark(cx).size(px(8.0)).rounded_full().flex_none()
}

fn group(id: &'static str, summary: String) -> Stateful<Div> {
    let tip = summary.clone();
    div()
        .id(id)
        .focusable()
        .tab_stop(true)
        .aria_label(summary)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .flex()
        .items_center()
        .gap(px(12.0))
        .flex_none()
        .min_w_0()
        .overflow_hidden()
}

/// A hollow muted point: nothing is going on.
fn idle_dot(cx: &App) -> Div {
    div()
        .size(px(8.0))
        .rounded_full()
        .flex_none()
        .border_1()
        .border_color(cx.theme().muted_foreground)
}

fn labelled_group(id: &'static str, label: &'static str, mark: Div, cx: &App) -> Stateful<Div> {
    group(id, label.to_owned()).flex_none().child(
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(mark)
            .child(div().text_color(cx.theme().foreground).child(label)),
    )
}

fn same_kind(left: AgentActivity, right: AgentActivity) -> bool {
    std::mem::discriminant(&left) == std::mem::discriminant(&right)
}

fn activity_text(activity: AgentActivity) -> String {
    match activity {
        AgentActivity::NeedsYou => labels::NEEDS_YOU.to_owned(),
        AgentActivity::Working => labels::WORKING.to_owned(),
        AgentActivity::Subagents(count) => labels::subagents(count),
    }
}

/// What each live session is doing; sessions that are idle, failed or inspectors are left out.
fn agent_activity(sessions: &[&SessionSnapshot]) -> Vec<(DiscussSessionId, AgentActivity)> {
    sessions
        .iter()
        .filter(|session| !session.is_inspector && !session.connection_failed())
        .filter_map(|session| {
            let activity = if !session.pending.is_empty() {
                AgentActivity::NeedsYou
            } else if session.turn_active {
                AgentActivity::Working
            } else {
                match session.live_subagents() {
                    0 => return None,
                    count => AgentActivity::Subagents(count),
                }
            };
            Some((session.id, activity))
        })
        .collect()
}

fn divider(cx: &App) -> Div {
    div()
        .w(px(1.0))
        .h(px(12.0))
        .flex_none()
        .bg(cx.theme().border)
}

impl Render for StatusBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (cells, summary) = match &self.facts.stages {
            Fact::Available(cells) => (Self::visible_cells(cells), Self::strip_summary(cells)),
            Fact::Unavailable => (&[][..], labels::STAGES_UNAVAILABLE.to_owned()),
        };
        let tip = summary.clone();
        let mut strip = div()
            .id("status-stages")
            .focusable()
            .tab_stop(true)
            .aria_label(summary)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .flex()
            .items_center()
            .gap(px(2.0))
            .flex_shrink_1()
            .min_w_0()
            .overflow_hidden();
        if matches!(&self.facts.stages, Fact::Unavailable) {
            strip = strip.child(labels::STAGES_UNAVAILABLE);
        }
        for (index, cell) in cells.iter().enumerate() {
            let name = cell.accessible_name();
            let tip = name.clone();
            strip = strip.child(
                cell.state
                    .mark(cx)
                    .id(("status-stage", index))
                    .focusable()
                    .tab_stop(true)
                    .aria_label(name)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .w(px(12.0))
                    .h(px(8.0))
                    .flex_none(),
            );
        }

        let mut bar = div()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .px(px(PAGE_PADDING))
            .gap(px(12.0))
            .text_size(px(12.0))
            .line_height(relative(1.0))
            .text_color(cx.theme().muted_foreground)
            .overflow_hidden()
            .child(strip);
        if let Fact::Available(stages) = &self.facts.stages {
            for state in MARK_LEGEND_ORDER {
                let count = stages.iter().filter(|cell| cell.state == state).count();
                if count == 0 {
                    continue;
                }
                let status = match state {
                    MarkState::Upcoming => labels::UPCOMING,
                    MarkState::Running => labels::CURRENT,
                    MarkState::DecisionDue => labels::DECISION,
                    MarkState::ApprovalDue => labels::APPROVAL,
                    MarkState::Landed => labels::COMPLETED,
                    MarkState::Waiting => labels::WAITING,
                    MarkState::Failed => labels::FAILED,
                    MarkState::CancelledNeverStarted => labels::NEVER_STARTED,
                    MarkState::Warning => labels::WARNING,
                    MarkState::Unavailable => labels::UNAVAILABLE,
                };
                let cell = state.mark(cx).w(px(12.0)).h(px(8.0)).flex_none();
                bar = bar.child(legend_entry(cell, labels::stage_count(count, status)));
            }
        }

        let agents = self.agents_group(cx);
        let build_count = self
            .domains
            .as_ref()
            .and_then(|domains| domains.store.running_builds())
            .and_then(Result::ok)
            .map(|builds| builds.count);
        let builds_label = build_count.map_or_else(|| labels::BUILDS_UNAVAILABLE.to_owned(), labels::builds_running);
        let builds = group("status-builds", builds_label.clone())
            .flex_none()
            .child(
                div()
                    .size(px(8.0))
                    .rounded_full()
                    .bg(if build_count.is_some_and(|count| count > 0) {
                        cx.theme().blue
                    } else {
                        cx.theme().muted_foreground
                    }),
            )
            .child(div().text_color(cx.theme().foreground).child(builds_label));

        let (machine_name, machine_state, peer_text) = match &self.facts.machines {
            Fact::Available(facts) => (
                labels::machine_running(&facts.name, facts.running),
                if facts.running > 0 {
                    MarkState::Running
                } else {
                    MarkState::Waiting
                },
                Some(labels::peers(facts.peers)),
            ),
            Fact::Unavailable => (labels::MACHINES_UNAVAILABLE.to_owned(), MarkState::Unavailable, None),
        };
        let summary = match &peer_text {
            Some(peers) => labels::harnesses(&[machine_name.as_str(), peers.as_str()]),
            None => machine_name.clone(),
        };
        let mut machines = group("status-machines", summary).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .flex_none()
                .child(dot(machine_state, cx))
                .child(div().text_color(cx.theme().foreground).child(machine_name)),
        );
        if let Some(peers) = peer_text {
            machines = machines.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_none()
                    .child(dot(MarkState::Waiting, cx))
                    .child(div().min_w_0().max_w(px(100.0)).truncate().child(peers)),
            );
        }

        let (identity, state) = match &self.facts.identity {
            Fact::Available(IdentityFact::Unlocked) => (labels::IDENTITY_UNLOCKED, MarkState::Landed),
            Fact::Available(IdentityFact::Locked) => (labels::IDENTITY_LOCKED, MarkState::Waiting),
            Fact::Available(IdentityFact::Plaintext) => (labels::IDENTITY_PLAINTEXT, MarkState::Waiting),
            Fact::Available(IdentityFact::Rootless) => (labels::IDENTITY_ROOTLESS, MarkState::Waiting),
            Fact::Unavailable => (labels::IDENTITY_UNAVAILABLE, MarkState::Unavailable),
        };
        let identity = group("status-identity", identity.to_owned())
            .flex_none()
            .child(dot(state, cx))
            .child(div().text_color(cx.theme().foreground).child(identity));
        let location = self.project_location(cx).map(|(path, branch)| {
            group("status-project", labels::project_location(&path, &branch))
                .flex_shrink_1()
                .child(div().min_w_0().truncate().child(mono_text(path)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .flex_none()
                        .child(
                            Icon::default()
                                .data(GIT_BRANCH)
                                .with_size(px(12.0))
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(mono_text(branch)),
                )
        });
        let has_location = location.is_some();
        let session = self.shown_session.clone().map(|session| {
            let id = session.id.to_string();
            // The dot says whether the session's connection to its provider is up.
            let state = match session.connection {
                SessionConnection::Ready => MarkState::Landed,
                SessionConnection::Starting => MarkState::Running,
                SessionConnection::Lost => MarkState::Failed,
            };
            group(
                "status-chat-session",
                labels::chat_session(&session.harness, &id, session.phase),
            )
            .flex_shrink_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_none()
                    .child(dot(state, cx))
                    .child(
                        div()
                            .text_color(cx.theme().foreground)
                            .child(session.harness),
                    ),
            )
            .child(
                div()
                    .min_w_0()
                    .max_w(px(160.0))
                    .truncate()
                    .child(mono_text(id)),
            )
        });
        let has_session = session.is_some();
        bar.child(div().flex_1().min_w_0())
            .children(location)
            .when(has_location, |bar| bar.child(divider(cx)))
            .children(session)
            .when(has_session, |bar| bar.child(divider(cx)))
            .child(agents)
            .child(divider(cx))
            .child(builds)
            .child(divider(cx))
            .child(machines)
            .child(divider(cx))
            .child(identity)
    }
}

/// Projects, tickets, session names, the machine and the identity all come from the store.
async fn read_facts(domains: &DomainServices) -> StatusFacts {
    let tickets = domains
        .store
        .tickets()
        .and_then(Result::ok)
        .zip(domains.store.projects().and_then(Result::ok))
        .map(|(tickets, projects)| {
            tickets
                .into_iter()
                .filter(|ticket| {
                    let view = &ticket.view;
                    matches!(view.ticket.state, TicketState::Active | TicketState::Cancelling { .. })
                        && projects.iter().any(|project| {
                            project.machine_kind == ProjectMachineKind::UserRepository
                                && project.id == view.ticket.project_id.0
                        })
                })
                .collect::<Vec<_>>()
        });
    let stages = tickets
        .as_ref()
        .map_or(Fact::Unavailable, |tickets| Fact::Available(stage_cells(tickets)));
    let machines = read_machines(domains, tickets.as_deref()).await;
    let names = read_session_names(domains).await;
    let identity = match stored_root_state(domains).await {
        Ok((status, _)) => Fact::Available(match status {
            RootStatus::Unlocked { .. } => IdentityFact::Unlocked,
            RootStatus::Locked { .. } => IdentityFact::Locked,
            RootStatus::Plaintext { .. } => IdentityFact::Plaintext,
            RootStatus::Rootless => IdentityFact::Rootless,
        }),
        Err(()) => Fact::Unavailable,
    };
    StatusFacts {
        stages,
        names,
        machines,
        identity,
    }
}

fn stage_cells(tickets: &[StoredTicket]) -> Vec<StageCell> {
    let mut cells = Vec::new();
    for view in tickets.iter().map(|ticket| &ticket.view) {
        for (index, entry) in view.ticket.entries.iter().enumerate() {
            if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
                cells.push(StageCell {
                    project: view.project_name.clone(),
                    ticket: view.ticket.title.clone(),
                    stage: entry.definition.step_name(entry.stage_number),
                    state: entry_mark_state(&entry.status, view.gates.get(index).and_then(Option::as_ref)),
                });
            }
        }
    }
    cells.sort_by(|left, right| {
        left.state
            .order_key()
            .cmp(&right.state.order_key())
            .then_with(|| left.project.cmp(&right.project))
            .then_with(|| left.ticket.cmp(&right.ticket))
            .then_with(|| left.stage.cmp(&right.stage))
    });
    cells
}

/// Each session's shown name: its title, else its session name.
async fn read_session_names(domains: &DomainServices) -> Fact<HashMap<DiscussSessionId, String>> {
    let Ok(sessions) = domains
        .store
        .query(Scope::Sessions, "", "", |requests| async move {
            dispatch_list_sessions(&requests, ListSessionsInput {}).await
        })
        .await
    else {
        return Fact::Unavailable;
    };
    Fact::Available(
        sessions
            .sessions
            .iter()
            .map(|session| {
                let name = session
                    .display_title
                    .clone()
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| session.session_name.clone());
                (session.discuss_session_id, name)
            })
            .collect(),
    )
}

async fn read_machines(domains: &DomainServices, tickets: Option<&[StoredTicket]>) -> Fact<MachineFacts> {
    let Ok(status) = stored_machine_status(domains).await else {
        return Fact::Unavailable;
    };
    let Some(tickets) = tickets else {
        return Fact::Unavailable;
    };
    let Some(running) = local_running(domains, &status, tickets).await else {
        return Fact::Unavailable;
    };
    Fact::Available(MachineFacts {
        name: status.inventory.local.name,
        running,
        peers: status.peers.admitted_remote_machines.len(),
    })
}

/// Counts the phases running on this machine, from each ticket's stored detail.
async fn local_running(domains: &DomainServices, machine: &MachineStatus, tickets: &[StoredTicket]) -> Option<usize> {
    let mut count = 0;
    for ticket in tickets {
        let view = &ticket.view;
        let running: Vec<_> = view
            .ticket
            .entries
            .iter()
            .filter(|entry| {
                matches!(entry.definition, SequenceDefinition::Stage { .. })
                    && matches!(entry.status, EntryStatus::Running)
            })
            .collect();
        if running.is_empty() {
            continue;
        }
        let detail = domains.store.ticket_detail(&view.ticket.id).await.ok()?;
        let stages = detail.stages.as_ref()?;
        for entry in running {
            let stage = stages
                .iter()
                .find(|stage| stage.stage_number == entry.stage_number)?;
            if stage
                .placement_machine
                .as_ref()
                .is_none_or(|target| *target == machine.transport_identity)
            {
                count += 1;
            }
        }
    }
    Some(count)
}
