//! Build runs as the store holds them: each run's row and log output, keyed by its own run id. A finished
//! run's logs are a held answer read once; a running run's logs are a stream fed by a watcher the store owns.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::fs::File;
use std::future::Future;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use corv::DiscussSessionId;
use notify::{Event, EventKind, RecursiveMode, Result as NotifyResult, Watcher as _, recommended_watcher};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::{AbortHandle, spawn_blocking};
use tokio::time::interval;
use uuid::Uuid;

use hades::ticket::{
    BuildRun, BuildRunReadOutput, BuildRunState, ListRunningBuildsInput, TicketBroadcast, TicketError, TicketId,
    TicketSudoService, build_log_paths, recorded_log_paths,
};
use hades::utils::events::YachBroadcast;

use super::{GlobalUnit, Scope, Store, StoreChange, Stored};

/// The active-build summary shared by the status bar and Chat.
#[derive(Debug, Eq, PartialEq)]
pub struct RunningBuilds {
    /// All active runs, including user-started builds.
    pub count: usize,
    /// Verified requesters with at least one active run.
    pub sessions: HashSet<DiscussSessionId>,
}

impl Store {
    /// Takes the cached active-build summary without dispatching a read.
    pub fn running_builds(&self) -> Option<Stored<RunningBuilds>> {
        self.state().running_builds.clone()
    }

    pub(super) async fn follow_running_builds(
        self,
        tickets: Arc<dyn TicketSudoService>,
        mut events: broadcast::Receiver<YachBroadcast>,
    ) {
        loop {
            let read = tickets.list_running_builds(ListRunningBuildsInput {}).await;
            let next = read
                .map(|output| {
                    Arc::new(RunningBuilds {
                        count: output.sessions.len(),
                        sessions: output.sessions.into_iter().flatten().collect(),
                    })
                })
                .map_err(|_| ());
            let changed = {
                let mut state = self.state();
                let changed = state.running_builds.as_ref() != Some(&next);
                state.running_builds = Some(next);
                changed
            };
            if changed {
                self.announce(StoreChange::Global(GlobalUnit::RunningBuilds));
            }
            loop {
                match events.recv().await {
                    Ok(YachBroadcast::Ticket(TicketBroadcast::BuildRunChanged { .. }))
                    | Err(broadcast::error::RecvError::Lagged(_)) => break,
                    Err(broadcast::error::RecvError::Closed) => return,
                    Ok(_) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write as _;
    use std::sync::{Arc, Mutex};

    use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};
    use hades::ticket::{BuildRun, BuildRunReadOutput, BuildRunState, TicketId, recorded_log_paths};
    use tokio::sync::broadcast;
    use uuid::Uuid;

    use super::{BuildRunFeed, LiveLogs, LogReader, Store};
    use crate::store::host::Reads;
    use crate::store::types::{Inner, State};

    fn store() -> Store {
        let (sender, _bus) = MockBus::new(8);
        Store {
            inner: Arc::new(Inner {
                reads: Reads {
                    requests: BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned())),
                    remote: None,
                },
                events: broadcast::channel(1).1,
                runtime: tokio::runtime::Handle::current(),
                state: Mutex::new(State::default()),
                changes: broadcast::channel(32).0,
                live: LiveLogs::default(),
                recipients: Default::default(),
            }),
        }
    }

    fn run(state: BuildRunState) -> BuildRun {
        BuildRun {
            run_id: Uuid::new_v4(),
            ticket_id: Some(TicketId("ticket".into())),
            stage_number: Some(1),
            machine_id: "machine".into(),
            workspace_identity: "workspace".into(),
            build_work_item_id: Uuid::new_v4(),
            build_name: "build".into(),
            state,
            exit_code: None,
            failure_category: None,
            started_at: 0,
            finished_at: None,
            source_machine_id: None,
            dispatch_role: None,
            remote_phase: None,
            log_destination: None,
            output_complete: Some(false),
            omissions: Vec::new(),
        }
    }

    #[tokio::test]
    async fn log_reads_append_once_without_replay() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let paths = (dir.join("stdout"), dir.join("stderr"));
        fs::write(&paths.0, b"first").unwrap();
        fs::write(&paths.1, b"error").unwrap();
        let (reader, first) = LogReader::new(paths.clone(), true).read_blocking().await;
        assert_eq!(first.stdout, b"first");
        assert_eq!(first.stderr, b"error");
        assert!(first.output_incomplete);
        assert!(!first.unavailable);
        OpenOptions::new()
            .append(true)
            .open(&paths.0)
            .unwrap()
            .write_all(b" second")
            .unwrap();
        OpenOptions::new()
            .append(true)
            .open(&paths.1)
            .unwrap()
            .write_all(b" again")
            .unwrap();
        let (mut reader, second) = reader.read_blocking().await;
        assert_eq!(second.stdout, b"first second");
        assert_eq!(second.stderr, b"error again");
        assert!(second.output_incomplete);
        assert_eq!(reader.read(), second);
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn missing_log_file_is_unavailable_after_prior_output() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let paths = (dir.join("stdout"), dir.join("stderr"));
        fs::write(&paths.0, b"first second").unwrap();
        fs::write(&paths.1, b"error again").unwrap();
        let (mut reader, first) = LogReader::new(paths.clone(), true).read_blocking().await;
        assert!(!first.unavailable);
        assert_eq!(first.stderr, b"error again");
        fs::remove_file(&paths.1).unwrap();
        let missing = reader.read();
        assert!(missing.unavailable);
        assert_eq!(missing.stderr, b"error again");
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn finished_feed_preserves_incomplete() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let store = store();
        let mut finished = run(BuildRunState::Succeeded);
        finished.log_destination = Some(dir.to_str().unwrap().to_owned());
        let paths = recorded_log_paths(finished.log_destination.as_deref().unwrap(), finished.run_id);
        fs::write(&paths.0, b"output").unwrap();
        fs::write(&paths.1, b"").unwrap();
        let feed = store
            .build_run(&TicketId("ticket".into()), finished.run_id, || async {
                Ok(BuildRunReadOutput { run: finished.clone() })
            })
            .await
            .unwrap();
        let BuildRunFeed::Finished { logs, .. } = feed else {
            panic!("expected finished feed")
        };
        assert!(logs.output_incomplete);
        assert_eq!(logs.stdout, b"output");
        assert!(!logs.unavailable);
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn running_feed_preserves_incomplete() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let store = store();
        let mut running = run(BuildRunState::Running);
        running.log_destination = Some(dir.to_str().unwrap().to_owned());
        let paths = recorded_log_paths(running.log_destination.as_deref().unwrap(), running.run_id);
        fs::write(&paths.0, b"output").unwrap();
        fs::write(&paths.1, b"").unwrap();
        let feed = store
            .build_run(&TicketId("ticket".into()), running.run_id, || async {
                Ok(BuildRunReadOutput { run: running.clone() })
            })
            .await
            .unwrap();
        let BuildRunFeed::Running { mut logs, .. } = feed else {
            panic!("expected running feed")
        };
        assert!(logs.borrow().output_incomplete);
        logs.changed().await.unwrap();
        assert!(logs.borrow().output_incomplete);
        assert_eq!(logs.borrow().stdout, b"output");
        store.inner.live.end(running.run_id);
        fs::remove_dir_all(dir).unwrap();
    }
}

