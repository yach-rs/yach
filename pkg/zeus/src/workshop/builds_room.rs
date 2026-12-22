//! The Workshop's named build library and direct editor.

use gpui::{
    AppContext as _, Context, Div, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window,
    div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    input::{Input, InputState},
};
use hades::project::{ListBuildTargetsInput, dispatch_list_build_targets};
use hades::ticket::{
    BuildChoice, BuildTarget, ClearBuildDefaultInput, ReadBuildDefaultInput, SetBuildDefaultInput,
    dispatch_read_build_default,
};
use hermes::Scope;
use uuid::Uuid;

use super::{WorkshopPage, data::WorkshopData};
use crate::application::shell::services::DomainServices;
use crate::components::build_target_chooser::{BuildTargetChooser, BuildTargetChosen};
use crate::components::{Button, library};
use crate::labels::builds as labels;
use hades::workshop::{
    BuildPayload, BuildStep, BuildValidationError, DeleteBuildInput, LinkWorkInput, ROOM_PAYLOAD_VERSION, RoomPayload,
    SaveBuildInput, UnlinkWorkInput, WorkItemRow, WorkshopError, dispatch_delete_build, dispatch_save_build,
};

#[derive(Default)]
pub(super) struct BuildsRoom {
    form: Option<BuildForm>,
    busy: bool,
    error: Option<BuildError>,
}

