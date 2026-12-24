//! State shared by the phone's terminal pane and its host binding.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hermes::{
    CallError, MAX_TERMINAL_COLUMNS, MAX_TERMINAL_INPUT_BYTES, MAX_TERMINAL_INPUT_ITEMS, MAX_TERMINAL_ROWS, PipeClient,
    TerminalCursorShape, TerminalInputItem, TerminalNamedKey, TerminalRefusal, TerminalRun, TerminalSessionId,
    TerminalSize, TerminalSnapshot,
};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::common::{HostReason, HostStatus};
use crate::project_terminal::ProjectTerminal;
use crate::shell::{Interaction, call_status};
use crate::{MobileApp, TerminalBridge, TerminalKey, TerminalPaneModel, TerminalRowView, TerminalRunView};

thread_local! {
    static ROWS: Rc<VecModel<TerminalRowView>> = Rc::default();
    static RUNS: RefCell<Vec<Rc<VecModel<TerminalRunView>>>> = const { RefCell::new(Vec::new()) };
    static ACTIONS: RefCell<Option<tokio::sync::mpsc::Sender<Action>>> = const { RefCell::new(None) };
}

/// The retained screen and the ordered input awaiting transmission.
#[derive(Clone, Default)]
pub(crate) struct TerminalState {
    pub(crate) snapshot: Option<TerminalSnapshot>,
    pub(crate) status: HostStatus,
    pub(crate) oversize: bool,
    pub(crate) ended: bool,
    pub(crate) congested: bool,
    pub(crate) session: Option<TerminalSessionId>,
    action_unknown: bool,
    input: VecDeque<TerminalInputItem>,
    input_bytes: usize,
}

enum Action {
    Grid(String, i32, i32),
    Input(TerminalInputItem),
    Retry(String, i32, i32, bool),
    Close,
}

/// Discard the pane's project state when its page leaves the stack.
pub(crate) fn release(interaction: &Interaction) {
    ACTIONS.with(|sender| {
        if let Some(sender) = sender.borrow().as_ref()
            && let Err(tokio::sync::mpsc::error::TrySendError::Full(action)) = sender.try_send(Action::Close)
        {
            let sender = sender.clone();
            interaction.runtime.spawn(async move {
                let _ = sender.send(action).await;
            });
        }
    });
}

