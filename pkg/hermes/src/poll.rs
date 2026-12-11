//! Visibility-scoped polling of existing typed reads.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aves::bus::BusRpcContext;
use corv::{DiscussAllowanceProjection, DiscussError, discuss_operation_descriptors_with_root_error};
use hades::utils::error::YachError;
use serde::{Deserialize, de::DeserializeOwned};
use tokio::runtime::Handle;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinHandle;

/// Interval between reads while a key is visible.
pub const POLL_INTERVAL: Duration = Duration::from_secs(60);
/// Maximum number of daily keys a report should register.
pub const MAX_DAY_KEYS: usize = 90;
/// Maximum simultaneous reads across a poller.
pub const MAX_CONCURRENT_READS: usize = 8;

/// A reusable asynchronous typed read.
pub type PollRead<T> = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<T, PollError>> + Send>> + Send + Sync>;

/// A failed read, including whether accounting is simply unavailable.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct PollError {
    pub message: String,
    pub accounting_unavailable: bool,
    #[source]
    cause: Arc<YachError>,
}

impl From<YachError> for PollError {
    fn from(error: YachError) -> Self {
        let accounting_unavailable = matches!(&error, YachError::Discuss(DiscussError::AccountingUnavailable));
        Self {
            message: error.to_string(),
            accounting_unavailable,
            cause: Arc::new(error),
        }
    }
}

/// A completed read, retaining the most recent successful value on failure.
#[derive(Clone)]
pub struct PollReading<T> {
    pub value: Option<T>,
    pub error: Option<PollError>,
    pub read_at_ms: i64,
}

/// Identifies a question and the type of its reply.
pub struct PollKey<T> {
    operation: String,
    discriminator: String,
    marker: PhantomData<fn() -> T>,
}

impl<T> fmt::Debug for PollKey<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PollKey")
            .field("operation", &self.operation)
            .field("discriminator", &self.discriminator)
            .finish()
    }
}

impl<T> PollKey<T> {
    pub fn new(operation: &str, discriminator: &str) -> Self {
        Self {
            operation: operation.to_owned(),
            discriminator: discriminator.to_owned(),
            marker: PhantomData,
        }
    }
}

impl<T> Clone for PollKey<T> {
    fn clone(&self) -> Self {
        Self::new(&self.operation, &self.discriminator)
    }
}
impl<T> PartialEq for PollKey<T> {
    fn eq(&self, other: &Self) -> bool {
        self.operation == other.operation && self.discriminator == other.discriminator
    }
}
impl<T> Eq for PollKey<T> {}
impl<T> Hash for PollKey<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.operation.hash(state);
        self.discriminator.hash(state);
    }
}

type Identity = (TypeId, String, String);

// Erasure is confined to the registry. TypeId is part of every identity and only the
// corresponding Entry<T> is inserted, so a lease never exposes an erased value.
struct Registry {
    entries: Mutex<HashMap<Identity, Arc<dyn Any + Send + Sync>>>,
    runtime: Handle,
    permits: Arc<Semaphore>,
    interval: Duration,
}

struct Entry<T> {
    state: Mutex<EntryState<T>>,
    revision: watch::Sender<u64>,
    request: watch::Sender<u64>,
}

struct EntryState<T> {
    leases: usize,
    reading: bool,
    dirty: bool,
    latest: Option<PollReading<T>>,
    task: Option<JoinHandle<()>>,
}

/// Shared poller using the application's backend runtime.
#[derive(Clone)]
pub struct Poller {
    inner: Arc<Registry>,
}

impl Poller {
    pub fn new(runtime: Handle) -> Self {
        Self::with_interval(runtime, POLL_INTERVAL)
    }

    fn with_interval(runtime: Handle, interval: Duration) -> Self {
        Self {
            inner: Arc::new(Registry {
                entries: Mutex::new(HashMap::new()),
                runtime,
                permits: Arc::new(Semaphore::new(MAX_CONCURRENT_READS)),
                interval,
            }),
        }
    }

