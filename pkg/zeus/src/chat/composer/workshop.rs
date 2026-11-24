use gpui::{AnyElement, Context, Div, IntoElement as _, ParentElement as _, Styled as _, Subscription, Window, div};
use gpui_kit::component::{Disableable as _, Selectable as _, button::ButtonVariants as _};
use uuid::Uuid;

use hades::project::Project;
use hades::user::WorkshopRoom;
use hades::workshop::{
    AcceptWorkshopTrialInput, ApproveProjectPatchInput, CopyWorkInput, LinkWorkInput, ListWorkshopProjectPatchesInput,
    ListWorkshopTrialsInput, ListWorkshopWorkInput, ProjectPatchRow, ProjectPatchStatus, RoomPayload, RunTrialInput,
    TrialRow, TrialStatus, WorkItemRow, dispatch_list_workshop_project_patches, dispatch_list_workshop_trials,
    dispatch_list_workshop_work, trial_supports_acceptance,
};
use {
    crate::application::shell::services::DomainServices, crate::components::Button,
    crate::components::project_store::ProjectStore, crate::labels::workshop as labels,
};

use super::Composer;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    Run,
    Accept,
    Link,
    Patch,
}

#[derive(Clone)]
struct Data {
    trials: Vec<TrialRow>,
    work: Vec<WorkItemRow>,
    projects: Vec<Project>,
    patches: Vec<ProjectPatchRow>,
}

#[derive(Default)]
pub(super) struct WorkshopActions {
    domains: Option<DomainServices>,
    pub(super) open: Option<Action>,
    data: Option<Data>,
    trial: Option<String>,
    work: Option<(String, i64, bool)>,
    project: Option<String>,
    patch: Option<Uuid>,
    busy: bool,
    failed: bool,
    generation: u64,
    project_watch: Option<Subscription>,
}

impl Composer {
    pub(in crate::chat) fn set_workshop_domains(&mut self, domains: Option<DomainServices>) {
        self.responses.user = domains.as_ref().map(|domains| domains.requests.clone());
        self.workshop.domains = domains;
    }

    pub(super) fn workshop_matching_actions(&self) -> Vec<(Action, &'static str, &'static str)> {
        if !self.commands_open {
            return Vec::new();
        }
        [
            (Action::Run, "chat-workshop-run", labels::CHAT_RUN),
            (Action::Accept, "chat-workshop-accept", labels::CHAT_ACCEPT),
            (Action::Link, "chat-workshop-link", labels::CHAT_LINK),
            (Action::Patch, "chat-workshop-patch", labels::CHAT_PATCH),
        ]
        .into_iter()
        .filter(|(_, _, label)| {
            label
                .to_lowercase()
                .contains(&self.command_search_text.to_lowercase())
        })
        .collect()
    }