/// Install the terminal bridge once; the project view supplies its placement.
pub(crate) fn bind(app: &MobileApp, interaction: Interaction) {
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<Action>(MAX_TERMINAL_INPUT_ITEMS);
    ACTIONS.with(|actions| *actions.borrow_mut() = Some(sender.clone()));
    let input_ready = Arc::new(AtomicBool::new(true));
    let size = Rc::new(Cell::new((0, 0)));
    let blocked = Arc::new(AtomicBool::new(false));
    let bridge = app.global::<TerminalBridge>();
    let weak = app.as_weak();
    let ui_sender = sender.clone();
    let ui_blocked = blocked.clone();
    let ui_ready = Arc::clone(&input_ready);
    let enqueue = Rc::new(move |action| {
        if ui_blocked.load(Ordering::Acquire) || !ui_ready.load(Ordering::Acquire) {
            return;
        }
        if ui_sender.try_send(action).is_err() {
            ui_blocked.store(true, Ordering::Release);
            if let Some(app) = weak.upgrade() {
                let bridge = app.global::<TerminalBridge>();
                let mut model = bridge.get_model();
                model.congested = true;
                bridge.set_model(model);
            }
        }
    });
    let send_text = enqueue.clone();
    bridge.on_text_committed(move |text| send_text(Action::Input(TerminalInputItem::Text(text.to_string()))));
    let send_key = enqueue.clone();
    bridge.on_key_pressed(move |key| {
        let key = match key {
            TerminalKey::ReturnKey => TerminalNamedKey::Return,
            TerminalKey::Escape => TerminalNamedKey::Escape,
            TerminalKey::Backspace => TerminalNamedKey::Backspace,
            TerminalKey::Up => TerminalNamedKey::Up,
            TerminalKey::Down => TerminalNamedKey::Down,
            TerminalKey::Left => TerminalNamedKey::Left,
            TerminalKey::Right => TerminalNamedKey::Right,
        };
        send_key(Action::Input(TerminalInputItem::Key(key)));
    });
    let weak = app.as_weak();
    let grid_sender = sender.clone();
    let grid_size = size.clone();
    bridge.on_grid_changed(move |columns, rows| {
        let columns = columns.min(i32::from(MAX_TERMINAL_COLUMNS));
        let rows = rows.min(i32::from(MAX_TERMINAL_ROWS));
        if grid_size.replace((columns, rows)) == (columns, rows) || columns <= 0 || rows <= 0 {
            return;
        }
        if let Some(app) = weak.upgrade()
            && (app.get_current_chat_tab() == 3
                || app.global::<TerminalBridge>().get_model().status != crate::LoadStatus::Idle)
        {
            let _ = grid_sender.try_send(Action::Grid(app.get_current_project_id().to_string(), columns, rows));
        }
    });
    let retry = {
        let sender = sender.clone();
        let weak = app.as_weak();
        let size = size.clone();
        let blocked = blocked.clone();
        move |fresh| {
            if let Some(app) = weak.upgrade() {
                let (columns, rows) = size.get();
                if sender
                    .try_send(Action::Retry(
                        app.get_current_project_id().to_string(),
                        columns,
                        rows,
                        fresh,
                    ))
                    .is_ok()
                {
                    blocked.store(false, Ordering::Release);
                }
            }
        }
    };
    let retry_action = retry.clone();
    bridge.on_retry(move || retry_action(false));
    let fresh = retry.clone();
    bridge.on_fresh_session(move || fresh(true));
    let focused_sender = sender.clone();
    let focused_size = size.clone();
    let focused_app = app.as_weak();
    bridge.on_focused(move || {
        let (columns, rows) = focused_size.get();
        if columns > 0
            && rows > 0
            && let Some(app) = focused_app.upgrade()
            && app.global::<TerminalBridge>().get_model().status == crate::LoadStatus::Idle
        {
            let _ = focused_sender.try_send(Action::Grid(app.get_current_project_id().to_string(), columns, rows));
        }
    });

    let weak = app.as_weak();
    let mut updates = interaction.state.subscribe();
    let runtime = interaction.runtime.clone();
    runtime.spawn(async move {
        let mut project_terminal = ProjectTerminal::default();
        let ProjectTerminal { state, project: current_project } = &mut project_terminal;
        let mut pending = VecDeque::new();
        loop {
            let mut input_failed = false;
            if let Some(session) = &state.session
                && !interaction.followed_terminal().is_some_and(|held| held.session == *session)
            {
                *state = TerminalState::default();
                current_project.clear();
            }
            tokio::select! {
                action = async {
                    if let Some(action) = pending.pop_front() { Some(action) } else { receiver.recv().await }
                } => {
                    let Some(action) = action else { break };
                    if receiver.is_empty() && blocked.swap(false, Ordering::AcqRel) {
                        let blocked = Arc::clone(&blocked);
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            let bridge = app.global::<TerminalBridge>();
                            let mut model = bridge.get_model();
                            model.congested = blocked.load(Ordering::Acquire);
                            bridge.set_model(model);
                        });
                    }
                    if matches!(action, Action::Close) {
                        interaction.release_terminal();
                        *state = TerminalState::default();
                        current_project.clear();
                        blocked.store(false, Ordering::Release);
                        input_ready.store(true, Ordering::Release);
                        let shown = state.clone();
                        let _ = weak.upgrade_in_event_loop(move |app| app.global::<TerminalBridge>().set_model(shown.model()));
                        continue;
                    }
                    let Some(client) = interaction.client() else {
                        state.status = HostStatus::ErrorWithRetry(HostReason::TransportUnavailable);
                        let shown = state.clone();
                        let _ = weak.upgrade_in_event_loop(move |app| app.global::<TerminalBridge>().set_model(shown.model()));
                        continue;
                    };
                    match action {
                        Action::Grid(project, columns, rows) => {
                             if project.is_empty() { continue; }
                             if *current_project != project { *state = TerminalState::default(); *current_project = project.clone(); }
                             if let Some(size) = TerminalState::valid_size(columns, rows) {
                                 if state.session.is_none() && state.status == HostStatus::Unavailable(HostReason::TooLarge) {
                                     state.status = HostStatus::Idle;
                                 }
                                 if state.session.is_none() && matches!(state.status, HostStatus::Idle) {
                                     state.status = HostStatus::Loading;
                                     let shown = state.clone();
                                     let _ = weak.upgrade_in_event_loop(move |app| app.global::<TerminalBridge>().set_model(shown.model()));
                                     state.open(&interaction, &client, project, size).await;
                                   } else if state.should_resize() {
                                     state.resize(&client, columns, rows).await;
                                 }
                             } else if state.status != HostStatus::OutcomeUnknown && !state.ended {
                                 state.status = HostStatus::Unavailable(HostReason::TooLarge);
                             }
                         }
                        Action::Retry(project, columns, rows, false) => {
                            if project.is_empty() || state.ended || !matches!(state.status, HostStatus::ErrorWithRetry(_)) { continue; }
                            if let Some(size) = TerminalState::valid_size(columns, rows) {
                                if state.session.is_none() { state.open(&interaction, &client, project, size).await; }
                                else { state.resize(&client, columns, rows).await; }
                            } else { state.status = HostStatus::Unavailable(HostReason::TooLarge); }
                        }
                        Action::Retry(project, columns, rows, true) => {
                            if project.is_empty() || !state.ended { continue; }
                            interaction.release_terminal();
                            *state = TerminalState::default();
                            *current_project = project.clone();
                            if let Some(size) = TerminalState::valid_size(columns, rows) {
                                state.open(&interaction, &client, project, size).await;
                            } else { state.status = HostStatus::Unavailable(HostReason::TooLarge); }
                        }
                        Action::Input(item) => {
                            if state.enqueue(item) && !state.send(&client).await {
                                input_ready.store(false, Ordering::Release);
                                input_failed = true;
                                pending.retain(|action| !matches!(action, Action::Input(_)));
                                while let Ok(action) = receiver.try_recv() {
                                    if !matches!(action, Action::Input(_)) { pending.push_back(action); }
                                }
                            }
                        }
                        Action::Close => unreachable!(),
                    }
                }
                changed = updates.changed() => {
                    if changed.is_err() { break; }
                    if interaction.followed_terminal().is_some_and(|held| held.ended) {
                        state.ended = true;
                        state.status = HostStatus::Unavailable(HostReason::HostError);
                    } else if let Some(client) = interaction.client() { state.refresh(&client); }
                }
            }
            let shown = state.clone();
            let ready = Arc::clone(&input_ready);
            let blocked = Arc::clone(&blocked);
            let sender = sender.clone();
            if weak.upgrade_in_event_loop(move |app| {
                if sender.capacity() == MAX_TERMINAL_INPUT_ITEMS {
                    blocked.store(false, Ordering::Release);
                }
                let mut model = shown.model();
                model.congested |= blocked.load(Ordering::Acquire);
                app.global::<TerminalBridge>().set_model(model);
                if input_failed { ready.store(true, Ordering::Release); }
            }).is_err() { break; }
        }
    });
}

