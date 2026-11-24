use std::{future::Future, sync::Arc};

use aves::bus::BusRpcContext;
use gpui::prelude::*;
use gpui::{App, Context, Entity, IntoElement, Render, Subscription, Window, div, px, rems};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputContentType, InputState},
};
use tokio::{runtime::Handle, sync::oneshot};
use uuid::Uuid;

use hades::{
    enclave::{
        CreateCredentialInput, CredentialMetadata, DeleteCredentialInput, EnclaveCredentialService, EnclaveError,
        HttpsCredential, HttpsOrigin, ListCredentialsInput, RenameCredentialInput, ReplaceCredentialInput,
        SecretString,
    },
    project::Project,
    publishing::{
        CredentialGrant, ListCredentialGrantsInput, PublishingSudoService, RemoveCredentialGrantInput,
        SetCredentialGrantInput,
    },
    ticket::ProjectId,
};

use {
    crate::application::theme::mono_text, crate::components::Button, crate::components::project_store::ProjectStore,
    crate::labels::publishing as labels, crate::settings::pages::types::action,
    crate::settings::pages::types::form_actions, crate::settings::pages::types::form_panel,
    crate::settings::pages::types::hint, crate::settings::pages::types::labeled,
};

const FIELD_WIDTH: f32 = 420.0;

#[derive(Clone, Copy)]
enum CustodyHint {
    Locked,
    Rootless,
    Plaintext,
    TransitionPending,
}

impl CustodyHint {
    fn from_error(error: &EnclaveError) -> Option<Self> {
        match error {
            EnclaveError::CredentialLocked => Some(Self::Locked),
            EnclaveError::CredentialRootless => Some(Self::Rootless),
            EnclaveError::CredentialPlaintext => Some(Self::Plaintext),
            EnclaveError::CredentialTransitionPending => Some(Self::TransitionPending),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Locked => labels::CUSTODY_LOCKED,
            Self::Rootless => labels::CUSTODY_ROOTLESS,
            Self::Plaintext => labels::CUSTODY_PLAINTEXT,
            Self::TransitionPending => labels::CUSTODY_PENDING,
        }
    }
}

#[derive(Clone, Copy)]
enum Form {
    Create,
    Rename(Uuid),
    Replace(Uuid),
}

#[derive(Default)]
struct Errors {
    name: Option<&'static str>,
    origin: Option<&'static str>,
    secret: Option<&'static str>,
    operation: Option<&'static str>,
}

/// Retained credential inventory and explicit mutation forms; secrets never enter the inventory.
pub(super) struct PublishingCredentials {
    runtime: Handle,
    enclave: Arc<dyn EnclaveCredentialService>,
    publishing: Arc<dyn PublishingSudoService>,
    name: Entity<InputState>,
    origin: Entity<InputState>,
    username: Entity<InputState>,
    token: Entity<InputState>,
    credentials: Vec<CredentialMetadata>,
    grants: Vec<CredentialGrant>,
    projects: Vec<Project>,
    loading: bool,
    reload_pending: bool,
    _project_store: Option<Subscription>,
    load_failed: bool,
    busy: bool,
    custody: Option<CustodyHint>,
    form: Option<Form>,
    confirm_delete: Option<Uuid>,
    errors: Errors,
}

