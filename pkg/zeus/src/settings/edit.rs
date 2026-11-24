use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    runtime::Handle,
    sync::{mpsc, watch},
};

use aves::{
    bus::BusRpcContext,
    config::{
        ConfigError, GetConfigSectionInput, SaveConfigSectionInput, dispatch_get_config_section,
        dispatch_save_config_section,
    },
};

use hades::utils::error::YachError;

pub(super) type SaveFuture = Pin<Box<dyn Future<Output = Result<(), YachError>> + Send>>;
type SaveOperation<T> = Arc<dyn Fn(T) -> SaveFuture + Send + Sync>;

#[derive(Clone, Copy)]
struct EditPolicy {
    trigger: CommitTrigger,
    behavior: ApplyBehavior,
}

/// Reads one owner-typed Config section through the existing Config bus operation.
pub(super) async fn read_section<T>(context: &BusRpcContext, section: &str) -> Result<T, YachError>
where
    T: DeserializeOwned,
{
    let response = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: section.to_owned(),
        },
    )
    .await?;
    serde_json::from_value(response.value)
        .map_err(ConfigError::from)
        .map_err(YachError::from)
}

/// Saves an owner-typed section through Config; the caller builds a complete typed value.
pub(super) fn save_section<T>(context: BusRpcContext, section: &'static str, value: T) -> SaveFuture
where
    T: Serialize + Send + 'static,
{
    Box::pin(async move {
        let value = serde_json::to_value(value)
            .map_err(ConfigError::from)
            .map_err(YachError::from)?;
        dispatch_save_config_section(
            &context,
            SaveConfigSectionInput {
                section: section.to_owned(),
                value,
            },
        )
        .await?;
        Ok(())
    })
}

/// Describes when the owning field commits validated input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CommitTrigger {
    /// Commit discrete values immediately after selection.
    Change,
    /// Commit completed text, number, or path input after focus leaves the field.
    Blur,
}

/// Describes what the owner can say about the value after a successful Config write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ApplyBehavior {
    /// A later owner watch update confirms the running value.
    Live,
}

/// Observable effective value, kept distinct from the persisted Config value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum EffectiveValue<T> {
    /// A value confirmed by the live owner.
    Live(T),
}

/// UI feedback state for one setting row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EditFeedback {
    /// No edit is currently awaiting a result.
    Idle,
    /// A validated value is queued or being persisted.
    Pending,
    /// The Config operation succeeded, but a live owner signal is still awaited.
    AwaitingRuntime,
    /// The value was saved, but runtime application is not observable or was rejected.
    SavedButNotReapplied,
    /// The live owner confirmed the saved value.
    AppliedLive,
    /// Config persistence failed; the attempted value remains available for retry.
    Failed,
}

/// Validity of the current completed field input, independent from an older save in flight.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum InputValidity {
    Valid,
    Invalid,
}

/// Read-only state consumed by a setting row for local feedback and retry.
#[derive(Clone, Debug)]
pub(super) struct EditSnapshot<T> {
    pub(super) persisted: T,
    pub(super) effective: EffectiveValue<T>,
    pub(super) attempted: Option<T>,
    pub(super) feedback: EditFeedback,
    pub(super) validity: InputValidity,
    pub(super) failure: Option<Arc<YachError>>,
}

impl<T> EditSnapshot<T> {
    fn new(persisted: T, effective: EffectiveValue<T>) -> Self {
        Self {
            persisted,
            effective,
            attempted: None,
            feedback: EditFeedback::Idle,
            validity: InputValidity::Valid,
            failure: None,
        }
    }
}

enum Command<T> {
    Commit(CommitTrigger, T),
    Invalid(CommitTrigger),
    Retry,
    External(T),
}

struct Queued<T> {
    value: T,
}

type SaveTask<T> = Pin<Box<dyn Future<Output = (Queued<T>, u64, Result<(), YachError>)> + Send>>;

/// Serializes a setting's typed Config saves and publishes UI state independently of views.
///
/// The supplied operation must use the owner's typed Config operation on the existing Tokio
/// runtime. The explicit runtime handle lets GPUI callers avoid running backend work on its
/// foreground executor. Dropping the view-side sender does not cancel an in-flight write.
pub(super) struct LiveEditController<T> {
    trigger: CommitTrigger,
    commands: mpsc::UnboundedSender<Command<T>>,
    snapshot: watch::Receiver<EditSnapshot<T>>,
}

