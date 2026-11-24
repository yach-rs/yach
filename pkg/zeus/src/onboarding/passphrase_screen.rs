//! First-touch and launch password step for the root custody key.
//!
//! The screen only collects text and emits events. Every root operation runs on the Tokio runtime
//! through the shell, so key derivation never touches the GPUI foreground executor.

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
    px,
};
use uuid::Uuid;
use zeroize::Zeroizing;

use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};

use crate::application::shell::services::DomainServices;
use crate::labels::first_touch as labels;
use hades::enclave::{
    CreateRootInput, EnclaveError, ReadRootStateInput, RootMechanism, RootMechanismKind, RootStatus, SecretString,
    UnlockFidoRootInput, UnlockRootInput,
};
use {crate::components::Button, crate::components::Input, crate::components::InputState};

/// Which action the password screen offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PassphraseMode {
    /// Set a password on a root that has none, or skip and keep it unencrypted.
    Create,
    /// Unlock a locked root with one of its password mechanisms.
    Unlock(Vec<RootMechanism>),
}

/// User intent from the password screen; the shell performs the root operation.
#[derive(Clone)]
pub(crate) enum PassphraseEvent {
    /// `None` is the explicit skip that leaves an unencrypted root.
    Create(Option<SecretString>),
    Unlock(SecretString),
    /// Select a security key by its stable mechanism ID.
    UnlockFido(Uuid, Option<SecretString>),
}

/// Next step decided from authoritative root and machine status.
pub(crate) enum PassphraseGate {
    /// Nothing to ask; continue the flow.
    Proceed,
    /// Show the password screen in this mode.
    Ask(PassphraseMode),
    /// Status could not be read; the flow stops for retry and never assumes Rootless.
    Unavailable,
}

/// Retained password entry surface; holds no secret after a successful action.
pub(crate) struct PassphraseScreen {
    mode: PassphraseMode,
    passphrase: Entity<InputState>,
    confirm: Entity<InputState>,
    busy: bool,
    error: Option<String>,
}

impl EventEmitter<PassphraseEvent> for PassphraseScreen {}

impl PassphraseScreen {
    pub(crate) fn new(mode: PassphraseMode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let passphrase = cx.new(|cx| InputState::new(window, cx).masked(true));
        let confirm = cx.new(|cx| InputState::new(window, cx).masked(true));
        Self {
            mode,
            passphrase,
            confirm,
            busy: false,
            error: None,
        }
    }

    /// Ends a failed attempt and keeps the screen open for another try.
    pub(crate) fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.busy = false;
        self.error = Some(message);
        cx.notify();
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        cx.notify();
    }

    fn reject(&mut self, message: &str, cx: &mut Context<Self>) {
        self.error = Some(message.to_owned());
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut passphrase = Zeroizing::new(self.passphrase.read(cx).value().to_string());
        let confirm = Zeroizing::new(self.confirm.read(cx).value().to_string());
        if passphrase.is_empty() {
            self.reject(labels::PASSPHRASE_EMPTY, cx);
            return;
        }
        match &self.mode {
            PassphraseMode::Create => {
                if *passphrase != *confirm {
                    self.reject(labels::PASSPHRASE_MISMATCH, cx);
                    return;
                }
                self.begin(cx);
                cx.emit(PassphraseEvent::Create(Some(SecretString::new(std::mem::take(
                    &mut *passphrase,
                )))));
            }
            PassphraseMode::Unlock(_) => {
                self.begin(cx);
                cx.emit(PassphraseEvent::Unlock(SecretString::new(std::mem::take(
                    &mut *passphrase,
                ))));
            }
        }
    }

    fn submit_fido(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut pin = Zeroizing::new(self.passphrase.read(cx).value().to_string());
        let pin = if pin.is_empty() {
            None
        } else {
            Some(SecretString::new(std::mem::take(&mut *pin)))
        };
        self.begin(cx);
        cx.emit(PassphraseEvent::UnlockFido(id, pin));
    }

    fn skip(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.begin(cx);
        cx.emit(PassphraseEvent::Create(None));
    }
}

