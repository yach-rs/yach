//! One phase's reviews, their decisions and evidence: Chat's supplemental rail and the ticket's Work stack.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _,
};
use hades::reviews::{
    CreateReviewAsUserInput, DecisionKind, EffectiveState, FindingDetail, FindingId, ReviewDetail, ReviewFieldValue,
    ReviewId, ReviewResult, ReviewSchema, ReviewSchemaId, ReviewSummary, ReviewTaskRef, ReviewWorkbookRef,
    WorkbookLevel,
};
use hades::{tasks::TaskId, ticket::TicketId};
use tokio::task::JoinHandle;

use crate::components::markdown::{compact_markdown, markdown};
use crate::components::marks::MarkState;
use crate::components::project_store::ProjectStore;
use crate::components::rail::{RailDetail, RailRow, rail_empty, rail_failure, rail_section};
use crate::components::reviews;
use crate::components::{Button, Input, InputState};
use crate::labels::reviews as labels;

pub(crate) type ReviewList = Result<Vec<ReviewSummary>, ()>;
pub(crate) type ReviewDetailResult = Result<Arc<ReviewDetail>, ()>;
pub(crate) type ReviewRefresh = (ReviewList, Option<ReviewDetailResult>, Result<bool, ()>);
type DecideFinding = dyn Fn(FindingId, DecisionKind, Option<String>) -> JoinHandle<Result<(), ()>>;
type OpenLocation = dyn Fn(String, &mut App);
type OpenTask = dyn Fn(u32, TaskId, &mut App);

/// Operations supplied by the owner of the review data.
pub(crate) struct ReviewCallbacks {
    pub(crate) refresh: Rc<dyn Fn(Option<ReviewId>) -> JoinHandle<ReviewRefresh>>,
    pub(crate) schemas: Rc<dyn Fn() -> JoinHandle<Result<Vec<ReviewSchema>, ()>>>,
    pub(crate) create: Rc<dyn Fn(CreateReviewAsUserInput) -> JoinHandle<Result<ReviewId, String>>>,
    pub(crate) decide: Rc<DecideFinding>,
    pub(crate) finalize: Rc<dyn Fn(ReviewId) -> JoinHandle<Result<(), ()>>>,
}

struct NewReview {
    request: Entity<InputState>,
    schema_id: Option<ReviewSchemaId>,
    schemas: Option<Vec<ReviewSchema>>,
}

pub(crate) struct ReviewsRail {
    ticket: TicketId,
    stage: u32,
    callbacks: ReviewCallbacks,
    gallery: Option<crate::components::workbook_gallery::GalleryReader>,
    reviews: Option<Vec<ReviewSummary>>,
    expanded_branch: Option<ReviewId>,
    open_location: Option<Rc<OpenLocation>>,
    open_task: Option<Rc<OpenTask>>,
    detail: Option<Arc<ReviewDetail>>,
    selected: Option<ReviewId>,
    review_back_stack: Vec<ReviewId>,
    finding: Option<FindingId>,
    draft: Option<(FindingId, Entity<InputState>, Subscription)>,
    new_review: Option<NewReview>,
    busy: bool,
    failed: bool,
    error: Option<(Option<FindingId>, String)>,
    archived: bool,
    generation: u64,
    /// Whether the list carries its own Reviews label; the ticket's Work stack heads it itself.
    list_heading: bool,
    /// Whether the list offers New review; only Chat's Reviews rail does.
    creates: bool,
    _watch: Option<Subscription>,
}

impl ReviewsRail {
    pub(crate) fn new(ticket: TicketId, stage: u32, callbacks: ReviewCallbacks, cx: &mut Context<Self>) -> Self {
        let watch = ProjectStore::watch_ticket(&ticket, cx, |rail: &mut Self, cx| rail.refresh(cx));
        let mut rail = Self {
            ticket,
            stage,
            callbacks,
            gallery: None,
            reviews: None,
            expanded_branch: None,
            open_location: None,
            open_task: None,
            detail: None,
            selected: None,
            review_back_stack: Vec::new(),
            finding: None,
            draft: None,
            new_review: None,
            busy: false,
            failed: false,
            error: None,
            archived: false,
            generation: 0,
            list_heading: true,
            creates: true,
            _watch: watch,
        };
        rail.refresh(cx);
        rail
    }

