//! Ticket-wide review decisions and their evidence in Chat's supplemental rail.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _,
};
use hades::reviews::{
    DecisionKind, EffectiveState, FindingId, ReviewDetail, ReviewId, ReviewResult, ReviewSummary, ReviewTaskRef,
    ReviewWorkbookRef, WorkbookLevel,
};
use hades::ticket::TicketId;

use crate::application::shell::services::DomainServices;
use crate::components::project_store::ProjectStore;
use crate::components::reviews;
use crate::components::{Button, InputState};
use crate::labels::reviews as labels;
use crate::utils::reviews as review_store;

pub(super) struct ReviewsRail {
    ticket: TicketId,
    domains: DomainServices,
    reviews: Option<Vec<ReviewSummary>>,
    detail: Option<Arc<ReviewDetail>>,
    selected: Option<ReviewId>,
    finding: Option<FindingId>,
    evidence: bool,
    draft: Option<(FindingId, Entity<InputState>, Subscription)>,
    busy: bool,
    failed: bool,
    error: Option<(Option<FindingId>, String)>,
    archived: bool,
    generation: u64,
    _watch: Option<Subscription>,
}

impl ReviewsRail {
    pub(super) fn new(ticket: TicketId, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let watch = ProjectStore::watch_ticket(&ticket, cx, |rail: &mut Self, cx| rail.refresh(cx));
        let mut rail = Self {
            ticket,
            domains,
            reviews: None,
            detail: None,
            selected: None,
            finding: None,
            evidence: false,
            draft: None,
            busy: false,
            failed: false,
            error: None,
            archived: false,
            generation: 0,
            _watch: watch,
        };
        rail.refresh(cx);
        rail
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let ticket = self.ticket.clone();
        let selected = self.selected;
        let task = self.domains.runtime.spawn(async move {
            let list = review_store::list(&store, &ticket).await;
            let detail = match selected {
                Some(id) => Some(review_store::detail(&store, &ticket, id).await),
                None => None,
            };
            let archived = store.ticket_detail(&ticket).await;
            (list, detail, archived)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                if !reviews::is_current(rail.generation, generation) {
                    return;
                }
                match result {
                    Ok((Ok(list), detail, archived)) => {
                        rail.reviews = Some(list);
                        rail.failed = false;
                        if let Ok(ticket) = archived {
                            rail.archived = ticket.archived;
                        }
                        match detail {
                            Some(Ok(detail)) => rail.detail = Some(detail),
                            Some(Err(_)) => {
                                rail.detail = None;
                                rail.failed = true;
                            }
                            None => rail.detail = None,
                        }
                    }
                    _ => rail.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_review(&mut self, id: ReviewId, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.finding = None;
        self.evidence = false;
        self.draft = None;
        self.error = None;
        self.detail = None;
        self.refresh(cx);
        cx.notify();
    }

    fn decide(&mut self, id: FindingId, decision: DecisionKind, reason: Option<String>, cx: &mut Context<Self>) {
        if self.busy || self.archived {
            return;
        }
        self.busy = true;
        self.error = None;
        let domains = self.domains.clone();
        let ticket = self.ticket.clone();
        let selected = self.selected;
        let task = self
            .domains
            .runtime
            .spawn(async move { review_store::decide(&domains, &ticket, id, decision, reason).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                rail.busy = false;
                if rail.selected == selected {
                    match result {
                        Ok(Ok(_)) => {
                            rail.draft = None;
                            rail.finding = rail.detail.as_ref().and_then(|detail| {
                                let start = detail
                                    .findings
                                    .iter()
                                    .position(|item| item.finding.id == id)
                                    .unwrap_or(0);
                                detail
                                    .findings
                                    .iter()
                                    .cycle()
                                    .skip(start + 1)
                                    .take(detail.findings.len().saturating_sub(1))
                                    .find(|item| {
                                        matches!(
                                            item.finding.effective,
                                            EffectiveState::Undecided | EffectiveState::Outstanding
                                        )
                                    })
                                    .map(|item| item.finding.id)
                            });
                            rail.evidence = rail.finding.is_some();
                            rail.refresh(cx);
                        }
                        _ => rail.error = Some((Some(id), labels::DECISION_FAILED.to_owned())),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn finalize(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected else { return };
        if self.busy || self.archived {
            return;
        }
        self.busy = true;
        let domains = self.domains.clone();
        let ticket = self.ticket.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { review_store::finalize(&domains, &ticket, id).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                rail.busy = false;
                if rail.selected == Some(id) {
                    if matches!(result, Ok(Ok(_))) {
                        rail.error = None;
                        rail.refresh(cx);
                    } else {
                        rail.error = Some((None, labels::FINALIZE_FAILED.to_owned()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn task_name(task: &ReviewTaskRef) -> &str {
    match task {
        ReviewTaskRef::Resolved { title, .. } => title,
        ReviewTaskRef::Unavailable { .. } => labels::TASK_UNAVAILABLE,
    }
}

fn decision_name(kind: DecisionKind) -> &'static str {
    match kind {
        DecisionKind::Fix => labels::FIX,
        DecisionKind::NoFix => labels::NO_FIX,
        DecisionKind::Reject => labels::REJECT,
        DecisionKind::Modify => labels::MODIFY,
    }
}

impl ReviewsRail {
    fn render_selector(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let mut upper = div().flex().flex_col().gap_1();
        if self.failed {
            upper = upper.child(labels::LOAD_FAILED);
        }
        if self.archived {
            upper = upper.child(labels::ARCHIVED_READ_ONLY);
        }
        if let Some(list) = &self.reviews {
            if list.is_empty() {
                upper = upper.child(labels::NO_REVIEWS);
            } else {
                upper = upper.child(labels::SELECTOR_HEADING);
                for review in list {
                    let id = review.id;
                    upper = upper.child(
                        div()
                            .id(id.0.to_string())
                            .cursor_pointer()
                            .border_t_1()
                            .border_color(theme.border)
                            .p_1()
                            .child(review.request.clone())
                            .child(reviews::result_mark(review.result, cx))
                            .child(reviews::progress(review))
                            .on_click(cx.listener(move |rail, _, _, cx| rail.select_review(id, cx))),
                    );
                }
                if self.selected.is_none() {
                    upper = upper.child(labels::SELECT_REVIEW_HINT);
                }
            }
        }
        upper
    }

    fn render_summary(&self, detail: &ReviewDetail, mut upper: Div) -> Div {
        upper = upper.child(detail.request.clone());
        if let Some(summary) = self
            .reviews
            .as_ref()
            .and_then(|list| list.iter().find(|review| review.id == detail.id))
        {
            upper = upper.child(reviews::progress(summary));
        }
        let outstanding = detail
            .findings
            .iter()
            .filter(|item| item.finding.effective == EffectiveState::Outstanding)
            .count();
        upper = upper.child(reviews::outstanding(outstanding));
        if detail.result != ReviewResult::Pending {
            let result = match detail.result {
                ReviewResult::Pass => labels::PASS,
                ReviewResult::Fail => labels::FAIL,
                ReviewResult::Pending => labels::PENDING,
            };
            upper = upper.child(if detail.findings.is_empty() {
                labels::finalized_no_findings(result)
            } else {
                labels::finalized_result(result)
            });
        } else if detail.findings.is_empty() {
            upper = upper.child(labels::NO_FINDINGS_YET);
        }
        upper
    }

    fn render_findings(&self, detail: &ReviewDetail, mut upper: Div, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        for item in &detail.findings {
            let finding = &item.finding;
            let id = finding.id;
            let mut row = div()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(theme.border)
                .p_1();
            row = row.child(
                div()
                    .id(id.0.to_string())
                    .cursor_pointer()
                    .flex()
                    .gap_2()
                    .child(reviews::actor(&finding.actor))
                    .child(finding.title.clone())
                    .child(reviews::effective_mark(finding.effective, cx))
                    .on_click(cx.listener(move |rail, _, _, cx| {
                        rail.finding = Some(id);
                        rail.evidence = true;
                        cx.notify();
                    })),
            );
            if detail.result == ReviewResult::Pending && !self.archived {
                let weak = cx.entity().downgrade();
                let callback = Rc::new(move |decision, window: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |rail, cx| {
                        if decision == DecisionKind::Modify {
                            let input =
                                cx.new(|cx| InputState::new(window, cx).placeholder(labels::MODIFY_REASON_PLACEHOLDER));
                            let subscription = cx.observe(&input, |_, _, cx| cx.notify());
                            rail.draft = Some((id, input, subscription));
                            rail.finding = Some(id);
                            rail.evidence = true;
                            cx.notify();
                        } else {
                            rail.decide(id, decision, None, cx);
                        }
                    });
                });
                row = row.child(reviews::action_row(&id.0.to_string(), self.busy, callback));
            }
            if let Some((Some(error_id), error)) = &self.error
                && *error_id == id
            {
                row = row.child(div().text_color(theme.danger).child(error.clone()));
            }
            upper = upper.child(row);
        }
        upper
    }

    fn render_inspector_tabs(&self, mut inspector: Div, cx: &mut Context<Self>) -> Div {
        inspector = inspector.child(
            div()
                .flex()
                .gap_1()
                .child(
                    Button::new("review-evidence")
                        .ghost()
                        .xsmall()
                        .label(labels::FINDING_EVIDENCE)
                        .selected(self.evidence)
                        .disabled(self.finding.is_none())
                        .on_click(cx.listener(|rail, _, _, cx| {
                            rail.evidence = true;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("review-context")
                        .ghost()
                        .xsmall()
                        .label(labels::REVIEW_CONTEXT)
                        .selected(!self.evidence)
                        .on_click(cx.listener(|rail, _, _, cx| {
                            rail.evidence = false;
                            cx.notify();
                        })),
                ),
        );
        inspector
    }

    fn render_evidence(&self, detail: &ReviewDetail, mut inspector: Div, cx: &mut Context<Self>) -> Div {
        if let Some(item) = detail
            .findings
            .iter()
            .find(|item| Some(item.finding.id) == self.finding)
        {
            for (name, value) in [
                (labels::EXPECTED, &item.finding.expected),
                (labels::ACTUAL, &item.finding.actual),
                (labels::IMPACT, &item.finding.impact),
                (labels::RISK, &item.finding.risk),
                (labels::EVIDENCE, &item.finding.evidence),
            ] {
                inspector = inspector.child(div().child(name).child(value.clone()));
            }
            inspector = inspector.child(labels::DECISION_HISTORY);
            for decision in &item.finding.decisions {
                inspector = inspector.child(labels::decision_line(
                    decision_name(decision.kind),
                    &reviews::actor(&decision.actor),
                    &decision.decided_at.to_string(),
                    decision.reason.as_deref(),
                ));
            }
            if let Some(task) = &item.remediation {
                inspector = inspector.child(
                    div()
                        .child(labels::REMEDIATION_TASK)
                        .child(task_name(task).to_owned()),
                );
            }
            if let Some((id, input, _)) = &self.draft
                && *id == item.finding.id
            {
                let id = *id;
                let weak = cx.entity().downgrade();
                let send = Rc::new(move |reason, _: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |rail, cx| rail.decide(id, DecisionKind::Modify, Some(reason), cx));
                });
                let weak = cx.entity().downgrade();
                let cancel = Rc::new(move |_: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |rail, cx| {
                        rail.draft = None;
                        cx.notify();
                    });
                });
                inspector = inspector.child(reviews::modify_reason(
                    "review-modify",
                    input,
                    self.busy,
                    send,
                    cancel,
                    cx,
                ));
            }
        }
        inspector
    }

    fn render_context(&self, detail: &ReviewDetail, mut inspector: Div, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let can_finalize = detail.result == ReviewResult::Pending
            && !self.archived
            && detail.findings.iter().all(|item| {
                !matches!(
                    item.finding.effective,
                    EffectiveState::Undecided | EffectiveState::Outstanding
                )
            });
        inspector = inspector
            .child(labels::FULL_REQUEST)
            .child(detail.request.clone())
            .child(labels::TASKS);
        for task in &detail.tasks {
            inspector = inspector.child(task_name(task).to_owned());
        }
        inspector = inspector.child(labels::WORKBOOKS);
        for workbook in &detail.workbooks {
            match workbook {
                ReviewWorkbookRef::Resolved { name, level, .. } => {
                    let level = match level {
                        WorkbookLevel::Global => labels::GLOBAL_WORKBOOK,
                        WorkbookLevel::Project => labels::PROJECT_WORKBOOK,
                        WorkbookLevel::Ticket => labels::TICKET_WORKBOOK,
                    };
                    inspector = inspector.child(div().child(name.clone()).child(level));
                }
                ReviewWorkbookRef::Unavailable { .. } => inspector = inspector.child(labels::WORKBOOK_UNAVAILABLE),
            }
        }
        inspector = inspector.child(labels::CHILD_REVIEWS);
        for child in &detail.children {
            inspector = inspector.child(
                div()
                    .child(child.request.clone())
                    .child(reviews::result_mark(child.result, cx)),
            );
        }
        if can_finalize {
            inspector = inspector.child(
                Button::new("review-finalize")
                    .xsmall()
                    .label(labels::FINALIZE)
                    .disabled(self.busy)
                    .on_click(cx.listener(|rail, _, _, cx| rail.finalize(cx))),
            );
        }
        if let Some((None, error)) = &self.error {
            inspector = inspector.child(div().text_color(theme.danger).child(error.clone()));
        }
        inspector
    }
}

impl Render for ReviewsRail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut upper = self.render_selector(cx);
        let mut inspector = div().flex().flex_col().gap_2();
        if let Some(detail) = &self.detail {
            upper = self.render_summary(detail, upper);
            upper = self.render_findings(detail, upper, cx);
            inspector = self.render_inspector_tabs(inspector, cx);
            inspector = if self.evidence {
                self.render_evidence(detail, inspector, cx)
            } else {
                self.render_context(detail, inspector, cx)
            };
        }
        let theme = cx.theme();
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("review-list-scroll")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .child(upper),
            )
            .child(
                div()
                    .id("review-inspector-scroll")
                    .min_h_0()
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(inspector),
            )
    }
}