impl Render for PassphraseScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(12.0))
            .p(px(crate::components::layout::PAGE_GUTTER));
        match &self.mode {
            PassphraseMode::Create => {
                content = content
                    .child(labels::PASSPHRASE_TITLE)
                    .child(labels::PASSPHRASE_EXPLAIN)
                    .child(labels::PASSPHRASE_FIELD)
                    .child(Input::new(&self.passphrase))
                    .child(labels::PASSPHRASE_CONFIRM_FIELD)
                    .child(Input::new(&self.confirm))
                    .child(
                        Button::new("passphrase-set")
                            .label(labels::PASSPHRASE_SET)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    )
                    .child(
                        Button::new("passphrase-skip")
                            .label(labels::PASSPHRASE_SKIP)
                            .on_click(cx.listener(|this, _, _, cx| this.skip(cx))),
                    )
                    .child(labels::PASSPHRASE_SKIP_GUIDANCE);
            }
            PassphraseMode::Unlock(mechanisms) => {
                content = content
                    .child(labels::PASSPHRASE_UNLOCK_TITLE)
                    .child(labels::PASSPHRASE_UNLOCK_EXPLAIN)
                    .child(labels::UNLOCK_SECRET_FIELD)
                    .child(Input::new(&self.passphrase));
                if mechanisms.len() == 1 {
                    content = content.child(crate::labels::identity::ONE_MECHANISM_WARNING);
                }
                if mechanisms
                    .iter()
                    .any(|mechanism| mechanism.kind == RootMechanismKind::Password)
                {
                    content = content.child(
                        Button::new("passphrase-unlock")
                            .label(labels::PASSPHRASE_UNLOCK)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    );
                }
                for mechanism in mechanisms
                    .iter()
                    .filter(|mechanism| mechanism.kind == RootMechanismKind::Fido2)
                {
                    let id = mechanism.id;
                    content = content.child(
                        Button::new(id.to_string())
                            .label(mechanism.label.clone())
                            .on_click(cx.listener(move |this, _, _, cx| this.submit_fido(id, cx))),
                    );
                }
                if mechanisms
                    .iter()
                    .any(|mechanism| mechanism.kind == RootMechanismKind::Fido2)
                {
                    content = content.child(crate::labels::identity::FIDO_HINT);
                }
            }
        }
        if self.busy {
            content = content.child(labels::PASSPHRASE_WORKING);
        }
        if let Some(error) = &self.error {
            content = content.child(error.clone());
        }
        content
    }
}

/// Decides the onboarding step after provider choice from authoritative root and machine status.
///
/// Only a fresh profile with no admitted peers may create a root. Failed reads fail closed.
pub(crate) async fn read_onboarding_gate(domains: &DomainServices, established: bool) -> PassphraseGate {
    let Some(enclave) = domains.enclave.clone() else {
        return PassphraseGate::Unavailable;
    };
    let Ok(root) = enclave.read_root_state(ReadRootStateInput {}).await else {
        return PassphraseGate::Unavailable;
    };
    let peers = if root.status == RootStatus::Rootless && !established {
        dispatch_read_machine_status(&domains.requests, ReadMachineStatusInput {})
            .await
            .ok()
            .map(|machine| !machine.status.peers.admitted_remote_machines.is_empty())
    } else {
        None
    };
    onboarding_gate(root.status, root.mechanisms, established, peers)
}

/// Applies the same fail-closed policy to every authoritative onboarding read.
fn onboarding_gate(
    status: RootStatus,
    mechanisms: Vec<RootMechanism>,
    established: bool,
    has_peers: Option<bool>,
) -> PassphraseGate {
    match status {
        RootStatus::Unlocked { .. } | RootStatus::Plaintext { .. } => PassphraseGate::Proceed,
        RootStatus::Locked { .. } if mechanisms.is_empty() => PassphraseGate::Unavailable,
        RootStatus::Locked { .. } => PassphraseGate::Ask(PassphraseMode::Unlock(mechanisms)),
        RootStatus::Rootless if established => PassphraseGate::Proceed,
        RootStatus::Rootless => match has_peers {
            Some(false) => PassphraseGate::Ask(PassphraseMode::Create),
            Some(true) => PassphraseGate::Proceed,
            None => PassphraseGate::Unavailable,
        },
    }
}

