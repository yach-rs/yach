use gpui::{
    AppContext as _, Context, Div, ElementId, Entity, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, rems,
};
use gpui_kit::component::input::Input;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _,
};
use hades::reviews::{
    ListReviewSchemasInput, ReviewField, ReviewFieldKind, ReviewSchema, ReviewSchemaId, SaveReviewSchemaInput,
    dispatch_list_review_schemas, dispatch_save_review_schema,
};
use hades::tasks::{ListTaskSchemasInput, TaskSchema, TaskSchemaId, dispatch_list_task_schemas};
use hermes::GlobalUnit;

use crate::application::shell::services::DomainServices;
use crate::components::project_store::ProjectStore;
use crate::components::{Button, InputState, library};
use crate::labels::workshop as labels;

struct Editor {
    id: Option<ReviewSchemaId>,
    name: Entity<InputState>,
    fields: Vec<(Entity<InputState>, bool, ReviewFieldKind)>,
    task_schema: Option<TaskSchemaId>,
    allow_parent: bool,
    _name_watch: Subscription,
}

pub(super) struct ReviewSchemas {
    domains: DomainServices,
    search: Entity<InputState>,
    order: Entity<library::OrderState>,
    catalog: Option<Vec<ReviewSchema>>,
    task_schemas: Vec<TaskSchema>,
    editor: Option<Editor>,
    error: Option<String>,
    saving: bool,
    generation: u64,
    _watches: [Option<Subscription>; 2],
    _library_watches: [Subscription; 2],
}

