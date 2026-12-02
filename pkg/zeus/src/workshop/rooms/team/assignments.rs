//! Permission assignment helpers for the installed team's harness.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, button::ButtonVariants as _,
    popover::Popover, switch::Switch,
};
use hades::project::ProjectMachineKind;
use hades::workshop::{
    ApplyWorkshopPermissionVersionInput, AttachWorkshopPermissionSetInput, DetachWorkshopPermissionSetInput,
    ListWorkshopPermissionSetsInput, PermissionAssignment, PermissionDefinition, PermissionSetsListedOutput,
    PermissionTarget, ReorderWorkshopPermissionAssignmentsInput, dispatch_list_workshop_permission_sets,
};
use hermes::GlobalUnit;

use crate::application::shell::services::DomainServices;
use crate::components::{Button, Input, InputState, library, project_store::ProjectStore};
use crate::labels::workshop as labels;

/// Retained assignments for one installed team and its provider.
pub(super) struct TeamAssignments {
    domains: DomainServices,
    team_id: String,
    provider: String,
    catalog: Option<Arc<PermissionSetsListedOutput>>,
    error: Option<String>,
    busy: bool,
    generation: u64,
    expanded_agent: Option<String>,
    selected_project: Option<String>,
    picker_search: Option<Entity<InputState>>,
    _search_watch: Option<Subscription>,
    _permissions_watch: Option<Subscription>,
    _projects_watch: Option<Subscription>,
}

enum AssignmentAction {
    Attach(AttachWorkshopPermissionSetInput),
    Detach(DetachWorkshopPermissionSetInput),
    Apply(ApplyWorkshopPermissionVersionInput),
    Reorder(ReorderWorkshopPermissionAssignmentsInput),
}

#[derive(Clone)]
struct AssignmentDrag {
    id: String,
    name: String,
}

impl Render for AssignmentDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        div()
            .bg(cx.theme().list_active)
            .px_3()
            .py_2()
            .child(self.name.clone())
    }
}

impl TeamAssignments {
    pub(super) fn new(team_id: String, provider: String, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let projects_watch = ProjectStore::global(cx).map(|store| cx.observe(&store, |_, _, cx| cx.notify()));
        let mut view = Self {
            domains,
            team_id,
            provider,
            catalog: None,
            error: None,
            busy: false,
            generation: 0,
            expanded_agent: None,
            selected_project: None,
            picker_search: None,
            _search_watch: None,
            _permissions_watch: ProjectStore::watch_global(GlobalUnit::Permissions, cx, Self::refresh),
            _projects_watch: projects_watch,
        };
        view.refresh(cx);
        view
    }

