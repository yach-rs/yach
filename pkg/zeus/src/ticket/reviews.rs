//! Ticket-wide review requests and their own findings.

use std::{rc::Rc, sync::Arc};

use gpui::{
    App, AppContext as _, Context, Div, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _,
};
use hades::reviews::{
    DecisionKind, EffectiveState, FindingDetail, FindingId, ReviewDetail, ReviewError, ReviewId, ReviewResult,
    ReviewSummary, ReviewTaskRef, ReviewWorkbookRef, WorkbookLevel,
};
use hades::ticket::TicketId;

use crate::application::shell::services::DomainServices;
use crate::components::project_store::ProjectStore;
use crate::components::reviews;
use crate::components::{Button, InputEvent, InputState};
use crate::labels::reviews as labels;
use crate::utils::reviews as review_store;

/// Retained review surface, constructed only when the ticket's Reviews tab opens.
pub(super) struct TicketReviews {
    ticket: TicketId,
    domains: DomainServices,
    archived: bool,
    list: Option<Vec<ReviewSummary>>,
    selected: Option<ReviewId>,
    finding: Option<FindingId>,
    detail: Option<Arc<ReviewDetail>>,
    generation: u64,
    busy: bool,
    error: Option<&'static str>,
    reason: Option<(FindingId, Entity<InputState>, Subscription)>,
    _ticket_unit: Option<Subscription>,
}

impl TicketReviews {
    pub(super) fn new(ticket: TicketId, domains: DomainServices, archived: bool, cx: &mut Context<Self>) -> Self {
        let ticket_unit = ProjectStore::watch_ticket(&ticket, cx, |view: &mut Self, cx| view.refresh(cx));
        let mut view = Self {
            ticket,
            domains,
            archived,
            list: None,
            selected: None,
            finding: None,
            detail: None,
            generation: 0,
            busy: false,
            error: None,
            reason: None,
            _ticket_unit: ticket_unit,
        };
        view.refresh(cx);
        view
    }

