//! Permission set definitions and the direct assignments of the agent being viewed.

use std::sync::Arc;

use gpui::{
    AppContext as _, Context, Div, ElementId, Entity, ParentElement as _, Render, Styled as _, Subscription, Window,
    div,
};
use gpui_kit::component::{Disableable as _, Sizable as _, checkbox::Checkbox, popover::Popover};
use hades::ticket::{
    AddPermissionSetInput, CapabilitySubject, ListPermissionSetsInput, PermissionEffect, PermissionOperation,
    PermissionRule, PermissionSet, PermissionSetsListedOutput, ResolveCapabilityAssignmentInput,
    ResolveProjectCapabilitiesInput, SetCapabilityAssignmentInput, SetGlobalCapabilityReferencesInput,
    SetPermissionRulesInput, dispatch_add_permission_set, dispatch_list_permission_sets,
    dispatch_resolve_capability_assignment, dispatch_resolve_project_capabilities, dispatch_set_capability_assignment,
    dispatch_set_global_capability_references, dispatch_set_permission_rules,
};
use hermes::{GlobalUnit, SharedProjects};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::components::{Button, InputState, library, project_store::ProjectStore};
use crate::labels::workshop as labels;

const OPERATIONS: [(&str, PermissionOperation, &str); 3] = [
    ("read", PermissionOperation::Read, labels::PERMISSION_READ),
    ("write", PermissionOperation::Write, labels::PERMISSION_WRITE),
    ("execute", PermissionOperation::Execute, labels::PERMISSION_EXECUTE),
];
const EFFECTS: [(Option<PermissionEffect>, &str); 4] = [
    (None, labels::PERMISSION_UNSET),
    (Some(PermissionEffect::Allow), labels::PERMISSION_ALLOW),
    (Some(PermissionEffect::Ask), labels::PERMISSION_ASK),
    (Some(PermissionEffect::Deny), labels::PERMISSION_DENY),
];

struct Draft {
    id: String,
    name: Option<(Entity<InputState>, Subscription)>,
    rules: Vec<PermissionRule>,
    references: Vec<String>,
}

pub(super) struct Permissions {
    domains: DomainServices,
    search: Entity<InputState>,
    order: Entity<library::OrderState>,
    catalog: Option<Arc<PermissionSetsListedOutput>>,
    draft: Option<Draft>,
    error: Option<&'static str>,
    saving: bool,
    generation: u64,
    _catalog_watch: Option<Subscription>,
    _watch: [Subscription; 2],
}

