use gpui::{
    AppContext as _, Context, Div, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window,
    div,
};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _};
use hades::documents::estimate_tokens;
use hades::user::WorkshopRoom;
use hades::workshop::{
    ArchiveStageSetInput, ContextPayload, CopyWorkInput, DismissStageDraftInput, LinkMode, LinkRow, LinkWorkInput,
    ListStageDraftsInput, ListWorkshopLinksInput, ListWorkshopWorkInput, MoveStageSetToDraftsInput,
    RestoreStageSetInput, RoomPayload, SaveStageSetInput, SetPayload, StageDraftRow, SwitchWorkInput, UnlinkWorkInput,
    WorkItemRow, WorkItemState, dispatch_archive_stage_set, dispatch_list_stage_drafts, dispatch_list_workshop_links,
    dispatch_list_workshop_work, dispatch_move_stage_set_to_drafts, dispatch_restore_stage_set,
};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::labels::workshop as labels;

#[derive(Clone, Copy)]
enum SetAction {
    Move,
    Archive,
    Restore,
}

struct Form {
    item: Option<Uuid>,
    draft: Option<Uuid>,
    instructions: Entity<TextareaState>,
    guidance: Entity<TextareaState>,
    knowledge: Entity<TextareaState>,
    version: u32,
    _subscriptions: [Subscription; 3],
}

pub(super) struct Sets {
    domains: Option<DomainServices>,
    projects: Vec<(String, String)>,
    work: Option<Vec<WorkItemRow>>,
    links: Vec<LinkRow>,
    drafts: Vec<StageDraftRow>,
    form: Option<Form>,
    selected: Option<String>,
    project: Option<String>,
    compare: Option<(String, i64, i64)>,
    updating: bool,
    error: Option<String>,
}

