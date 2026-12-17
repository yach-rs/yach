//! First-touch and launch password step for the root custody key.
//!
//! The screen only collects text and emits events. Every root operation runs on the Tokio runtime
//! through the shell, so key derivation never touches the GPUI foreground executor.

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};
use uuid::Uuid;
use zeroize::Zeroizing;

use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};

use crate::application::shell::services::DomainServices;
use crate::components::moment::{StepSpinner, StepState, step_screen};
use crate::components::{Button, Input, InputEvent, InputState};
use crate::labels::first_touch as labels;
use hades::enclave::{
    CreateRootInput, EnclaveError, ProbeSecurityKeyInput, ReadRootStateInput, RootMechanism, RootMechanismKind,
    RootStatus, SecretString, SecurityKeyStatus, UnlockFidoRootInput, UnlockRootInput,
};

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
    Unlock(Uuid, SecretString),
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
    domains: Option<DomainServices>,
    selected: Option<RootMechanism>,
    key: KeyStep,
    passphrase: Entity<InputState>,
    confirm: Entity<InputState>,
    _submit: Subscription,
    busy: bool,
    error: Option<String>,
    /// A rejected PIN is wiped from the field on the next render, which holds the window.
    clear_pin: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyStep {
    Idle,
    Checking,
    Pin,
    Touch,
    Retry,
}

impl EventEmitter<PassphraseEvent> for PassphraseScreen {}

