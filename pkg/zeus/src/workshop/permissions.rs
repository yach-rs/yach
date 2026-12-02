//! Harness-native permission set definitions and revision history.

use std::collections::BTreeMap;
use std::sync::Arc;

use corv::{GetProviderPolicySchemaInput, ProviderRuntimeState, dispatch_get_provider_policy_schema};
use gpui::{
    AppContext as _, Context, ElementId, Entity, ParentElement as _, Render, Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Editor, EditorState},
    popover::Popover,
};
use hades::app::discuss_context_operation;
use hades::project::validate_slot_value;
use hades::utils::acp_registry;
use hades::workshop::{
    CreateWorkshopPermissionSetInput, DeleteWorkshopPermissionSetInput, ListWorkshopPermissionSetsInput,
    PermissionAssignment, PermissionDefinition, PermissionSetsListedOutput, PermissionTarget,
    RenameWorkshopPermissionSetInput, SaveWorkshopPermissionSetVersionInput, WorkshopError,
    dispatch_create_workshop_permission_set, dispatch_delete_workshop_permission_set,
    dispatch_list_workshop_permission_sets, dispatch_rename_workshop_permission_set,
    dispatch_save_workshop_permission_set_version,
};
use hermes::GlobalUnit;
use serde_json::{Value, json};

use crate::application::shell::services::DomainServices;
use crate::components::{Button, InputState, library, project_store::ProjectStore};
use crate::labels::providers as provider_labels;
use crate::labels::workshop as labels;

struct Draft {
    saved: Option<PermissionDefinition>,
    name: Entity<InputState>,
    payload: Entity<EditorState>,
    harness: Option<String>,
    schema: Option<Value>,
    schema_failed: bool,
    schema_generation: u64,
    _watches: [Subscription; 2],
}

impl Draft {
    fn selector_disabled(&self, saving: bool) -> bool {
        selector_disabled(self.saved.as_ref(), saving)
    }
}

fn selector_disabled(saved: Option<&PermissionDefinition>, saving: bool) -> bool {
    saved.is_some() || saving
}

enum SaveRequest {
    Create(CreateWorkshopPermissionSetInput),
    Version(SaveWorkshopPermissionSetVersionInput),
}

fn save_request(
    saved: Option<&PermissionDefinition>,
    name: String,
    harness: String,
    payload: Value,
) -> Result<SaveRequest, WorkshopError> {
    match saved {
        Some(set) if set.harness != harness => Err(WorkshopError::PermissionHarnessImmutable),
        Some(set) => Ok(SaveRequest::Version(SaveWorkshopPermissionSetVersionInput {
            set_id: set.id.clone(),
            payload,
            expected_revision: set.versions.iter().map(|v| v.revision).max().unwrap_or(0),
            harness: Some(harness),
        })),
        None => Ok(SaveRequest::Create(CreateWorkshopPermissionSetInput {
            name,
            harness,
            payload,
        })),
    }
}

/// Display names for permission targets, read from the installed team catalog.
#[derive(Default)]
struct TargetNames {
    teams: BTreeMap<String, String>,
    agents: BTreeMap<String, String>,
}