/// Maximum retained bytes per log stream; the files retain the full output.
const LOG_LIMIT: usize = 256 * 1024;
const WATCH_RETRY: Duration = Duration::from_secs(1);

/// One run's log output as the store holds it: the last `LOG_LIMIT` bytes of each stream.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BuildLogs {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// A log file could not be read (for example, the workspace was cleaned up).
    pub unavailable: bool,
    /// The run reports that its captured output is incomplete.
    pub output_incomplete: bool,
    /// The watcher could not be started or failed; output may lag until it recovers.
    pub watch_failed: bool,
}

/// What the store returns for one build run.
pub enum BuildRunFeed {
    /// Finished: the row and its logs, both held answers keyed by this run id.
    Finished { run: Arc<BuildRun>, logs: Arc<BuildLogs> },
    /// Still running: the row and a live stream the store feeds. The stream ends (`changed()` returns `Err`)
    /// when the run changes; ask again to get `Finished`.
    Running {
        run: Arc<BuildRun>,
        logs: watch::Receiver<Arc<BuildLogs>>,
    },
}

/// The live log streams, one per running run that someone follows.
#[derive(Default)]
pub(super) struct LiveLogs(Mutex<HashMap<Uuid, LiveLog>>);

struct LiveLog {
    sender: Arc<watch::Sender<Arc<BuildLogs>>>,
    task: AbortHandle,
}

impl Drop for LiveLog {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl LiveLogs {
    fn lock(&self) -> MutexGuard<'_, HashMap<Uuid, LiveLog>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends a run's live stream; its followers ask again and read the run's current state.
    pub(super) fn end(&self, run_id: Uuid) {
        let ended = self.lock().remove(&run_id);
        drop(ended);
    }
}

struct LogReader {
    paths: (PathBuf, PathBuf),
    offsets: [u64; 2],
    logs: BuildLogs,
}

impl LogReader {
    fn new(paths: (PathBuf, PathBuf), output_incomplete: bool) -> Self {
        Self {
            paths,
            offsets: [0; 2],
            logs: BuildLogs {
                output_incomplete,
                ..BuildLogs::default()
            },
        }
    }