impl<T> LiveEditController<T>
where
    T: Clone + PartialEq + Send + Sync + 'static,
{
    /// Starts the serialized owner task on the supplied Tokio runtime.
    pub(super) fn new(
        runtime: &Handle,
        initial: T,
        trigger: CommitTrigger,
        behavior: ApplyBehavior,
        save: impl Fn(T) -> SaveFuture + Send + Sync + 'static,
    ) -> Self {
        let effective = EffectiveValue::Live(initial.clone());
        let (commands, receiver) = mpsc::unbounded_channel();
        let (snapshot_tx, snapshot) = watch::channel(EditSnapshot::new(initial, effective));
        let save = Arc::new(save);
        runtime.spawn(run_edits(receiver, snapshot_tx, save, trigger, behavior));

        Self {
            trigger,
            commands,
            snapshot,
        }
    }

    /// Returns a receiver for setting-local state updates.
    pub(super) fn subscribe(&self) -> watch::Receiver<EditSnapshot<T>> {
        self.snapshot.clone()
    }

    /// Commits a caller-validated discrete selection; text drafts are never sent per keystroke.
    pub(super) fn on_change(&self, value: T) {
        self.submit(CommitTrigger::Change, value);
    }

    /// Commits a caller-validated text, number, or path value after focus leaves the field.
    pub(super) fn on_blur(&self, value: T) {
        self.submit(CommitTrigger::Blur, value);
    }

    /// Marks completed input invalid without dispatching a Config write.
    pub(super) fn invalid(&self) {
        let _ = self.commands.send(Command::Invalid(self.trigger));
    }

    /// Applies an external Config/watch update without overwriting a newer local edit.
    pub(super) fn external_update(&self, value: T) {
        let _ = self.commands.send(Command::External(value));
    }

    fn submit(&self, trigger: CommitTrigger, value: T) {
        if trigger == self.trigger {
            let _ = self.commands.send(Command::Commit(trigger, value));
        }
    }
}

impl<T> LiveEditController<T> {
    /// Retries the last failed validated value.
    pub(super) fn retry(&self) {
        let _ = self.commands.send(Command::Retry);
    }
}

async fn run_edits<T>(
    mut commands: mpsc::UnboundedReceiver<Command<T>>,
    snapshot_tx: watch::Sender<EditSnapshot<T>>,
    save: SaveOperation<T>,
    trigger: CommitTrigger,
    behavior: ApplyBehavior,
) where
    T: Clone + PartialEq + Send + Sync + 'static,
{
    let mut snapshot = snapshot_tx.borrow().clone();
    let mut active: Option<SaveTask<T>> = None;
    let mut active_value: Option<T> = None;
    let mut queued: Option<Queued<T>> = None;
    let mut closed = false;
    let mut external_revision = 0_u64;

    loop {
        let saving = active.is_some();
        tokio::select! {
            command = commands.recv(), if !closed => match command {
                Some(command) => {
                    handle_command(
                        command,
                        &mut snapshot,
                        &mut queued,
                        EditPolicy { trigger, behavior },
                        saving,
                        active_value.as_ref(),
                        &mut external_revision,
                    );
                    snapshot_tx.send_replace(snapshot.clone());
                }
                None => closed = true,
            },
            completed = wait_for_save(&mut active), if saving => {
                active = None;
                active_value = None;
                let (request, observed_external_revision, result) = completed;
                finish_save(
                    request,
                    result,
                    &mut snapshot,
                    &queued,
                    behavior,
                    observed_external_revision,
                    external_revision,
                );
                snapshot_tx.send_replace(snapshot.clone());
            }
            else => break,
        }

        if active.is_none() {
            if let Some(next) = queued.take() {
                active_value = Some(next.value.clone());
                start_save(&mut active, next, Arc::clone(&save), external_revision);
            } else if closed {
                break;
            }
        }
    }
}

