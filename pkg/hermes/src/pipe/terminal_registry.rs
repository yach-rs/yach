//! Host terminal registry. Integration surface: `TerminalRegistry::{new, open, input,
//! resize, close_run, subscribe}` and `TerminalFeed::{Screen, Oversize, Ended}`.
//! `new` takes the same Auth service and admission watch as the pipe; `open` takes
//! only a host-resolved directory. All changing calls take their live connection guard.

use std::{
    collections::HashMap,
    future::Future,
    io::{self, Write},
    ops::{Deref, DerefMut},
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use aves::auth::{AuthSudoService, MachineIssuerId, OperationGrants, messages::ReadPeerGrantsInput};
use tokio::sync::{broadcast, mpsc, watch};
use uuid::Uuid;

use super::payloads::{
    TerminalAppRun, TerminalInputItem, TerminalRefusal, TerminalSessionId, TerminalSize, TerminalSnapshot,
};
use super::terminal::{
    ConnectionGuard, MAX_TERMINAL_COLUMNS, MAX_TERMINAL_ROWS, MAX_TERMINAL_SESSIONS_PER_PEER,
    MAX_TERMINAL_SNAPSHOT_BYTES, TerminalEvent, TerminalFactory, TerminalSession, may_control, plan_open,
};

/// A whole screen, an oversized screen, or the final session outcome.
#[derive(Clone, Debug)]
pub(crate) enum TerminalFeed {
    Screen(TerminalSnapshot),
    Oversize,
    Ended,
}

struct Entry {
    peer: MachineIssuerId,
    run: TerminalAppRun,
    project: String,
    session: Box<dyn TerminalSession>,
    ended: watch::Sender<bool>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.ended.send_replace(true);
        self.session.close();
    }
}

struct State {
    factory: Arc<dyn TerminalFactory>,
    sessions: Mutex<RegistryData>,
}

#[derive(Default)]
struct RegistryData {
    entries: HashMap<TerminalSessionId, Entry>,
    pending: HashMap<MachineIssuerId, usize>,
    pending_run: HashMap<MachineIssuerId, TerminalAppRun>,
    epochs: HashMap<MachineIssuerId, u64>,
}

impl Deref for RegistryData {
    type Target = HashMap<TerminalSessionId, Entry>;
    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}
impl DerefMut for RegistryData {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.entries
    }
}

struct Reservation {
    state: Arc<State>,
    peer: MachineIssuerId,
    active: bool,
}
impl Reservation {
    fn release(&mut self, data: &mut RegistryData) {
        if self.active {
            if let Some(count) = data.pending.get_mut(&self.peer) {
                *count -= 1;
                if *count == 0 {
                    data.pending.remove(&self.peer);
                    data.pending_run.remove(&self.peer);
                }
            }
            self.active = false;
        }
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let state = self.state.clone();
        if self.active
            && let Ok(mut data) = state.sessions.lock()
        {
            self.release(&mut data);
        };
    }
}

trait GrantReader: Send + Sync {
    fn allowed<'a>(&'a self, peer: &'a MachineIssuerId) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
}

struct AuthGrantReader(Arc<dyn AuthSudoService>);

impl GrantReader for AuthGrantReader {
    fn allowed<'a>(&'a self, peer: &'a MachineIssuerId) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            let read = self
                .0
                .read_peer_grants(ReadPeerGrantsInput { peer: peer.clone() });
            tokio::time::timeout(Duration::from_secs(3), read)
                .await
                .is_ok_and(|result| result.is_ok_and(|value| value.effective.operations == OperationGrants::All))
        })
    }
}

async fn recheck_grants(state: &State, grants: &dyn GrantReader, admission: &watch::Receiver<u64>) {
    let peers = match state.sessions.lock() {
        Ok(sessions) => sessions
            .values()
            .map(|entry| entry.peer.clone())
            .chain(sessions.pending.keys().cloned())
            .collect::<std::collections::HashSet<_>>(),
        Err(_) => return,
    };
    for peer in peers {
        let allowed = grants.allowed(&peer).await;
        if let Ok(mut sessions) = state.sessions.lock() {
            if admission.has_changed().unwrap_or(true) {
                return;
            }
            if !allowed {
                let epoch = sessions.epochs.entry(peer.clone()).or_default();
                *epoch = epoch.wrapping_add(1);
            }
            sessions.retain(|_, entry| keep_after_grant(&entry.peer, &peer, allowed));
        }
    }
}