impl Permissions {
    pub(super) fn new(
        domains: DomainServices,
        search: Entity<InputState>,
        order: Entity<library::OrderState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            domains,
            catalog: None,
            draft: None,
            error: None,
            saving: false,
            generation: 0,
            _catalog_watch: ProjectStore::watch_global(GlobalUnit::Permissions, cx, Self::refresh),
            _watch: [
                cx.observe(&search, |_, _, cx| cx.notify()),
                cx.observe(&order, |_, _, cx| cx.notify()),
            ],
            search,
            order,
        };
        view.refresh(cx);
        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let task = self.domains.runtime.spawn(async move {
            store
                .query_global(GlobalUnit::Permissions, "sets", |requests| async move {
                    dispatch_list_permission_sets(&requests, ListPermissionSetsInput {}).await
                })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                if let Ok(Ok(catalog)) = result {
                    view.catalog = Some(catalog);
                    if view.error == Some(labels::PERMISSION_LOAD_FAILED) {
                        view.error = None;
                    }
                } else {
                    view.error = Some(labels::PERMISSION_LOAD_FAILED);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn edit(&mut self, set: Option<&PermissionSet>, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.error = None;
        self.draft = Some(if let Some(set) = set {
            Draft {
                id: set.id.clone(),
                name: None,
                rules: set.rules.clone(),
                references: self
                    .catalog
                    .as_ref()
                    .and_then(|catalog| catalog.references.get(&set.id))
                    .cloned()
                    .unwrap_or_default(),
            }
        } else {
            let name = cx.new(|cx| InputState::new(window, cx).placeholder(labels::PERMISSION_NEW));
            let watch = cx.observe(&name, |_, _, cx| cx.notify());
            Draft {
                id: Uuid::new_v4().to_string(),
                name: Some((name, watch)),
                rules: Vec::new(),
                references: Vec::new(),
            }
        });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        if self.saving {
            return;
        }
        let name = draft
            .name
            .as_ref()
            .map(|(input, _)| input.read(cx).value().trim().to_owned());
        if name.as_ref().is_some_and(String::is_empty) {
            return;
        }
        let (id, rules, references) = (draft.id.clone(), draft.rules.clone(), draft.references.clone());
        let exists = self
            .catalog
            .as_ref()
            .is_some_and(|catalog| catalog.permission_sets.iter().any(|set| set.id == id));
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            let mut created = false;
            if let Some(name) = name
                && !exists
            {
                if dispatch_add_permission_set(&requests, AddPermissionSetInput { id: id.clone(), name })
                    .await
                    .is_err()
                {
                    return (false, false);
                }
                created = true;
            }
            if dispatch_set_global_capability_references(
                &requests,
                SetGlobalCapabilityReferencesInput {
                    set_id: id.clone(),
                    references,
                },
            )
            .await
            .is_err()
            {
                return (created, false);
            }
            (
                created,
                dispatch_set_permission_rules(
                    &requests,
                    SetPermissionRulesInput {
                        project_id: None,
                        id,
                        rules,
                    },
                )
                .await
                .is_ok(),
            )
        });
        self.saving = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let (created, saved) = task.await.unwrap_or_default();
            let _ = weak.update(cx, |view, cx| {
                view.saving = false;
                if (created || saved)
                    && let Some(draft) = &mut view.draft
                {
                    draft.name = None;
                }
                if saved {
                    view.error = None;
                } else {
                    view.error = Some(labels::PERMISSION_SAVE_FAILED);
                }
                view.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn rules(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(OPERATIONS.map(|(key, operation, title)| {
                let effect = draft
                    .rules
                    .iter()
                    .filter(|rule| rule.operation == operation)
                    .map(|rule| rule.effect)
                    .max_by_key(|effect| {
                        EFFECTS
                            .iter()
                            .position(|(candidate, _)| *candidate == Some(*effect))
                    });
                let current = EFFECTS
                    .iter()
                    .position(|(candidate, _)| *candidate == effect);
                let target = cx.weak_entity();
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(title)
                    .child(library::segmented(
                        key,
                        EFFECTS.map(|(_, label)| label.into()),
                        current,
                        self.saving,
                        move |index, _, cx| {
                            let _ = target.update(cx, |view, cx| {
                                if let Some(draft) = &mut view.draft {
                                    draft.rules.retain(|rule| rule.operation != operation);
                                    if let Some(effect) = EFFECTS[*index].0 {
                                        draft.rules.push(PermissionRule { operation, effect });
                                    }
                                }
                                cx.notify();
                            });
                        },
                    ))
            }))
    }

    fn references(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        div().flex().flex_col().gap_2().children(
            self.catalog
                .iter()
                .flat_map(|catalog| &catalog.permission_sets)
                .filter(|set| set.id != draft.id)
                .map(|set| {
                    let id = set.id.clone();
                    Checkbox::new(ElementId::Name(["permission-reference-", &id].concat().into()))
                        .label(set.name.clone())
                        .checked(draft.references.contains(&id))
                        .disabled(self.saving)
                        .on_change(cx.listener(move |view, checked: &bool, _, cx| {
                            if let Some(draft) = &mut view.draft {
                                change_choice(&mut draft.references, &id, *checked);
                            }
                            cx.notify();
                        }))
                }),
        )
    }
}

fn change_choice(ids: &mut Vec<String>, id: &str, checked: bool) {
    ids.retain(|existing| existing != id);
    if checked {
        ids.push(id.to_owned());
    }
}

impl Render for Permissions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        if self.draft.is_none()
            && !self.saving
            && let Some(set) = self
                .catalog
                .as_ref()
                .and_then(|catalog| catalog.permission_sets.first())
                .cloned()
        {
            let error = self.error;
            self.edit(Some(&set), window, cx);
            self.error = error;
        }
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut cards = library::Cards::new("workshop-permissions", &self.order);
        cards.drafting(
            self.draft
                .as_ref()
                .is_some_and(|draft| draft.name.is_some()),
        );
        let icon = || library::CardIcon::Glyph(gpui_kit::component::IconName::FileText);
        let mut rows = div().flex().flex_col();
        let mut visible = false;
        for set in self
            .catalog
            .iter()
            .flat_map(|catalog| &catalog.permission_sets)
        {
            if !set.name.to_lowercase().contains(&query) {
                cards.hidden(set.id.clone());
                continue;
            }
            visible = true;
            let card = library::workshop_card(
                ElementId::Name(set.id.clone().into()),
                set.name.clone(),
                labels::PERMISSIONS,
                self.draft.as_ref().is_some_and(|draft| draft.id == set.id),
                library::pill(labels::PERMISSION_RULES, library::PillTone::Grape, cx),
                (
                    icon(),
                    (set.created_at >= 0).then(|| set.created_at.saturating_mul(1_000)),
                ),
                cx,
            );
            let (id, name, set) = (set.id.clone(), set.name.clone(), set.clone());
            let open = cx.listener(move |view, _, window, cx| view.edit(Some(&set), window, cx));
            cards.push(
                id,
                name,
                card,
                open,
                library::CardMenu::new(library::ItemAction::NotOffered, library::ItemAction::NotOffered),
            );
        }
        if !visible {
            let note = match &self.catalog {
                None => self.error.unwrap_or(labels::PERMISSION_LOADING),
                Some(catalog) if catalog.permission_sets.is_empty() => labels::PERMISSION_EMPTY,
                Some(_) => labels::LIBRARY_NO_MATCHES,
            };
            rows = rows.child(library::list_note(note, cx));
        }
        if self.error == Some(labels::PERMISSION_LOAD_FAILED) {
            rows = rows.child(
                Button::new("permissions-retry")
                    .outline()
                    .small()
                    .label(labels::TEAM_RETRY)
                    .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
            );
        }
        let create = library::new_button("permission-new", labels::PERMISSION_NEW)
            .disabled(self.saving || self.catalog.is_none())
            .on_click(cx.listener(|view, _, window, cx| view.edit(None, window, cx)));
        let sidebar = library::sidebar(
            "permissions-rail",
            labels::PERMISSIONS,
            create,
            &self.search,
            cards.render(rows, cx),
            cx,
        );
        let detail = if let Some(draft) = &self.draft {
            let saved = self.catalog.as_ref().and_then(|catalog| {
                catalog
                    .permission_sets
                    .iter()
                    .find(|set| set.id == draft.id)
            });
            let dirty = saved.is_none_or(|set| {
                set.rules != draft.rules
                    || self
                        .catalog
                        .as_ref()
                        .and_then(|catalog| catalog.references.get(&draft.id))
                        .map(Vec::as_slice)
                        .unwrap_or_default()
                        != draft.references.as_slice()
            });
            let mut header = library::DetailHeader::new(
                icon(),
                saved
                    .map_or(labels::PERMISSION_NEW, |set| set.name.as_str())
                    .to_owned(),
                labels::PERMISSIONS,
            );
            if let Some((name, _)) = &draft.name {
                header = header.name(name);
            }
            let body = library::panel()
                .child(library::section(
                    labels::PERMISSION_RULES,
                    None::<Div>,
                    self.rules(draft, cx),
                    cx,
                ))
                .child(library::section(
                    labels::PERMISSION_REFERENCES,
                    None::<Div>,
                    self.references(draft, cx),
                    cx,
                ));
            let cancel = library::cancel_button("permissions-cancel")
                .label(labels::STAGES_CANCEL)
                .disabled(self.saving || !dirty)
                .on_click(cx.listener(|view, _, window, cx| {
                    let saved = view
                        .draft
                        .as_ref()
                        .and_then(|draft| {
                            view.catalog
                                .as_ref()?
                                .permission_sets
                                .iter()
                                .find(|set| set.id == draft.id)
                        })
                        .cloned()
                        .or_else(|| view.catalog.as_ref()?.permission_sets.first().cloned());
                    view.draft = None;
                    view.error = None;
                    if let Some(set) = saved {
                        view.edit(Some(&set), window, cx);
                    }
                    cx.notify();
                }));
            let save = library::save_button("permissions-save")
                .label(labels::STAGES_SAVE)
                .disabled(
                    self.saving
                        || !dirty
                        || draft
                            .name
                            .as_ref()
                            .is_some_and(|(name, _)| name.read(cx).value().trim().is_empty()),
                )
                .on_click(cx.listener(|view, _, _, cx| view.save(cx)));
            let mut footer = library::DetailFooter::new(cancel, save);
            if let Some(error) = self.error {
                footer = footer.error(error);
            }
            library::detail("permissions-editor", header, body, footer, cx)
        } else {
            library::empty_detail(self.error.unwrap_or(labels::PERMISSION_EMPTY), cx)
        };
        library::frame(sidebar, detail, cx)
    }
}

type Projects = Vec<(String, String)>;
type ProjectPermissions = (Vec<PermissionSet>, Vec<String>);

async fn project_permissions(store: &SharedProjects, project: String, agent: String) -> Result<ProjectPermissions, ()> {
    let key = ["assignments:", &project, ":", &agent].concat();
    let catalog_key = ["sets:", &project].concat();
    let catalog_project = project.clone();
    let (available, assigned) = tokio::join!(
        store.query_global(GlobalUnit::Permissions, &catalog_key, |requests| async move {
            dispatch_resolve_project_capabilities(
                &requests,
                ResolveProjectCapabilitiesInput {
                    project_id: catalog_project,
                },
            )
            .await
        }),
        store.query_global(GlobalUnit::Permissions, &key, |requests| async move {
            dispatch_resolve_capability_assignment(
                &requests,
                ResolveCapabilityAssignmentInput {
                    project_id: project,
                    subject: CapabilitySubject::Agent(agent),
                },
            )
            .await
        }),
    );
    Ok((
        available.map_err(|_| ())?.permission_sets.clone(),
        assigned.map_err(|_| ())?.direct_set_ids.clone(),
    ))
}

pub(super) struct AgentPermissions {
    domains: DomainServices,
    agent: String,
    projects: Projects,
    rows: Vec<Option<Result<ProjectPermissions, ()>>>,
    saving: Option<String>,
    error: Option<String>,
    generation: u64,
    _watch: Option<Subscription>,
}

impl AgentPermissions {
    pub(super) fn new(domains: DomainServices, agent: String, projects: Projects, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            domains,
            agent,
            projects,
            rows: Vec::new(),
            saving: None,
            error: None,
            generation: 0,
            _watch: ProjectStore::watch_global(GlobalUnit::Permissions, cx, Self::refresh),
        };
        view.refresh(cx);
        view
    }

    pub(super) fn matches(&self, agent: &str, projects: &[(String, String)]) -> bool {
        self.agent == agent && self.projects == projects
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let agent = self.agent.clone();
        let projects = self.projects.clone();
        let task = self.domains.runtime.spawn(async move {
            futures_util::future::join_all(
                projects
                    .into_iter()
                    .map(|(project, _)| project_permissions(&store, project, agent.clone())),
            )
            .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.rows = result.map_or_else(
                    |_| vec![Some(Err(())); view.projects.len()],
                    |rows| rows.into_iter().map(Some).collect(),
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn assign(&mut self, project: String, set: &str, checked: bool, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        let Some(index) = self.projects.iter().position(|(id, _)| *id == project) else {
            return;
        };
        let Some(Some(Ok((sets, assigned)))) = self.rows.get(index) else {
            return;
        };
        if !sets.iter().any(|candidate| candidate.id == set) {
            return;
        }
        let mut ids = assigned.clone();
        change_choice(&mut ids, set, checked);
        let requests = self.domains.requests.clone();
        let input = SetCapabilityAssignmentInput {
            project_id: project.clone(),
            subject: CapabilitySubject::Agent(self.agent.clone()),
            set_ids: ids.clone(),
        };
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_set_capability_assignment(&requests, input).await });
        self.saving = Some(project.clone());
        self.error = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let saved = matches!(task.await, Ok(Ok(_)));
            let _ = weak.update(cx, |view, cx| {
                view.saving = None;
                if saved {
                    if let Some(index) = view.projects.iter().position(|(id, _)| *id == project)
                        && let Some(Some(Ok((_, assigned)))) = view.rows.get_mut(index)
                    {
                        *assigned = ids;
                    }
                } else {
                    view.error = Some(project);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn picker(&self, project: &str, sets: &[PermissionSet], assigned: &[String], cx: &Context<Self>) -> Popover {
        let names = assigned
            .iter()
            .map(|id| {
                sets.iter()
                    .find(|set| &set.id == id)
                    .map_or(id.as_str(), |set| set.name.as_str())
            })
            .collect::<Vec<_>>()
            .join(labels::LIST_SEPARATOR);
        let (project, sets, assigned) = (project.to_owned(), sets.to_vec(), assigned.to_vec());
        let disabled = self.saving.is_some() || sets.is_empty();
        let target = cx.weak_entity();
        Popover::new(ElementId::Name(["agent-permission-picker-", &project].concat().into()))
            .overlay_closable(true)
            .trigger(
                Button::new("agent-permission-trigger")
                    .outline()
                    .small()
                    .disabled(disabled)
                    .label(if names.is_empty() {
                        labels::PERMISSION_NONE.to_owned()
                    } else {
                        names
                    }),
            )
            .content(move |_, _, _| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(sets.iter().map(|set| {
                        let (project, target, id) = (project.clone(), target.clone(), set.id.clone());
                        Checkbox::new(ElementId::Name(["agent-permission-", &id].concat().into()))
                            .label(set.name.clone())
                            .checked(assigned.contains(&id))
                            .on_change(move |checked, _, cx| {
                                let _ = target.update(cx, |view, cx| {
                                    view.assign(project.clone(), &id, *checked, cx);
                                });
                            })
                    }))
            })
    }
}

impl Render for AgentPermissions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let mut body = library::list_box(cx);
        if self.projects.is_empty() {
            body = body.child(library::list_note(labels::PERMISSION_NO_PROJECTS, cx));
        }
        for (index, (project, name)) in self.projects.iter().enumerate() {
            let mut row = div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .p_2()
                .child(name.clone());
            row = match self.rows.get(index).and_then(Option::as_ref) {
                Some(Ok((sets, assigned))) => row.child(self.picker(project, sets, assigned, cx)),
                Some(Err(())) => row.child(labels::PERMISSION_LOAD_FAILED),
                None => row.child(labels::PERMISSION_LOADING),
            };
            if self.error.as_ref() == Some(project) {
                row = row.child(labels::PERMISSION_SAVE_FAILED);
            }
            body = body.child(row);
        }
        library::section(labels::PERMISSIONS, None::<Div>, body, cx)
    }
}