    /// Registers interest and requests a fresh read, sharing any read already in flight.
    pub fn register<T: Clone + Send + Sync + 'static>(&self, key: PollKey<T>, read: PollRead<T>) -> PollLease<T> {
        let identity = (TypeId::of::<T>(), key.operation, key.discriminator);
        let mut entries = self
            .inner
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = if let Some(existing) = entries.get(&identity) {
            let entry = existing
                .clone()
                .downcast::<Entry<T>>()
                .expect("poll key type matches entry");
            {
                let mut state = entry.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.leases += 1;
                if !state.reading {
                    state.reading = true;
                    entry
                        .request
                        .send_modify(|revision| *revision = revision.wrapping_add(1));
                }
            }
            entry
        } else {
            let (revision, _) = watch::channel(0);
            let (request, receiver) = watch::channel(0);
            let entry = Arc::new(Entry {
                state: Mutex::new(EntryState {
                    leases: 1,
                    reading: true,
                    dirty: false,
                    latest: None,
                    task: None,
                }),
                revision,
                request,
            });
            let task = self.inner.runtime.spawn(run(
                Arc::clone(&entry),
                read,
                receiver,
                Arc::clone(&self.inner.permits),
                self.inner.interval,
            ));
            entry
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .task = Some(task);
            entries.insert(identity.clone(), entry.clone());
            entry
        };
        PollLease {
            entry,
            registry: Arc::clone(&self.inner),
            identity,
        }
    }
}

async fn run<T: Clone + Send + Sync + 'static>(
    entry: Arc<Entry<T>>,
    read: PollRead<T>,
    mut requests: watch::Receiver<u64>,
    permits: Arc<Semaphore>,
    interval: Duration,
) {
    loop {
        let deadline = tokio::time::Instant::now() + interval;
        let Ok(permit) = permits.acquire().await else { return };
        let result = read().await;
        drop(permit);
        let again = {
            let mut state = entry.state.lock().unwrap_or_else(PoisonError::into_inner);
            let value = match result.as_ref() {
                Ok(value) => Some(value.clone()),
                Err(_) => state
                    .latest
                    .as_ref()
                    .and_then(|reading| reading.value.clone()),
            };
            let read_at_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
                .unwrap_or(0);
            state.latest = Some(PollReading {
                value,
                error: result.err(),
                read_at_ms,
            });
            let again = std::mem::take(&mut state.dirty);
            state.reading = again;
            entry
                .revision
                .send_modify(|revision| *revision = revision.wrapping_add(1));
            again
        };
        if again {
            continue;
        }
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                let mut state = entry.state.lock().unwrap_or_else(PoisonError::into_inner);
                if state.reading { requests.borrow_and_update(); }
                state.reading = true;
            }
            changed = requests.changed() => { if changed.is_err() { return; } }
        }
    }
}

/// Retains one visible interest in a key. Dropping the last lease stops its task.
pub struct PollLease<T> {
    entry: Arc<Entry<T>>,
    registry: Arc<Registry>,
    identity: Identity,
}

impl<T> PollLease<T> {
    /// Requests a read after any read already in flight, coalescing concurrent refreshes.
    pub fn refresh(&self) {
        let mut state = self
            .entry
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.reading {
            state.dirty = true;
        } else {
            state.reading = true;
            self.entry
                .request
                .send_modify(|revision| *revision = revision.wrapping_add(1));
        }
    }
}

impl<T: Clone> PollLease<T> {
    pub fn latest(&self) -> Option<PollReading<T>> {
        self.entry
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .latest
            .clone()
    }
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.entry.revision.subscribe()
    }
}

impl<T> Drop for PollLease<T> {
    fn drop(&mut self) {
        let mut entries = self
            .registry
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut state = self
            .entry
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.leases -= 1;
        if state.leases == 0 {
            if let Some(task) = state.task.take() {
                task.abort();
            }
            entries.remove(&self.identity);
        }
    }
}

/// Current observed allowance, shared by reports and chat.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentAllowanceReply {
    pub entries: Vec<DiscussAllowanceProjection>,
}

/// The shared current allowance question.
pub fn current_allowance_key() -> PollKey<CurrentAllowanceReply> {
    PollKey::new("discuss.getCurrentAllowance", "")
}

/// Reads the existing observed allowance without refreshing the provider.
pub fn current_allowance_read(requests: BusRpcContext) -> PollRead<CurrentAllowanceReply> {
    discuss_read(requests, "discuss.getCurrentAllowance", || serde_json::json!({}))
}

