use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _,
};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _,
};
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

use super::{ListSegment, chips, empty_row, group, note, panel, rail_list, row, segment_button};
use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::components::layout::loading_line;
use crate::labels::workshop as labels;
use crate::workshop::rooms::TeamState;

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
    segment: ListSegment,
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
            segment: ListSegment::Live,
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
    fn render_drafts(&self, cx: &mut Context<Self>) -> Div {
        let mut rows = Vec::new();
        for (index, draft) in self.drafts.iter().enumerate() {
            let chosen = self
                .form
                .as_ref()
                .and_then(|form| form.draft)
                .map(|id| id.to_string())
                == Some(draft.id.clone());
            let status = if draft.ready {
                labels::STAGES_DRAFT_READY
            } else {
                labels::STAGES_DRAFTING
            };
            let draft = draft.clone();
            let name = div()
                .truncate()
                .child(draft.request.clone())
                .into_any_element();
            rows.push(
                TeamState::library_row(("context-draft", index), name, status, chosen, cx)
                    .when(!self.updating, |row| {
                        row.cursor_pointer().on_click(
                            cx.listener(move |view, _, window, cx| view.edit_draft(draft.clone(), window, cx)),
                        )
                    })
                    .into_any_element(),
            );
        }
        rail_list(rows, cx)
    }

    fn render_sets(&self, state: WorkItemState, cx: &mut Context<Self>) -> Div {
        let Some(work) = &self.work else {
            return div().px_3().child(loading_line(labels::FLOOR_LOADING, cx));
        };
        let mut rows = Vec::new();
        for (index, item) in work
            .iter()
            .enumerate()
            .filter(|(_, item)| item.state == state)
        {
            let name = item
                .revisions
                .iter()
                .find(|revision| revision.revision == item.current_revision)
                .and_then(|revision| match &revision.payload {
                    RoomPayload::Context(payload) => payload
                        .instructions
                        .lines()
                        .find(|line| !line.trim().is_empty()),
                    _ => None,
                })
                .map_or_else(
                    || labels::CONTEXT_SET_UNTITLED.to_owned(),
                    |line| line.trim().to_owned(),
                );
            let chosen =
                self.form.as_ref().is_some_and(|form| form.draft.is_none()) && self.selected.as_ref() == Some(&item.id);
            let meta = labels::floor_revision(&item.id, item.current_revision);
            let item = item.clone();
            rows.push(
                TeamState::library_row(
                    ("context-set", index),
                    div().truncate().child(name).into_any_element(),
                    meta,
                    chosen,
                    cx,
                )
                .when(!self.updating, |row| {
                    row.cursor_pointer()
                        .on_click(cx.listener(move |view, _, window, cx| view.edit(item.clone(), window, cx)))
                })
                .into_any_element(),
            );
        }
        rail_list(rows, cx)
    }

    fn render_form(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().pt_2().text_sm().text_color(muted).child(text);
        let text = [
            form.instructions.read(cx).value().to_string(),
            form.guidance.read(cx).value().to_string(),
            form.knowledge.read(cx).value().to_string(),
        ]
        .join("\n");
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label(labels::ROOM_INSTRUCTIONS))
            .child(Textarea::new(&form.instructions))
            .child(label(labels::REFINED_GUIDANCE))
            .child(Textarea::new(&form.guidance))
            .child(label(labels::ROOM_KNOWLEDGE))
            .child(Textarea::new(&form.knowledge))
            .child(note(labels::context_set_estimate(estimate_tokens(&text)), cx));
        let mut actions = div().flex().flex_wrap().items_center().gap_2().pt_3();
        let state = self
            .work
            .as_ref()
            .and_then(|work| {
                work.iter()
                    .find(|item| Some(&item.id) == self.selected.as_ref())
            })
            .map(|item| item.state);
        if form.draft.is_some() || state == Some(WorkItemState::Active) {
            actions = actions.child(
                Button::new("context-save")
                    .label(labels::STAGES_SAVE)
                    .outline()
                    .small()
                    .disabled(self.updating)
                    .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
            );
        }
        if form.draft.is_none()
            && let (Some(id), Some(state)) = (form.item, state)
        {
            let set_actions: &[(SetAction, &str)] = match state {
                WorkItemState::Active => &[
                    (SetAction::Move, labels::STAGES_MOVE_TO_DRAFTS),
                    (SetAction::Archive, labels::STAGES_ARCHIVE),
                ],
                WorkItemState::Archived => &[(SetAction::Restore, labels::STAGES_RESTORE)],
                _ => &[],
            };
            for (index, &(action, label)) in set_actions.iter().enumerate() {
                actions = actions.child(
                    Button::new(("context-action", index))
                        .label(label)
                        .ghost()
                        .small()
                        .disabled(self.updating)
                        .on_click(cx.listener(move |view, _, _, cx| view.change(id, action, cx))),
                );
            }
        }
        if form.draft.is_some() {
            actions = actions.child(
                Button::new("context-dismiss")
                    .label(labels::STAGES_DISMISS)
                    .ghost()
                    .small()
                    .disabled(self.updating)
                    .on_click(cx.listener(|view, _, _, cx| view.dismiss(cx))),
            );
        }
        body = body.child(actions);
        let mut projects = chips();
        for (index, (id, name)) in self.projects.iter().enumerate() {
            let id = id.clone();
            projects = projects.child(
                Button::new(("context-set-project", index))
                    .label(name.clone())
                    .outline()
                    .small()
                    .selected(self.project.as_ref() == Some(&id))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.project = Some(id.clone());
                        cx.notify();
                    })),
            );
        }
        body.child(label(labels::CONTEXT_SET_PROJECT))
            .child(projects)
    }

    fn render_usage(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let mut rows = panel(cx);
        let mut view = div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_4()
            .child(group(labels::CONTEXT_SET_USAGE, None));
        let Some(item) = self.work.as_ref().and_then(|items| {
            items
                .iter()
                .find(|item| Some(&item.id) == self.selected.as_ref())
        }) else {
            return view.child(rows.child(empty_row(labels::CONTEXT_SET_UNUSED, cx)));
        };
        let links: Vec<_> = self
            .links
            .iter()
            .filter(|link| !link.detached && link.work_item_id == item.id)
            .collect();
        if links.is_empty() {
            rows = rows.child(empty_row(labels::CONTEXT_SET_UNUSED, cx));
        }
        let muted = cx.theme().muted_foreground;
        for (index, link) in links.into_iter().enumerate() {
            let name = self
                .projects
                .iter()
                .find(|(id, _)| *id == link.project_id)
                .map_or(link.project_id.as_str(), |(_, name)| name.as_str());
            let behind = link
                .last_applied_revision
                .is_some_and(|revision| revision < item.current_revision);
            let mut meta = [
                match link.mode {
                    LinkMode::Linked => labels::ROOM_LINKED,
                    LinkMode::Copied => labels::ROOM_COPIED,
                }
                .to_owned(),
                labels::project_link_status(&link.work_item_id, link.last_applied_revision, item.current_revision),
            ]
            .join(" · ");
            if behind && link.mode == LinkMode::Copied {
                meta = [meta.as_str(), " · ", labels::CONTEXT_SET_DRIFT].concat();
            }
            let mut line = row(cx).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(name.to_owned())
                    .child(div().text_xs().text_color(muted).truncate().child(meta)),
            );
            if behind
                && let (Ok(link_id), Ok(item_id), Some(old)) = (
                    Uuid::parse_str(&link.id),
                    Uuid::parse_str(&item.id),
                    link.last_applied_revision,
                )
            {
                let revision = item.current_revision;
                let selected = item.id.clone();
                let project = link.project_id.clone();
                let copy = link.mode == LinkMode::Copied;
                line = line
                    .child(
                        Button::new(("context-compare", index))
                            .label(labels::CONTEXT_SET_COMPARE)
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.compare = Some((selected.clone(), old, revision));
                                cx.notify();
                            })),
                    )
                    .child(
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
            rows = rows.child(line);
        }
        view = view.child(rows);
        view.children(self.render_link_actions(form, item.current_revision, cx))
    }

    fn render_link_actions(&self, form: &Form, revision: i64, cx: &mut Context<Self>) -> Option<Div> {
        let (Some(project), Some(id)) = (&self.project, form.item) else {
            return None;
        };
        let project = project.clone();
        let copy_project = project.clone();
        Some(
            chips()
                .gap_2()
                .child(
                    Button::new("context-link")
                        .label(labels::CONTEXT_SET_LINK)
                        .outline()
                        .small()
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.link(id, revision, project.clone(), false, cx)),
                        ),
                )
                .child(
                    Button::new("context-copy")
                        .label(labels::CONTEXT_SET_PROMOTE)
                        .outline()
                        .small()
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.link(id, revision, copy_project.clone(), true, cx)),
                        ),
                ),
        )
    }

    fn render_compare(&self, cx: &App) -> Option<Div> {
        let (id, old, new) = self.compare.as_ref()?;
        let item = self
            .work
            .as_ref()
            .and_then(|work| work.iter().find(|item| &item.id == id))?;
        let mut columns = div().flex().gap_3();
        for revision in item
            .revisions
            .iter()
            .filter(|revision| revision.revision == *old || revision.revision == *new)
        {
            let mut column = panel(cx)
                .flex_1()
                .min_w_0()
                .gap_1()
                .p_3()
                .child(note(labels::floor_revision(id, revision.revision), cx));
            if let RoomPayload::Context(payload) = &revision.payload {
                column = column
                    .child(payload.instructions.clone())
                    .child(payload.guidance.join("\n"))
                    .child(payload.knowledge_ids.join("\n"));
            }
            columns = columns.child(column);
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .pt_4()
                .child(group(labels::CONTEXT_SET_COMPARE, None))
                .child(columns),
        )
    }
}