    /// The current project list, kept current by the shared store.
    pub(super) fn projects(&self) -> Option<hermes::ProjectList> {
        self.domains.store.projects()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let task = self.domains.runtime.spawn(async move {
            store
                .query_global(GlobalUnit::Permissions, "sets", |requests| async move {
                    dispatch_list_workshop_permission_sets(&requests, ListWorkshopPermissionSetsInput {}).await
                })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(catalog)) => {
                        view.catalog = Some(catalog);
                        view.error = None;
                    }
                    _ => view.error = Some(labels::PERMISSION_LOAD_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn attach(&mut self, target: PermissionTarget, set_id: String, cx: &mut Context<Self>) {
        let Some(catalog) = &self.catalog else { return };
        let Some(set) = definitions_for_harness(&catalog.definitions, &self.provider).find(|set| set.id == set_id)
        else {
            return;
        };
        let Some(input) = attach_request(set, &catalog.assignments, target, &self.provider) else {
            self.error = Some(labels::PERMISSION_ORDER_FULL.to_owned());
            cx.notify();
            return;
        };
        self.perform(AssignmentAction::Attach(input), cx);
    }

    fn perform(&mut self, action: AssignmentAction, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(service) = self.domains.workshop.clone() else {
            self.error = Some(labels::PERMISSION_ASSIGN_FAILED.to_owned());
            cx.notify();
            return;
        };
        self.busy = true;
        self.error = None;
        let task = self.domains.runtime.spawn(async move {
            match action {
                AssignmentAction::Attach(input) => service
                    .attach_workshop_permission_set(input)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                AssignmentAction::Detach(input) => service
                    .detach_workshop_permission_set(input)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                AssignmentAction::Apply(input) => service
                    .apply_workshop_permission_version(input)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                AssignmentAction::Reorder(input) => service
                    .reorder_workshop_permission_assignments(input)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(Ok(())) => {
                        view.domains
                            .store
                            .invalidate_global(GlobalUnit::Permissions);
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(labels::PERMISSION_ASSIGN_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reorder(&mut self, target: &PermissionTarget, from: &str, to: &str, cx: &mut Context<Self>) {
        let Some(catalog) = &self.catalog else { return };
        let ids = direct_assignments(&catalog.assignments, target, &self.provider)
            .into_iter()
            .map(|entry| entry.id.clone())
            .collect();
        if let Some(ids) = move_assignment(ids, from, to) {
            self.perform(AssignmentAction::Reorder(reorder_request(ids)), cx);
        }
    }

    fn picker(&self, id: &'static str, target: PermissionTarget, cx: &Context<Self>) -> Popover {
        let mut choices = Vec::new();
        let query = self
            .picker_search
            .as_ref()
            .map(|search| search.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        if let Some(catalog) = &self.catalog {
            let direct = direct_assignments(&catalog.assignments, &target, &self.provider);
            for set in definitions_for_harness(&catalog.definitions, &self.provider) {
                if set.name.to_lowercase().contains(&query) {
                    let assignment = direct
                        .iter()
                        .find(|entry| entry.set_id == set.id)
                        .map(|entry| entry.id.clone());
                    choices.push((set.id.clone(), set.name.clone(), assignment));
                }
            }
        }
        let owner = cx.weak_entity();
        let open_owner = owner.clone();
        let search = self.picker_search.clone();
        Popover::new(id)
            .on_open_change(move |open, window, cx| {
                if *open {
                    let _ = open_owner.update(cx, |view, cx| {
                        let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::PERMISSION_FIND_SET));
                        view._search_watch = Some(cx.observe(&input, |_, _, cx| cx.notify()));
                        view.picker_search = Some(input);
                        cx.notify();
                    });
                }
            })
            .trigger(
                Button::new(id)
                    .outline()
                    .small()
                    .label(labels::PERMISSION_ADD_SETS),
            )
            .content(move |_, _, cx| {
                let theme = cx.theme();
                let (muted, hover) = (theme.muted_foreground, theme.selection);
                let mut list = div()
                    .id("team-permission-choices")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(px(320.0))
                    .overflow_y_scroll();
                for (index, (id, name, assignment)) in choices.iter().enumerate() {
                    let (id, target, owner, assignment) =
                        (id.clone(), target.clone(), owner.clone(), assignment.clone());
                    let on = assignment.is_some();
                    let toggle: Rc<dyn Fn(&mut App)> = Rc::new(move |cx| {
                        let _ = owner.update(cx, |view, cx| {
                            if let Some(assignment) = &assignment {
                                view.perform(AssignmentAction::Detach(detach_request(assignment.clone())), cx);
                            } else {
                                view.attach(target.clone(), id.clone(), cx);
                            }
                        });
                    });
                    let switch_toggle = Rc::clone(&toggle);
                    list = list.child(
                        div()
                            .id(("team-permission-choice", index))
                            .flex()
                            .items_center()
                            .gap_3()
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(2.0))
                            .cursor_pointer()
                            .hover(move |row| row.bg(hover))
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .child(
                                Switch::new(("team-permission-switch", index))
                                    .checked(on)
                                    .on_change(move |_, _, cx| switch_toggle(cx)),
                            )
                            .on_click(move |_, _, cx| toggle(cx)),
                    );
                }
                if choices.is_empty() {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .text_sm()
                            .text_color(muted)
                            .child(labels::LIBRARY_NO_MATCHES),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .w(px(360.0))
                    .children(search.as_ref().map(|search| {
                        Input::new(search)
                            .focus_bordered(false)
                            .prefix(Icon::new(IconName::Search).small().text_color(muted))
                            .w_full()
                    }))
                    .child(list)
            })
    }

    fn direct_rows(&self, target: &PermissionTarget, empty: &'static str, cx: &mut Context<Self>) -> Div {
        let mut rows = library::list_box(cx);
        if let Some(catalog) = &self.catalog {
            let direct = direct_assignments(&catalog.assignments, target, &self.provider);
            if direct.is_empty() {
                rows = rows.child(div().px_3().py_2().child(library::muted(empty, cx)));
            }
            for (index, entry) in direct.iter().enumerate() {
                let set = catalog
                    .definitions
                    .iter()
                    .find(|set| set.id == entry.set_id);
                let name = set.map_or_else(|| entry.set_id.clone(), |set| set.name.clone());
                let latest = set.and_then(|set| set.versions.iter().map(|version| version.revision).max());
                let mut actions = div().flex().items_center().justify_end().gap_2();
                for (direction, neighbor, label) in [
                    (
                        "up",
                        index.checked_sub(1).and_then(|i| direct.get(i)),
                        labels::LIBRARY_MOVE_UP,
                    ),
                    ("down", direct.get(index + 1), labels::LIBRARY_MOVE_DOWN),
                ] {
                    let target = target.clone();
                    let from = entry.id.clone();
                    let to = neighbor.map(|entry| entry.id.clone());
                    actions = actions.child(
                        Button::new(ElementId::Name(
                            ["permission-move-", direction, "-", &entry.id]
                                .concat()
                                .into(),
                        ))
                        .outline()
                        .small()
                        .label(label)
                        .disabled(to.is_none() || self.busy)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(to) = &to {
                                view.reorder(&target, &from, to, cx);
                            }
                        })),
                    );
                }
                if let Some(revision) = newer_revision(entry.approved_revision, latest) {
                    let assignment_id = entry.id.clone();
                    actions = actions
                        .child(library::muted(labels::PERMISSION_NEWER_SAVED, cx))
                        .child(
                            Button::new(ElementId::Name(["permission-apply-", &entry.id].concat().into()))
                                .outline()
                                .small()
                                .label(labels::PERMISSION_APPLY)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.perform(
                                        AssignmentAction::Apply(apply_request(assignment_id.clone(), revision)),
                                        cx,
                                    )
                                })),
                        );
                }
                let assignment_id = entry.id.clone();
                actions = actions.child(
                    library::remove_button(ElementId::Name(["permission-detach-", &entry.id].concat().into()))
                        .disabled(self.busy)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.perform(AssignmentAction::Detach(detach_request(assignment_id.clone())), cx)
                        })),
                );
                let drag = AssignmentDrag {
                    id: entry.id.clone(),
                    name: name.clone(),
                };
                let target = target.clone();
                let destination = entry.id.clone();
                rows = rows.child(
                    div()
                        .id(ElementId::Name(["permission-drop-", &entry.id].concat().into()))
                        .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                        .on_drop(cx.listener(move |view, drag: &AssignmentDrag, _, cx| {
                            view.reorder(&target, &drag.id, &destination, cx)
                        }))
                        .child(library::list_row(
                            index == 0,
                            name,
                            None,
                            Some(actions.into_any_element()),
                            cx,
                        )),
                );
            }
        } else if self.error.is_none() {
            rows = rows.child(library::muted(labels::PERMISSION_LOADING, cx));
        }
        rows
    }

    /// The names of the sets that apply to an agent across projects: the team's, then its own.
    pub(super) fn agent_set_names(&self, agent_id: &str) -> Vec<String> {
        let Some(catalog) = &self.catalog else { return Vec::new() };
        let mut names: Vec<String> = Vec::new();
        for (_, assignments) in inherited_groups(&catalog.assignments, &self.team_id, agent_id, &self.provider) {
            for entry in assignments {
                let name = catalog
                    .definitions
                    .iter()
                    .find(|set| set.id == entry.set_id)
                    .map_or_else(|| entry.set_id.clone(), |set| set.name.clone());
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }

    /// The Show/Hide Permissions button beside an agent's model selector.
    pub(super) fn permissions_toggle(&self, agent_id: &str, agent_name: &str, cx: &mut Context<Self>) -> Button {
        let expanded = self.expanded_agent.as_deref() == Some(agent_id);
        let id = agent_id.to_owned();
        Button::new(ElementId::Name(["permission-disclosure-", agent_id].concat().into()))
            .outline()
            .label(if expanded {
                labels::PERMISSION_HIDE
            } else {
                labels::PERMISSION_SHOW
            })
            .accessibility_label(labels::permission_disclosure(agent_name, expanded))
            .on_click(cx.listener(move |view, _, _, cx| {
                view.expanded_agent = toggle_expanded(view.expanded_agent.as_deref(), &id);
                view.selected_project = None;
                cx.notify();
            }))
    }

    /// The agent's permissions, shown beneath its row while expanded.
    pub(super) fn agent_panel(&self, agent_id: &str, cx: &mut Context<Self>) -> Option<Div> {
        (self.expanded_agent.as_deref() == Some(agent_id)).then(|| {
            self.agent_permissions(agent_id, cx)
                .px_3()
                .py_3()
                .border_t_1()
                .border_color(cx.theme().border)
        })
    }

    fn project_picker(&self, projects: &[(String, String)], selected: Option<&str>, cx: &Context<Self>) -> Popover {
        let choices = projects.to_vec();
        let title = selected
            .and_then(|id| projects.iter().find(|(project_id, _)| project_id == id))
            .map_or_else(
                || labels::PERMISSION_CHOOSE_PROJECT.to_owned(),
                |(_, name)| name.clone(),
            );
        let owner = cx.weak_entity();
        Popover::new("permission-project-picker")
            .trigger(
                Button::new("permission-project-trigger")
                    .outline()
                    .small()
                    .label(title),
            )
            .content(move |_, _, _| {
                div()
                    .flex()
                    .flex_col()
                    .children(choices.iter().enumerate().map(|(index, (id, name))| {
                        let (id, owner) = (id.clone(), owner.clone());
                        Button::new(("permission-project-choice", index))
                            .ghost()
                            .label(name.clone())
                            .on_click(move |_, _, cx| {
                                let _ = owner.update(cx, |view, cx| {
                                    view.selected_project = Some(id.clone());
                                    cx.notify();
                                });
                            })
                    }))
            })
    }

    fn agent_permissions(&self, agent_id: &str, cx: &mut Context<Self>) -> Div {
        let global = PermissionTarget::AgentGlobal {
            agent_id: agent_id.to_owned(),
        };
        let projects_result = self.projects();
        let projects: Vec<_> = projects_result
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(|projects| {
                projects
                    .iter()
                    .filter(|project| project.machine_kind == ProjectMachineKind::UserRepository)
                    .map(|project| (project.id.clone(), project.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let selected = self
            .selected_project
            .as_deref()
            .filter(|id| projects.iter().any(|(project, _)| project == id))
            .or_else(|| projects.first().map(|(id, _)| id.as_str()));
        let mut project_controls = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().child(labels::PERMISSION_IN_PROJECT))
            .child(self.project_picker(&projects, selected, cx));
        let mut project_rows = div().flex().flex_col().gap_3();
        if let Some(project_id) = selected {
            let target = PermissionTarget::AgentProject {
                agent_id: agent_id.to_owned(),
                project_id: project_id.to_owned(),
            };
            project_controls =
                project_controls.child(self.picker("agent-project-permission-picker", target.clone(), cx));
            project_rows = project_rows.child(self.direct_rows(&target, labels::PERMISSION_PROJECT_EMPTY, cx));
            project_rows = project_rows.child(self.inherited_rows(agent_id, cx));
        } else {
            let message = match projects_result {
                Some(Err(_)) => labels::PERMISSION_PROJECTS_FAILED,
                Some(Ok(_)) => labels::PERMISSION_NO_PROJECTS,
                None => labels::PERMISSION_LOADING,
            };
            project_rows = project_rows.child(library::muted(message, cx));
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(labels::PERMISSION_ALL_PROJECTS))
                    .child(self.picker("agent-global-permission-picker", global.clone(), cx)),
            )
            .child(self.direct_rows(&global, labels::PERMISSION_NONE, cx))
            .child(project_controls)
            .child(project_rows);
        if let Some(error) = &self.error {
            body = body.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        body
    }

    fn inherited_rows(&self, agent_id: &str, cx: &mut Context<Self>) -> Div {
        let mut group = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::PERMISSION_INHERITED);
        if let Some(catalog) = &self.catalog {
            for (label, assignments) in inherited_groups(&catalog.assignments, &self.team_id, agent_id, &self.provider)
            {
                if assignments.is_empty() {
                    continue;
                }
                group = group.child(library::muted(label, cx));
                let mut list = library::list_box(cx);
                for (index, entry) in assignments.into_iter().enumerate() {
                    let name = catalog
                        .definitions
                        .iter()
                        .find(|set| set.id == entry.set_id)
                        .map_or_else(|| entry.set_id.clone(), |set| set.name.clone());
                    list = list.child(library::list_row(index == 0, name, None, None, cx));
                }
                group = group.child(list);
            }
        }
        group
    }

    /// The Team section, intended for composition in the installed team's detail.
    fn section(&self, cx: &mut Context<Self>) -> Div {
        let target = PermissionTarget::Team {
            team_id: self.team_id.clone(),
        };
        let mut content = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.direct_rows(&target, labels::PERMISSION_NONE, cx));
        if let Some(error) = &self.error {
            content = content.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        let picker = self.picker("team-permission-picker", target, cx);
        library::section(labels::TEAM_PERMISSIONS, Some(picker), content, cx)
    }
}

impl Render for TeamAssignments {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        self.section(cx)
    }
}

/// Only definitions for the installed harness can be offered for assignment.
fn definitions_for_harness<'a>(
    definitions: &'a [PermissionDefinition],
    harness: &'a str,
) -> impl Iterator<Item = &'a PermissionDefinition> {
    definitions
        .iter()
        .filter(move |definition| definition.harness == harness)
}

