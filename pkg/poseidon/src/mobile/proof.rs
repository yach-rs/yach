//! Phone-side proof of the pinned host's bus and peer pipe.

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use aves::auth::MachineIssuerId;
use aves::machine::messages::{
    MachineStatusOutput, ReadMachineStatusInput, dispatch_read_machine_status,
    machine_operation_descriptors_with_root_error,
};
use aves::machine::{MachinePeerService, call_remote_operation_with};
use hades::app::YachBackend;
use hades::enclave::ReadCertificateHistoryInput;
use hades::user::{GetUserStateInput, dispatch_get_user_state};
use hades::utils::error::YachError;
use hades::utils::pair::read_paired_host;
use hermes::{PipeBridge, PipeError};
use tokio::time::{sleep, timeout};

const ATTEMPTS: usize = 8;
const CHECK_BOUND: Duration = Duration::from_secs(10);
const BACKOFF: Duration = Duration::from_secs(2);

/// Progress and terminal outcomes for the mobile controller.
#[derive(Clone, Debug)]
pub(crate) enum ProofEvent {
    CheckingBus,
    WaitingForHostConfirmation,
    WaitingForPipe,
    AdoptionRequired(MachineIssuerId),
    Succeeded(String),
    Failed(ProofFailure),
}

/// Failures which require a manual retry or a corrected host record.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ProofFailure {
    HostRecord,
    Unavailable,
    Protocol,
}

#[derive(Clone, Copy)]
pub(super) enum Admission {
    Admitted,
    Waiting,
    NotBound,
    Unavailable,
}

trait ProofServices {
    fn admission(&self, host: &MachineIssuerId) -> impl Future<Output = Admission> + Send;
    fn bus(&self, host: &MachineIssuerId) -> impl Future<Output = Option<String>> + Send;
    fn ping_and_receipt(&self, host: &MachineIssuerId) -> impl Future<Output = Result<(), PipeError>> + Send;
}

struct LiveProof<'a> {
    backend: &'a YachBackend,
    pipe: &'a PipeBridge,
}

impl ProofServices for LiveProof<'_> {
    async fn admission(&self, host: &MachineIssuerId) -> Admission {
        admission(self.backend, host).await
    }

    async fn bus(&self, host: &MachineIssuerId) -> Option<String> {
        check_bus(self.backend, host).await
    }

    async fn ping_and_receipt(&self, host: &MachineIssuerId) -> Result<(), PipeError> {
        let previous = self.pipe.connection(host);
        if previous.is_some() {
            match self.prove_pipe(host).await {
                Ok(()) => return Ok(()),
                Err(PipeError::InvalidFrame) => return Err(PipeError::InvalidFrame),
                Err(PipeError::NotReady | PipeError::Timeout) => {}
            }
        }
        let machine = self
            .backend
            .machine_peer_services()
            .ok_or(PipeError::NotReady)?;
        timeout(CHECK_BOUND, machine.redial(host))
            .await
            .map_err(|_| PipeError::Timeout)?
            .map_err(|error| {
                tracing::warn!(%host, %error, "Could not redial paired machine");
                PipeError::NotReady
            })?;
        self.pipe
            .wait_ready(host, previous.as_ref(), CHECK_BOUND)
            .await?;
        self.prove_pipe(host).await
    }
}

impl LiveProof<'_> {
    async fn prove_pipe(&self, host: &MachineIssuerId) -> Result<(), PipeError> {
        let attempt = self.pipe.ping(host, CHECK_BOUND).await?;
        match timeout(CHECK_BOUND, attempt.confirm()).await {
            Ok(result) => result,
            Err(_) => Err(PipeError::Timeout),
        }
    }
}

/// Runs one bounded proof cycle; calling again starts a fresh manual retry.
pub(crate) async fn prove(backend: &YachBackend, data_dir: &Path, pipe: &PipeBridge, mut emit: impl FnMut(ProofEvent)) {
    let host = match read_paired_host(data_dir) {
        Ok(host) => host,
        _ => {
            emit(ProofEvent::Failed(ProofFailure::HostRecord));
            return;
        }
    };
    prove_host(&LiveProof { backend, pipe }, host, ATTEMPTS, BACKOFF, &mut emit).await;
}