impl TerminalState {
    /// A new grid change is independent of any earlier uncertain action.
    fn should_resize(&self) -> bool {
        self.session.is_some() && !self.ended
    }

    /// Project the last whole screen and outcome into retained Slint row models.
    pub(crate) fn model(&self) -> TerminalPaneModel {
        let status = if self.action_unknown {
            HostStatus::OutcomeUnknown
        } else {
            self.status
        };
        let (status, reason) = crate::common::status_reason(&status);
        let rows = RUNS.with(|models| {
            let mut models = models.borrow_mut();
            let count = self
                .snapshot
                .as_ref()
                .map_or(0, |snapshot| snapshot.rows.len());
            models.resize_with(count, Rc::default);
            let rows = self
                .snapshot
                .as_ref()
                .map(|snapshot| {
                    snapshot
                        .rows
                        .iter()
                        .enumerate()
                        .map(|(index, row)| {
                            let runs: Vec<_> = row
                                .runs
                                .iter()
                                .map(|run| TerminalRunView {
                                    text: run.text.clone().into(),
                                    foreground: run.style.foreground.map(i32::from).unwrap_or(-1),
                                    background: run.style.background.map(i32::from).unwrap_or(-1),
                                    bold: run.style.bold,
                                    dim: run.style.dim,
                                    inverse: run.style.inverse,
                                })
                                .collect();
                            models[index].set_vec(runs);
                            TerminalRowView {
                                runs: ModelRc::from(models[index].clone()),
                            }
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            ROWS.with(|model| {
                model.set_vec(rows);
                ModelRc::from(model.clone())
            })
        });
        let cursor = self.snapshot.as_ref().map(|snapshot| snapshot.cursor);
        TerminalPaneModel {
            rows,
            status,
            reason,
            ended: self.ended,
            oversize: self.oversize,
            congested: self.congested,
            cursor_row: cursor.map_or(0, |cursor| i32::from(cursor.row)),
            cursor_column: cursor.map_or(0, |cursor| i32::from(cursor.column)),
            cursor_shape: cursor.map_or(0, |cursor| match cursor.shape {
                TerminalCursorShape::Block => 0,
                TerminalCursorShape::Bar => 1,
                TerminalCursorShape::Underline => 2,
            }),
            cursor_shown: cursor.is_some_and(|cursor| cursor.shown),
        }
    }
    /// Merge neighboring runs without changing their order or attributes.
    pub(crate) fn screen(&mut self, mut snapshot: TerminalSnapshot) {
        for row in &mut snapshot.rows {
            let mut merged: Vec<TerminalRun> = Vec::new();
            for run in row.runs.drain(..) {
                if let Some(previous) = merged
                    .last_mut()
                    .filter(|previous| previous.style == run.style)
                {
                    previous.text.push_str(&run.text);
                } else {
                    merged.push(run);
                }
            }
            row.runs = merged;
        }
        self.snapshot = Some(snapshot);
        self.oversize = false;
        self.ended = false;
        self.status = HostStatus::Populated;
    }

    /// Refuse an invalid grid before it can reach the host.
    pub(crate) fn valid_size(columns: i32, rows: i32) -> Option<TerminalSize> {
        let columns = u16::try_from(columns).ok()?;
        let rows = u16::try_from(rows).ok()?;
        (columns > 0 && rows > 0 && columns <= MAX_TERMINAL_COLUMNS && rows <= MAX_TERMINAL_ROWS)
            .then_some(TerminalSize { columns, rows })
    }

    /// Queue text and keys together, preserving their arrival order.
    pub(crate) fn enqueue(&mut self, item: TerminalInputItem) -> bool {
        if self.congested || self.session.is_none() || self.ended {
            return false;
        }
        let bytes = match &item {
            TerminalInputItem::Text(text) => text.len(),
            TerminalInputItem::Key(_) => 0,
        };
        if bytes > MAX_TERMINAL_INPUT_BYTES {
            self.status = HostStatus::Unavailable(HostReason::Capacity);
            return false;
        }
        if self.input.len() >= MAX_TERMINAL_INPUT_ITEMS
            || self.input_bytes.saturating_add(bytes) > MAX_TERMINAL_INPUT_BYTES
        {
            self.congested = true;
            self.status = HostStatus::Unavailable(HostReason::Capacity);
            return false;
        }
        self.input_bytes += bytes;
        self.input.push_back(item);
        true
    }

    /// Take a batch once: a failed call must never replay it.
    pub(crate) fn take_input(&mut self) -> Vec<TerminalInputItem> {
        self.input_bytes = 0;
        self.congested = false;
        self.input.drain(..).collect()
    }

    /// A later screen or action cannot resolve an uncertain action outcome.
    fn action_status(&mut self, status: HostStatus) {
        self.action_unknown |= status == HostStatus::OutcomeUnknown;
        self.status = status;
    }

    /// Discover the current host before opening a project terminal.
    pub(crate) async fn open(
        &mut self,
        interaction: &Interaction,
        client: &PipeClient,
        project: String,
        size: TerminalSize,
    ) {
        let Some(app_run) = interaction.app_run() else {
            self.status = HostStatus::Unavailable(HostReason::TransportUnavailable);
            return;
        };
        if let Some(held) = interaction.followed_terminal()
            && held.project_id == project
            && held.app_run == app_run
        {
            self.session = Some(held.session);
            self.ended = held.ended;
            self.status = if held.ended {
                HostStatus::Unavailable(HostReason::HostError)
            } else {
                HostStatus::Loading
            };
            return;
        }
        let origin = interaction.state.snapshot();
        self.status = HostStatus::Loading;
        match client.discover_features().await {
            Ok(features) if !features.project => {
                self.status = HostStatus::Unavailable(HostReason::Unsupported);
                return;
            }
            Err(error) => {
                self.status = match error {
                    CallError::Unsupported => HostStatus::Unavailable(HostReason::Unsupported),
                    other => call_status(Err(other)),
                };
                return;
            }
            _ => {}
        }
        match client.open_terminal(project.clone(), size).await {
            Ok(Ok((session, _))) => {
                if interaction.state.snapshot().generation != origin.generation {
                    self.status = HostStatus::Unavailable(HostReason::StaleGeneration);
                    return;
                }
                self.ended = false;
                self.oversize = false;
                self.congested = false;
                self.session = Some(session.clone());
                interaction.follow_terminal(project, session, app_run);
                self.status = HostStatus::Loading;
            }
            Ok(Err(refusal)) => {
                self.status = match refusal {
                    TerminalRefusal::Capacity => HostStatus::Unavailable(HostReason::Capacity),
                    TerminalRefusal::NotSupported => HostStatus::Unavailable(HostReason::Unsupported),
                    TerminalRefusal::GridOutOfBounds { .. } => HostStatus::Unavailable(HostReason::TooLarge),
                    TerminalRefusal::SnapshotTooLarge => {
                        self.oversize = true;
                        HostStatus::Unavailable(HostReason::TooLarge)
                    }
                    TerminalRefusal::NotOwned => HostStatus::ErrorWithRetry(HostReason::NotAuthorized),
                    TerminalRefusal::Ended => {
                        self.ended = true;
                        HostStatus::Unavailable(HostReason::HostError)
                    }
                    TerminalRefusal::Unavailable => HostStatus::ErrorWithRetry(HostReason::HostError),
                };
            }
            Err(error) => self.status = call_status(Err(error)),
        }
    }

    /// Apply the current followed feed; an oversized screen does not end the session.
    pub(crate) fn refresh(&mut self, client: &PipeClient) {
        let Some(live) = self
            .session
            .as_ref()
            .and_then(|session| client.terminal_live(session))
        else {
            return;
        };
        if live.ended {
            self.ended = true;
            self.oversize = false;
        } else if live.oversize {
            self.oversize = true;
            self.status = HostStatus::Unavailable(HostReason::TooLarge);
        } else if let Some(snapshot) = live.snapshot {
            self.screen(snapshot);
        }
        if live.refused.is_some() {
            self.status = HostStatus::ErrorWithRetry(HostReason::HostError);
        }
    }

    /// Send the queued batch exactly once.
    pub(crate) async fn send(&mut self, client: &PipeClient) -> bool {
        let Some(session) = self.session.clone() else {
            return false;
        };
        let items = self.take_input();
        if items.is_empty() {
            return true;
        }
        let result = client.send_terminal_input(session, items).await;
        let succeeded = result.is_ok();
        let status = match result {
            Err(CallError::Capacity) => HostStatus::Unavailable(HostReason::Capacity),
            result => call_status(result),
        };
        self.action_status(status);
        succeeded
    }

    /// Resize only valid dimensions; the client serializes competing resizes.
    pub(crate) async fn resize(&mut self, client: &PipeClient, columns: i32, rows: i32) {
        let Some(size) = Self::valid_size(columns, rows) else {
            self.status = HostStatus::Unavailable(HostReason::TooLarge);
            return;
        };
        if let Some(session) = self.session.clone() {
            let status = call_status(client.resize_terminal(session, size).await);
            self.action_status(status);
        }
    }
}

#[cfg(test)]
mod tests {
    use hermes::{
        MAX_TERMINAL_INPUT_BYTES, MAX_TERMINAL_INPUT_ITEMS, TerminalCursor, TerminalCursorShape, TerminalInputItem,
        TerminalNamedKey, TerminalRow, TerminalRun, TerminalSessionId, TerminalSize, TerminalSnapshot, TerminalStyle,
    };
    use slint::Model;

    use super::{HostReason, HostStatus, TerminalState};
    use crate::LoadStatus;

    #[test]
    fn oversized_item_does_not_block_the_next_key() {
        let mut state = TerminalState {
            session: Some(TerminalSessionId("session".into())),
            ..Default::default()
        };
        assert!(!state.enqueue(TerminalInputItem::Text("x".repeat(MAX_TERMINAL_INPUT_BYTES + 1))));
        assert_eq!(state.status, HostStatus::Unavailable(HostReason::Capacity));
        assert!(!state.congested);
        assert!(state.enqueue(TerminalInputItem::Key(TerminalNamedKey::Return)));
        assert_eq!(
            state.take_input(),
            vec![TerminalInputItem::Key(TerminalNamedKey::Return)]
        );
    }

    #[test]
    fn draining_a_full_input_batch_clears_congestion() {
        let mut state = TerminalState {
            session: Some(TerminalSessionId("session".into())),
            ..Default::default()
        };
        for _ in 0..MAX_TERMINAL_INPUT_ITEMS {
            assert!(state.enqueue(TerminalInputItem::Key(TerminalNamedKey::Up)));
        }
        assert!(!state.enqueue(TerminalInputItem::Key(TerminalNamedKey::Down)));
        assert!(state.congested);
        assert_eq!(state.take_input().len(), MAX_TERMINAL_INPUT_ITEMS);
        assert!(!state.congested);
        assert!(state.enqueue(TerminalInputItem::Key(TerminalNamedKey::Down)));
    }

    #[test]
    fn unknown_action_survives_screen_updates_without_replaying_input() {
        let mut state = TerminalState {
            session: Some(TerminalSessionId("session".into())),
            ..Default::default()
        };
        assert!(state.enqueue(TerminalInputItem::Text("command".into())));
        assert_eq!(state.take_input(), vec![TerminalInputItem::Text("command".into())]);
        state.action_status(HostStatus::OutcomeUnknown);
        for (text, column) in [("retained", 3), ("later", 5)] {
            state.screen(TerminalSnapshot {
                size: TerminalSize { columns: 10, rows: 1 },
                rows: vec![TerminalRow {
                    runs: vec![TerminalRun {
                        text: text.into(),
                        style: TerminalStyle::default(),
                    }],
                }],
                cursor: TerminalCursor {
                    row: 0,
                    column,
                    shown: true,
                    shape: TerminalCursorShape::Bar,
                },
            });
            let model = state.model();
            assert_eq!(model.status, LoadStatus::OutcomeUnknown);
            assert_eq!(
                model
                    .rows
                    .row_data(0)
                    .unwrap()
                    .runs
                    .row_data(0)
                    .unwrap()
                    .text
                    .as_str(),
                text
            );
            assert_eq!(
                (
                    model.cursor_row,
                    model.cursor_column,
                    model.cursor_shape,
                    model.cursor_shown
                ),
                (0, i32::from(column), 1, true)
            );
            assert!(state.take_input().is_empty());
        }
        state.action_status(HostStatus::Populated);
        assert_eq!(state.model().status, LoadStatus::OutcomeUnknown);
    }

    #[test]
    fn grid_change_after_unknown_input_requests_resize_without_replaying_input() {
        let mut state = TerminalState {
            session: Some(TerminalSessionId("session".into())),
            ..Default::default()
        };
        assert!(state.enqueue(TerminalInputItem::Text("command".into())));
        assert_eq!(state.take_input(), vec![TerminalInputItem::Text("command".into())]);
        state.action_status(HostStatus::OutcomeUnknown);

        let grid = TerminalState::valid_size(70, 20);
        let resize = grid.filter(|_| state.should_resize());
        assert_eq!(resize, Some(TerminalSize { columns: 70, rows: 20 }));
        assert_eq!(state.model().status, LoadStatus::OutcomeUnknown);
        assert!(state.take_input().is_empty());
    }
}