    fn read(&mut self) -> BuildLogs {
        let stdout = read_tail(&self.paths.0, &mut self.offsets[0], &mut self.logs.stdout);
        let stderr = read_tail(&self.paths.1, &mut self.offsets[1], &mut self.logs.stderr);
        self.logs.unavailable = !stdout || !stderr;
        self.logs.clone()
    }

    /// Reads the appended bytes off the async runtime.
    async fn read_blocking(self) -> (Self, BuildLogs) {
        let mut reader = self;
        let paths = reader.paths.clone();
        let output_incomplete = reader.logs.output_incomplete;
        match spawn_blocking(move || {
            let logs = reader.read();
            (reader, logs)
        })
        .await
        {
            Ok(read) => read,
            Err(_) => {
                let mut reader = Self::new(paths, output_incomplete);
                reader.logs.unavailable = true;
                let logs = reader.logs.clone();
                (reader, logs)
            }
        }
    }

    /// Whether a watcher event concerns this run's log files.
    fn concerns(&self, event: &Event) -> bool {
        matches!(
            event.kind,
            EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_)
        ) && event.paths.iter().any(|path| {
            path.file_name().is_some()
                && (path.file_name() == self.paths.0.file_name() || path.file_name() == self.paths.1.file_name())
        })
    }
}

fn read_tail(path: &Path, offset: &mut u64, retained: &mut Vec<u8>) -> bool {
    let Ok(mut file) = File::open(path) else { return false };
    let Ok(metadata) = file.metadata() else { return false };
    let len = metadata.len();
    if len < *offset {
        retained.clear();
        *offset = 0;
    }
    if len.saturating_sub(*offset) > LOG_LIMIT as u64 {
        retained.clear();
        *offset = len - LOG_LIMIT as u64;
    }
    if file.seek(SeekFrom::Start(*offset)).is_err() {
        return false;
    }
    let mut chunk = [0; 8192];
    while *offset < len {
        let remaining = (len - *offset).min(chunk.len() as u64) as usize;
        match file.read(&mut chunk[..remaining]) {
            Ok(0) => break,
            Ok(n) => {
                *offset += n as u64;
                retained.extend_from_slice(&chunk[..n]);
                if retained.len() > LOG_LIMIT {
                    retained.drain(..retained.len() - LOG_LIMIT);
                }
            }
            Err(_) => return false,
        }
    }
    true
}

impl Store {
    /// One build run of `ticket_id` by its own id. `read` fetches the row; the caller supplies the privileged
    /// ticket read, as with `query`.
    pub async fn build_run<Fut>(
        &self,
        ticket_id: &TicketId,
        run_id: Uuid,
        read: impl Fn() -> Fut,
    ) -> Result<BuildRunFeed, TicketError>
    where
        Fut: Future<Output = Result<BuildRunReadOutput, TicketError>>,
    {
        let row_key = ["build-run:", run_id.to_string().as_str()].concat();
        let row = self
            .build_run_row(ticket_id, run_id, &row_key, &read)
            .await?;
        let paths = self.log_paths(ticket_id, &row);
        if !matches!(row.state, BuildRunState::Running) {
            return Ok(self.finished(ticket_id, row, paths).await);
        }
        let Some(paths) = paths else {
            let output_incomplete = row.output_complete == Some(false);
            return Ok(BuildRunFeed::Finished {
                run: row,
                logs: Arc::new(BuildLogs {
                    unavailable: true,
                    output_incomplete,
                    ..BuildLogs::default()
                }),
            });
        };
        let logs = self.follow_build_logs(run_id, paths, row.output_complete == Some(false));
        // A finish that landed while the stream was being opened leaves the row stale; read it again.
        let current = self
            .build_run_row(ticket_id, run_id, &row_key, &read)
            .await?;
        if matches!(current.state, BuildRunState::Running) {
            return Ok(BuildRunFeed::Running { run: current, logs });
        }
        drop(logs);
        self.inner.live.end(run_id);
        let paths = self.log_paths(ticket_id, &current);
        Ok(self.finished(ticket_id, current, paths).await)
    }

    async fn build_run_row<Fut>(
        &self,
        ticket_id: &TicketId,
        run_id: Uuid,
        key: &str,
        read: &impl Fn() -> Fut,
    ) -> Result<Arc<BuildRun>, TicketError>
    where
        Fut: Future<Output = Result<BuildRunReadOutput, TicketError>>,
    {
        let output = self
            .query(Scope::Ticket, &ticket_id.0, key, |_| read())
            .await?;
        if output.run.run_id != run_id {
            return Err(TicketError::NotFound);
        }
        Ok(Arc::new(output.run.clone()))
    }

