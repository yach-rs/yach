use corv::DiscussError;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, px,
};
use gpui_kit::component::{
    Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputState, Textarea, TextareaState},
};
use serde_json::{json, to_value};

use crate::workshop::{WorkshopDestination, WorkshopPage};
use hades::utils::error::YachError;
use {
    crate::application::shell::services::DomainServices, crate::components::Button, crate::components::InputEvent,
    crate::components::WindowExt as _, crate::labels::workshop as labels,
};

use super::intake::{IntakeDispatch, IntakePrecheck, IntakeSource};
use super::library::{EntryKind, EntryOrigin, LibraryEntry, PendingDialog};
use super::{TeamError, TeamSegment, dispatch};

#[derive(Clone, Eq, PartialEq)]
struct Snapshot {
    kind: EntryKind,
    id: String,
    url: String,
    title: String,
    body: String,
    provider: String,
}

struct Written {
    snapshot: Snapshot,
    id: String,
}

enum IntakeEvent {
    Cancel,
    Saved { kind: EntryKind, id: String },
}

enum WriteFailure {
    Unavailable,
    Discuss(DiscussError),
    Bus(TeamError),
}

enum IntakeDisplayError {
    Message(String),
    Write(WriteFailure),
    Team(TeamError),
}

impl WriteFailure {
    fn message(&self) -> String {
        match self {
            Self::Unavailable => labels::TEAM_INTAKE_UNAVAILABLE.to_owned(),
            Self::Discuss(error) => discuss_error_message(error),
            Self::Bus(TeamError::Bus(error)) => error_message(error),
            Self::Bus(_) => labels::TEAM_INTAKE_FAILED.to_owned(),
        }
    }
}

struct IntakeDialogInputs {
    mode: PendingDialog,
    kind: EntryKind,
    entries: Vec<LibraryEntry>,
    providers: Vec<String>,
    provider: Option<String>,
    domains: Option<DomainServices>,
    list_available: bool,
}

