//! Read-only Workshop machine rows, held under the host's Machine unit.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;

use aves::machine::MachineStatus;
use aves::machine::messages::{ReadMachineStatusInput, machine_operation_descriptors_with_root_error};
use hades::utils::error::YachError;
use hermes::{BusError, Call, CallError, CallSuccess, Held, HostBinding, Operations, PipeClient, Scope, Store};
use slint::{ComponentHandle, ModelRc};

use crate::common::{HostReason, HostStatus, Rows};
use crate::shell::{Interaction, bus_status, call_status, reshow};
use crate::workshop::Workshop;
use crate::{MobileApp, MobileLabels, MobileRow, StateMark, WorkshopMachinesActions};

#[derive(serde::Deserialize)]
struct MachineAnswer {
    status: MachineStatus,
    #[serde(default)]
    names: BTreeMap<String, String>,
}

fn operations() -> Operations {
    machine_operation_descriptors_with_root_error::<YachError>()
}

pub(crate) struct MachineResult {
    answer: Result<MachineAnswer, HostStatus>,
}

impl MachineResult {
    pub(crate) fn name(&self, id: &str) -> Option<&str> {
        let answer = self.answer.as_ref().ok()?;
        let name = if answer
            .status
            .transport_identity
            .to_string()
            .eq_ignore_ascii_case(id)
        {
            &answer.status.inventory.local.name
        } else {
            answer.names.get(&id.to_ascii_lowercase())?
        };
        (!name.trim().is_empty()).then_some(name.as_str())
    }
}

pub(crate) fn held(store: &Store, binding: &HostBinding) -> Option<Arc<MachineResult>> {
    let (scope, id, detail) = key(binding);
    store.held::<MachineResult>(scope, &id, &detail)
}

fn key(binding: &HostBinding) -> (Scope, String, String) {
    (
        Scope::Global,
        "machine".to_owned(),
        [
            "named-status/",
            &binding.host.to_string(),
            "/",
            &binding.generation.to_string(),
        ]
        .concat(),
    )
}

fn call_answer(result: Result<CallSuccess, CallError>) -> Result<MachineAnswer, HostStatus> {
    match result {
        Ok(CallSuccess::NamedMachines { status, names }) => Ok(MachineAnswer { status, names }),
        Ok(_) => Err(HostStatus::ErrorWithRetry(HostReason::HostError)),
        Err(error) => Err(call_status(Err(error))),
    }
}

/// Retains the Slint row model across host snapshots.
#[derive(Default)]
pub(crate) struct WorkshopMachines {
    rows: Rows<String, MobileRow>,
}

impl WorkshopMachines {
    /// Draw only the host-authorized answer, and mark only the proven host active.
    pub(crate) fn model(
        &mut self,
        app: &MobileApp,
        store: Option<&Store>,
        binding: Option<&HostBinding>,
    ) -> (HostStatus, ModelRc<MobileRow>) {
        let user = store.and_then(Store::user_state);
        let access = match &user {
            Some(Err(())) => HostStatus::Unavailable(HostReason::HostError),
            _ => Workshop::destination(
                user.as_ref()
                    .and_then(|value| value.as_ref().ok())
                    .map(AsRef::as_ref),
                true,
            ),
        };
        if access != HostStatus::Populated {
            return (access, self.rows.set(Vec::new()));
        }
        let Some(store) = store else {
            return (HostStatus::Loading, self.rows.set(Vec::new()));
        };
        let Some(binding) = binding else {
            return (
                HostStatus::Unavailable(HostReason::StaleGeneration),
                self.rows.set(Vec::new()),
            );
        };
        let Some(result) = held(store, binding) else {
            return (HostStatus::Loading, self.rows.set(Vec::new()));
        };
        let answer = match &result.answer {
            Ok(answer) => answer,
            Err(status) => return (*status, self.rows.set(Vec::new())),
        };
        let labels = app.global::<MobileLabels>();
        let machine = &answer.status;
        let connected = binding.host == machine.transport_identity;
        let row = |name: String, active: bool| MobileRow {
            title: name.into(),
            detail: if active {
                labels.get_machine_connected()
            } else {
                labels.get_machine_reachability_unknown()
            },
            mark: if active { StateMark::Active } else { StateMark::Waiting },
            opens: false,
        };
        let mut rows = vec![(
            machine.inventory.local.machine_key.clone(),
            row(machine.inventory.local.name.clone(), connected),
        )];
        rows.extend(
            machine
                .peers
                .admitted_remote_machines
                .iter()
                .map(|key| (key.clone(), row(peer_name(key, &answer.names), false))),
        );
        (HostStatus::Populated, self.rows.set(rows))
    }
}

fn peer_name(key: &str, names: &BTreeMap<String, String>) -> String {
    names
        .get(&key.to_ascii_lowercase())
        .filter(|name| !name.is_empty())
        .cloned()
        .unwrap_or_else(|| key.to_owned())
}

async fn ask_machines(
    store: &Store,
    key: (Scope, String, String),
    read: impl Future<Output = Result<MachineResult, Option<BusError>>> + Send + 'static,
) -> Result<Arc<MachineResult>, Option<BusError>> {
    Held::read_by(key, read).ask(store).await
}