    /// Update the ticket's archival state when its page receives a new ticket detail.
    pub(super) fn set_archived(&mut self, archived: bool, cx: &mut Context<Self>) {
        self.archived = archived;
        if archived {
            self.reason = None;
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let selected = self.selected;
        let store = self.domains.store.clone();
        let ticket = self.ticket.clone();
        let task = self.domains.runtime.spawn(async move {
            let list = review_store::list(&store, &ticket).await?;
            let selected = selected
                .filter(|id| list.iter().any(|item| item.id == *id))
                .or_else(|| list.first().map(|item| item.id));
            let detail = match selected {
                Some(id) => Some(review_store::detail(&store, &ticket, id).await?),
                None => None,
            };
            Ok::<_, ReviewError>((list, selected, detail))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if !reviews::is_current(view.generation, generation) {
                    return;
                }
                match result {
                    Ok(Ok((list, selected, detail))) => {
                        view.list = Some(list);
                        view.selected = selected;
                        view.detail = detail;
                        view.error = None;
                    }
                    _ => view.error = Some(labels::LOAD_FAILED),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn decide(&mut self, id: FindingId, decision: DecisionKind, reason: Option<String>, cx: &mut Context<Self>) {
        if self.busy || self.archived {
            return;
        }
        self.finding = Some(id);
        self.busy = true;
        self.error = None;
        let domains = self.domains.clone();
        let ticket = self.ticket.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { review_store::decide(&domains, &ticket, id, decision, reason).await });
        cx.spawn(async move |weak, cx| {
            let succeeded = matches!(task.await, Ok(Ok(_)));
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                if succeeded {
                    view.reason = None;
                    view.refresh(cx);
                } else {
                    view.error = Some(labels::DECISION_FAILED);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn finalize(&mut self, id: ReviewId, cx: &mut Context<Self>) {
        if self.busy || self.archived {
            return;
        }
        self.busy = true;
        self.error = None;
        let domains = self.domains.clone();
        let ticket = self.ticket.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { review_store::finalize(&domains, &ticket, id).await });
        cx.spawn(async move |weak, cx| {
            let succeeded = matches!(task.await, Ok(Ok(_)));
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                if succeeded {
                    view.refresh(cx);
                } else {
                    view.error = Some(labels::FINALIZE_FAILED);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn open_reason(&mut self, id: FindingId, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = Some(id);
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe(&input, |_: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        self.reason = Some((id, input, subscription));
        cx.notify();
    }

    fn finding_view(&self, item: &FindingDetail, editable: bool, cx: &mut Context<Self>) -> Div {
        let finding = &item.finding;
        let id = finding.id;
        let border = if self.finding == Some(id) {
            cx.theme().blue
        } else {
            cx.theme().border
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .border_1()
            .border_color(border)
            .p_2()
            .child(
                Button::new(id.0.to_string())
                    .label(finding.title.clone())
                    .ghost()
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.finding = Some(id);
                        cx.notify();
                    })),
            )
            .child(reviews::actor(&finding.actor))
            .child(reviews::effective_mark(finding.effective, cx));
        for (label, value) in reviews::finding_fields(finding, item.schema.as_ref()) {
            body = body.child(div().flex().gap_2().child(label.to_owned()).child(value));
        }
        if !finding.tasks.is_empty() {
            body = body.child(labels::PROPOSED_TASKS).children(
                finding
                    .tasks
                    .iter()
                    .map(|task| div().child(task.title.clone())),
            );
        }
        if !finding.verified_by.is_empty() {
            body = body.child(labels::VERIFIED_BY);
            for review in finding.verified_by.iter().copied() {
                body = body.child(
                    Button::new(review.0.to_string())
                        .ghost()
                        .small()
                        .label(labels::OPEN_VERIFYING_REVIEW)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.selected = Some(review);
                            view.detail = None;
                            view.finding = None;
                            view.reason = None;
                            view.refresh(cx);
                        })),
                );
            }
        }
        if let Some(task) = &item.remediation {
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(labels::REMEDIATION_TASK)
                    .child(task_ref(task)),
            );
        }
        let mut decisions: Vec<_> = finding.decisions.iter().collect();
        decisions.sort_by_key(|decision| decision.sequence);
        if !decisions.is_empty() {
            body = body.child(labels::DECISION_HISTORY);
        }
        for decision in decisions {
            let kind = match decision.kind {
                DecisionKind::Fix => labels::FIX,
                DecisionKind::NoFix => labels::NO_FIX,
                DecisionKind::Reject => labels::REJECT,
                DecisionKind::Modify => labels::MODIFY,
            };
            body = body.child(labels::decision_line(
                kind,
                &reviews::actor(&decision.actor),
                &labels::decided_at(decision.decided_at),
                decision.reason.as_deref(),
            ));
        }
        if editable {
            let weak = cx.weak_entity();
            let callback = Rc::new(move |decision, window: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| {
                    if decision == DecisionKind::Modify {
                        view.open_reason(id, window, cx);
                    } else {
                        view.decide(id, decision, None, cx);
                    }
                });
            });
            let key = id.0.to_string();
            body = body.child(reviews::action_row(&key, self.busy, callback));
            if let Some((active, input, _)) = &self.reason
                && *active == id
            {
                let weak = cx.weak_entity();
                let send = Rc::new(move |reason, _: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |view, cx| view.decide(id, DecisionKind::Modify, Some(reason), cx));
                });
                let weak = cx.weak_entity();
                let cancel = Rc::new(move |_: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |view, cx| {
                        view.reason = None;
                        cx.notify();
                    });
                });
                body = body.child(reviews::modify_reason(&key, input, self.busy, send, cancel, cx));
            }
        }
        body
    }