/// Assignments are scoped to one target and harness; position is local to that scope.
fn matches_target(left: &PermissionTarget, right: &PermissionTarget) -> bool {
    match (left, right) {
        (PermissionTarget::Team { team_id: a }, PermissionTarget::Team { team_id: b }) => a == b,
        (PermissionTarget::AgentGlobal { agent_id: a }, PermissionTarget::AgentGlobal { agent_id: b }) => a == b,
        (
            PermissionTarget::AgentProject {
                agent_id: a,
                project_id: ap,
            },
            PermissionTarget::AgentProject {
                agent_id: b,
                project_id: bp,
            },
        ) => a == b && ap == bp,
        _ => false,
    }
}

/// Return the direct assignments in their explicit order.
fn direct_assignments<'a>(
    assignments: &'a [PermissionAssignment],
    target: &PermissionTarget,
    harness: &str,
) -> Vec<&'a PermissionAssignment> {
    let mut direct: Vec<_> = assignments
        .iter()
        .filter(|entry| entry.harness == harness && matches_target(&entry.target, target))
        .collect();
    direct.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.id.cmp(&right.id))
    });
    direct
}

/// Appending must not wrap an exhausted position into an earlier order.
fn next_position(assignments: &[&PermissionAssignment]) -> Option<i64> {
    match assignments.iter().map(|entry| entry.position).max() {
        Some(position) => position.checked_add(1),
        None => Some(0),
    }
}