    pub(crate) fn with_gallery(mut self, gallery: Option<crate::components::workbook_gallery::GalleryReader>) -> Self {
        self.gallery = gallery;
        self
    }

    /// Drops the list's own Reviews label, for a page that heads the section itself.
    pub(crate) fn without_heading(mut self) -> Self {
        self.list_heading = false;
        self
    }

    /// Use the host's file viewer for review locations.
    pub(crate) fn with_open_location(mut self, open: impl Fn(String, &mut App) + 'static) -> Self {
        self.open_location = Some(Rc::new(open));
        self
    }

    /// Opens a materialized proposal in the host's existing task detail.
    pub(crate) fn with_open_task(mut self, open: impl Fn(u32, TaskId, &mut App) + 'static) -> Self {
        self.open_task = Some(Rc::new(open));
        self
    }

    /// Drops New review, for the ticket's Work stack, which only shows a stage's reviews.
    pub(crate) fn without_create(mut self) -> Self {
        self.creates = false;
        self
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let selected = self.selected;
        let task = (self.callbacks.refresh)(selected);
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                if !reviews::is_current(rail.generation, generation) {
                    return;
                }
                match result {
                    Ok((Ok(mut list), detail, archived)) => {
                        list.retain(|review| review.stage_number == Some(rail.stage));
                        if rail.reviews.as_ref().is_none_or(Vec::is_empty) {
                            rail.expanded_branch = list
                                .iter()
                                .find(|review| review.child_of.is_none())
                                .map(|review| review.id);
                        }
                        rail.reviews = Some(list);
                        rail.failed = false;
                        if let Ok(archived) = archived {
                            rail.archived = archived;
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
        self.draft = None;
        self.error = None;
        self.detail = None;
        self.refresh(cx);
        cx.notify();
    }

    fn open_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = cx.new(|cx| InputState::new(window, cx).placeholder(labels::REVIEW_REQUEST));
        self.new_review = Some(NewReview {
            request: request.clone(),
            schema_id: None,
            schemas: None,
        });
        self.error = None;
        let task = (self.callbacks.schemas)();
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                if let Some(form) = &mut rail.new_review
                    && form.request == request
                {
                    match result {
                        Ok(Ok(schemas)) => form.schemas = Some(schemas),
                        _ => rail.error = Some((None, labels::REVIEW_SCHEMAS_FAILED.to_owned())),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.new_review else {
            return;
        };
        if self.busy || self.archived || form.schemas.is_none() {
            return;
        }
        let input = CreateReviewAsUserInput {
            ticket_id: self.ticket.clone(),
            stage_number: self.stage,
            request: form.request.read(cx).value().to_string(),
            schema_id: form.schema_id,
        };
        self.busy = true;
        self.error = None;
        let task = (self.callbacks.create)(input);
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                rail.busy = false;
                match result {
                    Ok(Ok(id)) => {
                        rail.new_review = None;
                        rail.select_review(id, cx);
                    }
                    Ok(Err(error)) => rail.error = Some((None, error)),
                    Err(_) => rail.error = Some((None, labels::REVIEW_CREATE_FAILED.to_owned())),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn create_form(&self, form: &NewReview, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(rail_section(labels::REVIEW_REQUEST, cx))
            .child(Input::new(&form.request).disabled(self.busy).w_full());
        if let Some(schemas) = &form.schemas {
            body = body.child(rail_section(labels::REVIEW_SCHEMA, cx));
            let options = std::iter::once((None, labels::PHASE_DEFAULT_SCHEMA)).chain(
                schemas
                    .iter()
                    .map(|schema| (Some(schema.id), schema.name.as_str())),
            );
            for (index, (id, name)) in options.enumerate() {
                body = body.child(
                    Button::new(("new-review-schema", index))
                        .outline()
                        .small()
                        .label(name.to_owned())
                        .selected(form.schema_id == id)
                        .disabled(self.busy)
                        .on_click(cx.listener(move |rail, _, _, cx| {
                            if let Some(form) = &mut rail.new_review {
                                form.schema_id = id;
                            }
                            cx.notify();
                        })),
                );
            }
        }
        if let Some((None, error)) = &self.error {
            body = body.child(error.clone());
        }
        body.child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("create-review-submit")
                        .primary()
                        .small()
                        .label(labels::NEW_REVIEW)
                        .disabled(self.busy || self.archived || form.schemas.is_none())
                        .on_click(cx.listener(|rail, _, _, cx| rail.create(cx))),
                )
                .child(
                    Button::new("create-review-cancel")
                        .ghost()
                        .small()
                        .label(labels::CANCEL)
                        .disabled(self.busy)
                        .on_click(cx.listener(|rail, _, _, cx| {
                            rail.new_review = None;
                            rail.error = None;
                            cx.notify();
                        })),
                ),
        )
    }

    fn decide(&mut self, id: FindingId, decision: DecisionKind, reason: Option<String>, cx: &mut Context<Self>) {
        if self.busy || self.archived {
            return;
        }
        self.busy = true;
        self.error = None;
        let selected = self.selected;
        let task = (self.callbacks.decide)(id, decision, reason);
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
        let task = (self.callbacks.finalize)(id);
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

/// Bound the preview without splitting a UTF-8 character or altering the full request.
fn review_preview(request: &str) -> String {
    const LIMIT: usize = 240;
    let mut characters = request.char_indices();
    let Some((end, _)) = characters.nth(LIMIT - 1) else {
        return request.to_owned();
    };
    if characters.next().is_none() {
        return request.to_owned();
    }
    let mut preview = request[..end].trim_end().to_owned();
    preview.push('…');
    preview
}

/// Recognize a plain repository path with a numeric line or line-range suffix.
fn review_location_path(text: &str) -> Option<&str> {
    let (path, lines) = text.trim().trim_matches('`').rsplit_once(':')?;
    let mut bounds = lines.split(['-', '–']);
    let valid_line = |line: &str| line.parse::<u32>().is_ok_and(|number| number > 0);
    if !valid_line(bounds.next()?) || !bounds.next().is_none_or(valid_line) || bounds.next().is_some() {
        return None;
    }
    (!path.is_empty() && !path.contains([':', '[', ']', '`']) && !path.starts_with('/')).then_some(path)
}

impl ReviewsRail {
    /// The ticket's reviews, each a row that opens the review.
    fn render_list(&self, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col();
        let Some(reviews) = &self.reviews else { return list };
        if reviews.is_empty() {
            return list.child(rail_empty(labels::NO_PHASE_REVIEWS, cx));
        }
        if self.list_heading {
            list = list.child(rail_section(labels::REVIEWS, cx));
        }
        let mut children = HashMap::<_, Vec<_>>::new();
        for review in reviews {
            children.entry(review.child_of).or_default().push(review);
        }
        let mut pending: Vec<_> = children
            .remove(&None)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .map(|review| (review, 0_u8))
            .collect();
        while let Some((review, depth)) = pending.pop() {
            let id = review.id;
            let (state, word) = reviews::result_state(review.result);
            let word = if review.resolved { labels::RESOLVED } else { word };
            let expanded = self.expanded_branch == Some(id);
            let disclosure = if depth == 0 && children.contains_key(&Some(id)) {
                Some(
                    Button::new(id.0)
                        .ghost()
                        .small()
                        .icon(if expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .accessibility_label(if expanded {
                            labels::COLLAPSE_CHILD_REVIEWS
                        } else {
                            labels::EXPAND_CHILD_REVIEWS
                        })
                        .on_click(cx.listener(move |rail, _, _, cx| {
                            cx.stop_propagation();
                            rail.expanded_branch = if expanded { None } else { Some(id) };
                            cx.notify();
                        })),
                )
            } else {
                None
            };
            let row = if review.child_of.is_some() {
                Self::child_review_summary(review, cx)
            } else {
                RailRow::new(id.0.to_string(), review_preview(&review.request))
                    .mark(state)
                    .meta([word.to_owned(), reviews::progress(review)].join(labels::META_SEPARATOR))
            };
            let row = match disclosure {
                Some(button) => row.trailing(button),
                None if review.child_of.is_none() => row.opens(),
                None => row,
            };
            list = list.child(
                div().pl(px(f32::from(depth.min(6)) * 24.0)).child(
                    row.render(cx)
                        .cursor_pointer()
                        .on_click(cx.listener(move |rail, _, _, cx| rail.select_review(id, cx))),
                ),
            );
            if (depth > 0 || expanded)
                && let Some(branch) = children.remove(&Some(id))
            {
                pending.extend(
                    branch
                        .into_iter()
                        .rev()
                        .map(|child| (child, depth.saturating_add(1))),
                );
            }
        }
        list
    }

    /// Child rows show finding progress, not a separate review verdict.
    fn child_review_summary(review: &ReviewSummary, cx: &App) -> RailRow {
        let color = if review.finding_total == 0 {
            MarkState::ApprovalDue
        } else if review.finding_terminal == review.finding_total {
            MarkState::Landed
        } else {
            MarkState::DecisionDue
        };
        let progress = div()
            .text_size(px(12.0))
            .text_color(cx.theme().muted_foreground)
            .child(reviews::progress(review));
        RailRow::new(
            review.id.0.to_string(),
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(progress)
                .child(review_preview(&review.request)),
        )
        .custom_mark(color.mark(cx).size(px(8.0)).rounded_full())
    }

    /// One review: its outcome, its findings (each opening its evidence) and the context it reviewed.
    fn render_review(&self, detail: &ReviewDetail, cx: &mut Context<Self>) -> Div {
        let (state, word) = reviews::result_state(detail.result);
        let outstanding = detail
            .findings
            .iter()
            .filter(|item| item.finding.effective == EffectiveState::Outstanding)
            .count();
        let mut meta = Vec::new();
        if let Some(summary) = self
            .reviews
            .as_ref()
            .and_then(|list| list.iter().find(|review| review.id == detail.id))
        {
            meta.push(reviews::progress(summary));
        }
        meta.push(reviews::outstanding(outstanding));
        let status = if detail.resolved {
            meta.push(word.to_owned());
            labels::RESOLVED.to_owned()
        } else if matches!(detail.result, ReviewResult::Pending | ReviewResult::DeferredToParent) {
            word.to_owned()
        } else if detail.findings.is_empty() {
            labels::finalized_no_findings(word)
        } else {
            labels::finalized_result(word)
        };
        let mut status_row = RailRow::new("review-status", status)
            .mark(state)
            .meta(meta.join(labels::META_SEPARATOR));
        if let Some(action) = self.finalize_action(detail, cx) {
            status_row = status_row.trailing(action);
        }
        let mut view = div().flex().flex_col().child(status_row.render(cx));
        if let Some((None, error)) = &self.error {
            view = view.child(rail_failure(
                "review-finalize-retry",
                error.clone(),
                cx.listener(|rail, _, _, cx| rail.finalize(cx)),
                cx,
            ));
        }
        view = view
            .child(rail_section(labels::FULL_REQUEST, cx))
            .child(markdown("review-request", detail.request.clone()))
            .child(rail_section(labels::FINDINGS, cx));
        if detail.findings.is_empty() {
            view = view.child(rail_empty(labels::NO_FINDINGS_YET, cx));
        }
        let mut findings = div().flex().flex_col().pl_6();
        for (index, item) in detail.findings.iter().enumerate() {
            let finding = &item.finding;
            let id = finding.id;
            let word = if finding.verified_by.is_empty() {
                reviews::finding_label(finding.effective)
            } else {
                labels::VERIFIED
            };
            findings = findings.child(
                reviews::mark_finding(
                    RailRow::new(
                        id.0.to_string(),
                        labels::finding_preview(item.finding_number.unwrap_or(index + 1), &finding.title),
                    ),
                    finding.effective,
                    cx,
                )
                .meta([reviews::actor(&finding.actor), word.to_owned()].join(labels::META_SEPARATOR))
                .opens()
                .render(cx)
                .on_click(cx.listener(move |rail, _, _, cx| {
                    rail.finding = Some(id);
                    cx.notify();
                })),
            );
        }
        self.render_context(detail, view.child(findings), cx)
    }

    /// Attach the decision selector to an editable finding's status banner.
    fn finding_banner(&self, detail: &ReviewDetail, item: &FindingDetail, cx: &mut Context<Self>) -> RailRow {
        let finding = &item.finding;
        let id = finding.id;
        let row = RailRow::new("finding-status", reviews::finding_label(finding.effective))
            .meta(reviews::actor(&finding.actor));
        let row = reviews::mark_finding(row, finding.effective, cx);
        if detail.child_of.is_none() && detail.result == ReviewResult::Pending && !self.archived {
            let selected = if self
                .draft
                .as_ref()
                .is_some_and(|(draft, _, _)| *draft == id)
            {
                Some(DecisionKind::Modify)
            } else {
                match finding.effective {
                    EffectiveState::Undecided => None,
                    EffectiveState::Outstanding => Some(DecisionKind::Modify),
                    EffectiveState::Fix => Some(DecisionKind::Fix),
                    EffectiveState::NoFix => Some(DecisionKind::NoFix),
                    EffectiveState::Reject => Some(DecisionKind::Reject),
                }
            };
            let weak = cx.entity().downgrade();
            let callback = Rc::new(move |decision, window: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |rail, cx| {
                    if decision == DecisionKind::Modify {
                        let input =
                            cx.new(|cx| InputState::new(window, cx).placeholder(labels::MODIFY_REASON_PLACEHOLDER));
                        let subscription = cx.observe(&input, |_, _, cx| cx.notify());
                        rail.draft = Some((id, input, subscription));
                        cx.notify();
                    } else {
                        rail.decide(id, decision, None, cx);
                    }
                });
            });
            row.trailing(reviews::decision_selector(selected, self.busy, callback))
        } else {
            row
        }
    }

    /// One finding: its decisions, its evidence and its decision history.
    fn render_finding(&self, detail: &ReviewDetail, id: FindingId, cx: &mut Context<Self>) -> Div {
        let mut view = div().flex().flex_col();
        let Some(item) = detail.findings.iter().find(|item| item.finding.id == id) else {
            return view;
        };
        view = view.child(self.finding_banner(detail, item, cx).render(cx));
        if let Some((Some(error_id), error)) = &self.error
            && *error_id == id
        {
            view = view.child(rail_failure(
                "review-decision-retry",
                error.clone(),
                cx.listener(|rail, _, _, cx| {
                    rail.error = None;
                    rail.refresh(cx);
                }),
                cx,
            ));
        }
        if let Some((draft, input, _)) = &self.draft
            && *draft == id
        {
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
            view = view.child(reviews::modify_reason(
                "review-modify",
                input,
                self.busy,
                send,
                cancel,
                cx,
            ));
        }
        let title = compact_markdown("finding-title", item.finding.title.clone());
        let fields = reviews::finding_fields(&item.finding, item.schema.as_ref())
            .into_iter()
            .enumerate()
            .map(|(index, (name, value))| (name, self.finding_value(item, name, index, value)));
        for (name, value) in std::iter::once((labels::FINDING, title)).chain(fields) {
            view = view.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_6()
                    .py_2()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_semibold()
                            .child(name.to_owned()),
                    )
                    .child(value),
            );
        }
        if !item.finding.tasks.is_empty() {
            view = view.child(self.proposed_tasks(detail, item, cx));
        }
        self.render_finding_history(item, view, cx)
    }

    fn finding_value(&self, item: &FindingDetail, name: &str, index: usize, value: String) -> AnyElement {
        let field_id = ElementId::NamedInteger("finding-field".into(), index as u64);
        if let Some(ReviewFieldValue::GalleryImages(ids)) = item.finding.fields.get(name) {
            return div()
                .id(field_id)
                .flex()
                .flex_col()
                .gap_2()
                .children(self.gallery.iter().flat_map(|gallery| {
                    ids.iter()
                        .map(|id| gallery.image(&self.ticket, *id).max_w_full())
                }))
                .into_any_element();
        }
        let Some(open) = &self.open_location else {
            return compact_markdown(field_id, value);
        };
        let links = match item.finding.fields.get(name) {
            Some(ReviewFieldValue::Locations(locations)) => Some(
                locations
                    .iter()
                    .map(|location| {
                        let reference = labels::finding_location(location);
                        (reference.clone(), reference)
                    })
                    .collect(),
            ),
            _ if name.eq_ignore_ascii_case("locations") => value
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| review_location_path(line).map(|_| (line.trim().to_owned(), line.trim().to_owned())))
                .collect::<Option<Vec<_>>>(),
            _ => None,
        };
        let Some(links) = links.filter(|links| !links.is_empty()) else {
            return compact_markdown(field_id, value);
        };
        div()
            .id(field_id)
            .flex()
            .flex_col()
            .items_start()
            .children(links.into_iter().enumerate().map(|(index, (label, path))| {
                let open = open.clone();
                Button::new(("finding-location", index))
                    .link()
                    .small()
                    .label(label)
                    .on_click(move |_, _, cx| open(path.clone(), cx))
            }))
            .into_any_element()
    }

    fn proposed_tasks(&self, detail: &ReviewDetail, item: &FindingDetail, cx: &App) -> Div {
        let finding = &item.finding;
        // Finalization creates root proposals in their stored order, before any adopted proposals.
        let created = if detail.child_of.is_none() && finding.review_id == detail.id {
            finding.created_tasks.as_slice()
        } else {
            &[]
        };
        div()
            .flex()
            .flex_col()
            .child(rail_section(labels::PROPOSED_TASKS, cx))
            .children(finding.tasks.iter().enumerate().map(|(index, task)| {
                let row = RailRow::new(("proposed-task", index), task.title.clone());
                self.task_row(row, created.get(index).map(|id| (self.stage, *id)), cx)
            }))
    }

    fn task_row(&self, row: RailRow, target: Option<(u32, TaskId)>, cx: &App) -> gpui::Stateful<Div> {
        match (target, self.open_task.clone()) {
            (Some((stage, id)), Some(open)) => row
                .opens()
                .render(cx)
                .on_click(move |_, _, cx| open(stage, id, cx)),
            _ => row.render(cx),
        }
    }

    fn render_finding_history(&self, item: &FindingDetail, mut view: Div, cx: &mut Context<Self>) -> Div {
        if !item.finding.verified_by.is_empty() {
            view = view.child(rail_section(labels::VERIFIED_BY, cx));
            for review in item.finding.verified_by.iter().copied() {
                view = view.child(
                    Button::new(review.0.to_string())
                        .ghost()
                        .small()
                        .label(labels::OPEN_VERIFYING_REVIEW)
                        .on_click(cx.listener(move |rail, _, _, cx| rail.select_review(review, cx))),
                );
            }
        }
        if let Some(task) = &item.remediation {
            view = view
                .child(rail_section(labels::REMEDIATION_TASK, cx))
                .child(div().text_size(px(13.0)).child(task_name(task).to_owned()));
        }
        view = view.child(rail_section(labels::DECISION_HISTORY, cx));
        if item.finding.decisions.is_empty() {
            view = view.child(rail_empty(labels::UNDECIDED, cx));
        }
        for (index, decision) in item.finding.decisions.iter().enumerate() {
            view = view.child(
                RailRow::new(
                    ("finding-decision", index),
                    labels::decision_line(
                        decision_name(decision.kind),
                        &reviews::actor(&decision.actor),
                        &labels::decided_at(decision.decided_at),
                        decision.reason.as_deref(),
                    ),
                )
                .render(cx),
            );
        }
        view
    }

    /// The review's closing action, shown alongside its status when it can run.
    fn finalize_action(&self, detail: &ReviewDetail, cx: &mut Context<Self>) -> Option<Button> {
        let can_finalize = detail.result == ReviewResult::Pending
            && !self.archived
            && !detail.awaiting_children
            && (detail.child_of.is_some()
                || detail.findings.iter().all(|item| {
                    !matches!(
                        item.finding.effective,
                        EffectiveState::Undecided | EffectiveState::Outstanding
                    )
                }));
        can_finalize.then(|| {
            Button::new("review-finalize")
                .primary()
                .label(if detail.child_of.is_some() {
                    labels::DEFER_TO_PARENT
                } else {
                    labels::FINALIZE
                })
                .disabled(self.busy)
                .on_click(cx.listener(|rail, _, _, cx| rail.finalize(cx)))
        })
    }

    /// The review's workbooks, tasks and child reviews.
    fn render_context(&self, detail: &ReviewDetail, mut view: Div, cx: &mut Context<Self>) -> Div {
        if !detail.workbooks.is_empty() {
            view = view.child(rail_section(labels::WORKBOOKS, cx));
            for (index, workbook) in detail.workbooks.iter().enumerate() {
                let row = match workbook {
                    ReviewWorkbookRef::Resolved { name, level, .. } => {
                        RailRow::new(("review-workbook", index), name.clone()).meta(match level {
                            WorkbookLevel::Global => labels::GLOBAL_WORKBOOK,
                            WorkbookLevel::Project => labels::PROJECT_WORKBOOK,
                            WorkbookLevel::Ticket => labels::TICKET_WORKBOOK,
                        })
                    }
                    ReviewWorkbookRef::Unavailable { .. } => {
                        RailRow::new(("review-workbook", index), labels::WORKBOOK_UNAVAILABLE)
                    }
                };
                view = view.child(row.render(cx));
            }
        }
        if !detail.tasks.is_empty() {
            view = view.child(rail_section(labels::TASKS, cx));
            for (index, task) in detail.tasks.iter().enumerate() {
                let target = match task {
                    ReviewTaskRef::Resolved { id, stage_number, .. } => Some((*stage_number, *id)),
                    ReviewTaskRef::Unavailable { .. } => None,
                };
                let row = RailRow::new(("review-task", index), task_name(task).to_owned());
                view = view.child(self.task_row(row, target, cx));
            }
        }
        if detail.awaiting_children {
            view = view.child(rail_empty(labels::AWAITING_CHILDREN, cx));
        }
        if !detail.children.is_empty() {
            view = view.child(rail_section(labels::CHILD_REVIEWS, cx));
            for (index, child) in detail.children.iter().enumerate() {
                let (parent, child_id) = (detail.id, child.id);
                view = view.child(
                    RailRow::new(("review-child", index), review_preview(&child.request))
                        .meta(reviews::progress(child))
                        .opens()
                        .render(cx)
                        .on_click(cx.listener(move |rail, _, _, cx| {
                            rail.review_back_stack.push(parent);
                            rail.select_review(child_id, cx);
                        })),
                );
            }
        }
        view
    }
}

impl RailDetail for ReviewsRail {
    fn detail_title(&self) -> Option<SharedString> {
        let detail = self.detail.as_ref().filter(|_| self.selected.is_some());
        if let Some(id) = self.finding
            && let Some((index, item)) = detail.and_then(|detail| {
                detail
                    .findings
                    .iter()
                    .enumerate()
                    .find(|(_, item)| item.finding.id == id)
            })
        {
            return Some(labels::finding_heading(item.finding_number.unwrap_or(index + 1)).into());
        }
        self.selected?;
        Some(
            detail
                .map(|detail| SharedString::from(detail.request.clone()))
                .unwrap_or_else(|| SharedString::from(labels::REVIEWS)),
        )
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.finding.take().is_none() {
            if let Some(parent) = self.review_back_stack.pop() {
                self.select_review(parent, cx);
                return;
            }
            self.selected = None;
            self.detail = None;
        }
        self.draft = None;
        self.error = None;
        cx.notify();
    }
}

impl Render for ReviewsRail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col();
        if self.failed {
            body = body.child(rail_failure(
                "reviews-retry",
                labels::LOAD_FAILED,
                cx.listener(|rail, _, _, cx| rail.refresh(cx)),
                cx,
            ));
        }
        if self.archived {
            body = body.child(rail_empty(labels::ARCHIVED_READ_ONLY, cx));
        }
        if self.selected.is_none() {
            if let Some(form) = &self.new_review {
                return body.child(self.create_form(form, cx));
            }
            if !self.archived && self.creates {
                // A row of its own, so the button keeps its own width.
                body = body.child(
                    div().flex().child(
                        Button::new("new-phase-review")
                            .outline()
                            .small()
                            .label(labels::NEW_REVIEW)
                            .on_click(cx.listener(|rail, _, window, cx| rail.open_create(window, cx))),
                    ),
                );
            }
            return body.child(self.render_list(cx));
        }
        let Some(detail) = self.detail.clone() else {
            return body;
        };
        match self.finding {
            Some(id) => body.child(self.render_finding(&detail, id, cx)),
            None => body.child(self.render_review(&detail, cx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{review_location_path, review_preview};

    #[test]
    fn review_location_opens_the_path_without_its_line_suffix() {
        assert_eq!(review_location_path("pkg/src/mod.rs:131–146"), Some("pkg/src/mod.rs"));
        assert_eq!(review_location_path("`AGENTS.md:12`"), Some("AGENTS.md"));
        assert_eq!(review_location_path("https://example.test:13"), None);
        assert_eq!(review_location_path("pkg/src/mod.rs:invalid"), None);
    }

    #[test]
    fn review_preview_counts_characters_and_includes_the_ellipsis_in_the_limit() {
        let exact = "é".repeat(240);
        assert_eq!(review_preview(&exact), exact);
        let mut longer = exact;
        longer.push('界');
        let mut expected = "é".repeat(239);
        expected.push('…');
        assert_eq!(review_preview(&longer), expected);
    }
}