    fn detail_view(&self, detail: &ReviewDetail, cx: &mut Context<Self>) -> Div {
        let editable = !self.archived && detail.result == ReviewResult::Pending;
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .flex_1()
            .child(detail.request.clone())
            .child(reviews::result_mark(detail.result, cx));
        if !detail.tasks.is_empty() {
            body = body.child(labels::TASKS);
        }
        for task in &detail.tasks {
            body = body.child(task_ref(task));
        }
        if detail.resolved {
            body = body.child(labels::RESOLVED);
        }
        if !detail.workbooks.is_empty() {
            body = body.child(labels::WORKBOOKS);
        }
        for workbook in &detail.workbooks {
            body = body.child(match workbook {
                ReviewWorkbookRef::Resolved { name, level, .. } => {
                    div().flex().gap_2().child(name.clone()).child(match level {
                        WorkbookLevel::Global => labels::GLOBAL_WORKBOOK,
                        WorkbookLevel::Project => labels::PROJECT_WORKBOOK,
                        WorkbookLevel::Ticket => labels::TICKET_WORKBOOK,
                    })
                }
                ReviewWorkbookRef::Unavailable { id } => div()
                    .flex()
                    .gap_2()
                    .child(labels::WORKBOOK_UNAVAILABLE)
                    .child(id.to_string()),
            });
        }
        body = body.child(labels::FINDINGS).child(detail.request.clone());
        if detail.findings.is_empty() {
            body = body.child(labels::NO_FINDINGS);
        }
        for finding in &detail.findings {
            body = body.child(self.finding_view(finding, editable && detail.child_of.is_none(), cx));
        }
        if !detail.children.is_empty() {
            body = body.child(labels::SOURCE_REVIEWS);
        }
        for child in &detail.children {
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(child.request.clone())
                    .child(reviews::result_mark(child.result, cx)),
            );
        }
        if editable
            && !detail.awaiting_children
            && (detail.child_of.is_some()
                || detail.findings.iter().all(|item| {
                    matches!(
                        item.finding.effective,
                        EffectiveState::Fix | EffectiveState::NoFix | EffectiveState::Reject
                    )
                }))
        {
            let id = detail.id;
            body = body.child(
                Button::new("ticket-reviews-finalize")
                    .label(if detail.child_of.is_some() {
                        labels::DEFER_TO_PARENT
                    } else {
                        labels::FINALIZE
                    })
                    .small()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |view, _, _, cx| view.finalize(id, cx))),
            );
        }
        body
    }
}

fn task_ref(task: &ReviewTaskRef) -> Div {
    match task {
        ReviewTaskRef::Resolved { id, title, .. } => div()
            .flex()
            .gap_2()
            .child(title.clone())
            .child(id.0.to_string()),
        ReviewTaskRef::Unavailable { id } => div()
            .flex()
            .gap_2()
            .child(labels::TASK_UNAVAILABLE)
            .child(id.0.to_string()),
    }
}

impl Render for TicketReviews {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div().flex().flex_col().gap_3();
        if self.archived {
            root = root.child(labels::ARCHIVED_READ_ONLY);
        }
        if let Some(error) = self.error {
            root = root.child(div().text_color(cx.theme().danger).child(error));
        }
        let Some(list) = &self.list else {
            return root;
        };
        if list.is_empty() {
            return root.child(labels::NO_REVIEWS);
        }
        let mut selector = div()
            .flex()
            .flex_col()
            .gap_1()
            .w(px(300.0))
            .flex_shrink_0()
            .child(labels::TAB_TITLE);
        let mut ordered: Vec<_> = list.iter().collect();
        ordered.sort_by_key(|review| (review.stage_number.is_none(), review.stage_number));
        let mut group = None;
        for review in ordered {
            if group != Some(review.stage_number) {
                group = Some(review.stage_number);
                let title = review
                    .stage_number
                    .map_or_else(|| labels::TICKET_HISTORY.to_owned(), labels::phase_group);
                selector = selector.child(
                    div()
                        .pt_2()
                        .text_color(cx.theme().muted_foreground)
                        .child(title),
                );
            }
            let id = review.id;
            selector = selector
                .child(
                    Button::new(id.0.to_string())
                        .label(review.request.clone())
                        .outline()
                        .small()
                        .selected(self.selected == Some(id))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.selected = Some(id);
                            view.detail = None;
                            view.finding = None;
                            view.reason = None;
                            view.refresh(cx);
                        })),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(reviews::result_mark(review.result, cx))
                        .children(review.resolved.then_some(labels::RESOLVED))
                        .child(reviews::progress(review)),
                );
        }
        let mut row = div().flex().gap_4().child(selector);
        if let Some(detail) = &self.detail {
            row = row.child(self.detail_view(detail, cx));
        }
        root.child(row)
    }
}
