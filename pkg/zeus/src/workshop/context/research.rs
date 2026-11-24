use gpui::{AppContext as _, Context, Entity, EventEmitter, ParentElement as _, Render, Styled as _, Window, div};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, button::ButtonVariants as _};
use hades::documents::estimate_tokens;
use hades::user::WorkshopRoom;
use hades::workshop::{
    ApproveProjectPatchInput, DismissProjectPatchInput, DismissStageDraftInput, DismissSuggestionInput,
    ListStageDraftsInput, ListWorkshopProjectPatchesInput, ListWorkshopSuggestionsInput, ProjectPatch, ProjectPatchRow,
    ProjectPatchStatus, SaveStageSetInput, SetPayload, StageDraftRow, SuggestionKind, SuggestionRow, SuggestionState,
    dispatch_list_stage_drafts, dispatch_list_workshop_project_patches, dispatch_list_workshop_suggestions,
};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::components::{Button, Input, InputState};
use crate::labels::workshop as labels;

pub(super) struct Ask(pub String);
pub(super) struct Research {
    domains: Option<DomainServices>,
    input: Option<Entity<InputState>>,
    data: Option<(Vec<SuggestionRow>, Vec<StageDraftRow>, Vec<ProjectPatchRow>)>,
    error: bool,
    examined: Option<String>,
    busy: bool,
}
enum ActionOutcome {
    Saved,
    Failed,
}
impl ActionOutcome {
    fn from_result<T, E>(result: Result<T, E>) -> Self {
        match result {
            Ok(_) => Self::Saved,
            Err(_) => Self::Failed,
        }
    }
}
impl EventEmitter<Ask> for Research {}
impl Research {
    pub(super) fn new(domains: Option<DomainServices>) -> Self {
        Self {
            domains,
            input: None,
            data: None,
            error: false,
            examined: None,
            busy: false,
        }
    }
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else {
            self.error = true;
            cx.notify();
            return;
        };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            let (suggestions, drafts, patches) = tokio::join!(
                dispatch_list_workshop_suggestions(&requests, ListWorkshopSuggestionsInput {}),
                dispatch_list_stage_drafts(&requests, ListStageDraftsInput {}),
                dispatch_list_workshop_project_patches(
                    &requests,
                    ListWorkshopProjectPatchesInput {
                        project_id: None,
                        status: Some(ProjectPatchStatus::Proposed)
                    }
                ),
            );
            match (suggestions, drafts, patches) {
                (Ok(s), Ok(d), Ok(p)) => Some((s.suggestions, d.drafts, p.patches)),
                _ => None,
            }
        });
        cx.spawn(async move |weak, cx| {
            let data = task.await.ok().flatten();
            let _ = weak.update(cx, |view, cx| {
                view.error = data.is_none();
                view.data = data;
                cx.notify();
            });
        })
        .detach();
    }
    fn patch(&mut self, id: Uuid, accept: bool, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else { return };
        let Some(service) = domains.workshop.clone() else {
            self.error = true;
            cx.notify();
            return;
        };
        let task = domains.runtime.spawn(async move {
            if accept {
                ActionOutcome::from_result(
                    service
                        .approve_project_patch(ApproveProjectPatchInput { patch_id: id })
                        .await,
                )
            } else {
                ActionOutcome::from_result(
                    service
                        .dismiss_project_patch(DismissProjectPatchInput { patch_id: id })
                        .await,
                )
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.error = !matches!(result, Ok(ActionOutcome::Saved));
                if !view.error {
                    view.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn draft_action(&mut self, draft: StageDraftRow, shape: Option<SetPayload>, cx: &mut Context<Self>) {
        let (Some(domains), Ok(draft_id)) = (self.domains.clone(), Uuid::parse_str(&draft.id)) else {
            self.error = true;
            cx.notify();
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.error = true;
            cx.notify();
            return;
        };
        let work_item_id = match draft
            .work_item_id
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
        {
            Ok(id) => id,
            Err(_) => {
                self.error = true;
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.error = false;
        let task = domains.runtime.spawn(async move {
            if let Some(payload) = shape {
                ActionOutcome::from_result(
                    service
                        .save_stage_set(SaveStageSetInput {
                            draft_id: Some(draft_id),
                            work_item_id,
                            payload,
                            project_id: None,
                        })
                        .await,
                )
            } else {
                ActionOutcome::from_result(
                    service
                        .dismiss_stage_draft(DismissStageDraftInput { draft_id })
                        .await,
                )
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                view.error = !matches!(result, Ok(ActionOutcome::Saved));
                if !view.error {
                    view.examined = None;
                    view.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn dismiss(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else { return };
        let Some(service) = domains.workshop.clone() else {
            self.error = true;
            cx.notify();
            return;
        };
        let task = domains.runtime.spawn(async move {
            service
                .dismiss_suggestion(DismissSuggestionInput { suggestion_id: id })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.error = !matches!(result, Ok(Ok(_)));
                if !view.error {
                    view.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
impl Render for Research {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Button::new("context-research-refresh")
                    .label(labels::CONTEXT_RESEARCH_REFRESH)
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
            )
            .child(labels::CONTEXT_RESEARCH_SENTENCE);
        if let Some(input) = &self.input {
            body = body.child(Input::new(input)).child(
                Button::new("context-research-send")
                    .label(labels::FLYOVER_START)
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, _, cx| {
                        if let Some(input) = &view.input {
                            let text = input.read(cx).value().to_string();
                            if !text.trim().is_empty() {
                                cx.emit(Ask(text));
                            }
                        }
                    })),
            );
        } else {
            body = body.child(
                Button::new("context-research-input")
                    .label(labels::CONTEXT_RESEARCH_SENTENCE)
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.input = Some(
                            cx.new(|cx| InputState::new(window, cx).placeholder(labels::CONTEXT_RESEARCH_SENTENCE)),
                        );
                        cx.notify();
                    })),
            );
        }
        if self.error {
            body = body.child(labels::FLOOR_FAILED).child(
                Button::new("context-research-retry")
                    .label(labels::MANAGE_RETRY)
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
            );
        }
        let Some((suggestions, drafts, patches)) = &self.data else {
            return if self.error {
                body
            } else {
                body.child(labels::FLYOVER_LOADING)
            };
        };
        body = body.child(labels::FLYOVER_SUGGESTIONS);
        for (index, suggestion) in suggestions
            .iter()
            .filter(|s| {
                s.room == WorkshopRoom::Context
                    && s.kind == SuggestionKind::Research
                    && s.state == SuggestionState::Open
            })
            .enumerate()
        {
            let text = suggestion.objective.clone();
            let id = suggestion.id.clone();
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(suggestion.objective.clone())
                    .child(
                        Button::new(("context-research-start", index))
                            .label(labels::FLYOVER_START)
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |view, _, _, cx| {
                                cx.emit(Ask(text.clone()));
                                view.dismiss(id.clone(), cx);
                            })),
                    ),
            );
        }
        body = body.child(labels::STAGES_DRAFTS);
        for (index, draft) in drafts
            .iter()
            .filter(|draft| {
                draft
                    .shapes
                    .iter()
                    .any(|shape| matches!(shape, SetPayload::Context(_)))
            })
            .enumerate()
        {
            let mut row = div().flex().gap_2();
            if !draft.ready {
                row = row.child(Spinner::new().color(cx.theme().cyan));
            } else {
                row = row.child(labels::CONTEXT_DRAFT_MARK);
            }
            let id = draft.id.clone();
            body = body.child(
                row.child(draft.request.clone())
                    .child(if draft.ready {
                        labels::STAGES_DRAFT_READY
                    } else {
                        labels::STAGES_DRAFTING
                    })
                    .child(labels::context_draft_attribution(
                        draft.attribution.agent.as_deref(),
                        draft.attribution.provider.as_deref(),
                        draft.attribution.session_id.as_deref(),
                    ))
                    .child(if draft.work_item_id.is_some() {
                        labels::CONTEXT_DRAFT_REVISION
                    } else {
                        labels::CONTEXT_DRAFT_NEW
                    })
                    .child(
                        Button::new(("context-draft-open", index))
                            .label(labels::CONTEXT_DRAFT_OPEN)
                            .outline()
                            .small()
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.examined = Some(id.clone());
                                cx.notify();
                            })),
                    ),
            );
            if self.examined.as_deref() == Some(draft.id.as_str()) {
                for (shape_index, shape) in draft.shapes.iter().enumerate() {
                    let SetPayload::Context(payload) = shape else { continue };
                    let text = [
                        payload.instructions.clone(),
                        payload.guidance.join("\n"),
                        payload.knowledge_ids.join("\n"),
                    ]
                    .join("\n");
                    let chosen = shape.clone();
                    let save_draft = draft.clone();
                    let save = Button::new(("context-draft-save", index * 1000 + shape_index))
                        .label(labels::STAGES_SAVE)
                        .outline()
                        .small()
                        .disabled(!draft.ready || self.busy)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.draft_action(save_draft.clone(), Some(chosen.clone()), cx)
                        }));
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(labels::ROOM_INSTRUCTIONS)
                            .child(payload.instructions.clone())
                            .child(labels::REFINED_GUIDANCE)
                            .children(payload.guidance.iter().cloned())
                            .child(labels::ROOM_KNOWLEDGE)
                            .children(payload.knowledge_ids.iter().cloned())
                            .child(labels::context_set_estimate(estimate_tokens(&text)))
                            .child(save),
                    );
                }
                let dismiss_draft = draft.clone();
                body = body.child(
                    Button::new(("context-draft-dismiss", index))
                        .label(labels::STAGES_DISMISS)
                        .ghost()
                        .small()
                        .disabled(self.busy)
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.draft_action(dismiss_draft.clone(), None, cx)),
                        ),
                );
            }
        }
        body = body.child(labels::ROOM_PATCHES);
        for (index, patch) in patches
            .iter()
            .filter(|patch| {
                patch.room == WorkshopRoom::Context
                    && matches!(
                        patch.patch,
                        ProjectPatch::ContextDocFix { .. } | ProjectPatch::ContextDocPromotion { .. }
                    )
            })
            .enumerate()
        {
            let id = patch.id;
            let details = match &patch.patch {
                ProjectPatch::ContextDocFix {
                    path, content, title, ..
                } => div()
                    .child(labels::CONTEXT_PATCH_FIX)
                    .child(path.clone())
                    .children(title.clone())
                    .child(content.clone()),
                ProjectPatch::ContextDocPromotion {
                    path, source, target, ..
                } => {
                    let vault = |choice| match choice {
                        hades::project::ProjectVaultSelection::Personal => labels::CONTEXT_PERSONAL,
                        hades::project::ProjectVaultSelection::Project => labels::CONTEXT,
                    };
                    div()
                        .child(labels::CONTEXT_PATCH_PROMOTION)
                        .child(path.clone())
                        .child(labels::CONTEXT_PATCH_SOURCE)
                        .child(vault(*source))
                        .child(labels::CONTEXT_PATCH_TARGET)
                        .child(vault(*target))
                }
                _ => continue,
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(patch.project_id.clone())
                    .child(details)
                    .child(patch.rationale.clone())
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new(("context-patch-accept", index))
                                    .label(labels::STAGES_ACCEPT)
                                    .outline()
                                    .small()
                                    .on_click(cx.listener(move |view, _, _, cx| view.patch(id, true, cx))),
                            )
                            .child(
                                Button::new(("context-patch-decline", index))
                                    .label(labels::CONTEXT_DECLINE)
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(move |view, _, _, cx| view.patch(id, false, cx))),
                            ),
                    ),
            );
        }
        body
    }
}