struct BuildError {
    field: ErrorField,
    message: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ErrorField {
    Name,
    Steps,
    Interpreter,
    Command,
    Cwd,
    Timeout,
    General,
}

struct BuildForm {
    id: Option<Uuid>,
    target: Option<Entity<GlobalTarget>>,
    name: Entity<InputState>,
    steps: Vec<StepForm>,
    _subscription: Subscription,
}

struct StepForm {
    interpreter: Entity<InputState>,
    command: Entity<InputState>,
    cwd: Entity<InputState>,
    timeout: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

/// The Build-wide target is configuration, independent of the editable revision.
struct GlobalTarget {
    id: Uuid,
    domains: DomainServices,
    chooser: Option<Entity<BuildTargetChooser>>,
    subscription: Option<Subscription>,
    loading: bool,
    busy: bool,
    error: Option<String>,
    retry: Option<BuildChoice>,
    queued: Option<BuildChoice>,
}

impl GlobalTarget {
    fn new(id: Uuid, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            id,
            domains,
            chooser: None,
            subscription: None,
            loading: false,
            busy: false,
            error: None,
            retry: None,
            queued: None,
        };
        view.refresh(cx);
        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        if self.retry.is_none() {
            self.error = None;
        }
        let id = self.id;
        let key = id.to_string();
        let store = self.domains.store.clone();
        let task = self.domains.runtime.spawn(async move {
            store
                .query(Scope::Global, &key, "build-default", |requests| async move {
                    let (target, machines) = tokio::join!(
                        dispatch_read_build_default(&requests, ReadBuildDefaultInput { build_id: id }),
                        dispatch_list_build_targets(&requests, ListBuildTargetsInput {}),
                    );
                    Ok::<_, ()>(match (target, machines) {
                        (Ok(target), Ok(machines)) => Some((
                            target.target,
                            machines
                                .machines
                                .into_iter()
                                .map(|m| m.machine_id)
                                .collect::<Vec<_>>(),
                        )),
                        _ => None,
                    })
                })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.loading = false;
                if let Some((target, machines)) = result.ok().and_then(Result::ok).and_then(|v| (*v).clone()) {
                    let choice = match target {
                        None => BuildChoice::Default,
                        Some(BuildTarget::Local) => BuildChoice::Local,
                        Some(BuildTarget::Machine { machine_id }) => BuildChoice::Machine { machine_id },
                    };
                    let machines = machines
                        .into_iter()
                        .map(|key| (key.clone(), view.domains.machine_name(&key)))
                        .collect();
                    let chooser = cx.new(|cx| BuildTargetChooser::new(machines, choice, true, cx));
                    view.subscription = Some(cx.subscribe(&chooser, |view, _, event: &BuildTargetChosen, cx| {
                        view.save(event.0.clone(), cx)
                    }));
                    view.chooser = Some(chooser);
                } else {
                    view.error = Some(crate::labels::workshop::BUILD_DEFAULT_LOAD_FAILED.to_owned());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, choice: BuildChoice, cx: &mut Context<Self>) {
        if self.busy {
            self.queued = Some(choice);
            return;
        }
        if self.loading {
            return;
        }
        self.busy = true;
        self.error = None;
        self.retry = Some(choice.clone());
        let service = self.domains.ticket.clone();
        let build_id = self.id;
        let task = self.domains.runtime.spawn(async move {
            match choice {
                BuildChoice::Default | BuildChoice::Legacy => service
                    .clear_build_default(ClearBuildDefaultInput {
                        project_id: None,
                        build_id,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                choice => {
                    let target = match choice {
                        BuildChoice::Local => BuildTarget::Local,
                        BuildChoice::Machine { machine_id } => BuildTarget::Machine { machine_id },
                        _ => unreachable!(),
                    };
                    service
                        .set_build_default(SetBuildDefaultInput {
                            project_id: None,
                            build_id,
                            target,
                        })
                        .await
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                }
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(Ok(())) => {
                        view.retry = None;
                        view.domains
                            .store
                            .invalidate(Scope::Global, &view.id.to_string());
                    }
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(crate::labels::workshop::BUILD_DEFAULT_SAVE_FAILED.to_owned()),
                }
                if let Some(choice) = view.queued.take() {
                    view.save(choice, cx);
                } else if view.error.is_none() {
                    view.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for GlobalTarget {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(crate::labels::workshop::BUILD_DEFAULT);
        if !self.loading
            && let Some(chooser) = &self.chooser
        {
            body = body.child(chooser.clone());
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .text_color(cx.theme().danger)
                    .child(error.clone())
                    .child(
                        Button::new("build-default-retry")
                            .label(crate::labels::workshop::BUILD_DEFAULT_RETRY)
                            .on_click(cx.listener(|view, _, _, cx| {
                                if let Some(choice) = view.retry.clone() {
                                    view.save(choice, cx);
                                } else {
                                    view.domains
                                        .store
                                        .invalidate(Scope::Global, &view.id.to_string());
                                    view.refresh(cx);
                                }
                            })),
                    ),
            );
        }
        body
    }
}

fn input(value: String, window: &mut Window, cx: &mut Context<WorkshopPage>) -> (Entity<InputState>, Subscription) {
    let state = cx.new(|cx| {
        let mut state = InputState::new(window, cx);
        state.set_value(value, window, cx);
        state
    });
    let subscription = cx.observe(&state, |_, _, cx| cx.notify());
    (state, subscription)
}

fn step_form(step: BuildStep, window: &mut Window, cx: &mut Context<WorkshopPage>) -> StepForm {
    let (interpreter, a) = input(step.interpreter, window, cx);
    let (command, b) = input(step.command, window, cx);
    let (cwd, c) = input(step.cwd.unwrap_or_default(), window, cx);
    let (timeout, d) = input(
        step.timeout_secs
            .map(|value| value.to_string())
            .unwrap_or_default(),
        window,
        cx,
    );
    StepForm {
        interpreter,
        command,
        cwd,
        timeout,
        _subscriptions: vec![a, b, c, d],
    }
}

fn empty_step() -> BuildStep {
    BuildStep {
        interpreter: "sh".to_owned(),
        command: String::new(),
        cwd: None,
        timeout_secs: None,
    }
}

fn build_form(
    id: Option<Uuid>,
    payload: BuildPayload,
    window: &mut Window,
    cx: &mut Context<WorkshopPage>,
) -> BuildForm {
    let (name, subscription) = input(payload.name, window, cx);
    BuildForm {
        id,
        target: None,
        name,
        steps: payload
            .steps
            .into_iter()
            .map(|step| step_form(step, window, cx))
            .collect(),
        _subscription: subscription,
    }
}

fn current(item: &WorkItemRow) -> Option<&BuildPayload> {
    item.revisions
        .iter()
        .find(|revision| revision.revision == item.current_revision)
        .and_then(|revision| match &revision.payload {
            RoomPayload::Build(payload) => Some(payload),
            _ => None,
        })
}

/// The names of the projects a build is linked to, or a note that it is linked to none.
fn linked_label(item_id: &str, data: &WorkshopData) -> String {
    let names: Vec<&str> = data
        .projects
        .iter()
        .filter(|project| {
            data.links
                .iter()
                .any(|link| !link.detached && link.work_item_id == item_id && link.project_id == project.id)
        })
        .map(|project| project.name.as_str())
        .collect();
    if names.is_empty() {
        labels::NOT_LINKED.to_owned()
    } else {
        labels::linked_projects(&names)
    }
}

fn field_error(error: &WorkshopError) -> ErrorField {
    match error {
        WorkshopError::InvalidBuild(error) => match error {
            BuildValidationError::Name => ErrorField::Name,
            BuildValidationError::Steps | BuildValidationError::Size => ErrorField::Steps,
            BuildValidationError::Interpreter => ErrorField::Interpreter,
            BuildValidationError::Command => ErrorField::Command,
            BuildValidationError::Cwd => ErrorField::Cwd,
        },
        _ => ErrorField::General,
    }
}

impl WorkshopPage {
    fn new_build(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.builds.busy {
            return;
        }
        let payload = BuildPayload {
            payload_version: ROOM_PAYLOAD_VERSION,
            name: String::new(),
            steps: vec![empty_step()],
        };
        self.builds.form = Some(build_form(None, payload, window, cx));
        self.builds.error = None;
        cx.notify();
    }

    fn select_build(&mut self, id: Uuid, payload: BuildPayload, window: &mut Window, cx: &mut Context<Self>) {
        if self.builds.busy {
            return;
        }
        let mut form = build_form(Some(id), payload, window, cx);
        if let Some(domains) = self.data.domains.clone() {
            form.target = Some(cx.new(|cx| GlobalTarget::new(id, domains, cx)));
        }
        self.builds.form = Some(form);
        self.builds.error = None;
        cx.notify();
    }

    /// Opens the build, unless it is already open with its edits, and puts the cursor in its name.
    fn rename_build(&mut self, id: Uuid, payload: BuildPayload, window: &mut Window, cx: &mut Context<Self>) {
        if self.builds.form.as_ref().and_then(|form| form.id) != Some(id) {
            self.select_build(id, payload, window, cx);
        }
        if let Some(form) = &self.builds.form {
            library::focus_name(&form.name, window, cx);
        }
    }

    fn add_build_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.builds.busy || self.builds.form.is_none() {
            return;
        }
        let step = step_form(empty_step(), window, cx);
        if let Some(form) = &mut self.builds.form {
            form.steps.push(step);
        }
        cx.notify();
    }

    fn move_build_step(&mut self, index: usize, target: Option<usize>, cx: &mut Context<Self>) {
        if self.builds.busy {
            return;
        }
        if let Some(form) = &mut self.builds.form
            && index < form.steps.len()
        {
            match target {
                Some(target) if target < form.steps.len() => form.steps.swap(index, target),
                None => {
                    form.steps.remove(index);
                }
                _ => {}
            }
        }
        cx.notify();
    }

    fn save_build(&mut self, cx: &mut Context<Self>) {
        if self.builds.busy {
            return;
        }
        let Some(form) = &self.builds.form else {
            return;
        };
        let mut steps = Vec::with_capacity(form.steps.len());
        for step in &form.steps {
            let timeout = step.timeout.read(cx).value().trim().to_owned();
            let timeout_secs = if timeout.is_empty() {
                None
            } else if let Ok(value) = timeout.parse::<u64>() {
                Some(value)
            } else {
                self.builds.error = Some(BuildError {
                    field: ErrorField::Timeout,
                    message: labels::TIMEOUT_INVALID.to_owned(),
                });
                cx.notify();
                return;
            };
            let cwd = step.cwd.read(cx).value().to_string();
            steps.push(BuildStep {
                interpreter: step.interpreter.read(cx).value().to_string(),
                command: step.command.read(cx).value().to_string(),
                cwd: (!cwd.is_empty()).then_some(cwd),
                timeout_secs,
            });
        }
        let input = SaveBuildInput {
            work_item_id: form.id,
            payload: BuildPayload {
                payload_version: ROOM_PAYLOAD_VERSION,
                name: form.name.read(cx).value().to_string(),
                steps,
            },
        };
        let Some(domains) = self.data.domains.clone() else {
            self.build_error(labels::SAVE_FAILED, cx);
            return;
        };
        self.builds.busy = true;
        self.builds.error = None;
        let requests = domains.requests.clone();
        let task = domains
            .runtime
            .spawn(async move { dispatch_save_build(&requests, input).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                page.builds.busy = false;
                match result {
                    Ok(Ok(output)) => {
                        if let Some(form) = &mut page.builds.form {
                            form.id = Some(output.work_item_id);
                            if form.target.is_none()
                                && let Some(domains) = page.data.domains.clone()
                            {
                                form.target = Some(cx.new(|cx| GlobalTarget::new(output.work_item_id, domains, cx)));
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        page.builds.error = Some(BuildError {
                            field: field_error(&error),
                            message: error.to_string(),
                        })
                    }
                    Err(_) => {
                        page.builds.error = Some(BuildError {
                            field: ErrorField::General,
                            message: labels::SAVE_FAILED.to_owned(),
                        })
                    }
                }
                page.refresh_floor_after_write(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Deletes a build after detaching it from its projects; its open form closes.
    fn remove_build(&mut self, work_item_id: Uuid, cx: &mut Context<Self>) {
        if self.builds.busy {
            return;
        }
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        self.builds.busy = true;
        self.builds.error = None;
        let requests = domains.requests.clone();
        let task = domains
            .runtime
            .spawn(async move { dispatch_delete_build(&requests, DeleteBuildInput { work_item_id }).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                page.builds.busy = false;
                match result {
                    Ok(Ok(_)) => {
                        if page
                            .builds
                            .form
                            .as_ref()
                            .is_some_and(|form| form.id == Some(work_item_id))
                        {
                            page.builds.form = None;
                        }
                    }
                    Ok(Err(error)) => {
                        page.builds.error = Some(BuildError {
                            field: ErrorField::General,
                            message: error.to_string(),
                        })
                    }
                    Err(_) => {
                        page.builds.error = Some(BuildError {
                            field: ErrorField::General,
                            message: labels::REMOVE_FAILED.to_owned(),
                        })
                    }
                }
                page.refresh_floor_after_write(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn build_error(&mut self, message: &'static str, cx: &mut Context<Self>) {
        self.builds.error = Some(BuildError {
            field: ErrorField::General,
            message: message.to_owned(),
        });
        cx.notify();
    }

    fn change_build_link(
        &mut self,
        item: Uuid,
        revision: i64,
        project_id: String,
        link: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        if self.builds.busy {
            return;
        }
        let Some(domains) = self.data.domains.clone() else {
            self.build_error(labels::ACTION_FAILED, cx);
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.build_error(labels::ACTION_FAILED, cx);
            return;
        };
        self.builds.busy = true;
        self.builds.error = None;
        let task = domains.runtime.spawn(async move {
            match link {
                Some(link_id) => service
                    .unlink_work(UnlinkWorkInput { link_id })
                    .await
                    .map(|_| ()),
                None => service
                    .link_work(LinkWorkInput {
                        work_item_id: item,
                        revision,
                        project_id,
                    })
                    .await
                    .map(|_| ()),
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                page.builds.busy = false;
                if !matches!(result, Ok(Ok(()))) {
                    page.build_error(labels::ACTION_FAILED, cx);
                }
                page.refresh_floor_after_write(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn error_at(page: &WorkshopPage, field: ErrorField, cx: &Context<WorkshopPage>) -> Option<Div> {
    page.builds
        .error
        .as_ref()
        .filter(|error| error.field == field)
        .map(|error| {
            div()
                .text_color(cx.theme().danger)
                .child(error.message.clone())
        })
}

fn text_field(
    label: &'static str,
    state: &Entity<InputState>,
    field: ErrorField,
    page: &WorkshopPage,
    cx: &Context<WorkshopPage>,
) -> Div {
    library::field(
        label,
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Input::new(state).disabled(page.builds.busy).w_full())
            .children(error_at(page, field, cx)),
        cx,
    )
}

pub(super) fn render(page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    let data = match &page.data.data {
        None => return div().child(labels::LOADING),
        Some(Err(())) => return div().child(labels::LOAD_FAILED),
        Some(Ok(data)) => data,
    };
    let Some(search) = page.library_search() else {
        return div();
    };
    let query = search.read(cx).value().trim().to_lowercase();
    let mut rows = div().flex().flex_col();
    let mut cards = page.library_cards();
    cards.drafting(
        page.builds
            .form
            .as_ref()
            .is_some_and(|form| form.id.is_none()),
    );
    match &data.builds {
        Err(()) => rows = rows.child(library::list_note(labels::LOAD_FAILED, cx)),
        Ok(items) => {
            let mut count = 0;
            for item in items {
                let Some(payload) = current(item) else {
                    continue;
                };
                let Ok(id) = Uuid::parse_str(&item.id) else {
                    continue;
                };
                let meta = linked_label(&item.id, data);
                let badge = if meta == labels::NOT_LINKED {
                    library::pill(crate::labels::workshop::CARD_LOCAL, library::PillTone::Blue, cx)
                } else {
                    library::pill(crate::labels::workshop::CARD_LINKED, library::PillTone::Cyan, cx)
                };
                if !payload.name.to_lowercase().contains(&query) && !meta.to_lowercase().contains(&query) {
                    cards.hidden(item.id.clone());
                    continue;
                }
                count += 1;
                let payload = payload.clone();
                let selected = page
                    .builds
                    .form
                    .as_ref()
                    .is_some_and(|form| form.id == Some(id));
                let (renamed, target, removed) = (payload.clone(), cx.weak_entity(), cx.weak_entity());
                let remove = library::ItemAction::offered(move |_, cx| {
                    let _ = removed.update(cx, |page, cx| page.remove_build(id, cx));
                });
                let rename = library::ItemAction::offered(move |window, cx| {
                    let _ = target.update(cx, |page, cx| page.rename_build(id, renamed.clone(), window, cx));
                });
                cards.push(
                    item.id.clone(),
                    payload.name.clone(),
                    library::workshop_card(
                        gpui::ElementId::Name(item.id.clone().into()),
                        payload.name.clone(),
                        meta,
                        selected,
                        badge,
                        (
                            library::CardIcon::Glyph(library::BUILD_ICON),
                            super::rooms::revision_date(item),
                        ),
                        cx,
                    ),
                    cx.listener(move |page, _, window, cx| page.select_build(id, payload.clone(), window, cx)),
                    library::CardMenu::new(rename, remove),
                );
            }
            if items.is_empty() {
                rows = rows.child(library::list_note(labels::EMPTY, cx));
            } else if count == 0 {
                rows = rows.child(library::list_note(labels::NO_MATCHES, cx));
            }
        }
    }
    let actions = page
        .builds
        .form
        .as_ref()
        .and_then(|form| form.id)
        .and_then(|id| cards.actions(&id.to_string()));
    let rows = cards.render(rows, cx);
    let new = library::new_button("build-new", labels::NEW)
        .disabled(page.builds.busy)
        .on_click(cx.listener(|page, _, window, cx| page.new_build(window, cx)));
    let editor = match &page.builds.form {
        Some(form) => editor(page, data, form, actions, cx),
        None => library::empty_detail(labels::SELECT, cx),
    };
    library::frame(
        library::sidebar("builds-rail", labels::BUILDS, new, search, rows, cx),
        editor,
        cx,
    )
}

fn editor(
    page: &WorkshopPage,
    data: &WorkshopData,
    form: &BuildForm,
    actions: Option<library::ItemActions>,
    cx: &mut Context<WorkshopPage>,
) -> library::Detail {
    let mut steps = div()
        .flex()
        .flex_col()
        .gap(px(28.0))
        .children(error_at(page, ErrorField::Steps, cx));
    for (index, step) in form.steps.iter().enumerate() {
        let controls = div()
            .flex()
            .gap_2()
            .child(
                Button::new(("build-up", index))
                    .label(labels::UP)
                    .outline()
                    .small()
                    .disabled(page.builds.busy || index == 0)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if let Some(target) = index.checked_sub(1) {
                            page.move_build_step(index, Some(target), cx);
                        }
                    })),
            )
            .child(
                Button::new(("build-down", index))
                    .label(labels::DOWN)
                    .outline()
                    .small()
                    .disabled(page.builds.busy || index + 1 == form.steps.len())
                    .on_click(cx.listener(move |page, _, _, cx| page.move_build_step(index, Some(index + 1), cx))),
            )
            .child(
                library::remove_button(("build-remove", index))
                    .disabled(page.builds.busy)
                    .on_click(cx.listener(move |page, _, _, cx| page.move_build_step(index, None, cx))),
            );
        // Each step is its own section: its number on the rule with its order controls, its fields two by two.
        let pair = |left: Div, right: Div| {
            div()
                .flex()
                .gap_3()
                .child(div().flex_1().min_w_0().child(left))
                .child(div().flex_1().min_w_0().child(right))
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(pair(
                text_field(
                    labels::INTERPRETER,
                    &step.interpreter,
                    ErrorField::Interpreter,
                    page,
                    cx,
                ),
                text_field(labels::COMMAND, &step.command, ErrorField::Command, page, cx),
            ))
            .child(pair(
                text_field(labels::CWD, &step.cwd, ErrorField::Cwd, page, cx),
                text_field(labels::TIMEOUT, &step.timeout, ErrorField::Timeout, page, cx),
            ));
        steps = steps.child(library::section(labels::step(index + 1), Some(controls), body, cx));
    }
    let add = Button::new("build-add-step")
        .label(labels::ADD_STEP)
        .outline()
        .small()
        .disabled(page.builds.busy)
        .on_click(cx.listener(|page, _, window, cx| page.add_build_step(window, cx)));
    // The step sections follow a heading-only Steps rule whose right end holds Add step.
    let fields = div()
        .flex()
        .flex_col()
        .gap(px(28.0))
        .children(error_at(page, ErrorField::General, cx))
        .children(error_at(page, ErrorField::Name, cx))
        .child(library::section(labels::STEPS, Some(add), steps, cx));
    let cancel = library::cancel_button("build-cancel")
        .label(labels::CANCEL)
        .disabled(page.builds.busy)
        .on_click(cx.listener(|page, _, _, cx| {
            page.builds.form = None;
            page.builds.error = None;
            cx.notify();
        }));
    let save = library::save_button("build-save")
        .label(labels::SAVE)
        .disabled(page.builds.busy)
        .on_click(cx.listener(|page, _, _, cx| page.save_build(cx)));
    let mut footer = library::DetailFooter::new(cancel, save);
    if let Some(id) = form.id {
        let item = id.to_string();
        footer = page.projects_footer(footer, super::link_choices(data, &item, |_| true), page.builds.busy, cx);
    }
    let header = build_header(data, form, actions, cx);
    library::detail("build-editor", header, library::panel().child(fields), footer, cx)
}

/// The open build's header, from the same values as its card; a new build is a draft with no menu yet.
fn build_header(
    data: &WorkshopData,
    form: &BuildForm,
    actions: Option<library::ItemActions>,
    cx: &mut Context<WorkshopPage>,
) -> library::DetailHeader {
    let icon = library::CardIcon::Glyph(library::BUILD_ICON);
    let saved = form.id.and_then(|id| {
        let item = data
            .builds
            .as_ref()
            .ok()?
            .iter()
            .find(|item| item.id == id.to_string())?;
        Some((current(item)?.name.clone(), linked_label(&item.id, data)))
    });
    let (Some((name, meta)), Some(actions)) = (saved, actions) else {
        return library::DetailHeader::new(icon, labels::NEW, crate::labels::workshop::LIBRARY_NOT_SAVED)
            .pill(library::pill(
                crate::labels::workshop::LIBRARY_DRAFT,
                library::PillTone::Yellow,
                cx,
            ))
            .name(&form.name);
    };
    let pill = if meta == labels::NOT_LINKED {
        library::pill(crate::labels::workshop::CARD_LOCAL, library::PillTone::Blue, cx)
    } else {
        library::pill(crate::labels::workshop::CARD_LINKED, library::PillTone::Cyan, cx)
    };
    library::DetailHeader::new(icon, name, meta)
        .pill(pill)
        .actions(actions)
        .name(&form.name)
        .control(div().children(form.target.clone()))
}

impl WorkshopPage {
    /// Links the open build to a project, or removes its link.
    pub(super) fn toggle_build_project(&mut self, project: String, on: bool, cx: &mut Context<Self>) {
        let Some(id) = self.builds.form.as_ref().and_then(|form| form.id) else {
            return;
        };
        let Some(data) = self.data.data.as_ref().and_then(|data| data.as_ref().ok()) else {
            return;
        };
        let item = id.to_string();
        let Some(revision) = data
            .builds
            .as_ref()
            .ok()
            .and_then(|items| items.iter().find(|candidate| candidate.id == item))
            .map(|item| item.current_revision)
        else {
            return;
        };
        let link = super::active_link(data, &item, &project).and_then(|link| Uuid::parse_str(&link.id).ok());
        if on == link.is_some() {
            return;
        }
        self.change_build_link(id, revision, project, link, cx);
    }
}