/// Ask again on open or a Machine broadcast; the store coalesces and retains the answer.
pub(crate) async fn refresh(client: &PipeClient, store: &Store, binding: &HostBinding) -> HostStatus {
    let user = store.user_state();
    let access = match &user {
        Some(Err(())) => HostStatus::Unavailable(HostReason::HostError),
        _ => Workshop::destination(
            user.as_ref()
                .and_then(|value| value.as_ref().ok())
                .map(AsRef::as_ref),
            true,
        ),
    };
    if access != HostStatus::Populated {
        return access;
    }
    refresh_names(client, store, binding).await
}

/// Share the host's authorized machine names across Builds and Workshop.
pub(crate) async fn refresh_names(client: &PipeClient, store: &Store, binding: &HostBinding) -> HostStatus {
    if client.proven_binding().as_ref() != Some(binding) {
        return HostStatus::Unavailable(HostReason::StaleGeneration);
    }
    let (scope, id, detail) = key(binding);
    let read_client = client.clone();
    let expected = binding.clone();
    let read = async move {
        if read_client.proven_binding().as_ref() != Some(&expected) {
            return Err(None);
        }
        let result = match read_client.request(Call::ReadNamedMachines {}).await {
            Err(CallError::Unsupported) => match read_client.host() {
                Some(host) => host
                    .call(operations(), "readMachineStatus", ReadMachineStatusInput {})
                    .await
                    .map_err(|error| bus_status(Err(error))),
                None => Err(HostStatus::ErrorWithRetry(HostReason::TransportUnavailable)),
            },
            result => call_answer(result),
        };
        if read_client.proven_binding().as_ref() != Some(&expected) {
            return Err(None);
        }
        Ok(MachineResult { answer: result })
    };
    let result = ask_machines(store, (scope, id, detail), read).await;
    if client.proven_binding().as_ref() != Some(binding) {
        return HostStatus::Unavailable(HostReason::StaleGeneration);
    }
    match result {
        Ok(result) => match &result.answer {
            Ok(_) => HostStatus::Populated,
            Err(status) => *status,
        },
        Err(_) => HostStatus::ErrorWithRetry(HostReason::HostError),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use aves::{auth::Jwt, bus::BusRpcContext};
    use hermes::{CallError, Scope, Store};
    use tokio::runtime::Handle;
    use tokio::sync::{broadcast, mpsc};

    use super::{MachineResult, ask_machines, call_answer, peer_name};
    use crate::common::{HostReason, HostStatus};

    #[test]
    fn peer_names_use_saved_name_or_identity() {
        let names = BTreeMap::from([("abc".to_owned(), "Laptop".to_owned())]);
        assert_eq!(peer_name("ABC", &names), "Laptop");
        assert_eq!(peer_name("DEF", &names), "DEF");
    }

    #[test]
    fn named_machine_unknown_outcome_is_not_retryable() {
        assert!(matches!(
            call_answer(Err(CallError::OutcomeUnknown)),
            Err(HostStatus::OutcomeUnknown)
        ));
        assert!(matches!(
            call_answer(Err(CallError::NotAuthorized)),
            Err(HostStatus::ErrorWithRetry(HostReason::NotAuthorized))
        ));
    }

    #[tokio::test]
    async fn fresh_unknown_is_held_until_store_marks_it_stale() {
        let (sender, _bus) = mpsc::channel(8);
        let (_events, receiver) = broadcast::channel(8);
        let store = Store::start(
            BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned())),
            Handle::current(),
            receiver,
            None,
        );
        let key = (Scope::Global, "machine".to_owned(), "test".to_owned());
        let reads = Arc::new(AtomicUsize::new(0));
        for expected in [1, 1, 2] {
            if expected == 2 {
                store.invalidate(Scope::Global, "machine");
            }
            let reads = Arc::clone(&reads);
            let count = Arc::clone(&reads);
            let result = ask_machines(&store, key.clone(), async move {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(MachineResult {
                    answer: Err(HostStatus::OutcomeUnknown),
                })
            })
            .await
            .unwrap();
            assert!(matches!(result.answer, Err(HostStatus::OutcomeUnknown)));
            assert_eq!(reads.load(Ordering::SeqCst), expected);
        }
    }
}

/// Bind the retry action, capturing the proven host anew on each tap.
pub(crate) fn bind(app: &MobileApp, interaction: &Interaction) {
    let weak = app.as_weak();
    let interaction = interaction.clone();
    app.global::<WorkshopMachinesActions>().on_retry(move || {
        let Some(client) = interaction.client() else { return };
        let Some(binding) = client.proven_binding() else { return };
        let Some(store) = client.store() else { return };
        let (scope, id, detail) = key(&binding);
        if !store
            .held::<MachineResult>(scope, &id, &detail)
            .is_some_and(|result| matches!(result.answer, Err(HostStatus::ErrorWithRetry(_))))
        {
            return;
        }
        store.invalidate(scope, &id);
        let weak = weak.clone();
        interaction.runtime.spawn(async move {
            let _status = refresh(&client, &store, &binding).await;
            if client.proven_binding().as_ref() != Some(&binding) {
                return;
            }
            let _ = weak.upgrade_in_event_loop(|app| reshow(&app));
        });
    });
}