impl PublishingCredentials {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        runtime: Handle,
        _context: BusRpcContext,
        enclave: Arc<dyn EnclaveCredentialService>,
        publishing: Arc<dyn PublishingSudoService>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let origin = cx.new(|cx| InputState::new(window, cx));
        let username = cx.new(|cx| InputState::new(window, cx));
        let token = cx.new(|cx| InputState::new(window, cx).masked(true));
        let project_store =
            ProjectStore::global(cx).map(|store| cx.observe(&store, |view: &mut Self, _, cx| view.reload(cx)));
        let mut view = Self {
            runtime,
            enclave,
            publishing,
            name,
            origin,
            username,
            token,
            credentials: Vec::new(),
            grants: Vec::new(),
            projects: Vec::new(),
            loading: false,
            reload_pending: false,
            _project_store: project_store,
            load_failed: false,
            busy: false,
            custody: None,
            form: None,
            confirm_delete: None,
            errors: Errors::default(),
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            self.reload_pending = true;
            return;
        }
        self.reload_pending = false;
        self.loading = true;
        self.load_failed = false;
        let enclave = Arc::clone(&self.enclave);
        let publishing = Arc::clone(&self.publishing);
        let projects = ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned());
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let credentials = enclave.list_credentials(ListCredentialsInput {}).await;
            let grants = publishing
                .list_credential_grants(ListCredentialGrantsInput {
                    credential_id: None,
                    project_id: None,
                })
                .await;
            let _ = tx.send((credentials, grants, projects));
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await;
            let _ = weak.update(app, |this, cx| {
                this.loading = false;
                match result {
                    Ok((credentials, grants, projects)) => {
                        match credentials {
                            Ok(output) => this.credentials = output.credentials,
                            Err(_) => this.load_failed = true,
                        }
                        match grants {
                            Ok(output) => this.grants = output.grants,
                            Err(_) => this.load_failed = true,
                        }
                        match projects {
                            Some(Ok(projects)) => this.projects = projects,
                            None | Some(Err(())) => this.load_failed = true,
                        }
                    }
                    Err(_) => this.load_failed = true,
                }
                if this.reload_pending {
                    this.reload(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn start_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        let name = match form {
            Form::Rename(id) => self
                .credentials
                .iter()
                .find(|item| item.id == id)
                .map(|item| item.display_name.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
        self.name
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.origin
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        drop(SecretString::new(take_text(&self.username, window, cx)));
        drop(SecretString::new(take_text(&self.token, window, cx)));
        self.errors = Errors::default();
        self.confirm_delete = None;
        self.form = Some(form);
        cx.notify();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        drop(SecretString::new(take_text(&self.token, window, cx)));
        drop(SecretString::new(take_text(&self.username, window, cx)));
        self.form = None;
        self.confirm_delete = None;
        self.errors = Errors::default();
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.custody.is_some() {
            return;
        }
        let Some(form) = self.form else {
            return;
        };
        self.errors = Errors::default();
        let name = self.name.read(cx).value().trim().to_owned();
        let origin_text = self.origin.read(cx).value().trim().to_owned();
        let username = SecretString::new(take_text(&self.username, window, cx));
        let token = SecretString::new(take_text(&self.token, window, cx));
        let origin = if origin_text.is_empty() {
            None
        } else if !is_origin(&origin_text) {
            self.errors.origin = Some(labels::ORIGIN_INVALID);
            None
        } else {
            match HttpsOrigin::parse(&origin_text) {
                Ok(origin) => Some(origin),
                Err(_) => {
                    self.errors.origin = Some(labels::ORIGIN_INVALID);
                    None
                }
            }
        };
        if matches!(form, Form::Create | Form::Rename(_)) && name.is_empty() {
            self.errors.name = Some(labels::NAME_REQUIRED);
        }
        if matches!(form, Form::Create) && origin.is_none() {
            self.errors.origin = Some(labels::ORIGIN_INVALID);
        }
        let has_secret = !username.is_empty() || !token.is_empty();
        if (matches!(form, Form::Create) || has_secret) && (username.is_empty() || token.is_empty()) {
            self.errors.secret = Some(labels::SECRET_REQUIRED);
        }
        if matches!(form, Form::Replace(_)) && origin.is_none() && !has_secret && self.errors.origin.is_none() {
            self.errors.secret = Some(labels::NOTHING_TO_REPLACE);
        }
        if self.errors.name.is_some() || self.errors.origin.is_some() || self.errors.secret.is_some() {
            cx.notify();
            return;
        }
        let service = Arc::clone(&self.enclave);
        self.mutate(
            async move {
                match form {
                    Form::Create => {
                        let Some(origin) = origin else {
                            return Err(EnclaveError::CredentialOriginInvalid);
                        };
                        service
                            .create_credential(CreateCredentialInput {
                                display_name: name,
                                origin,
                                credential: HttpsCredential { username, token },
                            })
                            .await
                            .map(|_| ())
                    }
                    Form::Rename(id) => service
                        .rename_credential(RenameCredentialInput { id, display_name: name })
                        .await
                        .map(|_| ()),
                    Form::Replace(id) => service
                        .replace_credential(ReplaceCredentialInput {
                            id,
                            origin,
                            credential: has_secret.then_some(HttpsCredential { username, token }),
                        })
                        .await
                        .map(|_| ()),
                }
            },
            cx,
        );
    }

    fn mutate(
        &mut self,
        future: impl Future<Output = Result<(), EnclaveError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.errors.operation = None;
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = tx.send(future.await);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await;
            let _ = weak.update(app, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(())) => {
                        this.custody = None;
                        this.form = None;
                        this.confirm_delete = None;
                        this.reload(cx);
                    }
                    Ok(Err(error)) => {
                        this.custody = CustodyHint::from_error(&error);
                        if this.custody.is_none() {
                            match error {
                                EnclaveError::CredentialOriginInvalid | EnclaveError::CredentialOriginMismatch => {
                                    this.errors.origin = Some(labels::ORIGIN_INVALID)
                                }
                                EnclaveError::CredentialNotFound => {
                                    this.errors.operation = Some(labels::CREDENTIAL_MISSING)
                                }
                                _ => this.errors.operation = Some(labels::OPERATION_FAILED),
                            }
                        }
                    }
                    Err(_) => this.errors.operation = Some(labels::OPERATION_FAILED),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn delete(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.busy || self.custody.is_some() {
            return;
        }
        let service = Arc::clone(&self.enclave);
        self.mutate(
            async move {
                service
                    .delete_credential(DeleteCredentialInput { id })
                    .await
                    .map(|_| ())
            },
            cx,
        );
    }

    fn grant(&mut self, credential_id: Uuid, project_id: ProjectId, remove: bool, cx: &mut Context<Self>) {
        if self.busy || self.loading || self.load_failed || self.custody.is_some() {
            return;
        }
        self.busy = true;
        self.errors.operation = None;
        let service = Arc::clone(&self.publishing);
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let result = if remove {
                service
                    .remove_credential_grant(RemoveCredentialGrantInput {
                        credential_id,
                        project_id,
                    })
                    .await
                    .map(|_| ())
            } else {
                service
                    .set_credential_grant(SetCredentialGrantInput {
                        credential_id,
                        project_id,
                    })
                    .await
                    .map(|_| ())
            };
            let _ = tx.send(result.is_ok());
        });
        cx.spawn(async move |weak, app| {
            let success = rx.await.unwrap_or(false);
            let _ = weak.update(app, |this, cx| {
                this.busy = false;
                if success {
                    this.reload(cx);
                } else {
                    this.errors.operation = Some(labels::OPERATION_FAILED);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn field(
        label: &'static str,
        input: &Entity<InputState>,
        error: Option<&'static str>,
        secret: bool,
        cx: &App,
    ) -> impl IntoElement {
        let control = Input::new(input).aria_label(label);
        let control = if secret {
            control
                .content_type(InputContentType::Password)
                .mask_toggle()
        } else {
            control
        };
        labeled(label, control.w(px(FIELD_WIDTH)), cx).children(error.map(|text| {
            div()
                .text_size(rems(0.875))
                .text_color(cx.theme().danger)
                .child(text)
        }))
    }

    fn form_view(&self, form: Form, cx: &mut Context<Self>) -> impl IntoElement {
        let mut view = form_panel(cx);
        if matches!(form, Form::Create | Form::Rename(_)) {
            view = view.child(Self::field(labels::NAME, &self.name, self.errors.name, false, cx));
        }
        if matches!(form, Form::Create | Form::Replace(_)) {
            if matches!(form, Form::Replace(_)) {
                view = view.child(hint(labels::REPLACE_HINT, cx));
            }
            view = view
                .child(Self::field(labels::ORIGIN, &self.origin, self.errors.origin, false, cx))
                .child(Self::field(
                    labels::USERNAME,
                    &self.username,
                    self.errors.secret,
                    false,
                    cx,
                ))
                .child(Self::field(labels::TOKEN, &self.token, None, true, cx));
        }
        view.child(
            form_actions()
                .child(
                    Button::new("publishing-cancel")
                        .outline()
                        .label(labels::CANCEL)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                )
                .child(
                    Button::new("publishing-save")
                        .primary()
                        .label(labels::SAVE)
                        .disabled(self.busy || self.loading || self.load_failed || self.custody.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                ),
        )
    }

    fn grant_row(&self, grant: &CredentialGrant, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let credential_id = grant.credential_id;
        let project_id = grant.project_id.clone();
        let text = if grant.credential_present {
            project_id.0.clone()
        } else {
            labels::missing_reference(&credential_id.to_string())
        };
        div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(mono_text(text))
                    .when(!grant.credential_present, |row| {
                        row.child(mono_text(project_id.0.clone()))
                    }),
            )
            .child(
                Button::new(("publishing-remove-grant", index))
                    .text()
                    .label(labels::REMOVE_GRANT)
                    .disabled(self.busy || self.loading || self.load_failed || self.custody.is_some())
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.grant(credential_id, project_id.clone(), true, cx)),
                    ),
            )
    }

    fn credential_row(&self, item: &CredentialMetadata, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let id = item.id;
        let disabled = self.busy || self.loading || self.load_failed || self.custody.is_some();
        let grants: Vec<_> = self
            .grants
            .iter()
            .enumerate()
            .filter(|(_, grant)| grant.credential_id == id)
            .collect();
        let mut row = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pb(px(16.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(item.display_name.clone())
                    .child(mono_text(item.origin.as_origin_string()))
                    .child(hint(labels::updated_at(item.updated_at), cx)),
            )
            .child(
                action(
                    Button::new(("publishing-rename", index))
                        .outline()
                        .label(labels::RENAME)
                        .disabled(disabled)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.start_form(Form::Rename(id), window, cx)),
                        ),
                )
                .child(
                    Button::new(("publishing-replace", index))
                        .outline()
                        .label(labels::REPLACE)
                        .disabled(disabled)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.start_form(Form::Replace(id), window, cx)),
                        ),
                )
                .child(
                    Button::new(("publishing-delete", index))
                        .text()
                        .label(labels::DELETE)
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_delete = Some(id);
                            cx.notify();
                        })),
                ),
            );
        if self.confirm_delete == Some(id) {
            row = row.child(labels::CONFIRM_DELETE).child(
                action(
                    Button::new(("publishing-cancel-delete", index))
                        .outline()
                        .label(labels::CANCEL)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_delete = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new(("publishing-confirm-delete", index))
                        .danger()
                        .label(labels::CONFIRM)
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, _, cx| this.delete(id, cx))),
                ),
            );
        }
        row = row.child(hint(labels::GRANTS, cx).mt(px(8.0)));
        if grants.is_empty() {
            row = row.child(hint(labels::GRANTS_EMPTY, cx));
        }
        for (grant_index, grant) in grants {
            row = row.child(self.grant_row(grant, grant_index, cx));
        }
        row = row.child(hint(labels::GRANTS_CHOICES, cx).mt(px(8.0)));
        let mut choices = 0;
        for project in &self.projects {
            let project_id = ProjectId(project.id.clone());
            if self
                .grants
                .iter()
                .any(|grant| grant.credential_id == id && grant.project_id == project_id)
            {
                continue;
            }
            choices += 1;
            let mut key = String::from("publishing-add-grant-");
            key.push_str(&id.to_string());
            key.push(':');
            key.push_str(&project.id);
            row = row.child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .child(project.name.clone())
                    .child(
                        Button::new(key)
                            .outline()
                            .label(labels::GRANT)
                            .disabled(self.busy || self.loading || self.load_failed || self.custody.is_some())
                            .on_click(cx.listener(move |this, _, _, cx| this.grant(id, project_id.clone(), false, cx))),
                    ),
            );
        }
        if choices == 0 {
            row = row.child(hint(labels::GRANTS_NO_CHOICES, cx));
        }
        row
    }
}

