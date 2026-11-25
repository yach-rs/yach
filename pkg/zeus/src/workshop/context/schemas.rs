use gpui::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _};
use hades::documents::{
    ApplyBundleSchemaToProjectInput, BundleSchema, BundleSchemaAttachment, BundleSchemaId, BundleSchemaTemplate,
    BundleSlot, DetachBundleSchemaInput, GetBundleSchemaInput, ListBundleSchemaAttachmentsInput,
    ListBundleSchemaTemplatesInput, ListBundleSchemasInput, SaveBundleSchemaInput, SetBundleSchemaArchivedInput,
    dispatch_get_bundle_schema, dispatch_list_bundle_schema_attachments, dispatch_list_bundle_schema_templates,
    dispatch_list_bundle_schemas,
};
use hades::ticket::ProjectId;
use hades::workshop::{
    DismissStageDraftInput, ListStageDraftsInput, SetPayload, StageDraftRow, dispatch_list_stage_drafts,
};
use uuid::Uuid;

use super::{ListSegment, chips, empty_row, group, note, panel, rail_list, row, segment_button};
use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::components::layout::loading_line;
use crate::components::{Button, Input, InputState};
use crate::labels::workshop as labels;
use crate::workshop::rooms::TeamState;

struct SlotForm {
    kind: Entity<InputState>,
    description: Entity<InputState>,
    enabled: bool,
    repeats: bool,
    _subscriptions: [Subscription; 2],
}

