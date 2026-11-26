//! The Workshop's named build library and direct editor.

use gpui::{
    AppContext as _, Context, Div, Entity, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
};
use uuid::Uuid;

use super::{WorkshopPage, data::WorkshopData};
use crate::components::{Button, library};
use crate::labels::builds as labels;
use hades::ticket::ProjectId;
use hades::workshop::{
    BuildPayload, BuildScope, BuildStep, BuildValidationError, LinkWorkInput, ROOM_PAYLOAD_VERSION, RoomPayload,
    SaveBuildInput, UnlinkWorkInput, WorkItemRow, WorkshopError,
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
    Scope,
    Steps,
    Interpreter,
    Command,
    Cwd,
    Timeout,
    General,
}

struct BuildForm {
    id: Option<Uuid>,
    scope: BuildScope,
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
        scope: payload.scope,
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

fn scope_label(scope: &BuildScope, data: &WorkshopData) -> String {
    match scope {
        BuildScope::Global => labels::GLOBAL.to_owned(),
        BuildScope::Project(id) => labels::project_scope(
            data.projects
                .iter()
                .find(|project| project.id == id.0)
                .map_or(id.0.as_str(), |project| project.name.as_str()),
        ),
    }
}

fn field_error(error: &WorkshopError) -> ErrorField {
    match error {
        WorkshopError::BuildScopeChanged => ErrorField::Scope,
        WorkshopError::InvalidBuild(error) => match error {
            BuildValidationError::Name => ErrorField::Name,
            BuildValidationError::Scope => ErrorField::Scope,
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
            scope: BuildScope::Global,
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
        self.builds.form = Some(build_form(Some(id), payload, window, cx));
        self.builds.error = None;
        cx.notify();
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
                scope: form.scope.clone(),
                name: form.name.read(cx).value().to_string(),
                steps,
            },
        };
        let Some(domains) = self.data.domains.clone() else {
            self.build_error(labels::SAVE_FAILED, cx);
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.build_error(labels::SAVE_FAILED, cx);
            return;
        };
        self.builds.busy = true;
        self.builds.error = None;
        let task = domains
            .runtime
            .spawn(async move { service.save_build(input).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                page.builds.busy = false;
                match result {
                    Ok(Ok(output)) => {
                        if let Some(form) = &mut page.builds.form {
                            form.id = Some(output.work_item_id);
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
                page.refresh_floor(cx);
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
                page.refresh_floor(cx);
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
    let mut cards = library::Cards::default();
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
                let meta = scope_label(&payload.scope, data);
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
                cards.push(
                    item.id.clone(),
                    payload.name.clone(),
                    library::card(
                        gpui::ElementId::Name(item.id.clone().into()),
                        div()
                            .truncate()
                            .child(payload.name.clone())
                            .into_any_element(),
                        meta,
                        selected,
                        None,
                        (
                            gpui_kit::component::IconName::FileText,
                            item.created_at.checked_mul(1000),
                        ),
                        cx,
                    )
                    .on_click(
                        cx.listener(move |page, _, window, cx| page.select_build(id, payload.clone(), window, cx)),
                    ),
                );
            }
            if items.is_empty() {
                rows = rows.child(library::list_note(labels::EMPTY, cx));
            } else if count == 0 {
                rows = rows.child(library::list_note(labels::NO_MATCHES, cx));
            }
        }
    }
    let rows = page.render_library_cards(cards, rows, cx);
    let new = library::new_button("build-new", labels::NEW)
        .disabled(page.builds.busy)
        .on_click(cx.listener(|page, _, window, cx| page.new_build(window, cx)));
    let editor = match &page.builds.form {
        Some(form) => editor(page, data, form, cx),
        None => library::panel().child(library::muted(labels::SELECT, cx)),
    };
    library::frame(
        library::sidebar("builds-rail", labels::BUILDS, new, search, rows, cx),
        editor,
        cx,
    )
}

fn editor(page: &WorkshopPage, data: &WorkshopData, form: &BuildForm, cx: &mut Context<WorkshopPage>) -> Div {
    let mut scope = div().flex().flex_wrap().gap_2();
    let mut choices = vec![(BuildScope::Global, labels::GLOBAL.to_owned())];
    choices.extend(data.projects.iter().map(|project| {
        (
            BuildScope::Project(ProjectId(project.id.clone())),
            labels::project_scope(&project.name),
        )
    }));
    for (index, (choice, label)) in choices.into_iter().enumerate() {
        let selected = form.scope == choice;
        scope = scope.child(
            Button::new(("build-scope", index))
                .label(label)
                .outline()
                .small()
                .selected(selected)
                .disabled(page.builds.busy || form.id.is_some())
                .on_click(cx.listener(move |page, _, _, cx| {
                    if let Some(form) = &mut page.builds.form
                        && form.id.is_none()
                    {
                        form.scope = choice.clone();
                    }
                    cx.notify();
                })),
        );
    }
    let mut steps = div()
        .flex()
        .flex_col()
        .gap_4()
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
                Button::new(("build-remove", index))
                    .label(labels::REMOVE)
                    .outline()
                    .small()
                    .disabled(page.builds.busy)
                    .on_click(cx.listener(move |page, _, _, cx| page.move_build_step(index, None, cx))),
            );
        steps = steps.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(library::heading(labels::step(index + 1), Some(controls)))
                .child(text_field(
                    labels::INTERPRETER,
                    &step.interpreter,
                    ErrorField::Interpreter,
                    page,
                    cx,
                ))
                .child(text_field(
                    labels::COMMAND,
                    &step.command,
                    ErrorField::Command,
                    page,
                    cx,
                ))
                .child(text_field(labels::CWD, &step.cwd, ErrorField::Cwd, page, cx))
                .child(text_field(
                    labels::TIMEOUT,
                    &step.timeout,
                    ErrorField::Timeout,
                    page,
                    cx,
                )),
        );
    }
    let add = Button::new("build-add-step")
        .label(labels::ADD_STEP)
        .outline()
        .small()
        .disabled(page.builds.busy)
        .on_click(cx.listener(|page, _, window, cx| page.add_build_step(window, cx)));
    let fields = div()
        .flex()
        .flex_col()
        .gap_4()
        .child(library::heading(labels::BUILDS, None))
        .children(error_at(page, ErrorField::General, cx))
        .child(text_field(labels::NAME, &form.name, ErrorField::Name, page, cx))
        .child(library::field(
            labels::SCOPE,
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(scope)
                .children(error_at(page, ErrorField::Scope, cx)),
            cx,
        ))
        .child(library::section(labels::STEPS, Some(div().child(add)), steps))
        .children(project_links(page, data, form, cx));
    let cancel = Button::new("build-cancel")
        .label(labels::CANCEL)
        .outline()
        .disabled(page.builds.busy)
        .on_click(cx.listener(|page, _, _, cx| {
            page.builds.form = None;
            page.builds.error = None;
            cx.notify();
        }));
    let save = Button::new("build-save")
        .label(labels::SAVE)
        .primary()
        .disabled(page.builds.busy)
        .on_click(cx.listener(|page, _, _, cx| page.save_build(cx)));
    library::panel()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(library::detail("build-editor", fields))
        .child(library::footer(cx).child(cancel).child(save))
}

