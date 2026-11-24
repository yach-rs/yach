use gpui::{AppContext as _, Context, Entity, ParentElement as _, Render, Styled as _, Subscription, Window, div};
use gpui_kit::component::{Selectable as _, Sizable as _};
use hades::documents::{
    ApplyBundleSchemaToProjectInput, BundleSchema, BundleSchemaAttachment, BundleSchemaId, BundleSchemaTemplate,
    BundleSlot, DetachBundleSchemaInput, GetBundleSchemaInput, ListBundleSchemaAttachmentsInput,
    ListBundleSchemaTemplatesInput, ListBundleSchemasInput, SaveBundleSchemaInput, dispatch_get_bundle_schema,
    dispatch_list_bundle_schema_attachments, dispatch_list_bundle_schema_templates, dispatch_list_bundle_schemas,
};
use hades::ticket::ProjectId;

use crate::application::shell::services::DomainServices;
use crate::components::{Button, Input, InputState};
use crate::labels::workshop as labels;

struct SlotForm {
    kind: Entity<InputState>,
    description: Entity<InputState>,
    enabled: bool,
    repeats: bool,
    _subscriptions: [Subscription; 2],
}

struct Form {
    id: Option<BundleSchemaId>,
    name: Entity<InputState>,
    slots: Vec<SlotForm>,
    _subscription: Subscription,
}

pub(super) struct Schemas {
    domains: Option<DomainServices>,
    projects: Vec<(String, String)>,
    schemas: Option<Vec<BundleSchema>>,
    templates: Vec<BundleSchemaTemplate>,
    attachments: Vec<BundleSchemaAttachment>,
    form: Option<Form>,
    loaded: Option<(BundleSchema, Vec<BundleSlot>)>,
    selected_project: Option<String>,
    error: Option<String>,
}

impl Schemas {
    pub(super) fn new(domains: Option<DomainServices>, projects: Vec<(String, String)>) -> Self {
        Self {
            domains,
            projects,
            schemas: None,
            templates: Vec::new(),
            attachments: Vec::new(),
            form: None,
            loaded: None,
            selected_project: None,
            error: None,
        }
    }

    pub(super) fn open_project(&mut self, project: String, cx: &mut Context<Self>) {
        self.form = None;
        self.loaded = None;
        self.select_project(project, cx);
    }

    pub(super) fn select_project(&mut self, project: String, cx: &mut Context<Self>) {
        self.selected_project = Some(project);
        self.refresh(cx);
    }