fn attach_request(
    set: &PermissionDefinition,
    assignments: &[PermissionAssignment],
    target: PermissionTarget,
    harness: &str,
) -> Option<AttachWorkshopPermissionSetInput> {
    if set.harness != harness {
        return None;
    }
    let revision = set.versions.iter().map(|version| version.revision).max()?;
    let position = next_position(&direct_assignments(assignments, &target, harness))?;
    Some(AttachWorkshopPermissionSetInput {
        target,
        harness: harness.to_owned(),
        set_id: set.id.clone(),
        revision,
        position,
    })
}

fn detach_request(assignment_id: String) -> DetachWorkshopPermissionSetInput {
    DetachWorkshopPermissionSetInput { assignment_id }
}

fn apply_request(assignment_id: String, revision: i64) -> ApplyWorkshopPermissionVersionInput {
    ApplyWorkshopPermissionVersionInput {
        assignment_id,
        revision,
    }
}

fn reorder_request(assignment_ids: Vec<String>) -> ReorderWorkshopPermissionAssignmentsInput {
    ReorderWorkshopPermissionAssignmentsInput { assignment_ids }
}

fn move_assignment(mut ids: Vec<String>, from: &str, to: &str) -> Option<Vec<String>> {
    let source = ids.iter().position(|id| id == from)?;
    let destination = ids.iter().position(|id| id == to)?;
    if source == destination {
        return None;
    }
    let id = ids.remove(source);
    ids.insert(destination, id);
    Some(ids)
}