/// Process-lifetime owner of phone terminal sessions.
#[derive(Clone)]
pub(crate) struct TerminalRegistry {
    state: Arc<State>,
}

fn at_capacity(count: usize) -> bool {
    count >= MAX_TERMINAL_SESSIONS_PER_PEER
}
fn keep_after_grant<T: PartialEq>(owner: &T, checked: &T, allowed: bool) -> bool {
    owner != checked || allowed
}
fn authorized(guard: &dyn ConnectionGuard) -> Result<(), TerminalRefusal> {
    if guard.is_current() {
        Ok(())
    } else {
        Err(TerminalRefusal::NotOwned)
    }
}
fn valid_size(size: TerminalSize) -> bool {
    size.columns > 0 && size.rows > 0 && size.columns <= MAX_TERMINAL_COLUMNS && size.rows <= MAX_TERMINAL_ROWS
}
struct Budget(usize);
impl Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| io::Error::other("snapshot exceeds budget"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn snapshot(session: &dyn TerminalSession) -> TerminalFeed {
    let screen = session.screen();
    if serde_json::to_writer(Budget(MAX_TERMINAL_SNAPSHOT_BYTES), &screen).is_err() {
        TerminalFeed::Oversize
    } else {
        TerminalFeed::Screen(screen)
    }
}

impl TerminalRegistry {
    /// Constructs a registry and follows grant changes until the registry is dropped.
    pub(crate) fn new(
        factory: Arc<dyn TerminalFactory>,
        auth: Arc<dyn AuthSudoService>,
        admission: watch::Receiver<u64>,
    ) -> Self {
        Self::with_grants(factory, Arc::new(AuthGrantReader(auth)), admission)
    }

    fn with_grants(
        factory: Arc<dyn TerminalFactory>,
        grants: Arc<dyn GrantReader>,
        mut admission: watch::Receiver<u64>,
    ) -> Self {
        let state = Arc::new(State {
            factory,
            sessions: Mutex::new(RegistryData::default()),
        });
        let weak = Arc::downgrade(&state);
        tokio::spawn(async move {
            while admission.changed().await.is_ok() {
                let Some(state) = weak.upgrade() else { return };
                recheck_grants(&state, grants.as_ref(), &admission).await;
            }
        });
        Self { state }
    }

    /// Opens or reuses a project shell in a host-resolved directory.
    pub(crate) fn open(
        &self,
        peer: &MachineIssuerId,
        run: &TerminalAppRun,
        project: &str,
        directory: &Path,
        size: TerminalSize,
        guard: &dyn ConnectionGuard,
    ) -> Result<TerminalSessionId, TerminalRefusal> {
        if !valid_size(size) {
            return Err(TerminalRefusal::GridOutOfBounds {
                max_columns: MAX_TERMINAL_COLUMNS,
                max_rows: MAX_TERMINAL_ROWS,
            });
        }
        let mut sessions = self
            .state
            .sessions
            .lock()
            .map_err(|_| TerminalRefusal::Unavailable)?;
        let ids: Vec<_> = sessions
            .iter()
            .filter(|(_, entry)| &entry.peer == peer)
            .map(|(id, _)| id.clone())
            .collect();
        let owners: Vec<_> = ids
            .iter()
            .map(|id| {
                let entry = &sessions[id];
                (&entry.run, entry.project == project)
            })
            .collect();
        let plan = plan_open(run, &owners);
        authorized(guard)?;
        if sessions
            .pending_run
            .get(peer)
            .is_some_and(|pending| !may_control(run, pending))
        {
            let epoch = sessions.epochs.entry(peer.clone()).or_default();
            *epoch = epoch.wrapping_add(1);
            sessions.pending_run.insert(peer.clone(), run.clone());
        }
        for index in plan.end {
            sessions.remove(&ids[index]);
        }
        if let Some(index) = plan.reuse {
            return Ok(ids[index].clone());
        }
        if at_capacity(
            sessions
                .values()
                .filter(|entry| &entry.peer == peer)
                .count()
                + sessions.pending.get(peer).copied().unwrap_or(0),
        ) {
            return Err(TerminalRefusal::Capacity);
        }
        authorized(guard)?;
        let epoch = *sessions.epochs.entry(peer.clone()).or_default();
        *sessions.pending.entry(peer.clone()).or_default() += 1;
        sessions.pending_run.insert(peer.clone(), run.clone());
        let mut reservation = Reservation {
            state: self.state.clone(),
            peer: peer.clone(),
            active: true,
        };
        drop(sessions);
        let session = self
            .state
            .factory
            .start(directory, size)
            .map_err(|_| TerminalRefusal::Unavailable)?;
        let mut sessions = match self.state.sessions.lock() {
            Ok(sessions) => sessions,
            Err(error) => {
                drop(error);
                session.close();
                return Err(TerminalRefusal::Unavailable);
            }
        };
        reservation.release(&mut sessions);
        if let Err(refusal) = authorized(guard) {
            session.close();
            return Err(refusal);
        }
        if sessions.epochs.get(peer).copied().unwrap_or(0) != epoch {
            session.close();
            return Err(TerminalRefusal::NotOwned);
        }
        // A concurrent open may already have committed the requested shell.
        if let Some((id, _)) = sessions
            .iter()
            .find(|(_, entry)| &entry.peer == peer && may_control(run, &entry.run) && entry.project == project)
        {
            session.close();
            return Ok(id.clone());
        }
        let mut events = session.subscribe();
        let id = TerminalSessionId(Uuid::new_v4().to_string());
        let (ended, _) = watch::channel(false);
        sessions.insert(
            id.clone(),
            Entry {
                peer: peer.clone(),
                run: run.clone(),
                project: project.to_owned(),
                session,
                ended,
            },
        );
        let weak = Arc::downgrade(&self.state);
        let watched = id.clone();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(TerminalEvent::Exited) | Err(broadcast::error::RecvError::Closed) => {
                        remove_exited(&weak, &watched);
                        return;
                    }
                    Ok(TerminalEvent::Output) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                }
            }
        });
        Ok(id)
    }

    fn change<T>(
        &self,
        peer: &MachineIssuerId,
        run: &TerminalAppRun,
        id: &TerminalSessionId,
        guard: &dyn ConnectionGuard,
        action: impl FnOnce(&mut HashMap<TerminalSessionId, Entry>) -> T,
    ) -> Result<T, TerminalRefusal> {
        let mut sessions = self
            .state
            .sessions
            .lock()
            .map_err(|_| TerminalRefusal::Unavailable)?;
        let entry = sessions.get(id).ok_or(TerminalRefusal::Ended)?;
        if &entry.peer != peer || !may_control(run, &entry.run) {
            return Err(TerminalRefusal::NotOwned);
        }
        authorized(guard)?;
        Ok(action(&mut sessions))
    }

    /// Writes ordered input items without replay.
    pub(crate) fn input(
        &self,
        peer: &MachineIssuerId,
        run: &TerminalAppRun,
        id: &TerminalSessionId,
        items: &[TerminalInputItem],
        guard: &dyn ConnectionGuard,
    ) -> Result<(), TerminalRefusal> {
        self.change(peer, run, id, guard, |sessions| sessions[id].session.write(items))?
            .map_err(|_| TerminalRefusal::Unavailable)
    }

    /// Resizes a live shell.
    pub(crate) fn resize(
        &self,
        peer: &MachineIssuerId,
        run: &TerminalAppRun,
        id: &TerminalSessionId,
        size: TerminalSize,
        guard: &dyn ConnectionGuard,
    ) -> Result<(), TerminalRefusal> {
        if !valid_size(size) {
            return Err(TerminalRefusal::GridOutOfBounds {
                max_columns: MAX_TERMINAL_COLUMNS,
                max_rows: MAX_TERMINAL_ROWS,
            });
        }
        self.change(peer, run, id, guard, |sessions| sessions[id].session.resize(size))?
            .map_err(|_| TerminalRefusal::Unavailable)
    }

    /// Ends all sessions owned by this peer and app run.
    pub(crate) fn close_run(
        &self,
        peer: &MachineIssuerId,
        run: &TerminalAppRun,
        guard: &dyn ConnectionGuard,
    ) -> Result<(), TerminalRefusal> {
        let mut sessions = self
            .state
            .sessions
            .lock()
            .map_err(|_| TerminalRefusal::Unavailable)?;
        authorized(guard)?;
        let epoch = sessions.epochs.entry(peer.clone()).or_default();
        *epoch = epoch.wrapping_add(1);
        sessions.retain(|_, entry| &entry.peer != peer || !may_control(run, &entry.run));
        Ok(())
    }

    /// Commits a subscription under the current guard and sends an initial whole screen.
    pub(crate) fn subscribe(
        &self,
        peer: &MachineIssuerId,
        run: &TerminalAppRun,
        id: &TerminalSessionId,
        guard: &dyn ConnectionGuard,
    ) -> Result<mpsc::Receiver<TerminalFeed>, TerminalRefusal> {
        let (initial, mut events, mut ended) = self.change(peer, run, id, guard, |sessions| {
            let entry = &sessions[id];
            let events = entry.session.subscribe();
            (snapshot(entry.session.as_ref()), events, entry.ended.subscribe())
        })?;
        let (sender, receiver) = mpsc::channel(1);
        let weak = Arc::downgrade(&self.state);
        let id = id.clone();
        tokio::spawn(async move {
            if sender.send(initial).await.is_err() {
                return;
            }
            loop {
                tokio::select! {
                    _ = sender.closed() => return,
                    changed = ended.changed() => if changed.is_err() || *ended.borrow() { let _ = sender.send(TerminalFeed::Ended).await; return; },
                    event = events.recv() => {
                        match event {
                            Ok(TerminalEvent::Exited) | Err(broadcast::error::RecvError::Closed) => { let _ = sender.send(TerminalFeed::Ended).await; return; }
                            Ok(TerminalEvent::Output) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        }
                        let permit = match sender.reserve().await { Ok(permit) => permit, Err(_) => return };
                        let mut exited = false;
                        loop {
                            match events.try_recv() {
                                Ok(TerminalEvent::Exited) | Err(broadcast::error::TryRecvError::Closed) => { exited = true; break; }
                                Ok(TerminalEvent::Output) | Err(broadcast::error::TryRecvError::Lagged(_)) => {}
                                Err(broadcast::error::TryRecvError::Empty) => break,
                            }
                        }
                        if exited || *ended.borrow() { permit.send(TerminalFeed::Ended); return; }
                        let Some(state) = weak.upgrade() else { permit.send(TerminalFeed::Ended); return; };
                        let next = state.sessions.lock().ok().and_then(|sessions| sessions.get(&id).map(|entry| snapshot(entry.session.as_ref())));
                        match next {
                            Some(update) => { permit.send(update); }
                            None => { permit.send(TerminalFeed::Ended); return; }
                        }
                    }
                }
            }
        });
        Ok(receiver)
    }
}