    pub(super) fn set_projects(&mut self, projects: Vec<(String, String)>, cx: &mut Context<Self>) {
        self.projects = projects;
        cx.notify();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else {
            self.error = Some(labels::CONTEXT_EDITOR_UNAVAILABLE.to_owned());
            return;
        };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            let (schemas, templates, attachments) = tokio::join!(
                dispatch_list_bundle_schemas(&requests, ListBundleSchemasInput {}),
                dispatch_list_bundle_schema_templates(&requests, ListBundleSchemaTemplatesInput {}),
                dispatch_list_bundle_schema_attachments(&requests, ListBundleSchemaAttachmentsInput {}),
            );
            match (schemas, templates, attachments) {
                (Ok(s), Ok(t), Ok(a)) => Some((s.schemas, t.templates, a.attachments)),
                _ => None,
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Some((schemas, templates, attachments))) => {
                        view.schemas = Some(schemas);
                        view.templates = templates;
                        view.attachments = attachments;
                        if let Some(id) = view
                            .selected_project
                            .as_ref()
                            .and_then(|project| view.attachments.iter().find(|a| a.project_id.0 == *project))
                            .map(|a| a.schema_id)
                        {
                            view.load_schema(id, cx);
                        }
                    }
                    _ => view.error = Some(labels::FLOOR_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn slot(slot: BundleSlot, window: &mut Window, cx: &mut Context<Self>) -> SlotForm {
        let kind = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(slot.kind, window, cx);
            state
        });
        let description = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(slot.description, window, cx);
            state
        });
        let subscriptions = [
            cx.observe(&kind, |_, _, cx| cx.notify()),
            cx.observe(&description, |_, _, cx| cx.notify()),
        ];
        SlotForm {
            kind,
            description,
            enabled: slot.enabled,
            repeats: slot.repeats,
            _subscriptions: subscriptions,
        }
    }

    fn edit(
        &mut self,
        id: Option<BundleSchemaId>,
        name: String,
        slots: Vec<BundleSlot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(name, window, cx);
            state
        });
        let subscription = cx.observe(&name, |_, _, cx| cx.notify());
        self.form = Some(Form {
            id,
            name,
            slots: slots
                .into_iter()
                .map(|slot| Self::slot(slot, window, cx))
                .collect(),
            _subscription: subscription,
        });
        cx.notify();
    }

    fn load_schema(&mut self, id: BundleSchemaId, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else { return };
        let requests = domains.requests.clone();
        let task = domains
            .runtime
            .spawn(async move { dispatch_get_bundle_schema(&requests, GetBundleSchemaInput { schema_id: id }).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(output)) => {
                        // The input controls are constructed when the user chooses Edit.
                        view.loaded = output
                            .revisions
                            .into_iter()
                            .find(|r| r.revision == output.schema.current_revision)
                            .map(|r| (output.schema, r.slots));
                    }
                    _ => view.error = Some(labels::FLOOR_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(domains), Some(form)) = (self.domains.clone(), self.form.as_ref()) else {
            return;
        };
        let Some(service) = domains.documents.clone() else {
            self.error = Some(labels::CONTEXT_EDITOR_UNAVAILABLE.to_owned());
            cx.notify();
            return;
        };
        let input = SaveBundleSchemaInput {
            id: form.id,
            name: form.name.read(cx).value().to_string(),
            slots: form
                .slots
                .iter()
                .map(|slot| BundleSlot {
                    kind: slot.kind.read(cx).value().to_string(),
                    description: slot.description.read(cx).value().to_string(),
                    enabled: slot.enabled,
                    repeats: slot.repeats,
                })
                .collect(),
        };
        let task = domains.runtime.spawn(async move {
            service
                .save_bundle_schema(input)
                .await
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(output)) => {
                        if let Some(form) = &mut view.form {
                            form.id = Some(output.schema.id);
                        }
                        view.error = None;
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(labels::FLOOR_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn attach(&mut self, project_id: String, detach: bool, cx: &mut Context<Self>) {
        let (Some(domains), Some(id)) = (self.domains.clone(), self.form.as_ref().and_then(|f| f.id)) else {
            return;
        };
        let Some(service) = domains.documents.clone() else {
            self.error = Some(labels::CONTEXT_EDITOR_UNAVAILABLE.to_owned());
            cx.notify();
            return;
        };
        let task = domains.runtime.spawn(async move {
            if detach {
                service
                    .detach_bundle_schema(DetachBundleSchemaInput {
                        project_id: ProjectId(project_id),
                    })
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            } else {
                service
                    .apply_bundle_schema_to_project(ApplyBundleSchemaToProjectInput {
                        project_id: ProjectId(project_id),
                        schema_id: id,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(())) => {
                        view.error = None;
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(labels::FLOOR_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Schemas {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::CONTEXT_SCHEMA_NEW_TICKETS);
        if let Some(error) = &self.error {
            body = body.child(error.clone());
        }
        if self
            .domains
            .as_ref()
            .is_none_or(|domains| domains.documents.is_none())
        {
            body = body.child(labels::CONTEXT_EDITOR_UNAVAILABLE);
        }
        if let Some(schemas) = &self.schemas {
            for (index, schema) in schemas.iter().enumerate() {
                let id = schema.id;
                body = body.child(
                    Button::new(("bundle-schema", index))
                        .label(schema.name.clone())
                        .outline()
                        .small()
                        .on_click(cx.listener(move |view, _, _, cx| view.load_schema(id, cx))),
                );
            }
        } else {
            body = body.child(labels::FLOOR_LOADING);
        }
        body = body.child(
            Button::new("bundle-schema-new")
                .label(labels::CONTEXT_SCHEMA_NEW)
                .outline()
                .small()
                .on_click(cx.listener(|view, _, window, cx| view.edit(None, String::new(), Vec::new(), window, cx))),
        );
        body = body.child(labels::CONTEXT_SCHEMA_START_TEMPLATE);
        for (index, template) in self.templates.iter().enumerate() {
            let template = template.clone();
            body = body.child(
                Button::new(("bundle-template", index))
                    .label(template.name.clone())
                    .outline()
                    .small()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.edit(None, template.name.clone(), template.slots.clone(), window, cx)
                    })),
            );
        }
        if let Some((schema, slots)) = &self.loaded {
            let schema = schema.clone();
            let slots = slots.clone();
            body = body.child(schema.name.clone()).child(
                Button::new("bundle-schema-edit")
                    .label(labels::CONTEXT_SCHEMA_EDIT)
                    .outline()
                    .small()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.edit(Some(schema.id), schema.name.clone(), slots.clone(), window, cx)
                    })),
            );
        }
        if let Some(form) = &self.form {
            body = body.child(Input::new(&form.name));
            for (index, slot) in form.slots.iter().enumerate() {
                let enabled = Button::new(("bundle-enabled", index))
                    .label(labels::CONTEXT_SCHEMA_ENABLED)
                    .outline()
                    .small()
                    .selected(slot.enabled)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(slot) = view.form.as_mut().and_then(|f| f.slots.get_mut(index)) {
                            slot.enabled = !slot.enabled;
                        }
                        cx.notify();
                    }));
                let repeats = Button::new(("bundle-repeats", index))
                    .label(labels::CONTEXT_SCHEMA_REPEATS)
                    .outline()
                    .small()
                    .selected(slot.repeats)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(slot) = view.form.as_mut().and_then(|f| f.slots.get_mut(index)) {
                            slot.repeats = !slot.repeats;
                        }
                        cx.notify();
                    }));
                body = body.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(labels::CONTEXT_SCHEMA_KIND)
                        .child(Input::new(&slot.kind))
                        .child(labels::CONTEXT_SCHEMA_DESCRIPTION)
                        .child(Input::new(&slot.description))
                        .child(enabled)
                        .child(repeats),
                );
            }
            body = body.child(
                Button::new("bundle-add-slot")
                    .label(labels::CONTEXT_SCHEMA_ADD_SLOT)
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, window, cx| {
                        let slot = Self::slot(
                            BundleSlot {
                                kind: String::new(),
                                description: String::new(),
                                enabled: true,
                                repeats: false,
                            },
                            window,
                            cx,
                        );
                        if let Some(form) = &mut view.form {
                            form.slots.push(slot);
                        }
                        cx.notify();
                    })),
            );
            body = body.child(
                Button::new("bundle-save")
                    .label(labels::TEAM_SAVE)
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
            );
            body = body.child(labels::CONTEXT_SCHEMA_PROJECTS);
            for (index, (id, name)) in self.projects.iter().enumerate() {
                let attached = self.attachments.iter().find(|a| a.project_id.0 == *id);
                let current = attached
                    .and_then(|a| {
                        self.schemas
                            .as_ref()?
                            .iter()
                            .find(|schema| schema.id == a.schema_id)
                    })
                    .map_or(labels::CONTEXT_SCHEMA_NO_ATTACHMENT, |schema| schema.name.as_str());
                let project = id.clone();
                let detach = attached.is_some_and(|a| Some(a.schema_id) == form.id);
                let button = Button::new(("bundle-attach", index))
                    .label(if detach {
                        labels::CONTEXT_SCHEMA_DETACH
                    } else {
                        labels::CONTEXT_SCHEMA_APPLY
                    })
                    .outline()
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| view.attach(project.clone(), detach, cx)));
                body = body.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(name.clone())
                        .child(current.to_owned())
                        .child(button),
                );
            }
            body = body.child(labels::CONTEXT_SCHEMA_SLOT_PREVIEW);
            for slot in form.slots.iter().filter(|slot| slot.enabled) {
                let mut tile = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(slot.kind.read(cx).value().to_string())
                    .child(slot.description.read(cx).value().to_string());
                if slot.repeats {
                    tile = tile.child(labels::CONTEXT_SCHEMA_REPEATS);
                }
                body = body.child(tile);
            }
        }
        body
    }
}