impl PassphraseScreen {
    pub(crate) fn new(
        mode: PassphraseMode,
        domains: Option<DomainServices>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let passphrase = cx.new(|cx| InputState::new(window, cx).masked(true));
        let confirm = cx.new(|cx| InputState::new(window, cx).masked(true));
        let submit = cx.subscribe(&passphrase, |screen: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && matches!(&screen.mode, PassphraseMode::Unlock(_)) {
                screen.submit_unlock(cx);
            }
        });
        let mut screen = Self {
            mode,
            domains,
            selected: None,
            key: KeyStep::Idle,
            passphrase,
            confirm,
            _submit: submit,
            busy: false,
            error: None,
            clear_pin: false,
        };
        if let PassphraseMode::Unlock(mechanisms) = &screen.mode
            && let [only] = mechanisms.as_slice()
        {
            screen.select(only.clone(), cx);
        }
        screen
    }

    /// Ends a failed attempt and keeps the screen open for another try.
    /// A key that refused the touch may be waiting for its PIN, so the PIN field is offered next.
    pub(crate) fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.busy = false;
        if self.key == KeyStep::Touch {
            self.key = KeyStep::Pin;
            self.clear_pin = true;
        }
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

    fn submit_create(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.mode != PassphraseMode::Create {
            return;
        }
        let mut passphrase = Zeroizing::new(self.passphrase.read(cx).value().to_string());
        let confirm = Zeroizing::new(self.confirm.read(cx).value().to_string());
        if passphrase.is_empty() {
            self.reject(labels::PASSPHRASE_EMPTY, cx);
            return;
        }
        if *passphrase != *confirm {
            self.reject(labels::PASSPHRASE_MISMATCH, cx);
            return;
        }
        self.begin(cx);
        cx.emit(PassphraseEvent::Create(Some(SecretString::new(std::mem::take(
            &mut *passphrase,
        )))));
    }

    fn select(&mut self, mechanism: RootMechanism, cx: &mut Context<Self>) {
        let security_key = mechanism.kind == RootMechanismKind::Fido2;
        self.selected = Some(mechanism);
        self.error = None;
        self.key = KeyStep::Idle;
        if security_key {
            self.check_key(cx);
        } else {
            cx.notify();
        }
    }

    fn check_key(&mut self, cx: &mut Context<Self>) {
        let Some((domains, enclave)) = self
            .domains
            .as_ref()
            .and_then(|domains| Some((domains, domains.enclave.clone()?)))
        else {
            self.key = KeyStep::Retry;
            self.reject(labels::KEY_UNAVAILABLE, cx);
            return;
        };
        let task = domains
            .runtime
            .spawn(async move { enclave.probe_security_key(ProbeSecurityKeyInput {}).await });
        self.key = KeyStep::Checking;
        self.begin(cx);
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |screen, cx| {
                screen.busy = false;
                match result {
                    Ok(Ok(output)) => match output.status {
                        SecurityKeyStatus::Ready => screen.touch_key(None, cx),
                        SecurityKeyStatus::PinRequired => screen.key = KeyStep::Pin,
                        SecurityKeyStatus::PinNotSet => {
                            screen.key = KeyStep::Retry;
                            screen.reject(labels::KEY_PIN_NOT_SET, cx);
                        }
                    },
                    Ok(Err(error)) => {
                        screen.key = KeyStep::Retry;
                        screen.fail(error.to_string(), cx);
                    }
                    Err(_) => {
                        screen.key = KeyStep::Retry;
                        screen.reject(labels::KEY_UNAVAILABLE, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_unlock(&mut self, cx: &mut Context<Self>) {
        let Some(mechanism) = self.selected.as_ref().filter(|mechanism| {
            !self.busy && (mechanism.kind == RootMechanismKind::Password || self.key == KeyStep::Pin)
        }) else {
            return;
        };
        let (kind, id) = (mechanism.kind, mechanism.id);
        let mut secret = Zeroizing::new(self.passphrase.read(cx).value().to_string());
        if secret.is_empty() {
            self.reject(
                if kind == RootMechanismKind::Password {
                    labels::PASSPHRASE_EMPTY
                } else {
                    labels::KEY_PIN_EMPTY
                },
                cx,
            );
            return;
        }
        let secret = SecretString::new(std::mem::take(&mut *secret));
        if kind == RootMechanismKind::Fido2 {
            self.touch_key(Some(secret), cx);
        } else {
            self.begin(cx);
            cx.emit(PassphraseEvent::Unlock(id, secret));
        }
    }

    fn touch_key(&mut self, pin: Option<SecretString>, cx: &mut Context<Self>) {
        let Some(id) = self.selected.as_ref().map(|mechanism| mechanism.id) else {
            return;
        };
        self.key = KeyStep::Touch;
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

    fn render_unlock(&self, mechanisms: &[RootMechanism], cx: &mut Context<Self>) -> gpui::Div {
        let mut body = div().w(px(360.0)).max_w_full().flex().flex_col().gap_3();
        match &self.selected {
            None => {
                for mechanism in mechanisms {
                    let mechanism = mechanism.clone();
                    body = body.child(
                        Button::new(mechanism.id.to_string())
                            .outline()
                            .label(mechanism.label.clone())
                            .on_click(cx.listener(move |screen, _, _, cx| screen.select(mechanism.clone(), cx))),
                    );
                }
            }
            Some(mechanism) => match self.key {
                KeyStep::Checking => body = body.child(div().text_center().child(labels::KEY_CHECKING)),
                KeyStep::Touch => {
                    body = body.child(
                        div()
                            .text_center()
                            .child(labels::touch_key(&mechanism.label)),
                    )
                }
                KeyStep::Retry => {
                    body = body.child(
                        Button::new("unlock-recheck")
                            .outline()
                            .label(labels::KEY_RETRY)
                            .on_click(cx.listener(|screen, _, window, cx| {
                                screen
                                    .passphrase
                                    .update(cx, |input, cx| input.set_value(String::new(), window, cx));
                                screen.check_key(cx);
                            })),
                    );
                }
                KeyStep::Idle if self.busy => body = body.child(labels::PASSPHRASE_WORKING),
                KeyStep::Pin | KeyStep::Idle => {
                    let field = if self.key == KeyStep::Pin {
                        labels::KEY_PIN
                    } else {
                        labels::PASSPHRASE_FIELD
                    };
                    body = body
                        .child(field)
                        .child(Input::new(&self.passphrase).aria_label(field))
                        .child(
                            Button::new("passphrase-unlock")
                                .primary()
                                .label(labels::PASSPHRASE_UNLOCK)
                                .on_click(cx.listener(|this, _, _, cx| this.submit_unlock(cx))),
                        );
                    if self.key == KeyStep::Pin && self.error.is_some() {
                        body = body.child(
                            Button::new("unlock-recheck")
                                .outline()
                                .label(labels::KEY_RETRY)
                                .on_click(cx.listener(|screen, _, _, cx| {
                                    screen.clear_pin = true;
                                    screen.check_key(cx);
                                })),
                        );
                    }
                }
            },
        }
        if let Some(error) = &self.error {
            body = body.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        if mechanisms.len() > 1 && self.selected.is_some() && !self.busy {
            body = body.child(
                Button::new("unlock-change-method")
                    .text()
                    .label(labels::CHANGE_UNLOCK_METHOD)
                    .on_click(cx.listener(|screen, _, window, cx| {
                        screen
                            .passphrase
                            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
                        screen.selected = None;
                        screen.key = KeyStep::Idle;
                        screen.error = None;
                        cx.notify();
                    })),
            );
        }
        let steps = if self
            .selected
            .as_ref()
            .is_some_and(|item| item.kind == RootMechanismKind::Fido2)
        {
            let ready = matches!(self.key, KeyStep::Pin | KeyStep::Touch);
            vec![
                (
                    labels::KEY_CHECK_STEP.into(),
                    if ready {
                        StepState::Done
                    } else if self.key == KeyStep::Retry {
                        StepState::Failed
                    } else {
                        StepState::Current
                    },
                ),
                (
                    labels::PASSPHRASE_UNLOCK.into(),
                    if ready { StepState::Current } else { StepState::Upcoming },
                ),
            ]
        } else {
            Vec::new()
        };
        let spinner = if self.busy {
            StepSpinner::Waiting {
                size: px(200.0),
                reduce_motion: cx.reduce_motion(),
            }
        } else {
            StepSpinner::Progress(px(200.0))
        };
        step_screen(
            spinner,
            labels::PASSPHRASE_UNLOCK_TITLE.into(),
            body.into_any_element(),
            None,
            &steps,
            cx,
        )
    }
}

impl Render for PassphraseScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.clear_pin) {
            self.passphrase
                .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        }
        if let PassphraseMode::Unlock(mechanisms) = &self.mode {
            return div()
                .size_full()
                .p(px(crate::components::layout::PAGE_GUTTER))
                .flex()
                .flex_col()
                .child(self.render_unlock(mechanisms, cx).flex_1().min_h_0());
        }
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
                            .on_click(cx.listener(|this, _, _, cx| this.submit_create(cx))),
                    )
                    .child(
                        Button::new("passphrase-skip")
                            .label(labels::PASSPHRASE_SKIP)
                            .on_click(cx.listener(|this, _, _, cx| this.skip(cx))),
                    )
                    .child(labels::PASSPHRASE_SKIP_GUIDANCE);
            }
            PassphraseMode::Unlock(_) => unreachable!(),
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

/// Unlocks with the selected password mechanism.
pub(crate) async fn unlock_root_with(
    domains: &DomainServices,
    mechanism_id: Uuid,
    passphrase: SecretString,
) -> Result<(), EnclaveError> {
    let enclave = domains.enclave.clone().ok_or(EnclaveError::ChannelSend)?;
    enclave
        .unlock_root(UnlockRootInput {
            mechanism_id,
            passphrase,
        })
        .await
        .map(|_| ())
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