    /// The run's recorded log files, or its workspace and project's log folder for local runs.
    fn log_paths(&self, ticket_id: &TicketId, run: &BuildRun) -> Option<(PathBuf, PathBuf)> {
        if let Some(destination) = &run.log_destination {
            return Some(recorded_log_paths(destination, run.run_id));
        }
        let project_id = self.ticket(ticket_id)?.view.ticket.project_id.0;
        let projects = self.projects()?.ok()?;
        let project = projects.iter().find(|project| project.id == project_id)?;
        Some(build_log_paths(
            Path::new(&run.workspace_identity),
            project.build_log_dir.as_deref(),
            run.run_id,
        ))
    }

    async fn finished(
        &self,
        ticket_id: &TicketId,
        run: Arc<BuildRun>,
        paths: Option<(PathBuf, PathBuf)>,
    ) -> BuildRunFeed {
        let key = ["build-logs:", run.run_id.to_string().as_str()].concat();
        let output_incomplete = run.output_complete == Some(false);
        let logs = self
            .query(Scope::Ticket, &ticket_id.0, &key, |_| async move {
                Ok::<_, Infallible>(match paths {
                    Some(paths) => {
                        LogReader::new(paths, output_incomplete)
                            .read_blocking()
                            .await
                            .1
                    }
                    None => BuildLogs {
                        unavailable: true,
                        output_incomplete,
                        ..BuildLogs::default()
                    },
                })
            })
            .await;
        let logs = match logs {
            Ok(logs) => logs,
            Err(never) => match never {},
        };
        BuildRunFeed::Finished { run, logs }
    }

    /// Subscribes to the run's live stream, starting its watcher when nobody follows it yet.
    fn follow_build_logs(
        &self,
        run_id: Uuid,
        paths: (PathBuf, PathBuf),
        output_incomplete: bool,
    ) -> watch::Receiver<Arc<BuildLogs>> {
        let mut live = self.inner.live.lock();
        if let Some(entry) = live.get(&run_id)
            && !entry.task.is_finished()
        {
            return entry.sender.subscribe();
        }
        let (sender, receiver) = watch::channel(Arc::new(BuildLogs {
            output_incomplete,
            ..BuildLogs::default()
        }));
        let sender = Arc::new(sender);
        let store = self.clone();
        let task = self
            .inner
            .runtime
            .spawn(Self::watch_logs(
                store,
                run_id,
                Arc::clone(&sender),
                LogReader::new(paths, output_incomplete),
            ))
            .abort_handle();
        live.insert(run_id, LiveLog { sender, task });
        receiver
    }

    /// Feeds one run's stream from a watcher on its log folder until nobody follows it.
    async fn watch_logs(store: Store, run_id: Uuid, sender: Arc<watch::Sender<Arc<BuildLogs>>>, reader: LogReader) {
        let (events, mut incoming) = mpsc::channel(1);
        let names = (reader.paths.0.clone(), reader.paths.1.clone());
        let filter = LogReader::new(names, false);
        let watcher = recommended_watcher(move |event: NotifyResult<Event>| match event {
            Ok(event) if filter.concerns(&event) => {
                let _ = events.try_send(true);
            }
            Ok(_) => {}
            Err(_) => {
                let _ = events.try_send(false);
            }
        });
        let directory = reader.paths.0.parent().map(Path::to_path_buf);
        let (mut reader, mut logs) = reader.read_blocking().await;
        let (Ok(mut watcher), Some(directory)) = (watcher, directory) else {
            logs.watch_failed = true;
            sender.send_replace(Arc::new(logs));
            store.drop_live(run_id, &sender);
            return;
        };
        let mut watching = watcher
            .watch(&directory, RecursiveMode::NonRecursive)
            .is_ok();
        logs.watch_failed = !watching;
        sender.send_replace(Arc::new(logs));
        let mut retry = interval(WATCH_RETRY);
        loop {
            tokio::select! {
                () = sender.closed() => break,
                event = incoming.recv() => match event {
                    Some(true) => {}
                    Some(false) => watching = false,
                    None => break,
                },
                _ = retry.tick(), if !watching => {
                    watching = watcher.watch(&directory, RecursiveMode::NonRecursive).is_ok();
                }
            }
            let read = reader.read_blocking().await;
            reader = read.0;
            let mut logs = read.1;
            logs.watch_failed = !watching;
            sender.send_if_modified(|current| {
                if current.as_ref() == &logs {
                    return false;
                }
                *current = Arc::new(logs);
                true
            });
        }
        store.drop_live(run_id, &sender);
    }

    /// Removes a run's live entry once its own stream has ended, leaving any newer entry alone.
    fn drop_live(&self, run_id: Uuid, sender: &Arc<watch::Sender<Arc<BuildLogs>>>) {
        let mut live = self.inner.live.lock();
        if live
            .get(&run_id)
            .is_some_and(|entry| Arc::ptr_eq(&entry.sender, sender))
        {
            let ended = live.remove(&run_id);
            drop(live);
            drop(ended);
        }
    }
}
