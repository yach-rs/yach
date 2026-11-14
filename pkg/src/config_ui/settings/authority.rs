//! Local, root-authorized Sonya policy controls within Identity settings.

use std::sync::Arc;

use aves::bus::BusRpcContext;
use gpui::prelude::*;
use gpui::{Context, Div, IntoElement, Render, Window, div, px};
use gpui_kit::component::{Disableable as _, button::ButtonVariants as _};
use tokio::{runtime::Handle, sync::oneshot};
use uuid::Uuid;

use crate::application_ui::components::Button;
use crate::application_ui::labels::identity as labels;
use crate::application_ui::labels::settings as settings_labels;
use crate::enclave::{EnclaveManagementService, ReadRootStateInput, RootStatus, SignSonyaAuthorityInput};
use crate::gate::{
    AddSonyaDenialInput, GateSudoService, ReadSonyaAuthorityInput, RemoveSonyaDenialInput, SetSonyaGeneralGrantInput,
    SonyaAuthority, SonyaAuthorityAction, SonyaAuthorityChange, SonyaDenialScope,
};
use crate::project::{ListProjectsInput, dispatch_list_projects};
use crate::ticket::{ListTicketsInput, SequenceDefinition, dispatch_list_tickets};

struct Choice {
    label: String,
    scope: SonyaDenialScope,
}

struct Snapshot {
    root: RootStatus,
    authority: SonyaAuthority,
    choices: Vec<Choice>,
}

enum State {
    Loading,
    Ready(Snapshot),
    Failed(String),
}

pub(super) struct AuthorityView {
    runtime: Handle,
    context: Arc<BusRpcContext>,
    enclave: Arc<dyn EnclaveManagementService>,
    gate: Arc<dyn GateSudoService>,
    state: State,
    busy: bool,
    generation: u64,
    saved: bool,
}

impl AuthorityView {
    pub(super) fn new(
        runtime: &Handle,
        context: BusRpcContext,
        enclave: Arc<dyn EnclaveManagementService>,
        gate: Arc<dyn GateSudoService>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            runtime: runtime.clone(),
            context: Arc::new(context),
            enclave,
            gate,
            state: State::Loading,
            busy: false,
            generation: 0,
            saved: false,
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.saved = false;
        self.state = State::Loading;
        let context = Arc::clone(&self.context);
        let enclave = Arc::clone(&self.enclave);
        let gate = Arc::clone(&self.gate);
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let result = read_snapshot(&context, &*enclave, &*gate).await;
            let _ = tx.send(result);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await;
            let _ = weak.update(app, |this, cx| {
                if generation != this.generation {
                    return;
                }
                this.state = match result {
                    Ok(Ok(snapshot)) => State::Ready(snapshot),
                    Ok(Err(error)) => State::Failed(error),
                    Err(_) => State::Failed(labels::OPERATION_INTERRUPTED.to_owned()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn change(&mut self, action: SonyaAuthorityAction, cx: &mut Context<Self>) {
        if self.busy || !matches!(&self.state, State::Ready(snapshot) if editable(snapshot.root)) {
            return;
        }
        self.busy = true;
        self.saved = false;
        self.generation = self.generation.wrapping_add(1);
        let enclave = Arc::clone(&self.enclave);
        let gate = Arc::clone(&self.gate);
        let context = Arc::clone(&self.context);
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let result = async {
                let change = SonyaAuthorityChange {
                    request_id: Uuid::new_v4(),
                    action: action.clone(),
                };
                let authorization = enclave
                    .sign_sonya_authority(SignSonyaAuthorityInput { change })
                    .await
                    .map_err(|e| e.to_string())?
                    .authorization;
                let authority = match action {
                    SonyaAuthorityAction::SetGeneralGrant { granted } => {
                        gate.set_sonya_general_grant(SetSonyaGeneralGrantInput { granted, authorization })
                            .await
                            .map_err(|e| e.to_string())?
                            .authority
                    }
                    SonyaAuthorityAction::AddDenial { scope } => {
                        gate.add_sonya_denial(AddSonyaDenialInput { scope, authorization })
                            .await
                            .map_err(|e| e.to_string())?
                            .authority
                    }
                    SonyaAuthorityAction::RemoveDenial { scope } => {
                        gate.remove_sonya_denial(RemoveSonyaDenialInput { scope, authorization })
                            .await
                            .map_err(|e| e.to_string())?
                            .authority
                    }
                };
                let mut snapshot = read_snapshot(&context, &*enclave, &*gate).await?;
                snapshot.authority = authority;
                Ok(snapshot)
            }
            .await;
            let _ = tx.send(result);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await;
            let _ = weak.update(app, |this, cx| {
                this.busy = false;
                this.state = match result {
                    Ok(Ok(snapshot)) => {
                        this.saved = true;
                        State::Ready(snapshot)
                    }
                    Ok(Err(error)) => State::Failed(error),
                    Err(_) => State::Failed(labels::OPERATION_INTERRUPTED.to_owned()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ready(&self, snapshot: &Snapshot, cx: &mut Context<Self>) -> Div {
        let disabled = self.busy || !editable(snapshot.root);
        let granted = snapshot.authority.general_grant;
        let mut body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(if granted {
                labels::AUTHORITY_GRANTED
            } else {
                labels::AUTHORITY_NOT_GRANTED
            })
            .child(
                Button::new("authority-general")
                    .text()
                    .label(if granted {
                        labels::AUTHORITY_REVOKE
                    } else {
                        labels::AUTHORITY_GRANT
                    })
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(SonyaAuthorityAction::SetGeneralGrant { granted: !granted }, cx)
                    })),
            )
            .child(labels::AUTHORITY_DENIALS);
        if snapshot.authority.denials.is_empty() {
            body = body.child(labels::AUTHORITY_NO_DENIALS);
        }
        for (index, denial) in snapshot.authority.denials.iter().enumerate() {
            let scope = denial.scope.clone();
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(scope_label(&scope))
                    .child(
                        Button::new(("authority-remove", index))
                            .text()
                            .label(labels::AUTHORITY_REMOVE)
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change(SonyaAuthorityAction::RemoveDenial { scope: scope.clone() }, cx)
                            })),
                    ),
            );
        }
        body = body.child(labels::AUTHORITY_CHOICES);
        for (index, choice) in snapshot.choices.iter().enumerate() {
            let scope = choice.scope.clone();
            let exists = snapshot
                .authority
                .denials
                .iter()
                .any(|denial| denial.scope == scope);
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(choice.label.clone())
                    .child(
                        Button::new(("authority-add", index))
                            .text()
                            .label(labels::AUTHORITY_ADD)
                            .disabled(disabled || exists)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change(SonyaAuthorityAction::AddDenial { scope: scope.clone() }, cx)
                            })),
                    ),
            );
        }
        match snapshot.root {
            RootStatus::Rootless => body.child(labels::AUTHORITY_ROOTLESS),
            RootStatus::Locked { .. } => body.child(labels::AUTHORITY_LOCKED),
            _ if self.busy => body.child(labels::AUTHORITY_SAVING),
            _ if self.saved => body.child(labels::AUTHORITY_SAVED),
            _ => body,
        }
    }
}

