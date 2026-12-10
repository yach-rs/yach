//! First-touch choice and confirmed same-user pairing.

use aves::auth::{MachineIssuerId, PairingInvitation};
use aves::bus::SetPeerConnectivityInput;
use aves::messages::FirstContactInput;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
    px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _};
use hades::enclave::{ReadRootStateInput, RootStatus};
use hades::project::{ConfirmConnectionInput, ConnectionIntent, StagePairingAdoptionInput};

use crate::application::shell::services::DomainServices;
use crate::application::theme::page_heading;
use crate::components::{Button, Input, InputState};
use crate::labels::returning_user as labels;

#[derive(Clone)]
pub(crate) enum ReturningEvent {
    New,
    Staged(MachineIssuerId),
}

enum Step {
    Choice,
    Invite,
    Candidate(MachineIssuerId),
    Busy,
    Invalid,
    Failed(Option<MachineIssuerId>),
}

pub(crate) struct ReturningScreen {
    domains: DomainServices,
    invitation: Entity<InputState>,
    step: Step,
}

impl EventEmitter<ReturningEvent> for ReturningScreen {}

impl ReturningScreen {
    pub(crate) fn new(domains: DomainServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            domains,
            invitation: cx.new(|cx| InputState::new(window, cx).placeholder(labels::INVITE)),
            step: Step::Choice,
        }
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let invitation: PairingInvitation = match self.invitation.read(cx).value().trim().parse() {
            Ok(invitation) => invitation,
            Err(_) => {
                self.step = Step::Invalid;
                cx.notify();
                return;
            }
        };
        let domains = self.domains.clone();
        self.step = Step::Busy;
        let task = domains.runtime.clone().spawn(async move {
            let (auth, bus) = domains.machine_pairing.ok_or(())?;
            let root = domains
                .enclave
                .ok_or(())?
                .read_root_state(ReadRootStateInput {})
                .await
                .map_err(|_| ())?;
            if matches!(root.status, RootStatus::Plaintext { .. } | RootStatus::Locked { .. }) {
                return Err(());
            }
            bus.set_peer_connectivity(SetPeerConnectivityInput { enabled: true })
                .await
                .map_err(|_| ())?;
            auth.first_contact(FirstContactInput {
                invitation,
                wait_for_confirmation: false,
            })
            .await
            .map(|output| output.peer)
            .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |screen, cx| {
                screen.step = match result {
                    Ok(Ok(peer)) => Step::Candidate(peer),
                    _ => Step::Failed(None),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm(&mut self, peer: MachineIssuerId, cx: &mut Context<Self>) {
        let domains = self.domains.clone();
        let retry_peer = peer.clone();
        self.step = Step::Busy;
        let task = domains.runtime.clone().spawn(async move {
            domains
                .project
                .confirm_connection(ConfirmConnectionInput {
                    peer: peer.clone(),
                    intent: ConnectionIntent::SameUser,
                })
                .await
                .map_err(|_| ())?;
            domains
                .project
                .stage_pairing_adoption(StagePairingAdoptionInput { source_machine: peer })
                .await
                .map_err(|_| ())?;
            Ok::<_, ()>(())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |screen, cx| {
                if matches!(result, Ok(Ok(()))) {
                    cx.emit(ReturningEvent::Staged(retry_peer));
                } else {
                    screen.step = Step::Failed(Some(retry_peer));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for ReturningScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .size_full()
            .p(px(crate::components::layout::PAGE_GUTTER))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(16.0));
        if matches!(self.step, Step::Choice) {
            return content
                .child(page_heading(labels::TITLE))
                .child(
                    Button::new("returning-new")
                        .primary()
                        .label(labels::NEW)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ReturningEvent::New))),
                )
                .child(
                    Button::new("returning-existing")
                        .outline()
                        .label(labels::RETURNING)
                        .on_click(cx.listener(|screen, _, _, cx| {
                            screen.step = Step::Invite;
                            cx.notify();
                        })),
                );
        }
        content = content
            .child(page_heading(labels::INVITE_TITLE))
            .child(Input::new(&self.invitation).aria_label(labels::INVITE));
        match &self.step {
            Step::Candidate(peer) => {
                let peer = peer.clone();
                content = content
                    .child(labels::CONFIRM)
                    .child(peer.to_string())
                    .child(
                        Button::new("returning-confirm")
                            .primary()
                            .label(labels::CONFIRM_BUTTON)
                            .on_click(cx.listener(move |screen, _, _, cx| screen.confirm(peer.clone(), cx))),
                    );
            }
            Step::Failed(peer) => {
                let peer = peer.clone();
                content = content
                    .child(div().text_color(cx.theme().danger).child(labels::FAILED))
                    .child(
                        Button::new("returning-retry")
                            .outline()
                            .label(labels::RETRY)
                            .on_click(cx.listener(move |screen, _, _, cx| {
                                if let Some(peer) = &peer {
                                    screen.confirm(peer.clone(), cx);
                                } else {
                                    screen.connect(cx);
                                }
                            })),
                    );
            }
            Step::Invalid => {
                content = content
                    .child(div().text_color(cx.theme().danger).child(labels::INVALID))
                    .child(
                        Button::new("returning-invalid-retry")
                            .outline()
                            .label(labels::RETRY)
                            .on_click(cx.listener(|screen, _, _, cx| screen.connect(cx))),
                    );
            }
            Step::Busy => {
                content = content.child(labels::BUSY);
            }
            Step::Invite => {
                content = content.child(
                    Button::new("returning-connect")
                        .primary()
                        .label(labels::CONNECT)
                        .on_click(cx.listener(|screen, _, _, cx| screen.connect(cx))),
                );
            }
            Step::Choice => {}
        }
        content.child(
            Button::new("returning-back")
                .outline()
                .label(labels::BACK)
                .disabled(matches!(self.step, Step::Busy))
                .on_click(cx.listener(|screen, _, _, cx| {
                    screen.step = Step::Choice;
                    cx.notify();
                })),
        )
    }
}