async fn prove_host(
    services: &impl ProofServices,
    host: Option<MachineIssuerId>,
    attempts: usize,
    backoff: Duration,
    emit: &mut impl FnMut(ProofEvent),
) {
    let Some(host) = host else {
        emit(ProofEvent::Failed(ProofFailure::HostRecord));
        return;
    };
    for index in 0..attempts {
        match timeout(CHECK_BOUND, services.admission(&host)).await {
            Ok(Admission::NotBound) => {
                emit(ProofEvent::AdoptionRequired(host));
                return;
            }
            Ok(Admission::Admitted) => {
                emit(ProofEvent::CheckingBus);
                if let Ok(Some(name)) = timeout(CHECK_BOUND, services.bus(&host)).await {
                    emit(ProofEvent::WaitingForPipe);
                    match services.ping_and_receipt(&host).await {
                        Ok(()) => {
                            emit(ProofEvent::Succeeded(name));
                            return;
                        }
                        Err(PipeError::InvalidFrame) => {
                            emit(ProofEvent::Failed(ProofFailure::Protocol));
                            return;
                        }
                        Err(PipeError::NotReady | PipeError::Timeout) => {}
                    }
                } else {
                    emit(ProofEvent::WaitingForHostConfirmation);
                }
            }
            Ok(Admission::Waiting) | Ok(Admission::Unavailable) | Err(_) => {
                emit(ProofEvent::WaitingForHostConfirmation);
            }
        }
        if index + 1 < attempts {
            sleep(backoff).await;
        }
    }
    emit(ProofEvent::Failed(ProofFailure::Unavailable));
}

pub(super) async fn admission(backend: &YachBackend, host: &MachineIssuerId) -> Admission {
    let context = backend.harness_connection().bus_requests;
    let Ok(user) = dispatch_get_user_state(&context, GetUserStateInput {}).await else {
        return Admission::Unavailable;
    };
    let user_id = match require_identity(user.state.public_id) {
        Ok(user_id) => user_id,
        Err(admission) => return admission,
    };
    let Ok(history) = backend
        .enclave_management_service()
        .read_certificate_history(ReadCertificateHistoryInput { user_id })
        .await
    else {
        return Admission::Unavailable;
    };
    let host_key = host.to_string();
    if !history
        .bundle
        .bindings
        .iter()
        .any(|binding| &binding.body.machine_key.0 == host.public_key().as_bytes())
    {
        return Admission::NotBound;
    }
    let Ok(machine) = dispatch_read_machine_status(&context, ReadMachineStatusInput {}).await else {
        return Admission::Unavailable;
    };
    if machine.status.transport_identity.to_string() != host_key
        && machine
            .status
            .peers
            .admitted_remote_machines
            .iter()
            .any(|peer| peer == &host_key)
    {
        Admission::Admitted
    } else {
        Admission::Waiting
    }
}

fn require_identity<T>(identity: Option<T>) -> Result<T, Admission> {
    identity.ok_or(Admission::NotBound)
}