impl Render for PublishingCredentials {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut view = div().w_full().flex().flex_col().gap(px(12.0)).pt(px(12.0));
        if self.loading {
            view = view.child(hint(labels::CREDENTIALS_LOADING, cx));
        }
        if self.load_failed {
            view = view.child(labels::CREDENTIALS_LOAD_FAILED).child(action(
                Button::new("publishing-retry-load")
                    .outline()
                    .label(labels::RETRY)
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            ));
        }
        if let Some(custody) = self.custody {
            view = view.child(custody.label()).child(action(
                Button::new("publishing-retry-custody")
                    .outline()
                    .label(labels::RETRY)
                    .disabled(self.loading || self.busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.custody = None;
                        this.reload(cx);
                    })),
            ));
        }
        if self.busy {
            view = view.child(hint(labels::WORKING, cx));
        }
        if let Some(error) = self.errors.operation {
            view = view.child(div().text_color(cx.theme().danger).child(error));
        }
        if !self.loading && !self.load_failed && self.credentials.is_empty() {
            view = view.child(hint(labels::CREDENTIALS_EMPTY, cx));
        }
        for (index, item) in self.credentials.iter().enumerate() {
            view = view.child(self.credential_row(item, index, cx));
        }
        for (index, grant) in self.grants.iter().enumerate().filter(|(_, grant)| {
            !grant.credential_present
                && !self
                    .credentials
                    .iter()
                    .any(|item| item.id == grant.credential_id)
        }) {
            view = view.child(self.grant_row(grant, index, cx));
        }
        view = view.child(action(
            Button::new("publishing-add")
                .outline()
                .label(labels::ADD_CREDENTIAL)
                .disabled(self.busy || self.loading || self.load_failed || self.custody.is_some())
                .on_click(cx.listener(|this, _, window, cx| this.start_form(Form::Create, window, cx))),
        ));
        if let Some(form) = self.form {
            view = view.child(self.form_view(form, cx));
        }
        view
    }
}

fn take_text(input: &Entity<InputState>, window: &mut Window, cx: &mut App) -> String {
    let text = input.read(cx).value().to_string();
    input.update(cx, |input, cx| input.set_value(String::new(), window, cx));
    text
}

fn is_origin(value: &str) -> bool {
    value
        .strip_prefix("https://")
        .is_some_and(|authority| !authority.is_empty() && !authority.contains(['/', '?', '#', '@']))
}

pub(super) fn view(
    cx: &mut App,
    window: &mut Window,
    runtime: Handle,
    context: BusRpcContext,
    enclave: Arc<dyn EnclaveCredentialService>,
    publishing: Arc<dyn PublishingSudoService>,
) -> Entity<PublishingCredentials> {
    cx.new(|cx| PublishingCredentials::new(window, cx, runtime, context, enclave, publishing))
}
