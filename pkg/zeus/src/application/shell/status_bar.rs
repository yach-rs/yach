use aves::machine::MachineStatus;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use corv::{ListSessionsInput, dispatch_list_sessions};
use gpui::{
    App, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, tooltip::Tooltip};

use crate::application::theme::mono_text;
use crate::chat::{ChatPage, SessionConnection, ShownSession};
use crate::components::layout::PAGE_PADDING;
use crate::labels::{status_bar as labels, tickets_ui as ticket_labels};
use crate::utils::bus_watch::watch_bridge_with;
use hades::enclave::{ReadRootStateInput, RootStatus};
use hades::project::{ListSonyaScopeSessionsInput, ProjectMachineKind, dispatch_list_sonya_scope_sessions};
use hades::ticket::{EntryStatus, SequenceDefinition, TicketState};
use hermes::DiscussBridge;
use {
    crate::components::marks::MARK_LEGEND_ORDER, crate::components::marks::MarkState,
    crate::components::marks::entry_mark_state, crate::components::marks::legend_entry,
    crate::components::masthead::Masthead,
};

use super::services::DomainServices;
use crate::components::project_store::ProjectStore;
use hermes::{Scope, StoredTicket};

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

struct AgentFacts {
    sonya_working: bool,
    sessions: usize,
}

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
    agents: Fact<AgentFacts>,
    harness: Fact<Vec<String>>,
    machines: Fact<MachineFacts>,
    identity: Fact<IdentityFact>,
}

impl Default for StatusFacts {
    fn default() -> Self {
        Self {
            stages: Fact::Unavailable,
            agents: Fact::Unavailable,
            harness: Fact::Unavailable,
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
    /// The project the current page is about; its path and branch lead the right-hand groups.
    project: Option<String>,
    /// The open Chat page, whose shown session's harness and ID join the right-hand groups.
    chat: Option<Entity<ChatPage>>,
    /// What the bar last read of the Chat page's shown session.
    shown_session: Option<ShownSession>,
    _chat_watch: Option<Subscription>,
    _identity_watch: Option<Subscription>,
    _sessions_watch: Option<Subscription>,
    _project_watch: Option<Subscription>,
    _tickets_watch: Option<Subscription>,
    _bridge_watch: Task<()>,
}

impl StatusBar {
    pub(crate) fn new(domains: Option<DomainServices>, bridge: DiscussBridge, cx: &mut Context<Self>) -> Self {
        // The working-agents count comes from the store's chat sessions.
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
            project: None,
            chat: None,
            shown_session: None,
            _chat_watch: None,
            _identity_watch: None,
            _sessions_watch: sessions_watch,
            _project_watch: project_watch,
            _tickets_watch: tickets_watch,
            _bridge_watch: bridge_watch,
        };
        view.refresh(cx);
        view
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

    /// Re-reads only when a session starts, stops or changes activity, never per streamed chunk.
    fn bridge_changed(&mut self, cx: &mut Context<Self>) {
        let activity = self.bridge.activity().ok();
        if activity != self.activity {
            self.activity = activity;
            self.refresh(cx);
        }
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
        let bridge = self.bridge.clone();
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move { read_facts(&domains, &bridge).await });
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
        for state in MARK_LEGEND_ORDER {
            let label = match state {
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
            bar = bar.child(legend_entry(dot(state, cx), label));
        }

        let (sonya, agent_state, sessions) = match &self.facts.agents {
            Fact::Available(facts) => (
                if facts.sonya_working {
                    labels::SONYA_WORKING
                } else {
                    labels::SONYA_IDLE
                },
                if facts.sonya_working {
                    MarkState::Running
                } else {
                    MarkState::Waiting
                },
                Some(labels::sessions(facts.sessions)),
            ),
            Fact::Unavailable => (labels::AGENTS_UNAVAILABLE, MarkState::Unavailable, None),
        };
        let harness = match &self.facts.harness {
            Fact::Available(names) => labels::harnesses(&names.iter().map(String::as_str).collect::<Vec<_>>()),
            Fact::Unavailable => labels::HARNESS_UNAVAILABLE.to_owned(),
        };
        let mut agent_parts = vec![sonya];
        if let Some(value) = sessions.as_deref() {
            agent_parts.push(value);
        }
        if !harness.is_empty() {
            agent_parts.push(harness.as_str());
        }
        let mut agents = group("status-agents", labels::harnesses(&agent_parts))
            .flex_shrink_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_none()
                    .child(dot(agent_state, cx))
                    .child(div().text_color(cx.theme().foreground).child(sonya)),
            );
        if let Some(count) = sessions {
            agents = agents.child(div().min_w_0().truncate().child(count));
        }
        if !harness.is_empty() {
            agents = agents.child(div().min_w_0().truncate().child(mono_text(harness)));
        }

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
            .child(machines)
            .child(divider(cx))
            .child(identity)
    }
}

/// Projects, tickets and chat sessions come from the store; machine and identity facts are read here.
async fn read_facts(domains: &DomainServices, bridge: &DiscussBridge) -> StatusFacts {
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
    let agents = read_agents(domains).await;
    let identity = match &domains.enclave {
        Some(enclave) => match enclave.read_root_state(ReadRootStateInput {}).await {
            Ok(output) => Fact::Available(match output.status {
                RootStatus::Unlocked { .. } => IdentityFact::Unlocked,
                RootStatus::Locked { .. } => IdentityFact::Locked,
                RootStatus::Plaintext { .. } => IdentityFact::Plaintext,
                RootStatus::Rootless => IdentityFact::Rootless,
            }),
            Err(_) => Fact::Unavailable,
        },
        None => Fact::Unavailable,
    };
    let harness = match bridge.snapshot() {
        Ok(snapshot) => {
            let mut names: Vec<_> = snapshot
                .providers
                .into_iter()
                .map(|provider| provider.provider_name)
                .collect();
            names.sort();
            names.dedup();
            Fact::Available(names)
        }
        Err(_) => Fact::Unavailable,
    };
    StatusFacts {
        stages,
        agents,
        harness,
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

async fn read_agents(domains: &DomainServices) -> Fact<AgentFacts> {
    let Ok(sessions) = domains
        .store
        .query(Scope::Sessions, "", "", |requests| async move {
            dispatch_list_sessions(&requests, ListSessionsInput {}).await
        })
        .await
    else {
        return Fact::Unavailable;
    };
    let Ok(linked) = domains
        .store
        .query(Scope::Sessions, "", "", |requests| async move {
            dispatch_list_sonya_scope_sessions(&requests, ListSonyaScopeSessionsInput {}).await
        })
        .await
    else {
        return Fact::Unavailable;
    };
    let active: Vec<_> = sessions
        .sessions
        .iter()
        .filter(|session| session.active_turn)
        .collect();
    let sonya_working = active.iter().any(|session| {
        linked
            .sessions
            .iter()
            .any(|association| association.session_id == session.discuss_session_id)
    });
    Fact::Available(AgentFacts {
        sonya_working,
        sessions: active.len(),
    })
}

async fn read_machines(domains: &DomainServices, tickets: Option<&[StoredTicket]>) -> Fact<MachineFacts> {
    let Ok(output) = dispatch_read_machine_status(&domains.requests, ReadMachineStatusInput {}).await else {
        return Fact::Unavailable;
    };
    let Some(tickets) = tickets else {
        return Fact::Unavailable;
    };
    let Some(running) = local_running(domains, &output.status, tickets).await else {
        return Fact::Unavailable;
    };
    Fact::Available(MachineFacts {
        name: output.status.inventory.local.name,
        running,
        peers: output.status.peers.admitted_remote_machines.len(),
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