/// Wraps an existing Discuss operation, parsing its reply before publishing it.
pub fn discuss_read<T: DeserializeOwned + Send + 'static>(
    requests: BusRpcContext,
    qualified_operation: &'static str,
    input: impl Fn() -> serde_json::Value + Send + Sync + 'static,
) -> PollRead<T> {
    let input = Arc::new(input);
    Arc::new(move || {
        let requests = requests.clone();
        let input = Arc::clone(&input);
        Box::pin(async move {
            let descriptor = discuss_operation_descriptors_with_root_error::<YachError>()
                .into_iter()
                .find(|descriptor| descriptor.qualified_operation == qualified_operation)
                .ok_or_else(|| {
                    poll_error(
                        DiscussError::UnsupportedCapability {
                            capability: qualified_operation.to_owned(),
                        }
                        .into(),
                    )
                })?;
            let output = (descriptor.dispatch)(requests, input())
                .await
                .map_err(poll_error)?;
            serde_json::from_value(output).map_err(|error| poll_error(DiscussError::from(error).into()))
        })
    })
}

fn poll_error(error: YachError) -> PollError {
    error.into()
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn poller(interval: Duration) -> Poller {
        Poller::with_interval(Handle::current(), interval)
    }

    async fn next<T: Clone>(lease: &PollLease<T>, receiver: &mut watch::Receiver<u64>) -> PollReading<T> {
        receiver.changed().await.unwrap();
        lease.latest().unwrap()
    }

    #[tokio::test]
    async fn registrations_share_an_inflight_read_and_idle_registration_reads_again() {
        let poller = poller(Duration::from_secs(60));
        let count = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(Semaphore::new(0));
        let read: PollRead<usize> = {
            let (count, gate) = (count.clone(), gate.clone());
            Arc::new(move || {
                let (count, gate) = (count.clone(), gate.clone());
                Box::pin(async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    gate.acquire().await.unwrap().forget();
                    Ok(7)
                })
            })
        };
        let first = poller.register(PollKey::new("shared", ""), read.clone());
        let mut changed = first.subscribe();
        let second = poller.register(PollKey::new("shared", ""), read.clone());
        gate.add_permits(1);
        assert_eq!(next(&first, &mut changed).await.value, Some(7));
        assert_eq!(second.latest().unwrap().value, Some(7));
        tokio::task::yield_now().await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let _third = poller.register(PollKey::new("shared", ""), read);
        gate.add_permits(1);
        next(&first, &mut changed).await;
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn refresh_during_read_runs_one_more_read() {
        let poller = poller(Duration::from_secs(60));
        let count = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(Semaphore::new(0));
        let read: PollRead<usize> = {
            let (count, gate) = (count.clone(), gate.clone());
            Arc::new(move || {
                let (count, gate) = (count.clone(), gate.clone());
                Box::pin(async move {
                    let n = count.fetch_add(1, Ordering::SeqCst) + 1;
                    gate.acquire().await.unwrap().forget();
                    Ok(n)
                })
            })
        };
        let lease = poller.register(PollKey::new("refresh", ""), read);
        let mut changed = lease.subscribe();
        lease.refresh();
        lease.refresh();
        gate.add_permits(1);
        assert_eq!(next(&lease, &mut changed).await.value, Some(1));
        gate.add_permits(1);
        assert_eq!(next(&lease, &mut changed).await.value, Some(2));
        tokio::task::yield_now().await;
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn last_lease_stops_periodic_reads() {
        let poller = poller(Duration::from_millis(10));
        let count = Arc::new(AtomicUsize::new(0));
        let read: PollRead<usize> = {
            let count = count.clone();
            Arc::new(move || {
                let count = count.clone();
                Box::pin(async move { Ok(count.fetch_add(1, Ordering::SeqCst)) })
            })
        };
        let lease = poller.register(PollKey::new("stop", ""), read);
        let mut changed = lease.subscribe();
        next(&lease, &mut changed).await;
        drop(lease);
        let before = count.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(count.load(Ordering::SeqCst), before);
    }

    #[tokio::test]
    async fn failed_read_retains_the_previous_value() {
        let poller = poller(Duration::from_millis(10));
        let count = Arc::new(AtomicUsize::new(0));
        let read: PollRead<usize> = Arc::new(move || {
            let count = count.clone();
            Box::pin(async move {
                if count.fetch_add(1, Ordering::SeqCst) == 0 {
                    Ok(42)
                } else {
                    Err(PollError::from(YachError::Discuss(DiscussError::AccountingUnavailable)))
                }
            })
        });
        let lease = poller.register(PollKey::new("error", ""), read);
        let mut changed = lease.subscribe();
        assert_eq!(next(&lease, &mut changed).await.value, Some(42));
        let failed = next(&lease, &mut changed).await;
        assert_eq!(failed.value, Some(42));
        assert!(failed.error.unwrap().accounting_unavailable);
    }

    #[tokio::test]
    async fn typed_failures_survive_polling() {
        let poller = poller(Duration::from_secs(60));
        let count = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(Semaphore::new(0));
        let read: PollRead<()> = {
            let gate = gate.clone();
            Arc::new(move || {
                let (count, gate) = (count.clone(), gate.clone());
                Box::pin(async move {
                    gate.acquire().await.unwrap().forget();
                    let error = if count.fetch_add(1, Ordering::SeqCst) == 0 {
                        YachError::Io(io::Error::other("accounting unavailable"))
                    } else {
                        YachError::ConfigServiceUnavailable
                    };
                    Err(error.into())
                })
            })
        };
        let lease = poller.register(PollKey::new("typed-errors", ""), read);
        let mut changed = lease.subscribe();
        gate.add_permits(1);
        let first = next(&lease, &mut changed).await.error.unwrap();
        assert!(!first.accounting_unavailable);
        assert!(matches!(
            first
                .source()
                .unwrap()
                .downcast_ref::<Arc<YachError>>()
                .map(Arc::as_ref),
            Some(YachError::Io(_))
        ));
        assert_eq!(first.message, "accounting unavailable");
        lease.refresh();
        gate.add_permits(1);
        let second = next(&lease, &mut changed).await.error.unwrap();
        assert!(!second.accounting_unavailable);
        assert!(matches!(
            second
                .source()
                .unwrap()
                .downcast_ref::<Arc<YachError>>()
                .map(Arc::as_ref),
            Some(YachError::ConfigServiceUnavailable)
        ));
        assert!(matches!(
            first
                .clone()
                .source()
                .unwrap()
                .downcast_ref::<Arc<YachError>>()
                .map(Arc::as_ref),
            Some(YachError::Io(_))
        ));
    }

    #[tokio::test]
    async fn distinct_reply_types_never_share() {
        let poller = poller(Duration::from_secs(60));
        let a = poller.register(PollKey::new("same", ""), Arc::new(|| Box::pin(async { Ok(3_u32) })));
        let b = poller.register(
            PollKey::new("same", ""),
            Arc::new(|| Box::pin(async { Ok("three".to_owned()) })),
        );
        let (mut ar, mut br) = (a.subscribe(), b.subscribe());
        assert_eq!(next(&a, &mut ar).await.value, Some(3));
        assert_eq!(next(&b, &mut br).await.value.as_deref(), Some("three"));
    }

    #[tokio::test]
    async fn concurrency_is_bounded_and_waiters_are_served() {
        let poller = poller(Duration::from_secs(60));
        let active = Arc::new(AtomicUsize::new(0));
        let max = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(Semaphore::new(0));
        let started = Arc::new(Semaphore::new(0));
        let read: PollRead<()> = {
            let (active, max, gate, started) = (active.clone(), max.clone(), gate.clone(), started.clone());
            Arc::new(move || {
                let (active, max, gate, started) = (active.clone(), max.clone(), gate.clone(), started.clone());
                Box::pin(async move {
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    max.fetch_max(now, Ordering::SeqCst);
                    started.add_permits(1);
                    gate.acquire().await.unwrap().forget();
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
            })
        };
        let leases: Vec<_> = (0..MAX_CONCURRENT_READS + 2)
            .map(|i| poller.register(PollKey::new("cap", &i.to_string()), read.clone()))
            .collect();
        let mut receivers: Vec<_> = leases.iter().map(PollLease::subscribe).collect();
        for _ in 0..MAX_CONCURRENT_READS {
            started.acquire().await.unwrap().forget();
        }
        assert_eq!(active.load(Ordering::SeqCst), MAX_CONCURRENT_READS);
        gate.add_permits(leases.len());
        for (lease, receiver) in leases.iter().zip(&mut receivers) {
            next(lease, receiver).await;
        }
        assert!(max.load(Ordering::SeqCst) <= MAX_CONCURRENT_READS);
    }
}