fn editable(root: RootStatus) -> bool {
    matches!(root, RootStatus::Plaintext { .. } | RootStatus::Unlocked { .. })
}

fn scope_label(scope: &SonyaDenialScope) -> String {
    match scope {
        SonyaDenialScope::Project { project_id } => labels::authority_project_id(project_id),
        SonyaDenialScope::Ticket { ticket_id } => labels::authority_ticket_id(ticket_id),
        SonyaDenialScope::Flow {
            ticket_id,
            stage_number,
        } => labels::authority_flow_id(ticket_id, *stage_number),
    }
}

async fn read_snapshot(
    context: &BusRpcContext,
    enclave: &dyn EnclaveManagementService,
    gate: &dyn GateSudoService,
) -> Result<Snapshot, String> {
    let root = enclave
        .read_root_state(ReadRootStateInput {})
        .await
        .map_err(|e| e.to_string())?
        .status;
    let authority = gate
        .read_sonya_authority(ReadSonyaAuthorityInput {})
        .await
        .map_err(|e| e.to_string())?
        .authority;
    let projects = dispatch_list_projects(context, ListProjectsInput {})
        .await
        .map_err(|e| e.to_string())?
        .projects;
    let tickets = dispatch_list_tickets(context, ListTicketsInput { project_id: None })
        .await
        .map_err(|e| e.to_string())?
        .tickets;
    let mut choices = Vec::new();
    for project in projects {
        choices.push(Choice {
            label: labels::authority_project(&project.name, &project.id),
            scope: SonyaDenialScope::Project { project_id: project.id },
        });
    }
    for ticket in tickets {
        let id = ticket.id.0;
        choices.push(Choice {
            label: labels::authority_ticket(&ticket.title, &id),
            scope: SonyaDenialScope::Ticket { ticket_id: id.clone() },
        });
        for entry in ticket.entries {
            if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
                choices.push(Choice {
                    label: labels::authority_flow(&ticket.title, &id, entry.stage_number),
                    scope: SonyaDenialScope::Flow {
                        ticket_id: id.clone(),
                        stage_number: entry.stage_number,
                    },
                });
            }
        }
    }
    Ok(Snapshot {
        root,
        authority,
        choices,
    })
}

impl Render for AuthorityView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.state {
            State::Loading => div().child(labels::AUTHORITY_LOADING),
            State::Ready(snapshot) => self.ready(snapshot, cx),
            State::Failed(error) => div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(labels::AUTHORITY_FAILED)
                .child(error.clone())
                .child(
                    Button::new("authority-retry")
                        .text()
                        .label(settings_labels::RETRY)
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ),
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(labels::AUTHORITY_TITLE)
            .child(labels::AUTHORITY_EXPLANATION)
            .child(content)
    }
}
