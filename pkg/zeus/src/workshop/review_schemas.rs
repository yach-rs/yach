use gpui::{
    Anchor, App, AppContext as _, Context, Div, ElementId, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, switch::Switch};
use gpui_kit::component::{
    input::{Input, Textarea, TextareaState},
    popover::Popover,
};
use hades::reviews::{
    DeleteReviewSchemaInput, ListReviewSchemasInput, ReviewField, ReviewFieldKind, ReviewFinalizationMessage,
    ReviewSchema, ReviewSchemaId, SaveReviewSchemaInput, dispatch_delete_review_schema, dispatch_list_review_schemas,
    dispatch_save_review_schema,
};
use hades::tasks::{ListTaskSchemasInput, TaskSchema, TaskSchemaId, dispatch_list_task_schemas};
use hermes::{GlobalUnit, UserUnit};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::components::project_store::ProjectStore;
use crate::components::{Button, InputState, layout, library};
use crate::labels::workshop as labels;

struct Editor {
    id: Option<ReviewSchemaId>,
    name: Entity<InputState>,
    fields: Vec<(Entity<InputState>, bool, ReviewFieldKind)>,
    task_schema: Option<TaskSchemaId>,
    allow_parent: bool,
    finalization_mode: FinalizationMode,
    finalization_prompt: Entity<TextareaState>,
    finalization_command: Option<Uuid>,
    _name_watch: Subscription,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FinalizationMode {
    None,
    Prompt,
    Command,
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
    _commands_watch: Option<Subscription>,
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
            _commands_watch: ProjectStore::watch_user(UserUnit::SavedResponses, cx, |_: &mut Self, cx| cx.notify()),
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

    /// Opens the schema, unless it is already open with its edits, and puts the cursor in its name.
    fn rename(&mut self, schema: ReviewSchema, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if self.editor.as_ref().and_then(|editor| editor.id) != Some(schema.id) {
            self.edit(Some(schema), window, cx);
        }
        if let Some(editor) = &self.editor {
            library::focus_name(&editor.name, window, cx);
        }
    }

    fn edit(&mut self, schema: Option<ReviewSchema>, window: &mut Window, cx: &mut Context<Self>) {
        let allow_parent = schema.as_ref().is_some_and(|schema| schema.allow_parent);
        let (finalization_mode, prompt, finalization_command) = match schema
            .as_ref()
            .and_then(|schema| schema.finalization_message.as_ref())
        {
            Some(ReviewFinalizationMessage::Prompt(prompt)) => (FinalizationMode::Prompt, prompt.clone(), None),
            Some(ReviewFinalizationMessage::Command(id)) => (FinalizationMode::Command, String::new(), Some(*id)),
            None => (FinalizationMode::None, String::new(), None),
        };
        let finalization_prompt = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).rows(4);
            state.set_value(prompt, window, cx);
            state
        });
        let (id, name, fields, task_schema) = schema
            .map(|schema| (Some(schema.id), schema.name, schema.fields, schema.task_schema_id))
            .unwrap_or_default();
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(name, window, cx);
            state
        });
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
            finalization_mode,
            finalization_prompt,
            finalization_command,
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
        let finalization_message = match editor.finalization_mode {
            FinalizationMode::None => None,
            FinalizationMode::Prompt => {
                let prompt = editor.finalization_prompt.read(cx).value();
                let prompt = prompt.trim();
                if prompt.is_empty() {
                    self.error = Some(labels::REVIEW_FINALIZATION_PROMPT_REQUIRED.to_owned());
                    cx.notify();
                    return;
                }
                Some(ReviewFinalizationMessage::Prompt(prompt.to_owned()))
            }
            FinalizationMode::Command => {
                let Some(id) = editor.finalization_command else {
                    self.error = Some(labels::REVIEW_FINALIZATION_SELECT.to_owned());
                    cx.notify();
                    return;
                };
                Some(ReviewFinalizationMessage::Command(id))
            }
        };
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
            finalization_message,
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

    /// Removes a schema; an open editor for it closes. Reviews already opened keep their snapshot.
    fn remove(&mut self, schema_id: ReviewSchemaId, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.error = None;
        cx.notify();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_delete_review_schema(&requests, DeleteReviewSchemaInput { schema_id }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.saving = false;
                match result {
                    Ok(Ok(_)) => {
                        if view.editor.as_ref().and_then(|editor| editor.id) == Some(schema_id) {
                            view.editor = None;
                        }
                        view.refresh(cx);
                    }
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
            let kinds = [
                ReviewFieldKind::Text,
                ReviewFieldKind::Severity,
                ReviewFieldKind::Locations,
                ReviewFieldKind::Reviewer,
                ReviewFieldKind::GalleryImages,
            ];
            let choice = library::segmented(
                ("review-field-kind", index),
                kinds.map(|kind| SharedString::from(labels::review_field_kind(kind))),
                kinds.iter().position(|choice| choice == kind),
                self.saving,
                cx.listener(move |view, chosen: &usize, _, cx| {
                    if let Some((_, _, kind)) = view
                        .editor
                        .as_mut()
                        .and_then(|editor| editor.fields.get_mut(index))
                    {
                        *kind = kinds[*chosen];
                    }
                    cx.notify();
                }),
            );
            let required = Switch::new(("review-field-required", index))
                .label(labels::TASK_REQUIRED)
                .checked(*required || *kind == ReviewFieldKind::Reviewer)
                .disabled(self.saving || *kind == ReviewFieldKind::Reviewer)
                .on_change(cx.listener(move |view, on: &bool, _, cx| {
                    if let Some((_, required, _)) = view
                        .editor
                        .as_mut()
                        .and_then(|editor| editor.fields.get_mut(index))
                    {
                        *required = *on;
                    }
                    cx.notify();
                }));
            let remove = library::remove_button(("review-field-remove", index))
                .disabled(self.saving)
                .on_click(cx.listener(move |view, _, _, cx| {
                    if let Some(editor) = &mut view.editor
                        && index < editor.fields.len()
                    {
                        editor.fields.remove(index);
                    }
                    cx.notify();
                }));
            fields = fields.child(library::field_row(
                Input::new(name).disabled(self.saving).w_full(),
                choice,
                required,
                remove,
                cx,
            ));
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
        library::section(labels::TASK_FIELDS, Some(div().child(add)), fields, cx)
    }

    fn remediation(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let ids: Vec<Option<TaskSchemaId>> = std::iter::once(None)
            .chain(self.task_schemas.iter().map(|schema| Some(schema.id)))
            .collect();
        let names = std::iter::once(SharedString::from(labels::REVIEW_NO_TASK_SCHEMA)).chain(
            self.task_schemas
                .iter()
                .map(|schema| SharedString::from(schema.name.clone())),
        );
        let current = ids.iter().position(|id| *id == editor.task_schema);
        let choice = library::segmented(
            "review-task-schema",
            names,
            current,
            self.saving,
            cx.listener(move |view, chosen: &usize, _, cx| {
                if let Some(editor) = &mut view.editor {
                    editor.task_schema = ids.get(*chosen).copied().flatten();
                }
                cx.notify();
            }),
        );
        library::section(labels::REVIEW_TASK_SCHEMA, None::<Div>, div().child(choice), cx)
    }

    fn finalization(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let modes = [
            FinalizationMode::None,
            FinalizationMode::Prompt,
            FinalizationMode::Command,
        ];
        let choice = library::segmented(
            "review-finalization-mode",
            [
                labels::REVIEW_FINALIZATION_NONE,
                labels::REVIEW_FINALIZATION_PROMPT,
                labels::REVIEW_FINALIZATION_COMMAND,
            ]
            .map(SharedString::from),
            modes
                .iter()
                .position(|mode| *mode == editor.finalization_mode),
            self.saving,
            cx.listener(move |view, index: &usize, _, cx| {
                if let (Some(editor), Some(mode)) = (&mut view.editor, modes.get(*index)) {
                    editor.finalization_mode = *mode;
                }
                cx.notify();
            }),
        );
        let mut body = div().flex().flex_col().gap_2().child(choice);
        body = match editor.finalization_mode {
            FinalizationMode::None => body,
            FinalizationMode::Prompt => body.child(
                Textarea::new(&editor.finalization_prompt)
                    .aria_label(labels::REVIEW_FINALIZATION_PROMPT)
                    .disabled(self.saving),
            ),
            FinalizationMode::Command => body.child(self.finalization_command_picker(editor, cx)),
        };
        library::section(labels::REVIEW_FINALIZATION_MESSAGE, None::<Div>, body, cx)
    }

    fn finalization_command_picker(&self, editor: &Editor, cx: &Context<Self>) -> Div {
        let Some(Ok(commands)) = self.domains.store.saved_responses() else {
            return layout::hint(labels::STAGES_RESPONSE_UNAVAILABLE, cx);
        };
        let current = editor
            .finalization_command
            .map_or(labels::REVIEW_FINALIZATION_SELECT, |id| {
                commands
                    .iter()
                    .find(|command| command.id == id)
                    .map_or(labels::STAGES_RESPONSE_MISSING, |command| command.name.as_str())
            })
            .to_owned();
        let target = cx.weak_entity();
        layout::action(
            Popover::new("review-finalization-command")
                .anchor(Anchor::TopLeft)
                .overlay_closable(true)
                .trigger(
                    Button::new("review-choose-command")
                        .outline()
                        .label(current)
                        .disabled(self.saving || commands.is_empty()),
                )
                .content(move |_, _, cx| {
                    let popup = cx.weak_entity();
                    div()
                        .flex()
                        .flex_col()
                        .children(commands.iter().enumerate().map(|(index, command)| {
                            let (target, popup, id) = (target.clone(), popup.clone(), command.id);
                            layout::menu_item(("review-finalization-option", index), command.name.clone()).on_click(
                                move |_, window, cx| {
                                    let _ = popup.update(cx, |state, cx| state.dismiss(window, cx));
                                    let _ = target.update(cx, |view, cx| {
                                        if let Some(editor) = &mut view.editor {
                                            editor.finalization_command = Some(id);
                                        }
                                        cx.notify();
                                    });
                                },
                            )
                        }))
                }),
        )
    }

    fn editor(
        &self,
        editor: &Editor,
        actions: Option<library::ItemActions>,
        cx: &mut Context<Self>,
    ) -> library::Detail {
        let saved = editor.id.and_then(|id| {
            self.catalog
                .as_ref()?
                .iter()
                .find(|schema| schema.id == id)
                .cloned()
        });
        let icon = schema_icon();
        let defer = Switch::new("review-schema-allow-parent")
            .label(labels::REVIEW_SCHEMA_ALLOW_PARENT)
            .checked(editor.allow_parent)
            .disabled(self.saving)
            .on_change(cx.listener(|view, on: &bool, _, cx| {
                if let Some(editor) = &mut view.editor {
                    editor.allow_parent = *on;
                }
                cx.notify();
            }));
        let header = match (saved, actions) {
            (Some(schema), Some(actions)) => {
                library::DetailHeader::new(icon, schema.name.clone(), labels::REVIEW_SCHEMAS)
                    .pill(library::pill(
                        labels::task_schema_meta(schema.fields.len()),
                        library::PillTone::Grape,
                        cx,
                    ))
                    .actions(actions)
            }
            _ => library::DetailHeader::new(icon, labels::NEW_REVIEW_SCHEMA, labels::LIBRARY_NOT_SAVED)
                .pill(library::pill(labels::LIBRARY_DRAFT, library::PillTone::Yellow, cx)),
        }
        .name(&editor.name)
        .control(defer);
        let fields = library::panel()
            .child(self.fields(editor, cx))
            .child(self.remediation(editor, cx))
            .child(self.finalization(editor, cx));
        let cancel = library::cancel_button("review-schema-cancel")
            .label(labels::STAGES_CANCEL)
            .disabled(self.saving)
            .on_click(cx.listener(|view, _, _, cx| {
                view.editor = None;
                view.error = None;
                cx.notify();
            }));
        let save = library::save_button("review-schema-save")
            .label(labels::STAGES_SAVE)
            .disabled(self.saving)
            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx)));
        library::detail(
            "review-schema-fields",
            header,
            fields,
            self.footer(library::DetailFooter::new(cancel, save), cx),
            cx,
        )
    }

    /// The footer bar, carrying the last error on its left.
    fn footer(&self, footer: library::DetailFooter, _cx: &App) -> library::DetailFooter {
        match self.error.clone() {
            Some(error) => footer.error(error),
            None => footer,
        }
    }
}