fn remove_exited(state: &Weak<State>, id: &TerminalSessionId) {
    if let Some(state) = state.upgrade()
        && let Ok(mut sessions) = state.sessions.lock()
    {
        sessions.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::{ConnectionGuard, TerminalAppRun, at_capacity, authorized, keep_after_grant, may_control};
    use super::{
        GrantReader, TerminalEvent, TerminalFactory, TerminalRefusal, TerminalRegistry, TerminalSession, TerminalSize,
        recheck_grants,
    };
    use crate::pipe::payloads::{TerminalCursor, TerminalCursorShape, TerminalInputItem, TerminalSnapshot};
    use crate::pipe::terminal::TerminalOpenFailure;
    use aves::auth::MachineIssuerId;
    use std::{
        future::Future,
        io,
        path::Path,
        pin::Pin,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };
    use tokio::sync::{broadcast, watch};

    struct Guard(bool);
    impl ConnectionGuard for Guard {
        fn is_current(&self) -> bool {
            self.0
        }
    }

    struct AdmissionGuard(watch::Receiver<u64>);
    impl ConnectionGuard for AdmissionGuard {
        fn is_current(&self) -> bool {
            !self.0.has_changed().unwrap_or(true)
        }
    }

    #[test]
    fn another_run_cannot_control() {
        assert!(!may_control(
            &TerminalAppRun("one".into()),
            &TerminalAppRun("two".into())
        ));
    }
    #[test]
    fn full_peer_is_refused() {
        assert!(at_capacity(super::MAX_TERMINAL_SESSIONS_PER_PEER));
        assert!(!at_capacity(super::MAX_TERMINAL_SESSIONS_PER_PEER - 1));
    }
    #[test]
    fn withdrawn_grant_removes_only_that_peers_sessions() {
        let mut sessions = vec!["alice", "bob", "alice"];
        sessions.retain(|owner| keep_after_grant(owner, &"alice", false));
        assert_eq!(sessions, ["bob"]);
        assert!(keep_after_grant(&"alice", &"alice", true));
    }
    #[test]
    fn stale_guard_refuses_mutation_and_subscription() {
        assert!(authorized(&Guard(false)).is_err());
        assert!(authorized(&Guard(true)).is_ok());
    }

    #[derive(Default)]
    struct Counters {
        starts: AtomicUsize,
        closes: AtomicUsize,
        writes: AtomicUsize,
        resizes: AtomicUsize,
    }

    struct Factory(Arc<Counters>);
    struct BlockingFactory {
        counters: Arc<Counters>,
        entered: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }
    struct Session {
        counters: Arc<Counters>,
        events: broadcast::Sender<TerminalEvent>,
    }

    impl TerminalFactory for Factory {
        fn start(&self, _: &Path, _: TerminalSize) -> Result<Box<dyn TerminalSession>, TerminalOpenFailure> {
            self.0.starts.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Session {
                counters: self.0.clone(),
                events: broadcast::channel(8).0,
            }))
        }
    }
    impl TerminalFactory for BlockingFactory {
        fn start(&self, _: &Path, _: TerminalSize) -> Result<Box<dyn TerminalSession>, TerminalOpenFailure> {
            let start = self.counters.starts.fetch_add(1, Ordering::SeqCst);
            if start == 1 {
                if let Some(entered) = self.entered.lock().unwrap().take() {
                    let _ = entered.send(());
                }
                let _ = self.release.lock().unwrap().recv();
            }
            Ok(Box::new(Session {
                counters: self.counters.clone(),
                events: broadcast::channel(8).0,
            }))
        }
    }
    impl TerminalSession for Session {
        fn write(&self, _: &[TerminalInputItem]) -> io::Result<()> {
            self.counters.writes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn resize(&self, _: TerminalSize) -> io::Result<()> {
            self.counters.resizes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn screen(&self) -> TerminalSnapshot {
            TerminalSnapshot {
                size: size(),
                rows: vec![],
                cursor: TerminalCursor {
                    row: 0,
                    column: 0,
                    shown: true,
                    shape: TerminalCursorShape::Block,
                },
            }
        }
        fn subscribe(&self) -> broadcast::Receiver<TerminalEvent> {
            self.events.subscribe()
        }
        fn close(&self) {
            self.counters.closes.fetch_add(1, Ordering::SeqCst);
        }
    }
    struct Grants(AtomicBool);
    impl GrantReader for Grants {
        fn allowed<'a>(&'a self, _: &'a MachineIssuerId) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
            Box::pin(async move { self.0.load(Ordering::SeqCst) })
        }
    }
    struct FlipGuard(AtomicUsize);
    impl ConnectionGuard for FlipGuard {
        fn is_current(&self) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst) < 2
        }
    }
    fn peer() -> MachineIssuerId {
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
            .parse()
            .unwrap()
    }
    fn size() -> TerminalSize {
        TerminalSize { columns: 80, rows: 24 }
    }
    fn registry(counters: Arc<Counters>, grants: Arc<Grants>) -> (TerminalRegistry, watch::Sender<u64>) {
        let (sender, receiver) = watch::channel(0);
        (
            TerminalRegistry::with_grants(Arc::new(Factory(counters)), grants, receiver),
            sender,
        )
    }

    #[tokio::test]
    async fn stale_authority_cannot_mutate_or_subscribe() {
        let counters = Arc::new(Counters::default());
        let (registry, _admission) = registry(counters.clone(), Arc::new(Grants(AtomicBool::new(true))));
        let peer = peer();
        let run = TerminalAppRun("run".into());
        let id = registry
            .open(&peer, &run, "project", Path::new("/"), size(), &Guard(true))
            .unwrap();
        assert_eq!(
            registry.input(&peer, &run, &id, &[], &Guard(false)),
            Err(TerminalRefusal::NotOwned)
        );
        assert_eq!(
            registry.resize(&peer, &run, &id, size(), &Guard(false)),
            Err(TerminalRefusal::NotOwned)
        );
        assert!(matches!(
            registry.subscribe(&peer, &run, &id, &Guard(false)),
            Err(TerminalRefusal::NotOwned)
        ));
        assert_eq!(
            registry.close_run(&peer, &run, &Guard(false)),
            Err(TerminalRefusal::NotOwned)
        );
        assert!(registry.state.sessions.lock().unwrap().contains_key(&id));
        assert_eq!(counters.writes.load(Ordering::SeqCst), 0);
        assert_eq!(counters.resizes.load(Ordering::SeqCst), 0);
        assert_eq!(counters.closes.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn close_run_only_closes_owned_sessions_and_checks_live_guard() {
        let counters = Arc::new(Counters::default());
        let (registry, _admission) = registry(counters.clone(), Arc::new(Grants(AtomicBool::new(true))));
        let peer = peer();
        let run = TerminalAppRun("run".into());
        let other = TerminalAppRun("other".into());
        let one = registry
            .open(&peer, &run, "one", Path::new("/"), size(), &Guard(true))
            .unwrap();
        let two = registry
            .open(&peer, &run, "two", Path::new("/"), size(), &Guard(true))
            .unwrap();
        assert_eq!(
            registry.close_run(&peer, &run, &Guard(false)),
            Err(TerminalRefusal::NotOwned)
        );
        assert_eq!(registry.close_run(&peer, &other, &Guard(true)), Ok(()));
        assert!(registry.state.sessions.lock().unwrap().contains_key(&one));
        assert!(registry.state.sessions.lock().unwrap().contains_key(&two));
        assert_eq!(registry.close_run(&peer, &run, &Guard(true)), Ok(()));
        assert!(!registry.state.sessions.lock().unwrap().contains_key(&one));
        assert!(!registry.state.sessions.lock().unwrap().contains_key(&two));
        assert_eq!(counters.closes.load(Ordering::SeqCst), 2);
        assert_eq!(registry.close_run(&peer, &run, &Guard(true)), Ok(()));
    }

    #[tokio::test]
    async fn guard_flip_after_start_closes_uncommitted_shell() {
        let counters = Arc::new(Counters::default());
        let (registry, _admission) = registry(counters.clone(), Arc::new(Grants(AtomicBool::new(true))));
        let result = registry.open(
            &peer(),
            &TerminalAppRun("run".into()),
            "project",
            Path::new("/"),
            size(),
            &FlipGuard(AtomicUsize::new(0)),
        );
        assert_eq!(result, Err(TerminalRefusal::NotOwned));
        assert_eq!(counters.starts.load(Ordering::SeqCst), 1);
        assert_eq!(counters.closes.load(Ordering::SeqCst), 1);
        assert!(registry.state.sessions.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn obsolete_admission_before_open_never_starts_factory() {
        let counters = Arc::new(Counters::default());
        let (registry, admission) = registry(counters.clone(), Arc::new(Grants(AtomicBool::new(true))));
        let guard = AdmissionGuard(admission.subscribe());
        admission.send_replace(1);
        assert_eq!(
            registry.open(
                &peer(),
                &TerminalAppRun("run".into()),
                "project",
                Path::new("/"),
                size(),
                &guard
            ),
            Err(TerminalRefusal::NotOwned)
        );
        assert_eq!(counters.starts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn admission_change_during_start_discards_shell() {
        let counters = Arc::new(Counters::default());
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let factory = BlockingFactory {
            counters: counters.clone(),
            entered: std::sync::Mutex::new(Some(entered_tx)),
            release: std::sync::Mutex::new(release_rx),
        };
        // BlockingFactory blocks its second start.
        counters.starts.store(1, Ordering::SeqCst);
        let (admission, receiver) = watch::channel(0);
        let registry =
            TerminalRegistry::with_grants(Arc::new(factory), Arc::new(Grants(AtomicBool::new(false))), receiver);
        let guard = AdmissionGuard(admission.subscribe());
        let pending_registry = registry.clone();
        let pending = tokio::task::spawn_blocking(move || {
            pending_registry.open(
                &peer(),
                &TerminalAppRun("run".into()),
                "project",
                Path::new("/"),
                size(),
                &guard,
            )
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), entered_rx)
            .await
            .unwrap()
            .unwrap();
        admission.send_replace(1);
        release_tx.send(()).unwrap();
        assert_eq!(pending.await.unwrap(), Err(TerminalRefusal::NotOwned));
        assert!(registry.state.sessions.lock().unwrap().is_empty());
        assert_eq!(counters.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn withdrawn_grant_closes_live_registry_session() {
        let counters = Arc::new(Counters::default());
        let grants = Arc::new(Grants(AtomicBool::new(true)));
        let (registry, admission) = registry(counters.clone(), grants.clone());
        let snapshot = admission.subscribe();
        let peer = peer();
        let run = TerminalAppRun("run".into());
        let id = registry
            .open(&peer, &run, "project", Path::new("/"), size(), &Guard(true))
            .unwrap();
        let mut feed = registry.subscribe(&peer, &run, &id, &Guard(true)).unwrap();
        assert!(matches!(feed.recv().await, Some(super::TerminalFeed::Screen(_))));
        recheck_grants(&registry.state, grants.as_ref(), &snapshot).await;
        assert!(registry.state.sessions.lock().unwrap().contains_key(&id));
        grants.0.store(false, Ordering::SeqCst);
        recheck_grants(&registry.state, grants.as_ref(), &snapshot).await;
        assert!(!registry.state.sessions.lock().unwrap().contains_key(&id));
        assert_eq!(counters.closes.load(Ordering::SeqCst), 1);
        assert!(matches!(feed.recv().await, Some(super::TerminalFeed::Ended)));
    }

    async fn pending_start(close: bool) {
        let counters = Arc::new(Counters::default());
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let factory = BlockingFactory {
            counters: counters.clone(),
            entered: std::sync::Mutex::new(Some(entered_tx)),
            release: std::sync::Mutex::new(release_rx),
        };
        let (_admission, receiver) = watch::channel(0);
        let registry =
            TerminalRegistry::with_grants(Arc::new(factory), Arc::new(Grants(AtomicBool::new(true))), receiver);
        let peer = peer();
        let run = TerminalAppRun("run".into());
        let first = registry
            .open(&peer, &run, "one", Path::new("/"), size(), &Guard(true))
            .unwrap();
        let other = registry.clone();
        let pending_peer = peer.clone();
        let pending_run = run.clone();
        let pending = tokio::task::spawn_blocking(move || {
            other.open(&pending_peer, &pending_run, "two", Path::new("/"), size(), &Guard(true))
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), entered_rx)
            .await
            .unwrap()
            .unwrap();
        let concurrent_registry = registry.clone();
        let concurrent_peer = peer.clone();
        let concurrent_run = run.clone();
        let concurrent = tokio::task::spawn_blocking(move || {
            if close {
                concurrent_registry.close_run(&concurrent_peer, &concurrent_run, &Guard(true))
            } else {
                concurrent_registry.input(&concurrent_peer, &concurrent_run, &first, &[], &Guard(true))
            }
        });
        let concurrent_result = tokio::time::timeout(std::time::Duration::from_secs(2), concurrent).await;
        release_tx.send(()).unwrap();
        assert_eq!(concurrent_result.unwrap().unwrap(), Ok(()));
        if !close {
            assert_eq!(counters.writes.load(Ordering::SeqCst), 1);
        }
        let result = pending.await.unwrap();
        if close {
            assert_eq!(result, Err(TerminalRefusal::NotOwned));
            assert_eq!(counters.closes.load(Ordering::SeqCst), 2);
        } else {
            assert!(result.is_ok());
        }
    }

    #[tokio::test]
    async fn input_proceeds_while_another_start_is_pending() {
        pending_start(false).await;
    }

    #[tokio::test]
    async fn close_run_invalidates_a_pending_start() {
        pending_start(true).await;
    }
}