    pub(super) fn choose_workshop_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if !self.workshop.busy {
            self.commands_open = false;
            self.open_workshop_action(action, cx);
        }
    }

    pub(super) fn workshop_command_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let offset = self.matching_commands(cx).len();
        self.workshop_matching_actions()
            .into_iter()
            .enumerate()
            .map(|(index, (action, id, label))| {
                Button::new(id)
                    .label(label)
                    .ghost()
                    .selected(self.selected_command == offset + index)
                    .disabled(self.workshop.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_workshop_action(action, cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn open_workshop_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.workshop.project_watch.is_none()
            && let Some(store) = ProjectStore::global(cx)
        {
            self.workshop.project_watch = Some(cx.observe(&store, |this, store, cx| {
                if matches!(this.workshop.open, Some(Action::Link | Action::Patch)) {
                    if let Some(Ok(projects)) = store.read(cx).projects()
                        && let Some(data) = &mut this.workshop.data
                    {
                        data.projects = projects.clone();
                        cx.notify();
                    } else if this.workshop.failed
                        && let Some(action) = this.workshop.open
                    {
                        this.open_workshop_action(action, cx);
                    }
                }
            }));
        }
        self.workshop.open = Some(action);
        self.workshop.data = None;
        self.workshop.failed = false;
        self.workshop.trial = None;
        self.workshop.work = None;
        self.workshop.project = None;
        self.workshop.patch = None;
        self.workshop.generation = self.workshop.generation.wrapping_add(1);
        let generation = self.workshop.generation;
        let Some(domains) = self.workshop.domains.clone() else {
            self.workshop.failed = true;
            cx.notify();
            return;
        };
        let requests = domains.requests.clone();
        let projects = ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned());
        let projects_unavailable = projects.as_ref().is_none_or(Result::is_err);
        let task = domains.runtime.spawn(async move {
            let trials = if matches!(action, Action::Run | Action::Accept) {
                dispatch_list_workshop_trials(&requests, ListWorkshopTrialsInput {})
                    .await
                    .map_err(|_| ())?
                    .trials
            } else {
                Vec::new()
            };
            let work = if matches!(action, Action::Accept | Action::Link) {
                dispatch_list_workshop_work(&requests, ListWorkshopWorkInput { room: None })
                    .await
                    .map_err(|_| ())?
                    .items
            } else {
                Vec::new()
            };
            let projects = if matches!(action, Action::Link | Action::Patch) {
                projects.unwrap_or(Err(()))?
            } else {
                Vec::new()
            };
            let patches = if action == Action::Patch {
                dispatch_list_workshop_project_patches(
                    &requests,
                    ListWorkshopProjectPatchesInput {
                        project_id: None,
                        status: Some(ProjectPatchStatus::Proposed),
                    },
                )
                .await
                .map_err(|_| ())?
                .patches
            } else {
                Vec::new()
            };
            Ok::<_, ()>(Data {
                trials,
                work,
                projects,
                patches,
            })
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |this, cx| {
                if this.workshop.generation == generation {
                    match result {
                        Ok(mut data) => {
                            if matches!(action, Action::Link | Action::Patch)
                                && let Some(Ok(projects)) =
                                    ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned())
                            {
                                data.projects = projects;
                            }
                            this.workshop.data = Some(data);
                        }
                        Err(()) => {
                            if projects_unavailable
                                && matches!(action, Action::Link | Action::Patch)
                                && ProjectStore::global(cx)
                                    .and_then(|store| store.read(cx).projects().cloned())
                                    .is_some_and(|projects| projects.is_ok())
                            {
                                this.open_workshop_action(action, cx);
                            } else {
                                this.workshop.failed = true;
                            }
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn submit_workshop(&mut self, operation: Operation, cx: &mut Context<Self>) {
        let Some(domains) = self.workshop.domains.clone() else {
            self.workshop.failed = true;
            cx.notify();
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.workshop.failed = true;
            cx.notify();
            return;
        };
        self.workshop.busy = true;
        self.workshop.failed = false;
        let task = domains.runtime.spawn(async move {
            match operation {
                Operation::Run(trial_id) => service
                    .run_trial(RunTrialInput { trial_id })
                    .await
                    .map(|_| ())
                    .map_err(|_| ()),
                Operation::Accept(trial_id, work_item_id) => service
                    .accept_workshop_trial(AcceptWorkshopTrialInput { trial_id, work_item_id })
                    .await
                    .map(|_| ())
                    .map_err(|_| ()),
                Operation::Link(work_item_id, project_id, revision, false) => service
                    .link_work(LinkWorkInput {
                        work_item_id,
                        project_id,
                        revision,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|_| ()),
                Operation::Link(work_item_id, project_id, revision, true) => service
                    .copy_work(CopyWorkInput {
                        work_item_id,
                        project_id,
                        revision,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|_| ()),
                Operation::Patch(patch_id) => service
                    .approve_project_patch(ApproveProjectPatchInput { patch_id })
                    .await
                    .map(|_| ())
                    .map_err(|_| ()),
            }
        });
        cx.spawn(async move |weak, cx| {
            let ok = matches!(task.await, Ok(Ok(())));
            let _ = weak.update(cx, |this, cx| {
                this.workshop.busy = false;
                this.workshop.failed = !ok;
                if ok {
                    this.workshop.open = None;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_workshop_actions(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        let action = self.workshop.open.expect("open Workshop action");
        let mut view = div().flex().flex_col().gap_2();
        if let Some(data) = self.workshop.data.clone() {
            view = match action {
                Action::Run | Action::Accept => self.render_trials(view, action, &data, cx),
                Action::Link => self.render_links(view, &data, cx),
                Action::Patch => self.render_patches(view, &data, cx),
            };
        } else if !self.workshop.failed {
            view = view.child(labels::CHAT_LOADING);
        }
        if self.workshop.failed {
            view = view.child(labels::CHAT_FAILED);
        }
        view.child(
            Button::new("chat-workshop-cancel")
                .label(labels::ROOM_CANCEL)
                .disabled(self.workshop.busy)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workshop.open = None;
                    this.workshop.generation = this.workshop.generation.wrapping_add(1);
                    cx.notify();
                })),
        )
    }

    fn render_trials(&self, mut view: Div, action: Action, data: &Data, cx: &mut Context<Self>) -> Div {
        view = view.child(labels::CHAT_CHOOSE_TRIAL);
        let trials: Vec<_> = data
            .trials
            .iter()
            .filter(|trial| {
                if action == Action::Run {
                    trial.status == TrialStatus::Pending
                } else {
                    trial_supports_acceptance(trial)
                }
            })
            .collect();
        if trials.is_empty() {
            return view.child(labels::CHAT_EMPTY);
        }
        for trial in trials {
            let id = trial.id.clone();
            let room = match trial.room {
                WorkshopRoom::Stages => labels::STAGES,
                WorkshopRoom::Tasks => labels::TASKS,
                WorkshopRoom::Publication => labels::PUBLICATION,
                WorkshopRoom::Context => labels::CONTEXT,
                WorkshopRoom::Terrain => labels::TERRAIN,
            };
            let name = match &trial.payload {
                RoomPayload::Stages(payload) => payload.name.as_str(),
                RoomPayload::Tasks(payload) => payload.name.as_str(),
                _ => room,
            };
            let name = if name.trim().is_empty() { room } else { name };
            let mut description = div().child(room);
            if name != room {
                description = description.child(name.to_owned());
            }
            view = view.child(
                description.child(trial.id.clone()).child(
                    Button::new(gpui::ElementId::Name(["chat-trial-", &id].concat().into()))
                        .label(if action == Action::Run {
                            labels::ROOM_RUN
                        } else {
                            labels::CHAT_ACCEPT
                        })
                        .disabled(self.workshop.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if action == Action::Run {
                                if let Ok(id) = Uuid::parse_str(&id) {
                                    this.submit_workshop(Operation::Run(id), cx);
                                }
                            } else {
                                this.workshop.trial = Some(id.clone());
                                cx.notify();
                            }
                        })),
                ),
            );
        }
        if let Some(id) = &self.workshop.trial
            && let Ok(trial_id) = Uuid::parse_str(id)
        {
            view = view.child(labels::CHAT_CHOOSE_ACCEPT).child(
                Button::new("chat-accept-new")
                    .label(labels::ROOM_ACCEPT_NEW)
                    .disabled(self.workshop.busy)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.submit_workshop(Operation::Accept(trial_id, None), cx)),
                    ),
            );
            let room = data
                .trials
                .iter()
                .find(|trial| trial.id == *id)
                .map(|trial| trial.room);
            for item in data.work.iter().filter(|item| Some(item.room) == room) {
                if let Ok(work_id) = Uuid::parse_str(&item.id) {
                    view = view.child(
                        Button::new(gpui::ElementId::Name(["chat-accept-", &item.id].concat().into()))
                            .label(labels::floor_revision(&item.id, item.current_revision))
                            .disabled(self.workshop.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.submit_workshop(Operation::Accept(trial_id, Some(work_id)), cx)
                            })),
                    );
                }
            }
        }
        view
    }

    fn render_links(&self, mut view: Div, data: &Data, cx: &mut Context<Self>) -> Div {
        if self.workshop.work.is_none() {
            view = view.child(labels::CHAT_CHOOSE_WORK);
            if data.work.is_empty() {
                return view.child(labels::CHAT_EMPTY);
            }
            for item in &data.work {
                for revision in &item.revisions {
                    for copy in [false, true] {
                        let choice = (item.id.clone(), revision.revision, copy);
                        let id = [if copy { "chat-copy-" } else { "chat-link-" }, &revision.id].concat();
                        view = view.child(
                            div()
                                .child(labels::floor_revision(&item.id, revision.revision))
                                .child(
                                    Button::new(gpui::ElementId::Name(id.into()))
                                        .label(if copy { labels::ROOM_COPY } else { labels::ROOM_LINK })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.workshop.work = Some(choice.clone());
                                            cx.notify();
                                        })),
                                ),
                        );
                    }
                }
            }
        } else if self.workshop.project.is_none() {
            view = view.child(labels::ROOM_SELECT_PROJECT);
            for project in &data.projects {
                let id = project.id.clone();
                view = view.child(
                    Button::new(gpui::ElementId::Name(["chat-project-", &id].concat().into()))
                        .label(project.name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workshop.project = Some(id.clone());
                            cx.notify();
                        })),
                );
            }
        } else if let (Some((item, revision, copy)), Some(project_id)) = (&self.workshop.work, &self.workshop.project)
            && let (Ok(item_id), Some(project)) = (
                Uuid::parse_str(item),
                data.projects
                    .iter()
                    .find(|project| project.id == *project_id),
            )
        {
            let project_id = project_id.clone();
            let revision = *revision;
            let copy = *copy;
            view = view
                .child(labels::room_confirm_link(&project.name, item, revision, copy))
                .child(
                    Button::new("chat-link-confirm")
                        .label(labels::ROOM_CONFIRM)
                        .primary()
                        .disabled(self.workshop.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.submit_workshop(Operation::Link(item_id, project_id.clone(), revision, copy), cx)
                        })),
                );
        }
        view
    }

    fn render_patches(&self, mut view: Div, data: &Data, cx: &mut Context<Self>) -> Div {
        if data.patches.is_empty() {
            return view.child(labels::CHAT_EMPTY);
        }
        for patch in &data.patches {
            let project = data
                .projects
                .iter()
                .find(|project| project.id == patch.project_id)
                .map(|project| project.name.clone())
                .unwrap_or_else(|| patch.project_id.clone());
            let details = serde_json::to_string_pretty(&patch.patch).unwrap_or_default();
            let id = patch.id;
            view = view.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(project)
                    .child(patch.rationale.clone())
                    .child(details)
                    .child(
                        Button::new(gpui::ElementId::Name(["chat-patch-", &id.to_string()].concat().into()))
                            .label(labels::CHAT_PATCH)
                            .disabled(self.workshop.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.workshop.patch = Some(id);
                                cx.notify();
                            })),
                    ),
            );
        }
        if let Some(id) = self.workshop.patch {
            view = view.child(labels::CHAT_PATCH_CONFIRM).child(
                Button::new("chat-patch-confirm")
                    .label(labels::ROOM_CONFIRM)
                    .primary()
                    .disabled(self.workshop.busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.submit_workshop(Operation::Patch(id), cx))),
            );
        }
        view
    }
}

enum Operation {
    Run(Uuid),
    Accept(Uuid, Option<Uuid>),
    Link(Uuid, String, i64, bool),
    Patch(Uuid),
}
