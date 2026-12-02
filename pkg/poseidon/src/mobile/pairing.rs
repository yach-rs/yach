//! Phone-side pairing, independent of presentation and process lifecycle.

use std::future::Future;
use std::io::Error as IoError;
use std::path::PathBuf;
use std::sync::Arc;

use aves::auth::{MachineIssuerId, PairingInvitation};
use aves::bus::SetPeerConnectivityInput;
use aves::messages::FirstContactInput;
use hades::app::YachBackend;
use hades::enclave::{ReadRootStateInput, RootStatus};
use hades::project::{ConfirmConnectionInput, ConnectionIntent, StagePairingAdoptionInput};
use hades::utils::error::YachError;
use hades::utils::pair::write_paired_host;
use thiserror::Error;

use super::labels;

/// A failure classified by the pairing step that produced it.
#[derive(Debug, Error)]
pub(super) enum PairingFailure {
    #[error("{}", labels::INVALID_INVITATION)]
    InvalidInvitation,
    #[error("{}", labels::PAIRING_FAILED)]
    RootRead(#[source] YachError),
    #[error("{}", labels::PAIRING_FAILED)]
    RootRequiresUnlock,
    #[error("{}", labels::PAIRING_FAILED)]
    Connectivity(#[source] YachError),
    #[error("{}", labels::PAIRING_FAILED)]
    FirstContact(#[source] YachError),
    #[error("{}", labels::PAIRING_FAILED)]
    Confirmation(#[source] YachError),
    #[error("{}", labels::PAIRING_FAILED)]
    HostRecord(#[source] IoError),
    #[error("{}", labels::PAIRING_FAILED)]
    Adoption(#[source] YachError),
}

impl PairingFailure {
    /// The text shown to the user: which step failed and the error it reported.
    pub(super) fn message(&self) -> String {
        let (step, error): (&str, &dyn std::fmt::Display) = match self {
            Self::InvalidInvitation => return labels::INVALID_INVITATION.to_owned(),
            Self::RootRequiresUnlock => return labels::ROOT_REQUIRES_UNLOCK.to_owned(),
            Self::RootRead(error) => (labels::STEP_ROOT, error),
            Self::Connectivity(error) => (labels::STEP_CONNECTIVITY, error),
            Self::FirstContact(error) => (labels::STEP_FIRST_CONTACT, error),
            Self::Confirmation(error) => (labels::STEP_CONFIRMATION, error),
            Self::HostRecord(error) => (labels::STEP_HOST_RECORD, error),
            Self::Adoption(error) => {
                let mut cause: &dyn std::error::Error = error;
                while let Some(source) = cause.source() {
                    cause = source;
                }
                return labels::pairing_step_failed(labels::STEP_ADOPTION, cause);
            }
        };
        labels::pairing_step_failed(step, error)
    }
}

/// Retains the current pairing step for retry when a later step fails.
#[derive(Debug)]
pub(super) enum PairingState {
    Idle,
    Candidate {
        peer: MachineIssuerId,
    },
    Confirmed {
        peer: MachineIssuerId,
        error: Option<PairingFailure>,
    },
    Pinned {
        peer: MachineIssuerId,
        error: Option<PairingFailure>,
    },
    AdoptionStaged,
    Failed(PairingFailure),
    Cancelled,
}

/// The controller owns this flow and performs departure after adoption is staged.
pub(super) struct LivePairing {
    backend: Arc<YachBackend>,
    data_dir: PathBuf,
}

pub(super) trait PairingServices {
    fn first_contact(&self, text: &str) -> impl Future<Output = Result<MachineIssuerId, PairingFailure>> + Send;
    fn check_root(&self) -> impl Future<Output = Result<(), PairingFailure>> + Send;
    fn confirm(&self, peer: MachineIssuerId) -> impl Future<Output = Result<(), PairingFailure>> + Send;
    fn pin(&self, peer: &MachineIssuerId) -> Result<(), PairingFailure>;
    fn adopt(&self, peer: MachineIssuerId) -> impl Future<Output = Result<(), PairingFailure>> + Send;
}

pub(super) struct PairingFlow<S = LivePairing> {
    services: S,
    state: PairingState,
    /// The error of a step that left the state unchanged, kept so the user sees why it stopped.
    last_failure: Option<PairingFailure>,
}

impl PairingFlow<LivePairing> {
    pub(super) fn new(backend: Arc<YachBackend>, data_dir: PathBuf) -> Self {
        Self {
            services: LivePairing { backend, data_dir },
            state: PairingState::Idle,
            last_failure: None,
        }
    }

    pub(super) fn resume(backend: Arc<YachBackend>, data_dir: PathBuf, peer: MachineIssuerId) -> Self {
        Self {
            services: LivePairing { backend, data_dir },
            state: PairingState::Pinned { peer, error: None },
            last_failure: None,
        }
    }
}

impl<S: PairingServices> PairingFlow<S> {
    #[cfg(test)]
    pub(super) fn candidate(services: S, peer: MachineIssuerId) -> Self {
        Self {
            services,
            state: PairingState::Candidate { peer },
            last_failure: None,
        }
    }

    pub(super) fn state(&self) -> &PairingState {
        &self.state
    }

    /// Why the flow stopped, if a step failed; `None` when nothing failed.
    pub(super) fn failure(&self) -> Option<&PairingFailure> {
        match &self.state {
            PairingState::Failed(error)
            | PairingState::Confirmed { error: Some(error), .. }
            | PairingState::Pinned { error: Some(error), .. } => Some(error),
            _ => self.last_failure.as_ref(),
        }
    }

    /// Authenticates the scanned host and waits indefinitely for the user's decision.
    pub(super) async fn accept(&mut self, text: &str) {
        if !matches!(
            self.state,
            PairingState::Idle | PairingState::Failed(_) | PairingState::Cancelled
        ) {
            return;
        }
        self.state = match self.services.first_contact(text).await {
            Ok(peer) => PairingState::Candidate { peer },
            Err(error) => PairingState::Failed(error),
        };
    }

    /// Confirm the candidate, or resume a previously confirmed step without reconfirming it.
    pub(super) async fn confirm_or_retry(&mut self) {
        let peer = match &self.state {
            PairingState::Candidate { peer } => {
                let peer = peer.clone();
                self.last_failure = None;
                if let Err(error) = self.services.check_root().await {
                    self.last_failure = Some(error);
                    self.state = PairingState::Candidate { peer };
                    return;
                }
                if let Err(error) = self.services.confirm(peer.clone()).await {
                    self.last_failure = Some(error);
                    self.state = PairingState::Candidate { peer };
                    return;
                }
                self.state = PairingState::Confirmed { peer, error: None };
                return;
            }
            PairingState::Confirmed { peer, .. } | PairingState::Pinned { peer, .. } => peer.clone(),
            _ => return,
        };
        if matches!(self.state, PairingState::Confirmed { .. }) {
            if let Err(error) = self.services.pin(&peer) {
                self.state = PairingState::Confirmed {
                    peer,
                    error: Some(error),
                };
                return;
            }
            self.state = PairingState::Pinned { peer, error: None };
            return;
        }
        self.state = match self.services.adopt(peer.clone()).await {
            Ok(()) => PairingState::AdoptionStaged,
            Err(error) => PairingState::Pinned {
                peer,
                error: Some(error),
            },
        };
    }

    /// Stop presenting this flow; previously completed pairing effects are not reversed.
    pub(super) fn cancel(&mut self) {
        if !matches!(self.state, PairingState::AdoptionStaged) {
            self.state = PairingState::Cancelled;
        }
    }
}

impl PairingServices for LivePairing {
    async fn first_contact(&self, text: &str) -> Result<MachineIssuerId, PairingFailure> {
        let invitation: PairingInvitation = text
            .trim()
            .parse()
            .map_err(|_| PairingFailure::InvalidInvitation)?;
        self.check_root().await?;
        self.backend
            .bus_sudo_service()
            .set_peer_connectivity(SetPeerConnectivityInput { enabled: true })
            .await
            .map_err(|error| PairingFailure::Connectivity(error.into()))?;
        let result = self
            .backend
            .auth_sudo_service()
            // Exchange identities immediately. Adoption checks desktop trust on a fresh connection.
            .first_contact(FirstContactInput {
                invitation,
                wait_for_confirmation: false,
            })
            .await
            .map_err(|error| PairingFailure::FirstContact(error.into()))?;
        Ok(result.peer)
    }

    async fn check_root(&self) -> Result<(), PairingFailure> {
        let root = self
            .backend
            .enclave_management_service()
            .read_root_state(ReadRootStateInput {})
            .await
            .map_err(|error| PairingFailure::RootRead(error.into()))?;
        if matches!(root.status, RootStatus::Plaintext { .. } | RootStatus::Locked { .. }) {
            return Err(PairingFailure::RootRequiresUnlock);
        }
        Ok(())
    }

    async fn confirm(&self, peer: MachineIssuerId) -> Result<(), PairingFailure> {
        self.backend
            .project_sudo_service()
            .confirm_connection(ConfirmConnectionInput {
                peer,
                intent: ConnectionIntent::SameUser,
            })
            .await
            .map_err(|error| PairingFailure::Confirmation(error.into()))?;
        Ok(())
    }

    fn pin(&self, peer: &MachineIssuerId) -> Result<(), PairingFailure> {
        write_paired_host(&self.data_dir, peer).map_err(PairingFailure::HostRecord)
    }

    async fn adopt(&self, peer: MachineIssuerId) -> Result<(), PairingFailure> {
        self.backend
            .project_sudo_service()
            .stage_pairing_adoption(StagePairingAdoptionInput { source_machine: peer })
            .await
            .map_err(|error| PairingFailure::Adoption(error.into()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Mock {
        peer: MachineIssuerId,
        calls: Mutex<Vec<&'static str>>,
        failures: Mutex<usize>,
    }

    impl PairingServices for Mock {
        async fn first_contact(&self, _: &str) -> Result<MachineIssuerId, PairingFailure> {
            self.calls.lock().unwrap().push("contact");
            Ok(self.peer.clone())
        }
        async fn check_root(&self) -> Result<(), PairingFailure> {
            Ok(())
        }
        async fn confirm(&self, _: MachineIssuerId) -> Result<(), PairingFailure> {
            self.calls.lock().unwrap().push("confirm");
            Ok(())
        }
        fn pin(&self, _: &MachineIssuerId) -> Result<(), PairingFailure> {
            self.calls.lock().unwrap().push("pin");
            Ok(())
        }
        async fn adopt(&self, _: MachineIssuerId) -> Result<(), PairingFailure> {
            self.calls.lock().unwrap().push("adopt");
            let mut failures = self.failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                Err(PairingFailure::Adoption(IoError::other("not ready").into()))
            } else {
                Ok(())
            }
        }
    }

    fn mock(failures: usize) -> Mock {
        Mock {
            peer: "0000000000000000000000000000000000000000000000000000000000000000"
                .parse()
                .unwrap(),
            calls: Mutex::new(Vec::new()),
            failures: Mutex::new(failures),
        }
    }

    #[tokio::test]
    async fn phone_first_retries_adoption_without_reconfirming() {
        let mut flow = PairingFlow {
            services: mock(1),
            state: PairingState::Idle,
            last_failure: None,
        };
        flow.accept("invitation").await;
        flow.confirm_or_retry().await;
        flow.confirm_or_retry().await;
        flow.confirm_or_retry().await;
        assert!(matches!(
            flow.state(),
            PairingState::Pinned {
                error: Some(PairingFailure::Adoption(_)),
                ..
            }
        ));
        flow.confirm_or_retry().await;
        assert!(matches!(flow.state(), PairingState::AdoptionStaged));
        assert_eq!(
            *flow.services.calls.lock().unwrap(),
            ["contact", "confirm", "pin", "adopt", "adopt"]
        );
    }

    #[tokio::test]
    async fn pinned_relaunch_resumes_only_adoption() {
        let services = mock(0);
        let peer = services.peer.clone();
        let mut flow = PairingFlow {
            services,
            state: PairingState::Pinned { peer, error: None },
            last_failure: None,
        };
        flow.confirm_or_retry().await;
        assert!(matches!(flow.state(), PairingState::AdoptionStaged));
        assert_eq!(*flow.services.calls.lock().unwrap(), ["adopt"]);
    }

    #[tokio::test]
    async fn cancelled_confirmation_does_not_advance() {
        let mut flow = PairingFlow {
            services: mock(0),
            state: PairingState::Idle,
            last_failure: None,
        };
        flow.accept("invitation").await;
        flow.confirm_or_retry().await;
        flow.cancel();
        flow.confirm_or_retry().await;
        assert!(matches!(flow.state(), PairingState::Cancelled));
        assert_eq!(*flow.services.calls.lock().unwrap(), ["contact", "confirm"]);
    }
}