async fn check_bus(backend: &YachBackend, host: &MachineIssuerId) -> Option<String> {
    let machine = backend.machine_peer_services()?;
    let owner = backend.pairing_owner()?;
    if !machine.connectivity.is_enabled() {
        return None;
    }
    let operations = machine_operation_descriptors_with_root_error::<YachError>();
    let operation = operations
        .iter()
        .find(|operation| operation.operation == "readMachineStatus")?;
    let (endpoint, _) = machine.transport().await;
    let response = call_remote_operation_with(
        &endpoint,
        &owner,
        &backend.auth_sudo_service(),
        host.clone(),
        operation.qualified_operation.to_owned(),
        serde_json::json!({}),
    )
    .await
    .ok()?;
    // A missing display name must not turn a successful legacy proof into a failure.
    let name = serde_json::from_value::<MachineStatusOutput>(response)
        .ok()
        .filter(|answer| &answer.status.transport_identity == host)
        .map(|answer| answer.status.inventory.local.name)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| host.to_string());
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Mock {
        admission: Admission,
        bus: bool,
        pong: bool,
        calls: Mutex<Vec<&'static str>>,
    }

    impl ProofServices for Mock {
        async fn admission(&self, _: &MachineIssuerId) -> Admission {
            self.calls.lock().unwrap().push("admission");
            self.admission
        }
        async fn bus(&self, _: &MachineIssuerId) -> Option<String> {
            self.calls.lock().unwrap().push("bus");
            self.bus.then(|| "Desktop".to_owned())
        }
        async fn ping_and_receipt(&self, _: &MachineIssuerId) -> Result<(), PipeError> {
            self.calls.lock().unwrap().push("ping");
            if !self.pong {
                return Err(PipeError::Timeout);
            }
            self.calls.lock().unwrap().push("receipt");
            Ok(())
        }
    }

    fn mock(admission: Admission, bus: bool, pong: bool) -> Mock {
        Mock {
            admission,
            bus,
            pong,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn host() -> MachineIssuerId {
        "0000000000000000000000000000000000000000000000000000000000000000"
            .parse()
            .unwrap()
    }

    async fn run(mock: &Mock, host: Option<MachineIssuerId>) -> Vec<ProofEvent> {
        let mut events = Vec::new();
        prove_host(mock, host, 2, Duration::ZERO, &mut |event| events.push(event)).await;
        events
    }

    #[tokio::test]
    async fn missing_host_never_contacts_peer() {
        let services = mock(Admission::Admitted, true, true);
        let events = run(&services, None).await;
        assert!(matches!(
            events.as_slice(),
            [ProofEvent::Failed(ProofFailure::HostRecord)]
        ));
        assert!(services.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn failed_bus_waits_and_never_pings() {
        let services = mock(Admission::Admitted, false, true);
        let events = run(&services, Some(host())).await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ProofEvent::WaitingForHostConfirmation))
        );
        assert!(matches!(
            events.last(),
            Some(ProofEvent::Failed(ProofFailure::Unavailable))
        ));
        assert!(!services.calls.lock().unwrap().contains(&"ping"));
    }

    #[tokio::test]
    async fn unavailable_admission_waits_before_exhaustion() {
        for admission in [Admission::Waiting, Admission::Unavailable] {
            let services = mock(admission, true, true);
            let events = run(&services, Some(host())).await;
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, ProofEvent::WaitingForHostConfirmation))
            );
            assert!(matches!(
                events.last(),
                Some(ProofEvent::Failed(ProofFailure::Unavailable))
            ));
            assert!(!services.calls.lock().unwrap().contains(&"ping"));
        }
    }

    #[tokio::test]
    async fn receipt_follows_bus_and_matching_pong_only() {
        let services = mock(Admission::Admitted, true, true);
        let events = run(&services, Some(host())).await;
        assert!(matches!(events.last(), Some(ProofEvent::Succeeded(name)) if name == "Desktop"));
        assert_eq!(*services.calls.lock().unwrap(), ["admission", "bus", "ping", "receipt"]);

        let services = mock(Admission::Admitted, true, false);
        let events = run(&services, Some(host())).await;
        assert!(matches!(
            events.last(),
            Some(ProofEvent::Failed(ProofFailure::Unavailable))
        ));
        assert!(!services.calls.lock().unwrap().contains(&"receipt"));
    }

    #[tokio::test]
    async fn unbound_host_requests_adoption_without_bus() {
        let services = mock(Admission::NotBound, true, true);
        let events = run(&services, Some(host())).await;
        assert!(matches!(events.as_slice(), [ProofEvent::AdoptionRequired(_)]));
        assert_eq!(*services.calls.lock().unwrap(), ["admission"]);
    }

    #[tokio::test]
    async fn rootless_user_requests_adoption_without_bus_or_ping() {
        let services = mock(require_identity(None::<()>).unwrap_err(), true, true);
        let events = run(&services, Some(host())).await;
        assert!(matches!(events.as_slice(), [ProofEvent::AdoptionRequired(_)]));
        assert_eq!(*services.calls.lock().unwrap(), ["admission"]);
    }
}