impl Render for Sets {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rail = match self.segment {
            ListSegment::Drafts => self.render_drafts(cx),
            ListSegment::Live => self.render_sets(WorkItemState::Active, cx),
            ListSegment::Archived => self.render_sets(WorkItemState::Archived, cx),
        };
        let mut detail = div().flex().flex_col().gap_2().p_3();
        if let Some(error) = &self.error {
            detail = detail.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        detail = if let Some(form) = &self.form {
            detail
                .child(self.render_form(form, cx))
                .child(self.render_usage(form, cx))
                .children(self.render_compare(cx))
        } else {
            detail.child(note(labels::CONTEXT_SET_SELECT, cx))
        };
        let counts = self.work.as_ref().map(|work| {
            [WorkItemState::Active, WorkItemState::Archived]
                .map(|state| work.iter().filter(|item| item.state == state).count())
        });
        let [live, archived] = counts.unwrap_or_default();
        let mut tabs = div().flex().items_center();
        for (segment, count) in [
            (ListSegment::Live, live),
            (ListSegment::Drafts, self.drafts.len()),
            (ListSegment::Archived, archived),
        ] {
            tabs = tabs.child(
                segment_button("context-sets", segment, count, self.segment == segment).on_click(cx.listener(
                    move |view, _, _, cx| {
                        if view.segment != segment {
                            view.segment = segment;
                            view.form = None;
                            view.selected = None;
                            view.compare = None;
                            cx.notify();
                        }
                    },
                )),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(tabs)
            .child(
                div()
                    .flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(TeamState::library_rail("context-sets-rail".into(), rail, cx))
                    .child(
                        div()
                            .id("context-sets-detail")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .child(detail),
                    ),
            )
    }
}