impl ReviewSchemas {
    pub(super) fn new(
        domains: DomainServices,
        search: Entity<InputState>,
        order: Entity<library::OrderState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let watches = [GlobalUnit::ReviewSchemas, GlobalUnit::TaskSchemas]
            .map(|unit| ProjectStore::watch_global(unit, cx, |view: &mut Self, cx| view.refresh(cx)));
        let library_watches = [
            cx.subscribe(&search, |_, _, event: &gpui_kit::component::input::InputEvent, cx| {
                if matches!(event, gpui_kit::component::input::InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe(&order, |_, _, cx| cx.notify()),
        ];
        let mut view = Self {
            domains,
            search,
            order,
            catalog: None,
            task_schemas: Vec::new(),
            editor: None,
            error: None,
            saving: false,
            generation: 0,
            _watches: watches,
            _library_watches: library_watches,
        };
        view.refresh(cx);
        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let task = self.domains.runtime.spawn(async move {
            tokio::join!(
                store.query_global(GlobalUnit::ReviewSchemas, "schemas", |requests| async move {
                    dispatch_list_review_schemas(&requests, ListReviewSchemasInput {}).await
                }),
                store.query_global(GlobalUnit::TaskSchemas, "schemas", |requests| async move {
                    dispatch_list_task_schemas(&requests, ListTaskSchemasInput {}).await
                })
            )
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if generation != view.generation {
                    return;
                }
                if let Ok((Ok(schemas), Ok(tasks))) = result {
                    view.catalog = Some(schemas.schemas.clone());
                    view.task_schemas.clone_from(&tasks.schemas);
                } else {
                    view.error = Some(labels::REVIEW_SCHEMAS_FAILED.to_owned());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn edit(&mut self, schema: Option<ReviewSchema>, window: &mut Window, cx: &mut Context<Self>) {
        let allow_parent = schema.as_ref().is_some_and(|schema| schema.allow_parent);
        let (id, name, fields, task_schema) = schema
            .map(|schema| (Some(schema.id), schema.name, schema.fields, schema.task_schema_id))
            .unwrap_or_default();
        let name = input(name, labels::REVIEW_SCHEMA_NAME, window, cx);
        let name_watch = cx.observe(&name, |_, _, cx| cx.notify());
        self.editor = Some(Editor {
            id,
            name,
            fields: fields
                .into_iter()
                .map(|field| {
                    (
                        input(field.name, labels::TASK_FIELD_NAME_PLACEHOLDER, window, cx),
                        field.required,
                        field.kind,
                    )
                })
                .collect(),
            task_schema,
            allow_parent,
            _name_watch: name_watch,
        });
        self.error = None;
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        if self.saving {
            return;
        }
        let input = SaveReviewSchemaInput {
            id: editor.id,
            name: editor.name.read(cx).value().to_string(),
            fields: editor
                .fields
                .iter()
                .map(|(name, required, kind)| ReviewField {
                    name: name.read(cx).value().to_string(),
                    required: *required,
                    kind: *kind,
                })
                .collect(),
            task_schema_id: editor.task_schema,
            allow_parent: editor.allow_parent,
        };
        self.saving = true;
        self.error = None;
        cx.notify();
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_save_review_schema(&requests, input).await });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.saving = false;
                match result {
                    Ok(Ok(saved)) => view.edit(Some(saved.schema), window, cx),
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(labels::REVIEW_SCHEMAS_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fields(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let mut fields = div()
            .flex()
            .flex_col()
            .border_1()
            .border_color(cx.theme().border);
        if editor.fields.is_empty() {
            fields = fields.child(library::list_note(labels::TASK_NO_FIELDS, cx));
        }
        for (index, (name, required, kind)) in editor.fields.iter().enumerate() {
            let choices = [
                ReviewFieldKind::Text,
                ReviewFieldKind::Severity,
                ReviewFieldKind::Locations,
                ReviewFieldKind::Reviewer,
            ]
            .into_iter()
            .enumerate()
            .map(|(position, choice)| {
                Button::new(("review-field-kind", index * 4 + position))
                    .small()
                    .outline()
                    .label(labels::review_field_kind(choice))
                    .selected(*kind == choice)
                    .disabled(self.saving)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some((_, _, kind)) = view
                            .editor
                            .as_mut()
                            .and_then(|editor| editor.fields.get_mut(index))
                        {
                            *kind = choice;
                        }
                        cx.notify();
                    }))
            });
            fields = fields.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(name).disabled(self.saving).w_full()),
                    )
                    .child(div().flex().flex_wrap().gap_1().children(choices))
                    .child(
                        Button::new(("review-field-required", index))
                            .small()
                            .outline()
                            .label(labels::TASK_REQUIRED)
                            .selected(*required || *kind == ReviewFieldKind::Reviewer)
                            .disabled(self.saving || *kind == ReviewFieldKind::Reviewer)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if let Some((_, required, _)) = view
                                    .editor
                                    .as_mut()
                                    .and_then(|editor| editor.fields.get_mut(index))
                                {
                                    *required = !*required;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(("review-field-remove", index))
                            .small()
                            .ghost()
                            .label(labels::REVIEW_SCHEMA_REMOVE_FIELD)
                            .disabled(self.saving)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if let Some(editor) = &mut view.editor
                                    && index < editor.fields.len()
                                {
                                    editor.fields.remove(index);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        let add = Button::new("review-field-add")
            .small()
            .outline()
            .label(labels::TASK_ADD_FIELD)
            .disabled(self.saving)
            .on_click(cx.listener(|view, _, window, cx| {
                let field = input(String::new(), labels::TASK_FIELD_NAME_PLACEHOLDER, window, cx);
                if let Some(editor) = &mut view.editor {
                    editor.fields.push((field, false, ReviewFieldKind::Text));
                }
                cx.notify();
            }));
        library::section(labels::TASK_FIELDS, Some(div().child(add)), fields)
    }

    fn remediation(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let options = std::iter::once((None, labels::REVIEW_NO_TASK_SCHEMA)).chain(
            self.task_schemas
                .iter()
                .map(|schema| (Some(schema.id), schema.name.as_str())),
        );
        let mut choices = div().flex().flex_wrap().gap_2();
        for (index, (id, name)) in options.enumerate() {
            choices = choices.child(
                Button::new(("review-task-schema", index))
                    .small()
                    .outline()
                    .label(name.to_owned())
                    .selected(editor.task_schema == id)
                    .disabled(self.saving)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(editor) = &mut view.editor {
                            editor.task_schema = id;
                        }
                        cx.notify();
                    })),
            );
        }
        library::section(labels::REVIEW_TASK_SCHEMA, None, choices)
    }

    fn editor(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let name = editor.name.read(cx).value().trim().to_owned();
        let title = if name.is_empty() {
            labels::NEW_REVIEW_SCHEMA.to_owned()
        } else {
            name
        };
        let fields = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(library::heading(title, None))
            .child(library::field(
                labels::TEAM_NAME,
                div()
                    .max_w(rems(28.0))
                    .child(Input::new(&editor.name).disabled(self.saving).w_full()),
                cx,
            ))
            .child(
                div().child(
                    Button::new("review-schema-allow-parent")
                        .outline()
                        .small()
                        .label(labels::REVIEW_SCHEMA_ALLOW_PARENT)
                        .selected(editor.allow_parent)
                        .disabled(self.saving)
                        .on_click(cx.listener(|view, _, _, cx| {
                            if let Some(editor) = &mut view.editor {
                                editor.allow_parent = !editor.allow_parent;
                            }
                            cx.notify();
                        })),
                ),
            )
            .child(self.fields(editor, cx))
            .child(self.remediation(editor, cx));
        let cancel = Button::new("review-schema-cancel")
            .outline()
            .label(labels::STAGES_CANCEL)
            .disabled(self.saving)
            .on_click(cx.listener(|view, _, _, cx| {
                view.editor = None;
                view.error = None;
                cx.notify();
            }));
        let save = Button::new("review-schema-save")
            .primary()
            .label(labels::STAGES_SAVE)
            .disabled(self.saving)
            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx)));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(library::detail("review-schema-fields", fields))
            .child(library::footer(cx).child(cancel).child(save))
    }
}

fn input(
    value: String,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<ReviewSchemas>,
) -> Entity<InputState> {
    cx.new(|cx| {
        let mut state = InputState::new(window, cx).placeholder(placeholder);
        state.set_value(value, window, cx);
        state
    })
}

impl ReviewSchemas {
    fn catalog(&self, cx: &mut Context<Self>) -> Div {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut rows = div().flex().flex_col();
        let mut cards = library::Cards::default();
        match &self.catalog {
            Some(schemas) if schemas.is_empty() => {
                rows = rows.child(library::list_note(labels::REVIEW_SCHEMAS_EMPTY, cx))
            }
            Some(schemas) => {
                let mut found = false;
                for schema in schemas {
                    let key = schema.id.0.to_string();
                    let meta = labels::task_schema_meta(schema.fields.len());
                    if !schema.name.to_lowercase().contains(&query) && !meta.to_lowercase().contains(&query) {
                        cards.hidden(key);
                        continue;
                    }
                    found = true;
                    let name = schema.name.clone();
                    let selected = self.editor.as_ref().and_then(|editor| editor.id) == Some(schema.id);
                    let schema = schema.clone();
                    let card = library::marked_card(
                        ElementId::Name(key.clone().into()),
                        div().truncate().child(name.clone()).into_any_element(),
                        "",
                        selected,
                        Some(library::pill(meta, cx.theme().muted_foreground, cx)),
                        (library::yach_mark(cx.theme().green), None),
                        cx,
                    )
                    .on_click(cx.listener(move |view, _, window, cx| {
                        if !view.saving {
                            view.edit(Some(schema.clone()), window, cx);
                        }
                    }));
                    cards.push(key, name, card);
                }
                if !found {
                    rows = rows.child(library::list_note(labels::LIBRARY_NO_MATCHES, cx));
                }
            }
            None => {
                rows = rows.child(library::list_note(
                    if self.error.is_some() {
                        labels::REVIEW_SCHEMAS_FAILED
                    } else {
                        labels::REVIEW_SCHEMAS_LOADING
                    },
                    cx,
                ))
            }
        }
        cards.render(
            rows,
            super::TABS[super::WorkshopPage::tab_of(super::WorkshopDestination::ReviewSchemas)].0,
            &self.order,
            cx,
        )
    }
}

impl Render for ReviewSchemas {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let create = library::new_button("review-schema-new", labels::NEW_REVIEW_SCHEMA)
            .disabled(self.saving || self.catalog.is_none())
            .on_click(cx.listener(|view, _, window, cx| view.edit(None, window, cx)));
        let sidebar = library::sidebar(
            "review-schemas-rail",
            labels::REVIEW_SCHEMAS,
            create,
            &self.search,
            self.catalog(cx),
            cx,
        );
        let mut panel = library::panel().flex_1().min_h_0().min_w_0().children(
            self.error
                .clone()
                .map(|error| div().text_color(cx.theme().danger).child(error)),
        );
        panel = match &self.editor {
            Some(editor) => panel.child(self.editor(editor, cx)),
            None => panel.child(library::muted(labels::REVIEW_SELECT_SCHEMA, cx)),
        };
        library::frame(sidebar, panel, cx)
    }
}