struct Form {
    id: Option<BundleSchemaId>,
    draft: Option<Uuid>,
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
    drafts: Vec<StageDraftRow>,
    segment: ListSegment,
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
            drafts: Vec::new(),
            segment: ListSegment::Live,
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
            let (schemas, templates, attachments, drafts) = tokio::join!(
                dispatch_list_bundle_schemas(&requests, ListBundleSchemasInput {}),
                dispatch_list_bundle_schema_templates(&requests, ListBundleSchemaTemplatesInput {}),
                dispatch_list_bundle_schema_attachments(&requests, ListBundleSchemaAttachmentsInput {}),
                dispatch_list_stage_drafts(&requests, ListStageDraftsInput {}),
            );
            match (schemas, templates, attachments, drafts) {
                (Ok(s), Ok(t), Ok(a), Ok(d)) => Some((
                    s.schemas,
                    t.templates,
                    a.attachments,
                    d.drafts
                        .into_iter()
                        .filter(|draft| matches!(draft.shapes.first(), Some(SetPayload::Schema(_))))
                        .collect::<Vec<_>>(),
                )),
                _ => None,
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Some((schemas, templates, attachments, drafts))) => {
                        view.drafts = drafts;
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
            let mut state = InputState::new(window, cx).placeholder(labels::CONTEXT_SCHEMA_KIND);
            state.set_value(slot.kind, window, cx);
            state
        });
        let description = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(labels::CONTEXT_SCHEMA_DESCRIPTION);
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
        draft: Option<Uuid>,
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
            draft,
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
        let draft = form.draft;
        let workshop = domains.workshop.clone();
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
            let saved = service
                .save_bundle_schema(input)
                .await
                .map_err(|e| e.to_string())?;
            if let (Some(draft_id), Some(workshop)) = (draft, workshop) {
                workshop
                    .dismiss_stage_draft(DismissStageDraftInput { draft_id })
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Ok::<_, String>(saved)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(output)) => {
                        if let Some(form) = &mut view.form {
                            form.id = Some(output.schema.id);
                            form.draft = None;
                        }
                        view.segment = ListSegment::Live;
                        view.loaded = None;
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

    /// Archive or restore a live schema; projects already using it keep it.
    fn set_archived(&mut self, schema_id: BundleSchemaId, archived: bool, cx: &mut Context<Self>) {
        let Some(service) = self
            .domains
            .as_ref()
            .and_then(|domains| domains.documents.clone())
        else {
            self.error = Some(labels::CONTEXT_EDITOR_UNAVAILABLE.to_owned());
            cx.notify();
            return;
        };
        let Some(domains) = self.domains.clone() else { return };
        let task = domains.runtime.spawn(async move {
            service
                .set_bundle_schema_archived(SetBundleSchemaArchivedInput { schema_id, archived })
                .await
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(_)) => {
                        view.error = None;
                        view.loaded = None;
                        view.form = None;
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

impl Schemas {
    fn render_rail(&self, cx: &mut Context<Self>) -> Div {
        if self.segment == ListSegment::Drafts {
            let editing = self.form.as_ref().and_then(|form| form.draft);
            let mut rows = Vec::new();
            for (index, draft) in self.drafts.iter().enumerate() {
                let Some(SetPayload::Schema(payload)) = draft.shapes.first().cloned() else {
                    continue;
                };
                let draft_id = Uuid::parse_str(&draft.id).ok();
                let status = if draft.ready {
                    labels::STAGES_DRAFT_READY
                } else {
                    labels::STAGES_DRAFTING
                };
                rows.push(
                    TeamState::library_row(
                        ("bundle-schema-draft", index),
                        div()
                            .truncate()
                            .child(draft.request.clone())
                            .into_any_element(),
                        status,
                        draft_id.is_some() && editing == draft_id,
                        cx,
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.edit(None, draft_id, payload.name.clone(), payload.slots.clone(), window, cx)
                    }))
                    .into_any_element(),
                );
            }
            return rail_list(rows, cx);
        }
        let Some(schemas) = &self.schemas else {
            return div().px_3().child(loading_line(labels::FLOOR_LOADING, cx));
        };
        let archived = self.segment == ListSegment::Archived;
        let chosen = self.loaded.as_ref().map(|(schema, _)| schema.id);
        let mut rows = Vec::new();
        for (index, schema) in schemas
            .iter()
            .filter(|schema| schema.archived == archived)
            .enumerate()
        {
            let id = schema.id;
            let attached: Vec<&str> = self
                .attachments
                .iter()
                .filter(|attachment| attachment.schema_id == id)
                .filter_map(|attachment| {
                    self.projects
                        .iter()
                        .find(|(project, _)| *project == attachment.project_id.0)
                        .map(|(_, name)| name.as_str())
                })
                .collect();
            let meta = if attached.is_empty() {
                labels::CONTEXT_SCHEMA_UNATTACHED.to_owned()
            } else {
                attached.join(", ")
            };
            rows.push(
                TeamState::library_row(
                    ("bundle-schema", index),
                    div()
                        .truncate()
                        .child(schema.name.clone())
                        .into_any_element(),
                    meta,
                    self.form.is_none() && chosen == Some(id),
                    cx,
                )
                .cursor_pointer()
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.form = None;
                    view.load_schema(id, cx);
                }))
                .into_any_element(),
            );
        }
        rail_list(rows, cx)
    }

    fn render_loaded(&self, cx: &mut Context<Self>) -> Div {
        let Some((schema, slots)) = &self.loaded else {
            return note(labels::CONTEXT_SCHEMA_SELECT, cx);
        };
        let edit_schema = schema.clone();
        let edit_slots = slots.clone();
        let schema_id = schema.id;
        let archived = schema.archived;
        let mut list = panel(cx);
        if slots.is_empty() {
            list = list.child(empty_row(labels::CONTEXT_NONE, cx));
        }
        for slot in slots {
            let flags = [
                (!slot.enabled).then_some(labels::CONTEXT_SCHEMA_DISABLED),
                slot.repeats.then_some(labels::CONTEXT_SCHEMA_REPEATS),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
            list = list.child(
                row(cx)
                    .child(
                        div()
                            .w(rems(10.0))
                            .flex_none()
                            .truncate()
                            .child(mono_text(slot.kind.clone())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(slot.description.clone()),
                    )
                    .child(note(flags, cx)),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(group(
                schema.name.clone(),
                Some(
                    chips()
                        .gap_2()
                        .when(!schema.archived, |actions| {
                            actions.child(
                                Button::new("bundle-schema-edit")
                                    .label(labels::CONTEXT_SCHEMA_EDIT)
                                    .outline()
                                    .small()
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.edit(
                                            Some(edit_schema.id),
                                            None,
                                            edit_schema.name.clone(),
                                            edit_slots.clone(),
                                            window,
                                            cx,
                                        )
                                    })),
                            )
                        })
                        .child(
                            Button::new("bundle-schema-archive")
                                .label(if archived {
                                    labels::STAGES_RESTORE
                                } else {
                                    labels::STAGES_ARCHIVE
                                })
                                .ghost()
                                .small()
                                .on_click(
                                    cx.listener(move |view, _, _, cx| view.set_archived(schema_id, !archived, cx)),
                                ),
                        )
                        .into_any_element(),
                ),
            ))
            .child(list)
    }

    fn render_form(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().text_sm().text_color(muted).child(text);
        let mut slots = panel(cx);
        if form.slots.is_empty() {
            slots = slots.child(empty_row(labels::CONTEXT_NONE, cx));
        }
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
            slots = slots.child(
                row(cx)
                    .child(
                        div()
                            .w(rems(12.0))
                            .flex_none()
                            .child(Input::new(&slot.kind)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&slot.description)),
                    )
                    .child(chips().flex_none().child(enabled).child(repeats)),
            );
        }
        let mut attachments = panel(cx);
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
            attachments = attachments.child(
                row(cx)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(name.clone())
                            .child(div().text_xs().text_color(muted).child(current.to_owned())),
                    )
                    .child(
                        Button::new(("bundle-attach", index))
                            .label(if detach {
                                labels::CONTEXT_SCHEMA_DETACH
                            } else {
                                labels::CONTEXT_SCHEMA_APPLY
                            })
                            .outline()
                            .small()
                            .on_click(cx.listener(move |view, _, _, cx| view.attach(project.clone(), detach, cx))),
                    ),
            );
        }
        if self.projects.is_empty() {
            attachments = attachments.child(empty_row(labels::CONTEXT_NONE, cx));
        }
        let mut preview = div().flex().flex_wrap().gap_2();
        for slot in form.slots.iter().filter(|slot| slot.enabled) {
            preview = preview.child(
                panel(cx)
                    .w(rems(14.0))
                    .gap_1()
                    .p_3()
                    .border_dashed()
                    .child(
                        div()
                            .truncate()
                            .child(mono_text(slot.kind.read(cx).value().to_string())),
                    )
                    .child(note(slot.description.read(cx).value().to_string(), cx))
                    .when(slot.repeats, |tile| {
                        tile.child(note(labels::CONTEXT_SCHEMA_REPEATS, cx))
                    }),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(label(labels::CONTEXT_SCHEMA_NAME))
            .child(div().max_w(rems(28.0)).child(Input::new(&form.name)))
            .child(div().pt_2().child(label(labels::CONTEXT_SCHEMA_SLOTS)))
            .child(slots)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("bundle-add-slot")
                            .label(labels::CONTEXT_SCHEMA_ADD_SLOT)
                            .ghost()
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
                    )
                    .child(
                        Button::new("bundle-save")
                            .label(labels::TEAM_SAVE)
                            .outline()
                            .small()
                            .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
                    ),
            )
            .child(
                div()
                    .pt_4()
                    .child(group(labels::CONTEXT_SCHEMA_PROJECTS, None)),
            )
            .child(attachments)
            .child(
                div()
                    .pt_4()
                    .child(group(labels::CONTEXT_SCHEMA_SLOT_PREVIEW, None)),
            )
            .child(preview)
    }
}