/// A review schema's mark.
fn schema_icon() -> library::CardIcon {
    library::CardIcon::Glyph(gpui_kit::component::IconName::FileText)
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
    /// The catalog's cards, and the open schema's card actions for its header.
    fn catalog(&self, cx: &mut Context<Self>) -> (Div, Option<library::ItemActions>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut rows = div().flex().flex_col();
        let tab = super::TABS[super::WorkshopPage::tab_of(super::WorkshopDestination::ReviewSchemas)].0;
        let mut cards = library::Cards::new(tab, &self.order);
        cards.drafting(
            self.editor
                .as_ref()
                .is_some_and(|editor| editor.id.is_none()),
        );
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
                    let card = library::workshop_card(
                        ElementId::Name(key.clone().into()),
                        name.clone(),
                        labels::REVIEW_SCHEMAS,
                        selected,
                        library::pill(meta, library::PillTone::Grape, cx),
                        (schema_icon(), schema.updated_at.or(schema.last_used_at)),
                        cx,
                    );
                    let (renamed, view, removed, schema_id) =
                        (schema.clone(), cx.weak_entity(), cx.weak_entity(), schema.id);
                    let rename = library::ItemAction::offered(move |window, cx| {
                        let _ = view.update(cx, |view, cx| view.rename(renamed.clone(), window, cx));
                    });
                    let remove = library::ItemAction::offered(move |_, cx| {
                        let _ = removed.update(cx, |view, cx| view.remove(schema_id, cx));
                    });
                    let open = cx.listener(move |view, _, window, cx| {
                        if !view.saving {
                            view.edit(Some(schema.clone()), window, cx);
                        }
                    });
                    cards.push(key, name, card, open, library::CardMenu::new(rename, remove));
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
        let actions = self
            .editor
            .as_ref()
            .and_then(|editor| editor.id)
            .and_then(|id| cards.actions(&id.0.to_string()));
        let rows = cards.render(rows, cx);
        (rows, actions)
    }
}

impl Render for ReviewSchemas {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let create = library::new_button("review-schema-new", labels::NEW_REVIEW_SCHEMA)
            .disabled(self.saving || self.catalog.is_none())
            .on_click(cx.listener(|view, _, window, cx| view.edit(None, window, cx)));
        let (rows, actions) = self.catalog(cx);
        let sidebar = library::sidebar(
            "review-schemas-rail",
            labels::REVIEW_SCHEMAS,
            create,
            &self.search,
            rows,
            cx,
        );
        let detail = match &self.editor {
            Some(editor) => self.editor(editor, actions, cx),
            None => library::empty_detail(
                self.error
                    .clone()
                    .unwrap_or_else(|| labels::REVIEW_SELECT_SCHEMA.to_owned()),
                cx,
            ),
        };
        library::frame(sidebar, detail, cx)
    }
}