fn project_links(
    page: &WorkshopPage,
    data: &WorkshopData,
    form: &BuildForm,
    cx: &mut Context<WorkshopPage>,
) -> Option<Div> {
    if form.scope != BuildScope::Global {
        return None;
    }
    let id = form.id?;
    let item = data
        .builds
        .as_ref()
        .ok()?
        .iter()
        .find(|item| item.id == id.to_string())?;
    let mut projects = div().flex().flex_col().gap_2();
    if data.projects.is_empty() {
        projects = projects.child(labels::NO_PROJECTS);
    }
    for (index, project) in data.projects.iter().enumerate() {
        let link = data
            .links
            .iter()
            .find(|link| !link.detached && link.work_item_id == item.id && link.project_id == project.id);
        let link_id = link.and_then(|link| Uuid::parse_str(&link.id).ok());
        let project_id = project.id.clone();
        let revision = item.current_revision;
        projects = projects.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(project.name.clone())
                .child(
                    Button::new(("build-project", index))
                        .label(if link.is_some() { labels::UNLINK } else { labels::APPLY })
                        .outline()
                        .small()
                        .disabled(page.builds.busy || (link.is_some() && link_id.is_none()))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.change_build_link(id, revision, project_id.clone(), link_id, cx)
                        })),
                ),
        );
    }
    Some(library::section(labels::PROJECTS, None, projects))
}