impl Render for Schemas {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let counts = self.schemas.as_ref().map(|schemas| {
            let archived = schemas.iter().filter(|schema| schema.archived).count();
            [schemas.len() - archived, archived]
        });
        let [live, archived] = counts.unwrap_or_default();
        let mut tabs = div().flex().items_center();
        for (segment, count) in [
            (ListSegment::Live, live),
            (ListSegment::Drafts, self.drafts.len()),
            (ListSegment::Archived, archived),
        ] {
            tabs = tabs.child(
                segment_button("context-schemas", segment, count, self.segment == segment).on_click(cx.listener(
                    move |view, _, _, cx| {
                        if view.segment != segment {
                            view.segment = segment;
                            view.form = None;
                            view.loaded = None;
                            cx.notify();
                        }
                    },
                )),
            );
        }
        let mut templates = chips().gap_2();
        for (index, template) in self.templates.iter().enumerate() {
            let template = template.clone();
            templates = templates.child(
                Button::new(("bundle-template", index))
                    .label(labels::context_from_template(&template.name))
                    .ghost()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.segment = ListSegment::Live;
                        view.edit(None, None, template.name.clone(), template.slots.clone(), window, cx)
                    })),
            );
        }
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(tabs)
            .child(div().flex_1())
            .child(templates)
            .child(
                Button::new("bundle-schema-new")
                    .label(labels::CONTEXT_SCHEMA_NEW)
                    .outline()
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.segment = ListSegment::Live;
                        view.edit(None, None, String::new(), Vec::new(), window, cx)
                    })),
            );
        let unavailable = self
            .domains
            .as_ref()
            .is_none_or(|domains| domains.documents.is_none());
        let mut detail = div().flex().flex_col().gap_2().p_3().child(note(
            if unavailable {
                labels::CONTEXT_EDITOR_UNAVAILABLE
            } else {
                labels::CONTEXT_SCHEMA_NEW_TICKETS
            },
            cx,
        ));
        if let Some(error) = &self.error {
            detail = detail.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        detail = match &self.form {
            Some(form) => detail.child(self.render_form(form, cx)),
            None => detail.child(self.render_loaded(cx)),
        };
        let rail = self.render_rail(cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(header)
            .child(
                div()
                    .flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(TeamState::library_rail("context-schemas-rail".into(), rail, cx))
                    .child(
                        div()
                            .id("context-schemas-detail")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .child(detail),
                    ),
            )
    }
}