struct IntakeDialog {
    mode: PendingDialog,
    kind: EntryKind,
    id: Entity<InputState>,
    url: Entity<InputState>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    providers: Vec<String>,
    provider: Option<String>,
    choosing: bool,
    entries: Vec<LibraryEntry>,
    list_available: bool,
    domains: Option<DomainServices>,
    confirmation: Option<(Snapshot, String, String)>,
    written: Option<Written>,
    busy: bool,
    error: Option<IntakeDisplayError>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<IntakeEvent> for IntakeDialog {}

pub(super) fn open(page: &mut WorkshopPage, window: &mut Window, cx: &mut Context<WorkshopPage>) {
    let Some(mode) = page.team.pending_dialog.take() else {
        return;
    };
    if window.has_active_dialog(cx) {
        return;
    }
    let kind = match page.selection {
        WorkshopDestination::Team(TeamSegment::Skills) => EntryKind::Skill,
        _ => EntryKind::Agent,
    };
    let entries = page
        .team
        .agents
        .iter()
        .chain(&page.team.skills)
        .cloned()
        .collect();
    let providers = page.team.builtin.providers.clone();
    let provider = page
        .team
        .builtin
        .provider
        .clone()
        .filter(|p| providers.contains(p));
    let domains = page.data.domains.clone();
    let list_available = !page.team.loading && !page.team.failed;
    let body = cx.new(|cx| {
        IntakeDialog::new(
            IntakeDialogInputs {
                mode,
                kind,
                entries,
                providers,
                provider,
                domains,
                list_available,
            },
            window,
            cx,
        )
    });
    cx.subscribe_in(&body, window, |page, _, event: &IntakeEvent, window, cx| {
        window.close_dialog(cx);
        if let IntakeEvent::Saved { kind, id } = event {
            let kind = *kind;
            page.team.selected = Some(LibraryEntry {
                kind,
                origin: EntryOrigin::Custom,
                id: id.clone(),
                name: id.clone(),
                job_title: None,
                customized: false,
                tokens: None,
            });
            let segment = match kind {
                EntryKind::Agent => TeamSegment::Agents,
                EntryKind::Skill => TeamSegment::Skills,
            };
            page.select(WorkshopDestination::Team(segment), cx);
            page.refresh_team(cx);
            page.select_custom(window, cx);
        }
        cx.notify();
    })
    .detach();
    let weak = body.downgrade();
    let title = match mode {
        PendingDialog::Import => labels::TEAM_IMPORT,
        PendingDialog::New => labels::TEAM_NEW,
    };
    window.open_dialog(cx, move |dialog, _, _| {
        let weak = weak.clone();
        dialog
            .title(title)
            .width(px(560.0))
            .centered()
            .close_button(false)
            .overlay_closable(false)
            .on_cancel(move |_, _, cx| weak.read_with(cx, |body, _| !body.busy).unwrap_or(true))
            .child(body.clone())
    });
}

impl IntakeDialog {
    fn new(inputs: IntakeDialogInputs, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let IntakeDialogInputs {
            mode,
            kind,
            entries,
            providers,
            provider,
            domains,
            list_available,
        } = inputs;
        let id = cx.new(|cx| InputState::new(window, cx));
        let url = cx.new(|cx| InputState::new(window, cx));
        let title = cx.new(|cx| InputState::new(window, cx));
        let body = cx.new(|cx| TextareaState::new(window, cx).auto_grow(8, 20));
        let mut subscriptions = Vec::new();
        for input in [&id, &url, &title] {
            subscriptions.push(cx.subscribe(input, |dialog: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    dialog.changed(cx);
                }
            }));
        }
        subscriptions.push(cx.subscribe(&body, |dialog: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                dialog.changed(cx);
            }
        }));
        Self {
            mode,
            kind,
            id,
            url,
            title,
            body,
            providers,
            provider,
            choosing: false,
            entries,
            list_available,
            domains,
            confirmation: None,
            written: None,
            busy: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.written = None;
        self.confirmation = None;
        self.error = None;
        cx.notify();
    }

    fn snapshot(&self, cx: &Context<Self>) -> Option<Snapshot> {
        Some(Snapshot {
            kind: self.kind,
            id: self.id.read(cx).value().to_string(),
            url: self.url.read(cx).value().to_string(),
            title: self.title.read(cx).value().to_string(),
            body: self.body.read(cx).value().to_string(),
            provider: self.provider.clone()?,
        })
    }

    fn source(&self, snapshot: &Snapshot) -> IntakeSource {
        match self.mode {
            PendingDialog::Import => IntakeSource::Url {
                kind: snapshot.kind,
                url: snapshot.url.clone(),
                id: if snapshot.id.is_empty() {
                    None
                } else {
                    Some(snapshot.id.clone())
                },
            },
            PendingDialog::New => IntakeSource::Markdown {
                kind: snapshot.kind,
                id: snapshot.id.clone(),
                document: snapshot.body.clone(),
                job_title: snapshot.title.clone(),
            },
        }
    }

    fn save(&mut self, confirmed: bool, cx: &mut Context<Self>) {
        if self.busy || !self.list_available {
            return;
        }
        let Some(snapshot) = self.snapshot(cx) else {
            return;
        };
        let Some(domains) = self.domains.clone() else {
            self.error = Some(IntakeDisplayError::Message(labels::TEAM_INTAKE_UNAVAILABLE.to_owned()));
            cx.notify();
            return;
        };
        self.error = None;
        if let Some(written) = &self.written {
            if written.snapshot == snapshot {
                self.install(domains, snapshot, written.id.clone(), cx);
                return;
            }
            self.written = None;
        }
        let prepared = match self.source(&snapshot).prepare(&self.entries) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.error = Some(IntakeDisplayError::Message(error.to_string()));
                cx.notify();
                return;
            }
        };
        if let IntakePrecheck::NeedsReplacementConfirmation { id, name } = prepared.precheck() {
            let authorized = confirmed
                && self
                    .confirmation
                    .as_ref()
                    .is_some_and(|(previous, previous_id, _)| *previous == snapshot && *previous_id == id);
            if !authorized {
                self.confirmation = Some((snapshot, id, name));
                cx.notify();
                return;
            }
        }
        let id = prepared.id().to_owned();
        let dispatch = match prepared.dispatch(confirmed) {
            Ok(dispatch) => dispatch,
            Err(error) => {
                self.error = Some(IntakeDisplayError::Message(error.to_string()));
                cx.notify();
                return;
            }
        };
        self.confirmation = None;
        self.busy = true;
        let runtime = domains.runtime.clone();
        let write_domains = domains.clone();
        let task = runtime.spawn(async move { write(write_domains, dispatch).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |dialog, cx| match result {
                Ok(Ok(())) => {
                    if !dialog.entries.iter().any(|entry| {
                        entry.kind == snapshot.kind && entry.origin == EntryOrigin::Custom && entry.id == id
                    }) {
                        dialog.entries.push(LibraryEntry {
                            kind: snapshot.kind,
                            origin: EntryOrigin::Custom,
                            id: id.clone(),
                            name: id.clone(),
                            job_title: None,
                            customized: false,
                            tokens: None,
                        });
                    }
                    dialog.written = Some(Written {
                        snapshot: snapshot.clone(),
                        id: id.clone(),
                    });
                    dialog.install(domains, snapshot, id, cx);
                }
                Ok(Err(error)) => {
                    dialog.busy = false;
                    dialog.error = Some(IntakeDisplayError::Write(error));
                    cx.notify();
                }
                Err(error) => {
                    dialog.busy = false;
                    dialog.error = Some(IntakeDisplayError::Team(TeamError::Task(error)));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn install(&mut self, domains: DomainServices, snapshot: Snapshot, id: String, cx: &mut Context<Self>) {
        self.busy = true;
        let runtime = domains.runtime.clone();
        let install_id = id.clone();
        let kind = snapshot.kind;
        let task = runtime.spawn(async move {
            let (name, input) = match kind {
                EntryKind::Agent => (
                    "installCustomAgent",
                    json!({"providerName": snapshot.provider, "agentId": install_id}),
                ),
                EntryKind::Skill => (
                    "installCustomSkill",
                    json!({"providerName": snapshot.provider, "skillId": install_id}),
                ),
            };
            dispatch(domains.requests, name, input).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |dialog, cx| {
                dialog.busy = false;
                match result {
                    Ok(Ok(_)) => cx.emit(IntakeEvent::Saved { kind, id }),
                    Ok(Err(error)) => dialog.error = Some(IntakeDisplayError::Team(error)),
                    Err(error) => dialog.error = Some(IntakeDisplayError::Team(TeamError::Task(error))),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn error_message(error: &YachError) -> String {
    match error {
        YachError::Discuss(error) => return discuss_error_message(error),
        _ => labels::TEAM_INTAKE_FAILED,
    }
    .to_owned()
}

fn discuss_error_message(error: &DiscussError) -> String {
    match error {
        DiscussError::CustomAssetIdCollision => labels::TEAM_INTAKE_BUILTIN,
        DiscussError::AssetImport { stage, .. } => match stage.as_str() {
            "fetch" => labels::TEAM_INTAKE_FETCH_FAILED,
            "parse" | "parse_markdown" | "frontmatter" => labels::TEAM_INTAKE_PARSE_FAILED,
            "skill paths" | "bundle" => labels::TEAM_INTAKE_BUNDLE_FAILED,
            _ => labels::TEAM_INTAKE_IMPORT_FAILED,
        },
        DiscussError::ImportAddressBlocked => labels::TEAM_INTAKE_BLOCKED,
        _ => labels::TEAM_INTAKE_FAILED,
    }
    .to_owned()
}

async fn write(domains: DomainServices, input: IntakeDispatch) -> Result<(), WriteFailure> {
    let (name, payload) = match input {
        IntakeDispatch::ImportAgent(input) => {
            return domains
                .discuss
                .as_ref()
                .ok_or(WriteFailure::Unavailable)?
                .import_custom_agent_from_url(input)
                .await
                .map(|_| ())
                .map_err(WriteFailure::Discuss);
        }
        IntakeDispatch::ImportSkill(input) => {
            return domains
                .discuss
                .as_ref()
                .ok_or(WriteFailure::Unavailable)?
                .import_custom_skill_from_url(input)
                .await
                .map(|_| ())
                .map_err(WriteFailure::Discuss);
        }
        IntakeDispatch::CreateAgent(input) => ("createCustomAgent", to_value(input)),
        IntakeDispatch::UpdateAgent(input) => ("updateCustomAgent", to_value(input)),
        IntakeDispatch::CreateSkill(input) => ("createCustomSkill", to_value(input)),
        IntakeDispatch::UpdateSkill(input) => ("updateCustomSkill", to_value(input)),
    };
    let payload = payload
        .map_err(TeamError::from)
        .map_err(WriteFailure::Bus)?;
    dispatch(domains.requests, name, payload)
        .await
        .map(|_| ())
        .map_err(WriteFailure::Bus)
}

impl Render for IntakeDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut view = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::TEAM_INTAKE_KIND);
        let mut kinds = div().flex().gap_2();
        for (id, label, kind) in [
            ("intake-agent", labels::TEAM_INTAKE_AGENT, EntryKind::Agent),
            ("intake-skill", labels::TEAM_INTAKE_SKILL, EntryKind::Skill),
        ] {
            let button = Button::new(id).label(label).outline().disabled(self.busy);
            let button = if self.kind == kind { button.primary() } else { button };
            kinds = kinds.child(button.on_click(cx.listener(move |dialog, _, _, cx| {
                if dialog.kind != kind {
                    dialog.kind = kind;
                    dialog.changed(cx);
                }
            })));
        }
        view = view.child(kinds);
        if matches!(self.mode, PendingDialog::Import) {
            view = view
                .child(labels::TEAM_INTAKE_URL)
                .child(Input::new(&self.url).disabled(self.busy))
                .child(labels::TEAM_INTAKE_OPTIONAL_ID);
        } else {
            view = view.child(labels::TEAM_ID);
        }
        view = view.child(Input::new(&self.id).disabled(self.busy));
        if matches!(self.mode, PendingDialog::New) {
            if self.kind == EntryKind::Agent {
                view = view
                    .child(labels::TEAM_JOB_TITLE)
                    .child(Input::new(&self.title).disabled(self.busy));
            }
            view = view
                .child(labels::TEAM_BODY)
                .child(Textarea::new(&self.body).disabled(self.busy));
        }
        view = view.child(labels::TEAM_INTAKE_PROVIDER);
        if let Some(provider) = &self.provider {
            view = view.child(
                Button::new("intake-provider")
                    .label(labels::team_provider(provider))
                    .outline()
                    .disabled(self.busy)
                    .on_click(cx.listener(|dialog, _, _, cx| {
                        dialog.choosing = !dialog.choosing;
                        cx.notify();
                    })),
            );
            if self.choosing {
                for (index, provider) in self.providers.iter().enumerate() {
                    let provider = provider.clone();
                    view = view.child(
                        Button::new(("intake-provider-option", index))
                            .label(provider.clone())
                            .ghost()
                            .on_click(cx.listener(move |dialog, _, _, cx| {
                                if dialog.provider.as_ref() != Some(&provider) {
                                    dialog.provider = Some(provider.clone());
                                    dialog.changed(cx);
                                }
                                dialog.choosing = false;
                                cx.notify();
                            })),
                    );
                }
            }
        } else {
            view = view.child(labels::TEAM_INTAKE_NO_PROVIDER);
        }
        if !self.list_available {
            view = view.child(labels::TEAM_INTAKE_LIST_UNAVAILABLE);
        }
        if let Some(error) = &self.error {
            let message = match error {
                IntakeDisplayError::Message(message) => message.clone(),
                IntakeDisplayError::Write(error) => error.message(),
                IntakeDisplayError::Team(TeamError::Bus(error)) => error_message(error),
                IntakeDisplayError::Team(_) => labels::TEAM_INTAKE_FAILED.to_owned(),
            };
            view = view.child(message);
        }
        if let Some((_, id, name)) = &self.confirmation {
            view = view.child(labels::team_intake_replace(name, id)).child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("intake-replace")
                            .label(labels::TEAM_INTAKE_REPLACE)
                            .primary()
                            .disabled(self.busy)
                            .on_click(cx.listener(|dialog, _, _, cx| dialog.save(true, cx))),
                    )
                    .child(
                        Button::new("intake-replace-cancel")
                            .label(labels::ROOM_CANCEL)
                            .outline()
                            .disabled(self.busy)
                            .on_click(cx.listener(|dialog, _, _, cx| {
                                dialog.confirmation = None;
                                cx.notify();
                            })),
                    ),
            );
        } else {
            view = view.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("intake-cancel")
                            .label(labels::ROOM_CANCEL)
                            .outline()
                            .disabled(self.busy)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(IntakeEvent::Cancel))),
                    )
                    .child(
                        Button::new("intake-save")
                            .label(labels::TEAM_SAVE)
                            .primary()
                            .disabled(self.busy || self.provider.is_none() || !self.list_available)
                            .on_click(cx.listener(|dialog, _, _, cx| dialog.save(false, cx))),
                    ),
            );
        }
        view
    }
}