fn handle_command<T>(
    command: Command<T>,
    snapshot: &mut EditSnapshot<T>,
    queued: &mut Option<Queued<T>>,
    policy: EditPolicy,
    saving: bool,
    active_value: Option<&T>,
    external_revision: &mut u64,
) where
    T: Clone + PartialEq,
{
    match command {
        Command::Commit(event, value) if event == policy.trigger => {
            if queued
                .as_ref()
                .is_some_and(|current| current.value == value)
            {
                snapshot.validity = InputValidity::Valid;
                return;
            }
            if active_value.is_some_and(|current| current == &value) {
                *queued = None;
                snapshot.attempted = Some(value);
                snapshot.failure = None;
                snapshot.feedback = EditFeedback::Pending;
                snapshot.validity = InputValidity::Valid;
                return;
            }
            if !saving && queued.is_none() && snapshot.persisted == value {
                snapshot.attempted = None;
                snapshot.validity = InputValidity::Valid;
                if snapshot.failure.is_none() {
                    snapshot.feedback = current_feedback(&snapshot.persisted, &snapshot.effective);
                }
                return;
            }
            snapshot.attempted = Some(value.clone());
            snapshot.failure = None;
            snapshot.feedback = EditFeedback::Pending;
            snapshot.validity = InputValidity::Valid;
            *queued = Some(Queued { value });
        }
        Command::Invalid(event) if event == policy.trigger => snapshot.validity = InputValidity::Invalid,
        Command::Retry if !saving && queued.is_none() => {
            if let Some(value) = snapshot.attempted.clone() {
                snapshot.feedback = EditFeedback::Pending;
                snapshot.failure = None;
                snapshot.validity = InputValidity::Valid;
                *queued = Some(Queued { value });
            }
        }
        Command::External(value) => {
            *external_revision = external_revision.wrapping_add(1);
            snapshot.persisted = value.clone();
            if policy.behavior == ApplyBehavior::Live {
                snapshot.effective = EffectiveValue::Live(value);
            }
            if !saving && queued.is_none() {
                snapshot.attempted = None;
                snapshot.failure = None;
                snapshot.feedback = EditFeedback::AppliedLive;
            }
        }
        Command::Commit(_, _) | Command::Invalid(_) | Command::Retry => {}
    }
}

fn finish_save<T>(
    request: Queued<T>,
    result: Result<(), YachError>,
    snapshot: &mut EditSnapshot<T>,
    queued: &Option<Queued<T>>,
    behavior: ApplyBehavior,
    observed_external_revision: u64,
    external_revision: u64,
) where
    T: Clone + PartialEq,
{
    match result {
        Ok(()) => {
            if observed_external_revision == external_revision || snapshot.persisted == request.value {
                snapshot.persisted = request.value.clone();
            }
            snapshot.failure = None;
            if queued.is_some() {
                snapshot.feedback = EditFeedback::Pending;
            } else {
                snapshot.attempted = None;
                snapshot.feedback = match behavior {
                    ApplyBehavior::Live if snapshot.effective == EffectiveValue::Live(request.value) => {
                        EditFeedback::AppliedLive
                    }
                    ApplyBehavior::Live => EditFeedback::AwaitingRuntime,
                };
            }
        }
        Err(error) if is_owner_update_failure(&error) => {
            if observed_external_revision == external_revision || snapshot.persisted == request.value {
                snapshot.persisted = request.value;
            }
            snapshot.failure = queued.is_none().then(|| Arc::new(error));
            if let Some(next) = queued {
                snapshot.attempted = Some(next.value.clone());
                snapshot.feedback = EditFeedback::Pending;
            } else {
                snapshot.feedback = EditFeedback::SavedButNotReapplied;
            }
        }
        Err(error) => {
            snapshot.failure = queued.is_none().then(|| Arc::new(error));
            if let Some(next) = queued {
                snapshot.attempted = Some(next.value.clone());
                snapshot.feedback = EditFeedback::Pending;
            } else {
                snapshot.feedback = EditFeedback::Failed;
            }
        }
    }
}

fn current_feedback<T: Clone + PartialEq>(persisted: &T, effective: &EffectiveValue<T>) -> EditFeedback {
    match effective {
        EffectiveValue::Live(value) if value == persisted => EditFeedback::AppliedLive,
        EffectiveValue::Live(_) => EditFeedback::AwaitingRuntime,
    }
}

fn start_save<T>(active: &mut Option<SaveTask<T>>, request: Queued<T>, save: SaveOperation<T>, external_revision: u64)
where
    T: Clone + Send + 'static,
{
    *active = Some(Box::pin(async move {
        let result = save(request.value.clone()).await;
        (request, external_revision, result)
    }));
}

async fn wait_for_save<T>(active: &mut Option<SaveTask<T>>) -> (Queued<T>, u64, Result<(), YachError>) {
    active
        .as_mut()
        .expect("save future is present when selected")
        .as_mut()
        .await
}

fn is_owner_update_failure(error: &YachError) -> bool {
    matches!(error, YachError::Config(ConfigError::OwnerUpdate { .. }))
}