/// The inherited section consists only of its two read-only source groups.
fn inherited_groups<'a>(
    assignments: &'a [PermissionAssignment],
    team_id: &str,
    agent_id: &str,
    harness: &str,
) -> [(&'static str, Vec<&'a PermissionAssignment>); 2] {
    [
        (
            labels::PERMISSION_FROM_TEAM,
            direct_assignments(
                assignments,
                &PermissionTarget::Team {
                    team_id: team_id.to_owned(),
                },
                harness,
            ),
        ),
        (
            labels::PERMISSION_FROM_ALL_PROJECTS,
            direct_assignments(
                assignments,
                &PermissionTarget::AgentGlobal {
                    agent_id: agent_id.to_owned(),
                },
                harness,
            ),
        ),
    ]
}

fn newer_revision(approved: i64, latest: Option<i64>) -> Option<i64> {
    latest.filter(|revision| *revision > approved)
}

fn toggle_expanded(current: Option<&str>, agent: &str) -> Option<String> {
    if current == Some(agent) {
        None
    } else {
        Some(agent.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assignment(id: &str, target: PermissionTarget, harness: &str, position: i64) -> PermissionAssignment {
        PermissionAssignment {
            id: id.to_owned(),
            target,
            harness: harness.to_owned(),
            set_id: id.to_owned(),
            approved_revision: 1,
            position,
            created_at: 0,
        }
    }

    #[test]
    fn direct_order_and_append_are_local_to_target_and_harness() {
        let team = || PermissionTarget::Team { team_id: "team".into() };
        let entries = vec![
            assignment("later", team(), "codex", 7),
            assignment("earlier", team(), "codex", 2),
            assignment("other harness", team(), "opencode", 99),
            assignment(
                "other target",
                PermissionTarget::AgentGlobal {
                    agent_id: "agent".into(),
                },
                "codex",
                100,
            ),
        ];
        let direct = direct_assignments(&entries, &team(), "codex");
        assert_eq!(
            direct
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            ["earlier", "later"]
        );
        assert_eq!(next_position(&direct), Some(8));
        assert_eq!(next_position(&[]), Some(0));
    }

    #[test]
    fn append_does_not_wrap() {
        let entry = assignment(
            "full",
            PermissionTarget::Team { team_id: "team".into() },
            "codex",
            i64::MAX,
        );
        assert_eq!(next_position(&[&entry]), None);
    }

    #[test]
    fn picker_definitions_match_the_installed_harness() {
        let definitions = [
            PermissionDefinition {
                id: "one".into(),
                name: "One".into(),
                harness: "codex".into(),
                created_at: 0,
                versions: vec![],
            },
            PermissionDefinition {
                id: "two".into(),
                name: "Two".into(),
                harness: "opencode".into(),
                created_at: 0,
                versions: vec![],
            },
        ];
        assert_eq!(
            definitions_for_harness(&definitions, "codex")
                .map(|set| set.id.as_str())
                .collect::<Vec<_>>(),
            ["one"]
        );
    }

    fn versioned_set(harness: &str) -> PermissionDefinition {
        PermissionDefinition {
            id: "set".into(),
            name: "Set".into(),
            harness: harness.into(),
            created_at: 0,
            versions: vec![
                hades::workshop::PermissionVersion {
                    revision: 1,
                    payload: serde_json::json!({}),
                    created_at: 0,
                },
                hades::workshop::PermissionVersion {
                    revision: 3,
                    payload: serde_json::json!({}),
                    created_at: 1,
                },
            ],
        }
    }

    #[test]
    fn attach_uses_latest_saved_version_and_scope_local_append_for_every_provider() {
        for provider in ["opencode", "claude", "codex", "grok", "agy"] {
            let set = versioned_set(provider);
            let targets = [
                PermissionTarget::Team { team_id: "team".into() },
                PermissionTarget::AgentGlobal {
                    agent_id: "agent".into(),
                },
                PermissionTarget::AgentProject {
                    agent_id: "agent".into(),
                    project_id: "project".into(),
                },
            ];
            for target in targets {
                let existing = assignment("prior", target.clone(), provider, 7);
                let request: AttachWorkshopPermissionSetInput =
                    attach_request(&set, &[existing], target.clone(), provider).unwrap();
                assert!(matches_target(&request.target, &target));
                assert_eq!(request.harness, provider);
                assert_eq!(request.set_id, "set");
                assert_eq!(request.revision, 3);
                assert_eq!(request.position, 8);
                assert!(attach_request(&set, &[], target, "wrong-provider").is_none());
            }
        }
    }

    #[test]
    fn project_direct_entries_do_not_include_team_or_global_inheritance() {
        let team = PermissionTarget::Team { team_id: "team".into() };
        let global = PermissionTarget::AgentGlobal {
            agent_id: "agent".into(),
        };
        let project = PermissionTarget::AgentProject {
            agent_id: "agent".into(),
            project_id: "project".into(),
        };
        let entries = vec![
            assignment("team", team.clone(), "codex", 0),
            assignment("global", global.clone(), "codex", 0),
        ];
        assert!(direct_assignments(&entries, &project, "codex").is_empty());
        assert_eq!(direct_assignments(&entries, &team, "codex")[0].id, "team");
        assert_eq!(direct_assignments(&entries, &global, "codex")[0].id, "global");
        let groups = inherited_groups(&entries, "team", "agent", "codex");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0, labels::PERMISSION_FROM_TEAM);
        assert_eq!(groups[0].1[0].id, "team");
        assert_eq!(groups[1].0, labels::PERMISSION_FROM_ALL_PROJECTS);
        assert_eq!(groups[1].1[0].id, "global");
        assert!(groups.iter().all(|(label, _)| !label.contains("Allowed")));
    }

    #[test]
    fn newer_saved_revision_does_not_change_the_approved_revision() {
        assert_eq!(newer_revision(1, Some(3)), Some(3));
        assert_eq!(newer_revision(3, Some(3)), None);
        assert_eq!(newer_revision(3, None), None);
    }

    #[test]
    fn privileged_detach_and_apply_inputs_pin_the_assignment_and_revision() {
        let detach: DetachWorkshopPermissionSetInput = detach_request("assignment".into());
        assert_eq!(detach.assignment_id, "assignment");
        let apply: ApplyWorkshopPermissionVersionInput = apply_request("assignment".into(), 3);
        assert_eq!(apply.assignment_id, "assignment");
        assert_eq!(apply.revision, 3);
    }

    #[test]
    fn reorder_request_keeps_the_complete_requested_order() {
        let target = PermissionTarget::Team { team_id: "team".into() };
        let entries = vec![
            assignment("first", target.clone(), "codex", 0),
            assignment("second", target.clone(), "codex", 1),
            assignment(
                "other",
                PermissionTarget::AgentGlobal {
                    agent_id: "agent".into(),
                },
                "codex",
                0,
            ),
        ];
        let direct = direct_assignments(&entries, &target, "codex");
        let ids = move_assignment(direct.iter().map(|entry| entry.id.clone()).collect(), "second", "first").unwrap();
        let input = reorder_request(ids);
        assert_eq!(input.assignment_ids, ["second", "first"]);
        assert!(move_assignment(vec!["first".into()], "missing", "first").is_none());
    }

    #[test]
    fn disclosure_switches_or_closes_one_agent() {
        let first = toggle_expanded(None, "first");
        assert_eq!(first.as_deref(), Some("first"));
        let second = toggle_expanded(first.as_deref(), "second");
        assert_eq!(second.as_deref(), Some("second"));
        assert_eq!(toggle_expanded(second.as_deref(), "second"), None);
    }
}