impl Sets {
    pub(super) fn new(domains: Option<DomainServices>, projects: Vec<(String, String)>) -> Self {
        Self {
            domains,
            projects,
            work: None,
            links: Vec::new(),
            drafts: Vec::new(),
            form: None,
            selected: None,
            project: None,
            compare: None,
            updating: false,
            error: None,
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else {
            self.error = Some(labels::CONTEXT_EDITOR_UNAVAILABLE.to_owned());
            return;
        };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            let (work, links, drafts) = tokio::join!(
                dispatch_list_workshop_work(
                    &requests,
                    ListWorkshopWorkInput {
                        room: Some(WorkshopRoom::Context)
                    }
                ),
                dispatch_list_workshop_links(
                    &requests,
                    ListWorkshopLinksInput {
                        project_id: None,
                        room: Some(WorkshopRoom::Context)
                    }
                ),
                dispatch_list_stage_drafts(&requests, ListStageDraftsInput {}),
            );
            match (work, links, drafts) {
                (Ok(w), Ok(l), Ok(d)) => Ok((w.items, l.links, d.drafts)),
                (Err(error), _, _) => Err(error.to_string()),
                (_, Err(error), _) => Err(error.to_string()),
                (_, _, Err(error)) => Err(error.to_string()),
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok((work, links, drafts))) => {
                        view.work = Some(work);
                        view.links = links;
                        view.drafts = drafts
                            .into_iter()
                            .filter(|draft| matches!(draft.shapes.first(), Some(SetPayload::Context(_))))
                            .collect();
                    }
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(labels::FLOOR_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn edit(&mut self, item: WorkItemRow, window: &mut Window, cx: &mut Context<Self>) {
        if self.updating {
            return;
        }
        let Ok(id) = Uuid::parse_str(&item.id) else { return };
        let Some(RoomPayload::Context(payload)) = item
            .revisions
            .iter()
            .find(|r| r.revision == item.current_revision)
            .map(|r| &r.payload)
        else {
            return;
        };
        self.open_form(payload.clone(), Some(id), None, Some(item.id), window, cx);
    }

    fn edit_draft(&mut self, draft: StageDraftRow, window: &mut Window, cx: &mut Context<Self>) {
        if self.updating {
            return;
        }
        let (Ok(id), Some(SetPayload::Context(payload))) = (Uuid::parse_str(&draft.id), draft.shapes.first()) else {
            return;
        };
        let item = match draft.work_item_id.as_deref() {
            Some(id) => match Uuid::parse_str(id) {
                Ok(id) => Some(id),
                Err(_) => return,
            },
            None => None,
        };
        self.open_form(payload.clone(), item, Some(id), draft.work_item_id, window, cx);
    }

    fn open_form(
        &mut self,
        payload: ContextPayload,
        item: Option<Uuid>,
        draft: Option<Uuid>,
        selected: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let instructions = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).rows(4);
            state.set_value(payload.instructions.clone(), window, cx);
            state
        });
        let guidance = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).rows(4);
            state.set_value(payload.guidance.join("\n"), window, cx);
            state
        });
        let knowledge = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).rows(4);
            state.set_value(payload.knowledge_ids.join("\n"), window, cx);
            state
        });
        let subscriptions = [
            cx.observe(&instructions, |_, _, cx| cx.notify()),
            cx.observe(&guidance, |_, _, cx| cx.notify()),
            cx.observe(&knowledge, |_, _, cx| cx.notify()),
        ];
        self.selected = selected;
        self.form = Some(Form {
            item,
            draft,
            instructions,
            guidance,
            knowledge,
            version: payload.payload_version,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    pub(super) fn set_projects(&mut self, projects: Vec<(String, String)>, cx: &mut Context<Self>) {
        self.projects = projects;
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.updating {
            return;
        }
        let (Some(domains), Some(form)) = (self.domains.clone(), self.form.as_ref()) else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.error = Some(labels::CONTEXT_EDITOR_UNAVAILABLE.to_owned());
            cx.notify();
            return;
        };
        let payload = ContextPayload {
            payload_version: form.version,
            instructions: form.instructions.read(cx).value().to_string(),
            guidance: form
                .guidance
                .read(cx)
                .value()
                .lines()
                .map(str::to_owned)
                .collect(),
            knowledge_ids: form
                .knowledge
                .read(cx)
                .value()
                .lines()
                .map(str::to_owned)
                .collect(),
        };
        let input = SaveStageSetInput {
            draft_id: form.draft,
            work_item_id: form.item,
            payload: payload.into(),
            project_id: None,
        };
        let task = domains.runtime.spawn(async move {
            service
                .save_stage_set(input)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        });
        self.finish_and_close(task, cx);
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.updating {
            return;
        }
        let (Some(domains), Some(draft_id)) = (self.domains.clone(), self.form.as_ref().and_then(|form| form.draft))
        else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.error = Some(labels::CONTEXT_EDITOR_UNAVAILABLE.to_owned());
            cx.notify();
            return;
        };
        let task = domains.runtime.spawn(async move {
            service
                .dismiss_stage_draft(DismissStageDraftInput { draft_id })
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        });
        self.finish_and_close(task, cx);
    }

    fn change(&mut self, item: Uuid, action: SetAction, cx: &mut Context<Self>) {
        if self.updating {
            return;
        }
        let Some(domains) = self.domains.clone() else { return };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            match action {
                SetAction::Move => {
                    dispatch_move_stage_set_to_drafts(&requests, MoveStageSetToDraftsInput { work_item_id: item })
                        .await
                        .map(|_| ())
                }
                SetAction::Archive => {
                    dispatch_archive_stage_set(&requests, ArchiveStageSetInput { work_item_id: item })
                        .await
                        .map(|_| ())
                }
                SetAction::Restore => {
                    dispatch_restore_stage_set(&requests, RestoreStageSetInput { work_item_id: item })
                        .await
                        .map(|_| ())
                }
            }
            .map_err(|error| error.to_string())
        });
        self.finish_and_close(task, cx);
    }

    fn finish_and_close(&mut self, task: JoinHandle<Result<(), String>>, cx: &mut Context<Self>) {
        self.updating = true;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.updating = false;
                match result {
                    Ok(Ok(())) => {
                        view.form = None;
                        view.selected = None;
                        view.error = None;
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(labels::ROOM_ACTION_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish(&mut self, task: JoinHandle<Result<(), String>>, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(())) => {
                        view.error = None;
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(labels::ROOM_ACTION_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn link(&mut self, item: Uuid, revision: i64, project_id: String, copy: bool, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else { return };
        let Some(service) = domains.workshop.clone() else {
            self.error = Some(labels::CONTEXT_EDITOR_UNAVAILABLE.to_owned());
            cx.notify();
            return;
        };
        let task = domains.runtime.spawn(async move {
            if copy {
                service
                    .copy_work(CopyWorkInput {
                        work_item_id: item,
                        project_id,
                        revision,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            } else {
                service
                    .link_work(LinkWorkInput {
                        work_item_id: item,
                        project_id,
                        revision,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
        });
        self.finish(task, cx);
    }

    fn update_link(
        &mut self,
        link: Uuid,
        item: Uuid,
        project_id: String,
        revision: i64,
        copy: bool,
        cx: &mut Context<Self>,
    ) {
        if self.updating {
            return;
        }
        let Some(domains) = self.domains.clone() else { return };
        let Some(service) = domains.workshop.clone() else {
            self.error = Some(labels::CONTEXT_EDITOR_UNAVAILABLE.to_owned());
            cx.notify();
            return;
        };
        self.updating = true;
        cx.notify();
        let task = domains.runtime.spawn(async move {
            if copy {
                service
                    .unlink_work(UnlinkWorkInput { link_id: link })
                    .await
                    .map_err(|e| e.to_string())?;
                service
                    .copy_work(CopyWorkInput {
                        work_item_id: item,
                        project_id,
                        revision,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            } else {
                service
                    .switch_work(SwitchWorkInput {
                        link_id: link,
                        work_item_id: item,
                        revision,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.updating = false;
                view.error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(error),
                    Err(_) => Some(labels::ROOM_ACTION_FAILED.to_owned()),
                };
                view.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn render_drafts(&self, mut body: Div, cx: &mut Context<Self>) -> Div {
        body = body.child(labels::STAGES_DRAFTS);
        for (index, draft) in self.drafts.iter().enumerate() {
            let draft = draft.clone();
            let description = draft.request.clone();
            let status = if draft.ready {
                labels::STAGES_DRAFT_READY
            } else {
                labels::STAGES_DRAFTING
            };
            body = body
                .child(
                    Button::new(("context-draft", index))
                        .label(description)
                        .outline()
                        .small()
                        .disabled(self.updating)
                        .on_click(cx.listener(move |view, _, window, cx| view.edit_draft(draft.clone(), window, cx))),
                )
                .child(status);
        }
        body
    }

    fn render_sets(&self, mut body: Div, cx: &mut Context<Self>) -> Div {
        if let Some(work) = &self.work {
            for (state, heading) in [
                (WorkItemState::Active, labels::STAGES_SETS),
                (WorkItemState::Archived, labels::STAGES_ARCHIVED),
            ] {
                body = body.child(heading);
                for (index, item) in work
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.state == state)
                {
                    let item = item.clone();
                    body = body.child(
                        Button::new((
                            if state == WorkItemState::Active {
                                "context-active"
                            } else {
                                "context-archived"
                            },
                            index,
                        ))
                        .label(labels::floor_revision(&item.id, item.current_revision))
                        .outline()
                        .small()
                        .disabled(self.updating)
                        .on_click(cx.listener(move |view, _, window, cx| view.edit(item.clone(), window, cx))),
                    );
                }
            }
        } else {
            body = body.child(labels::FLOOR_LOADING);
        }
        body
    }

    fn render_form(&self, mut body: Div, form: &Form, cx: &mut Context<Self>) -> Div {
        let text = [
            form.instructions.read(cx).value().to_string(),
            form.guidance.read(cx).value().to_string(),
            form.knowledge.read(cx).value().to_string(),
        ]
        .join("\n");
        body = body
            .child(labels::ROOM_INSTRUCTIONS)
            .child(Textarea::new(&form.instructions))
            .child(labels::REFINED_GUIDANCE)
            .child(Textarea::new(&form.guidance))
            .child(labels::ROOM_KNOWLEDGE)
            .child(Textarea::new(&form.knowledge))
            .child(labels::context_set_estimate(estimate_tokens(&text)));
        for (index, (id, name)) in self.projects.iter().enumerate() {
            let id = id.clone();
            body = body.child(
                Button::new(("context-set-project", index))
                    .label(name.clone())
                    .outline()
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.project = Some(id.clone());
                        cx.notify();
                    })),
            );
        }
        if form.draft.is_some() {
            body = body.child(
                Button::new("context-dismiss")
                    .label(labels::STAGES_DISMISS)
                    .outline()
                    .small()
                    .disabled(self.updating)
                    .on_click(cx.listener(|view, _, _, cx| view.dismiss(cx))),
            );
        }
        let state = self
            .work
            .as_ref()
            .and_then(|work| {
                work.iter()
                    .find(|item| Some(&item.id) == self.selected.as_ref())
            })
            .map(|item| item.state);
        if form.draft.is_none()
            && let (Some(id), Some(state)) = (form.item, state)
        {
            let actions: &[(SetAction, &str)] = match state {
                WorkItemState::Active => &[
                    (SetAction::Move, labels::STAGES_MOVE_TO_DRAFTS),
                    (SetAction::Archive, labels::STAGES_ARCHIVE),
                ],
                WorkItemState::Archived => &[(SetAction::Restore, labels::STAGES_RESTORE)],
                _ => &[],
            };
            for (index, &(action, label)) in actions.iter().enumerate() {
                body = body.child(
                    Button::new(("context-action", index))
                        .label(label)
                        .outline()
                        .small()
                        .disabled(self.updating)
                        .on_click(cx.listener(move |view, _, _, cx| view.change(id, action, cx))),
                );
            }
        }
        if form.draft.is_some() || state == Some(WorkItemState::Active) {
            body = body.child(
                Button::new("context-save")
                    .label(labels::STAGES_SAVE)
                    .outline()
                    .small()
                    .disabled(self.updating)
                    .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
            );
        }
        body
    }

    fn render_usage(&self, mut body: Div, form: &Form, cx: &mut Context<Self>) -> Div {
        body = body.child(labels::CONTEXT_SET_USAGE);
        if let Some(item) = self.work.as_ref().and_then(|items| {
            items
                .iter()
                .find(|item| Some(&item.id) == self.selected.as_ref())
        }) {
            for (index, link) in self
                .links
                .iter()
                .filter(|link| !link.detached && link.work_item_id == item.id)
                .enumerate()
            {
                let name = self
                    .projects
                    .iter()
                    .find(|(id, _)| *id == link.project_id)
                    .map_or(link.project_id.as_str(), |(_, name)| name.as_str());
                let mut row = div()
                    .flex()
                    .gap_2()
                    .child(name.to_owned())
                    .child(match link.mode {
                        LinkMode::Linked => labels::ROOM_LINKED,
                        LinkMode::Copied => labels::ROOM_COPIED,
                    })
                    .child(labels::project_link_status(
                        &link.work_item_id,
                        link.last_applied_revision,
                        item.current_revision,
                    ));
                if link
                    .last_applied_revision
                    .is_some_and(|revision| revision < item.current_revision)
                {
                    if link.mode == LinkMode::Copied {
                        row = row.child(labels::CONTEXT_SET_DRIFT);
                    }
                    if let (Ok(link_id), Ok(item_id), Some(old)) = (
                        Uuid::parse_str(&link.id),
                        Uuid::parse_str(&item.id),
                        link.last_applied_revision,
                    ) {
                        let revision = item.current_revision;
                        let selected = item.id.clone();
                        let project = link.project_id.clone();
                        let copy = link.mode == LinkMode::Copied;
                        row = row.child(
                            Button::new(("context-compare", index))
                                .label(labels::CONTEXT_SET_COMPARE)
                                .outline()
                                .small()
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.compare = Some((selected.clone(), old, revision));
                                    cx.notify();
                                })),
                        );
                        row = row.child(
                            Button::new(("context-update-copy", index))
                                .label(if copy {
                                    labels::CONTEXT_SET_UPDATE_COPY
                                } else {
                                    labels::CONTEXT_SET_SWITCH_CURRENT
                                })
                                .outline()
                                .small()
                                .disabled(self.updating || link.pending_revision.is_some())
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.update_link(link_id, item_id, project.clone(), revision, copy, cx)
                                })),
                        );
                    }
                }
                body = body.child(row);
            }
            body = self.render_link_actions(body, form, item.current_revision, cx);
        }
        body
    }

    fn render_link_actions(&self, mut body: Div, form: &Form, revision: i64, cx: &mut Context<Self>) -> Div {
        if let (Some(project), Some(id)) = (&self.project, form.item) {
            let project = project.clone();
            let copy_project = project.clone();
            body = body.child(
                Button::new("context-link")
                    .label(labels::CONTEXT_SET_LINK)
                    .outline()
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| view.link(id, revision, project.clone(), false, cx))),
            );
            body = body.child(
                Button::new("context-copy")
                    .label(labels::CONTEXT_SET_PROMOTE)
                    .outline()
                    .small()
                    .on_click(
                        cx.listener(move |view, _, _, cx| view.link(id, revision, copy_project.clone(), true, cx)),
                    ),
            );
        }
        body
    }

    fn render_compare(&self, mut body: Div) -> Div {
        if let Some((id, old, new)) = &self.compare
            && let Some(item) = self
                .work
                .as_ref()
                .and_then(|work| work.iter().find(|item| &item.id == id))
        {
            for revision in item
                .revisions
                .iter()
                .filter(|revision| revision.revision == *old || revision.revision == *new)
            {
                body = body.child(labels::floor_revision(id, revision.revision));
                if let RoomPayload::Context(payload) = &revision.payload {
                    body = body
                        .child(payload.instructions.clone())
                        .child(payload.guidance.join("\n"))
                        .child(payload.knowledge_ids.join("\n"));
                }
            }
        }
        body
    }
}

impl Render for Sets {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::ROOM_YOUR_CONTEXT);
        if let Some(error) = &self.error {
            body = body.child(error.clone());
        }
        body = self.render_drafts(body, cx);
        body = self.render_sets(body, cx);
        if let Some(form) = &self.form {
            body = self.render_form(body, form, cx);
            body = self.render_usage(body, form, cx);
            body = self.render_compare(body);
        }
        body
    }
}