impl TargetNames {
    fn from_catalog(catalog: &Value) -> Self {
        let mut names = Self::default();
        let entries = catalog.get("entries").and_then(Value::as_array);
        for entry in entries.into_iter().flatten() {
            let Some(leader) = entry.get("leaderId").and_then(Value::as_str) else {
                continue;
            };
            if let Some(name) = entry.get("name").and_then(Value::as_str) {
                names.teams.insert(leader.to_owned(), name.to_owned());
            }
            for member in entry
                .get("members")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let (Some(id), Some(name)) = (
                    member.get("agentId").and_then(Value::as_str),
                    member.get("name").and_then(Value::as_str),
                ) {
                    names.agents.insert(id.to_owned(), name.to_owned());
                }
            }
        }
        names
    }

    fn agent<'a>(&'a self, id: &'a str) -> &'a str {
        self.agents.get(id).map_or(id, String::as_str)
    }

    /// One name per attachment of the set, in first-seen order without repeats.
    fn attachments(
        &self,
        set_id: &str,
        assignments: &[PermissionAssignment],
        projects: &[(String, String)],
    ) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for entry in assignments.iter().filter(|entry| entry.set_id == set_id) {
            let name = match &entry.target {
                PermissionTarget::Team { team_id } => self
                    .teams
                    .get(team_id)
                    .cloned()
                    .unwrap_or_else(|| self.agent(team_id).to_owned()),
                PermissionTarget::AgentGlobal { agent_id } => self.agent(agent_id).to_owned(),
                PermissionTarget::AgentProject { agent_id, project_id } => {
                    let project = projects
                        .iter()
                        .find(|(id, _)| id == project_id)
                        .map_or(project_id.as_str(), |(_, name)| name.as_str());
                    labels::permission_agent_in_project(self.agent(agent_id), project)
                }
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}

fn provider_label(id: &str) -> String {
    acp_registry::display_name(id).map_or_else(|| id.to_owned(), provider_labels::provider_name)
}

fn latest_revision(set: &PermissionDefinition) -> Option<i64> {
    set.versions.iter().map(|version| version.revision).max()
}

fn latest_payload(set: &PermissionDefinition) -> Option<&Value> {
    set.versions
        .iter()
        .max_by_key(|version| version.revision)
        .map(|version| &version.payload)
}

fn row_harness(set: &PermissionDefinition) -> &str {
    &set.harness
}

fn validated_payload(schema: Option<&Value>, text: &str) -> Result<Value, String> {
    let schema = schema.ok_or_else(|| labels::PERMISSION_SCHEMA_UNAVAILABLE.to_owned())?;
    let value: Value = serde_json::from_str(text).map_err(|error| labels::permission_invalid(&error.to_string()))?;
    validate_slot_value(schema, &value).map_err(|error| labels::permission_invalid(&error.to_string()))?;
    Ok(value)
}

pub(super) struct Permissions {
    domains: DomainServices,
    search: Entity<InputState>,
    order: Entity<library::OrderState>,
    providers: Vec<String>,
    catalog: Option<Arc<PermissionSetsListedOutput>>,
    /// Team names by leader ID and agent names by agent ID, for naming attachments.
    names: TargetNames,
    draft: Option<Draft>,
    error: Option<String>,
    saving: bool,
    generation: u64,
    schema_generation: u64,
    _catalog_watch: Option<Subscription>,
    _watch: [Subscription; 2],
}

impl Permissions {
    pub(super) fn new(
        domains: DomainServices,
        search: Entity<InputState>,
        order: Entity<library::OrderState>,
        providers: Option<Vec<ProviderRuntimeState>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            domains,
            providers: providers
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.provider_name)
                .collect(),
            catalog: None,
            names: TargetNames::default(),
            draft: None,
            error: None,
            saving: false,
            generation: 0,
            schema_generation: 0,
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
            let names = store
                .query_global(GlobalUnit::DiscussCatalog, "listTeamCatalog", |requests| async move {
                    let operation = discuss_context_operation("listTeamCatalog").ok_or(())?;
                    (operation.dispatch)(requests, json!({}))
                        .await
                        .map_err(|_| ())
                })
                .await
                .map(|catalog| TargetNames::from_catalog(&catalog))
                .unwrap_or_default();
            let sets = store
                .query_global(GlobalUnit::Permissions, "sets", |requests| async move {
                    dispatch_list_workshop_permission_sets(&requests, ListWorkshopPermissionSetsInput {}).await
                })
                .await;
            (sets, names)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok((Ok(catalog), names)) => {
                        view.catalog = Some(catalog);
                        view.names = names;
                        view.error = None;
                    }
                    _ => view.error = Some(labels::PERMISSION_LOAD_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn edit(&mut self, saved: Option<PermissionDefinition>, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let name_text = saved.as_ref().map_or(String::new(), |set| set.name.clone());
        let text = saved
            .as_ref()
            .and_then(|set| set.versions.iter().max_by_key(|v| v.revision))
            .and_then(|v| serde_json::to_string_pretty(&v.payload).ok())
            .unwrap_or_default();
        let harness = saved
            .as_ref()
            .map(|set| set.harness.clone())
            .or_else(|| self.providers.first().cloned());
        let name = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(labels::PERMISSION_NEW);
            input.set_value(name_text, window, cx);
            input
        });
        let payload = cx.new(|cx| {
            let mut input = EditorState::new(window, cx).language("json");
            input.set_value(text, window, cx);
            input
        });
        let watches = [
            cx.observe(&name, |_, _, cx| cx.notify()),
            cx.observe(&payload, |_, _, cx| cx.notify()),
        ];
        self.schema_generation = self.schema_generation.wrapping_add(1);
        self.draft = Some(Draft {
            saved,
            name,
            payload,
            harness,
            schema: None,
            schema_failed: false,
            schema_generation: self.schema_generation,
            _watches: watches,
        });
        self.error = None;
        self.load_schema(cx);
        cx.notify();
    }

    fn load_schema(&mut self, cx: &mut Context<Self>) {
        self.schema_generation = self.schema_generation.wrapping_add(1);
        let generation = self.schema_generation;
        let Some(draft) = self.draft.as_mut() else { return };
        draft.schema = None;
        draft.schema_failed = false;
        draft.schema_generation = generation;
        let Some(provider_name) = draft.harness.clone() else {
            draft.schema_failed = true;
            return;
        };
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_get_provider_policy_schema(&requests, GetProviderPolicySchemaInput { provider_name }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                let Some(draft) = view.draft.as_mut() else { return };
                if draft.schema_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(output)) => draft.schema = Some(output.schema.payload_schema),
                    _ => draft.schema_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(draft) = &self.draft else { return };
        let name = draft.name.read(cx).value().trim().to_owned();
        let Some(harness) = draft.harness.clone() else { return };
        let Ok(payload) = validated_payload(draft.schema.as_ref(), draft.payload.read(cx).value().as_ref()) else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let rename = draft
            .saved
            .as_ref()
            .filter(|set| set.name != name)
            .map(|set| RenameWorkshopPermissionSetInput {
                set_id: set.id.clone(),
                name: name.clone(),
            });
        let payload_changed = draft
            .saved
            .as_ref()
            .is_none_or(|set| latest_payload(set) != Some(&payload));
        let request = if payload_changed {
            match save_request(draft.saved.as_ref(), name, harness, payload) {
                Ok(request) => Some(request),
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            if let Some(input) = rename {
                dispatch_rename_workshop_permission_set(&requests, input)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            match request {
                Some(SaveRequest::Version(input)) => dispatch_save_workshop_permission_set_version(&requests, input)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                Some(SaveRequest::Create(input)) => dispatch_create_workshop_permission_set(&requests, input)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                None => Ok(()),
            }
        });
        self.saving = true;
        self.error = None;
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.saving = false;
                match result {
                    Ok(Ok(())) => {
                        view.draft = None;
                        view.domains
                            .store
                            .invalidate_global(GlobalUnit::Permissions);
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(labels::PERMISSION_SAVE_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, set_id: String, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let requests = self.domains.requests.clone();
        let input = DeleteWorkshopPermissionSetInput { set_id: set_id.clone() };
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_delete_workshop_permission_set(&requests, input).await });
        self.saving = true;
        self.error = None;
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.saving = false;
                match result {
                    Ok(Ok(_)) => {
                        if view
                            .draft
                            .as_ref()
                            .and_then(|d| d.saved.as_ref())
                            .is_some_and(|s| s.id == set_id)
                        {
                            view.draft = None;
                        }
                        view.domains
                            .store
                            .invalidate_global(GlobalUnit::Permissions);
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(labels::PERMISSION_SAVE_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn harness_picker(&self, draft: &Draft, cx: &Context<Self>) -> Popover {
        let choices = self.providers.clone();
        let target = cx.weak_entity();
        Popover::new("permission-harness-picker")
            .trigger(
                Button::new("permission-harness")
                    .outline()
                    .small()
                    .disabled(draft.selector_disabled(self.saving))
                    .label(
                        draft
                            .harness
                            .clone()
                            .unwrap_or_else(|| labels::PERMISSION_CHOOSE_HARNESS.to_owned()),
                    ),
            )
            .content(move |_, _, _| {
                div()
                    .flex()
                    .flex_col()
                    .children(choices.iter().enumerate().map(|(index, name)| {
                        let (name, target) = (name.clone(), target.clone());
                        Button::new(("permission-provider", index))
                            .ghost()
                            .label(name.clone())
                            .on_click(move |_, _, cx| {
                                let _ = target.update(cx, |view, cx| {
                                    if let Some(draft) = &mut view.draft
                                        && !draft.selector_disabled(view.saving)
                                    {
                                        draft.harness = Some(name.clone());
                                        view.load_schema(cx);
                                        cx.notify();
                                    }
                                });
                            })
                    }))
            })
    }
}

impl Render for Permissions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        if self.draft.is_none()
            && !self.saving
            && let Some(set) = self
                .catalog
                .as_ref()
                .and_then(|c| c.definitions.first())
                .cloned()
        {
            self.edit(Some(set), window, cx);
        }
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut cards = library::Cards::new("workshop-permissions", &self.order);
        cards.drafting(self.draft.as_ref().is_some_and(|d| d.saved.is_none()));
        let icon = || library::CardIcon::Glyph(gpui_kit::component::IconName::FileText);
        let mut rows = div().flex().flex_col();
        let mut visible = false;
        for set in self.catalog.iter().flat_map(|c| &c.definitions) {
            if !set.name.to_lowercase().contains(&query) && !set.harness.to_lowercase().contains(&query) {
                cards.hidden(set.id.clone());
                continue;
            }
            visible = true;
            let card = library::workshop_card(
                ElementId::Name(set.id.clone().into()),
                set.name.clone(),
                row_harness(set).to_owned(),
                self.draft
                    .as_ref()
                    .and_then(|d| d.saved.as_ref())
                    .is_some_and(|d| d.id == set.id),
                library::pill(
                    labels::permission_attachments(
                        self.catalog
                            .iter()
                            .flat_map(|c| &c.assignments)
                            .filter(|entry| entry.set_id == set.id)
                            .count(),
                    ),
                    library::PillTone::Grape,
                    cx,
                ),
                (
                    icon(),
                    (set.created_at >= 0).then(|| set.created_at.saturating_mul(1000)),
                ),
                cx,
            );
            let (id, name, set) = (set.id.clone(), set.name.clone(), set.clone());
            let (rename_view, remove_view) = (cx.weak_entity(), cx.weak_entity());
            let (rename_set, remove_id) = (set.clone(), id.clone());
            let rename = library::ItemAction::offered(move |window, cx| {
                let _ = rename_view.update(cx, |view, cx| {
                    if view
                        .draft
                        .as_ref()
                        .and_then(|d| d.saved.as_ref())
                        .map(|s| &s.id)
                        != Some(&rename_set.id)
                    {
                        view.edit(Some(rename_set.clone()), window, cx);
                    }
                    if let Some(draft) = &view.draft {
                        library::focus_name(&draft.name, window, cx);
                    }
                });
            });
            let remove = library::ItemAction::offered(move |_, cx| {
                let _ = remove_view.update(cx, |view, cx| view.remove(remove_id.clone(), cx));
            });
            cards.push(
                id,
                name,
                card,
                cx.listener(move |view, _, window, cx| view.edit(Some(set.clone()), window, cx)),
                library::CardMenu::new(rename, remove),
            );
        }
        if !visible {
            rows = rows.child(library::list_note(
                if self.catalog.is_none() {
                    labels::PERMISSION_LOADING
                } else if self
                    .catalog
                    .as_ref()
                    .is_some_and(|c| c.definitions.is_empty())
                {
                    labels::PERMISSION_EMPTY
                } else {
                    labels::LIBRARY_NO_MATCHES
                },
                cx,
            ));
        }
        let header_actions = self
            .draft
            .as_ref()
            .and_then(|d| d.saved.as_ref())
            .and_then(|set| cards.actions(&set.id));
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
            let validation = validated_payload(draft.schema.as_ref(), draft.payload.read(cx).value().as_ref());
            let name = draft.name.read(cx).value().trim().to_owned();
            let dirty = draft.saved.as_ref().is_none_or(|set| {
                set.name != name
                    || latest_payload(set)
                        .is_none_or(|saved| !validation.as_ref().is_ok_and(|payload| payload == saved))
            });
            let mut subtitle = draft
                .harness
                .as_deref()
                .map(provider_label)
                .into_iter()
                .collect::<Vec<_>>();
            if let Some(set) = &draft.saved {
                subtitle.extend(latest_revision(set).map(labels::permission_revision));
                let projects = self
                    .domains
                    .store
                    .projects()
                    .and_then(Result::ok)
                    .map(|projects| {
                        projects
                            .iter()
                            .map(|project| (project.id.clone(), project.name.clone()))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let assigned = self
                    .catalog
                    .as_ref()
                    .map_or(&[][..], |c| c.assignments.as_slice());
                let attachments = self.names.attachments(&set.id, assigned, &projects);
                if !attachments.is_empty() {
                    subtitle.push(labels::permission_attached_to(
                        &attachments.join(labels::PERMISSION_LIST_SEPARATOR),
                    ));
                }
            }
            let mut header = library::DetailHeader::new(
                icon(),
                draft
                    .saved
                    .as_ref()
                    .map_or(labels::PERMISSION_NEW, |s| s.name.as_str())
                    .to_owned(),
                subtitle.join(labels::PERMISSION_SEPARATOR),
            )
            .name(&draft.name);
            match &draft.saved {
                Some(set) => {
                    let count = self
                        .catalog
                        .iter()
                        .flat_map(|c| &c.assignments)
                        .filter(|entry| entry.set_id == set.id)
                        .count();
                    header = header.pill(library::pill(
                        labels::permission_attachments(count),
                        library::PillTone::Grape,
                        cx,
                    ));
                    if let Some(actions) = header_actions {
                        header = header.actions(actions);
                    }
                }
                None => header = header.control(self.harness_picker(draft, cx)),
            }
            let mut body = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap_2()
                .px_3()
                .py_4()
                .child(
                    div().flex().flex_col().flex_1().min_h_0().child(
                        Editor::new(&draft.payload)
                            .h_full()
                            .w_full()
                            .disabled(self.saving),
                    ),
                );
            if let Err(error) = &validation {
                body = body.child(div().text_color(cx.theme().danger).child(error.clone()));
            }
            let cancel = library::cancel_button("permissions-cancel")
                .disabled(self.saving || !dirty)
                .on_click(cx.listener(|view, _, window, cx| {
                    let saved = view.draft.as_ref().and_then(|d| d.saved.clone());
                    if saved.is_some() {
                        view.edit(saved, window, cx);
                    } else {
                        view.draft = None;
                        cx.notify();
                    }
                }));
            let save = library::save_button("permissions-save")
                .disabled(self.saving || !dirty || validation.is_err() || name.is_empty())
                .on_click(cx.listener(|view, _, _, cx| view.save(cx)));
            let mut footer = library::DetailFooter::new(cancel, save);
            if let Some(error) = &self.error {
                footer = footer.error(error.clone());
            }
            library::detail_fill(header, body, footer, cx)
        } else {
            library::empty_detail(self.error.as_deref().unwrap_or(labels::PERMISSION_EMPTY), cx)
        };
        library::frame(sidebar, detail, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn definition() -> PermissionDefinition {
        PermissionDefinition {
            id: "s".into(),
            name: "Set".into(),
            harness: "opencode".into(),
            created_at: 0,
            versions: vec![
                hades::workshop::PermissionVersion {
                    revision: 1,
                    payload: json!({"mode":"ask"}),
                    created_at: 0,
                },
                hades::workshop::PermissionVersion {
                    revision: 2,
                    payload: json!({"mode":"deny"}),
                    created_at: 1,
                },
            ],
        }
    }

    #[test]
    fn schema_rejects_unknown_controls_and_values() {
        let schema =
            json!({"type":"object","properties":{"mode":{"enum":["ask","deny"]}},"additionalProperties":false});
        assert!(validated_payload(Some(&schema), r#"{"unknown":true}"#).is_err());
        assert!(validated_payload(Some(&schema), r#"{"mode":"allow"}"#).is_err());
        assert!(validated_payload(Some(&schema), r#"{"mode":"ask"}"#).is_ok());
    }

    #[test]
    fn the_latest_revision_labels_the_set() {
        let set = definition();
        assert_eq!(row_harness(&set), "opencode");
        assert_eq!(latest_revision(&set), Some(2));
        assert_eq!(latest_payload(&set), Some(&json!({"mode":"deny"})));
    }

    #[test]
    fn existing_harness_is_fixed_and_changing_it_is_rejected() {
        let set = definition();
        assert!(!selector_disabled(None, false));
        assert!(selector_disabled(Some(&set), false));
        assert!(selector_disabled(None, true));
        assert!(matches!(
            save_request(Some(&set), set.name.clone(), "other".into(), json!({})),
            Err(WorkshopError::PermissionHarnessImmutable)
        ));
        assert_eq!(set.harness, "opencode");
    }

    #[test]
    fn new_and_existing_sets_construct_public_write_requests() {
        let set = definition();
        match save_request(None, "New".into(), "opencode".into(), json!({"mode":"ask"})) {
            Ok(SaveRequest::Create(input)) => {
                assert_eq!(input.name, "New");
                assert_eq!(input.harness, "opencode");
            }
            _ => panic!("expected create"),
        }
        match save_request(
            Some(&set),
            set.name.clone(),
            set.harness.clone(),
            json!({"mode":"deny"}),
        ) {
            Ok(SaveRequest::Version(input)) => {
                assert_eq!(input.set_id, "s");
                assert_eq!(input.expected_revision, 2);
                assert_eq!(input.harness.as_deref(), Some("opencode"));
            }
            _ => panic!("expected version"),
        }
    }
}