/// Launch-time gate for a finished user: only a locked root with mechanisms asks for a password.
pub(crate) async fn read_launch_gate(domains: &DomainServices) -> PassphraseGate {
    let Some(enclave) = domains.enclave.clone() else {
        return PassphraseGate::Unavailable;
    };
    let Ok(root) = enclave.read_root_state(ReadRootStateInput {}).await else {
        return PassphraseGate::Unavailable;
    };
    match root.status {
        RootStatus::Locked { .. } if !root.mechanisms.is_empty() => {
            PassphraseGate::Ask(PassphraseMode::Unlock(root.mechanisms))
        }
        RootStatus::Locked { .. } => PassphraseGate::Unavailable,
        _ => PassphraseGate::Proceed,
    }
}

/// Creates the root; `None` is the explicit unencrypted skip. Runs on the Tokio runtime.
pub(crate) async fn create_root_with(
    domains: &DomainServices,
    passphrase: Option<SecretString>,
) -> Result<(), EnclaveError> {
    let Some(enclave) = domains.enclave.clone() else {
        return Err(EnclaveError::ChannelSend);
    };
    enclave
        .create_root(CreateRootInput { passphrase })
        .await
        .map(|_| ())
}

/// Tries each password mechanism in order; a wrong passphrase on all of them is reported as such.
pub(crate) async fn unlock_root_with(domains: &DomainServices, passphrase: SecretString) -> Result<(), EnclaveError> {
    let Some(enclave) = domains.enclave.clone() else {
        return Err(EnclaveError::ChannelSend);
    };
    let root = enclave.read_root_state(ReadRootStateInput {}).await?;
    for mechanism in root
        .mechanisms
        .into_iter()
        .filter(|mechanism| mechanism.kind == RootMechanismKind::Password)
    {
        match enclave
            .unlock_root(UnlockRootInput {
                mechanism_id: mechanism.id,
                passphrase: passphrase.clone(),
            })
            .await
        {
            Ok(_) => return Ok(()),
            Err(EnclaveError::WrongPassphrase) => {}
            Err(error) => return Err(error),
        }
    }
    Err(EnclaveError::WrongPassphrase)
}

/// Uses the selected security key; the optional PIN stays in the privileged service call.
pub(crate) async fn unlock_fido_with(
    domains: &DomainServices,
    mechanism_id: Uuid,
    pin: Option<SecretString>,
) -> Result<(), EnclaveError> {
    let enclave = domains.enclave.clone().ok_or(EnclaveError::ChannelSend)?;
    enclave
        .unlock_fido_root(UnlockFidoRootInput { mechanism_id, pin })
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{PassphraseGate, PassphraseMode, RootMechanism, RootMechanismKind, RootStatus, onboarding_gate};
    use uuid::Uuid;

    #[test]
    fn rootless_creation_requires_a_fresh_profile_and_known_empty_peers() {
        assert!(matches!(
            onboarding_gate(RootStatus::Rootless, vec![], false, Some(false)),
            PassphraseGate::Ask(PassphraseMode::Create)
        ));
        assert!(matches!(
            onboarding_gate(RootStatus::Rootless, vec![], true, None),
            PassphraseGate::Proceed
        ));
        assert!(matches!(
            onboarding_gate(RootStatus::Rootless, vec![], false, Some(true)),
            PassphraseGate::Proceed
        ));
        assert!(matches!(
            onboarding_gate(RootStatus::Rootless, vec![], false, None),
            PassphraseGate::Unavailable
        ));
    }

    #[test]
    fn locked_roots_require_an_existing_unlock_mechanism() {
        let status = RootStatus::Locked { public_key: [1; 32] };
        assert!(matches!(
            onboarding_gate(status, vec![], false, None),
            PassphraseGate::Unavailable
        ));
        let mechanism = RootMechanism {
            id: Uuid::nil(),
            label: "key".into(),
            created_at: 0,
            kind: RootMechanismKind::Fido2,
        };
        assert!(matches!(
            onboarding_gate(status, vec![mechanism], false, None),
            PassphraseGate::Ask(PassphraseMode::Unlock(_))
        ));
    }

    #[test]
    fn existing_unlocked_and_plaintext_roots_are_not_created_again() {
        assert!(matches!(
            onboarding_gate(RootStatus::Unlocked { public_key: [1; 32] }, vec![], false, None),
            PassphraseGate::Proceed
        ));
        assert!(matches!(
            onboarding_gate(RootStatus::Plaintext { public_key: [1; 32] }, vec![], false, None),
            PassphraseGate::Proceed
        ));
    }
}
