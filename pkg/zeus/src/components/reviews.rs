use std::rc::Rc;

use gpui::{App, Div, Entity, ParentElement as _, Styled as _, Window, div};
use gpui_kit::component::{Disableable as _, Sizable as _, button::ButtonVariants as _};
use hades::reviews::{
    DecisionKind, EffectiveState, Finding, ReviewActor, ReviewFieldKind, ReviewFieldValue, ReviewResult, ReviewSchema,
    ReviewSummary,
};

use crate::components::marks::MarkState;
use crate::components::{Button, Input, InputState};
use crate::labels::reviews as labels;

/// The owner handles Modify by opening a reason input, not by recording a decision yet.
pub(crate) type DecisionCallback = Rc<dyn Fn(DecisionKind, &mut Window, &mut App)>;

/// Display stored finding values in schema order, with the original fields for older reviews.
pub(crate) fn finding_fields<'a>(finding: &'a Finding, schema: Option<&'a ReviewSchema>) -> Vec<(&'a str, String)> {
    match schema {
        Some(schema) => schema
            .fields
            .iter()
            .filter_map(|field| {
                let value = if field.kind == ReviewFieldKind::Reviewer {
                    actor(&finding.actor)
                } else {
                    match finding.fields.get(&field.name)? {
                        ReviewFieldValue::Text(value) => value.clone(),
                        ReviewFieldValue::Locations(locations) => locations
                            .iter()
                            .map(labels::finding_location)
                            .collect::<Vec<_>>()
                            .join("\n"),
                    }
                };
                Some((field.name.as_str(), value))
            })
            .collect(),
        None => vec![
            (labels::EXPECTED, finding.expected.clone()),
            (labels::ACTUAL, finding.actual.clone()),
            (labels::IMPACT, finding.impact.clone()),
            (labels::RISK, finding.risk.clone()),
            (labels::EVIDENCE, finding.evidence.clone()),
        ],
    }
}

/// The four direct decisions for a finding. `id` is a stable, unique widget prefix.
pub(crate) fn action_row(id: &str, disabled: bool, on_decision: DecisionCallback) -> Div {
    let mut row = div().flex().items_center().gap_1();
    for (suffix, label, decision) in [
        ("fix", labels::FIX, DecisionKind::Fix),
        ("no-fix", labels::NO_FIX, DecisionKind::NoFix),
        ("reject", labels::REJECT, DecisionKind::Reject),
        ("modify", labels::MODIFY, DecisionKind::Modify),
    ] {
        let mut key = id.to_owned();
        key.push('/');
        key.push_str(suffix);
        let callback = on_decision.clone();
        row = row.child(
            Button::new(key)
                .ghost()
                .xsmall()
                .label(label)
                .disabled(disabled)
                .on_click(move |_, window, cx| callback(decision, window, cx)),
        );
    }
    row
}

pub(crate) type ReasonCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;
pub(crate) type CancelCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Render a retained reason input; the owner observes it and redraws when its value changes.
pub(crate) fn modify_reason(
    id: &str,
    input: &Entity<InputState>,
    busy: bool,
    on_send: ReasonCallback,
    on_cancel: CancelCallback,
    cx: &App,
) -> Div {
    let disabled = busy || input.read(cx).value().trim().is_empty();
    let mut send_id = id.to_owned();
    send_id.push_str("/send");
    let mut cancel_id = id.to_owned();
    cancel_id.push_str("/cancel");
    let input_for_send = input.clone();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(labels::MODIFY_REASON_REQUIRED)
        .child(
            Input::new(input)
                .aria_label(labels::MODIFY_REASON_REQUIRED)
                .disabled(busy),
        )
        .child(
            div()
                .flex()
                .gap_1()
                .child(
                    Button::new(cancel_id)
                        .ghost()
                        .xsmall()
                        .label(labels::CANCEL)
                        .disabled(busy)
                        .on_click(move |_, window, cx| on_cancel(window, cx)),
                )
                .child(
                    Button::new(send_id)
                        .xsmall()
                        .label(labels::SEND)
                        .disabled(disabled)
                        .on_click(move |_, window, click_cx: &mut App| {
                            let reason = input_for_send.read(click_cx).value().trim().to_owned();
                            if !reason.is_empty() {
                                on_send(reason, window, click_cx);
                            }
                        }),
                ),
        )
}

/// Name an attributed reviewer or decision maker.
pub(crate) fn actor(actor: &ReviewActor) -> String {
    match actor {
        ReviewActor::User => labels::USER.to_owned(),
        ReviewActor::Agent { provider, name, .. } => labels::agent(provider, name),
    }
}

/// Display the terminal finding count.
pub(crate) fn progress(review: &ReviewSummary) -> String {
    labels::decided_summary(review.finding_terminal as usize, review.finding_total as usize)
}

/// Display the outstanding count when the detail supplies it.
pub(crate) fn outstanding(count: usize) -> String {
    labels::outstanding_summary(count)
}

/// A review outcome's state for the shared classifier, and its word.
pub(crate) fn result_state(result: ReviewResult) -> (MarkState, &'static str) {
    match result {
        ReviewResult::Pending => (MarkState::Waiting, labels::PENDING),
        ReviewResult::DeferredToParent => (MarkState::Waiting, labels::DEFERRED_TO_PARENT),
        ReviewResult::Pass => (MarkState::Landed, labels::PASS),
        ReviewResult::Fail => (MarkState::Failed, labels::FAIL),
    }
}

/// A finding's current disposition for the shared classifier, and its word.
pub(crate) fn effective_state(effective: EffectiveState) -> (MarkState, &'static str) {
    match effective {
        EffectiveState::Undecided => (MarkState::Waiting, labels::UNDECIDED),
        EffectiveState::Outstanding => (MarkState::DecisionDue, labels::OUTSTANDING),
        EffectiveState::Fix => (MarkState::Failed, labels::FIX),
        EffectiveState::NoFix => (MarkState::Landed, labels::NO_FIX),
        EffectiveState::Reject => (MarkState::Landed, labels::REJECTED),
    }
}

/// Render the outcome with a distinct form and the shared semantic role.
pub(crate) fn result_mark(result: ReviewResult, cx: &App) -> Div {
    let (state, label) = result_state(result);
    let glyph = match result {
        ReviewResult::Pending => "○",
        ReviewResult::DeferredToParent => "↳",
        ReviewResult::Pass => "✓",
        ReviewResult::Fail => "✗",
    };
    mark(state, glyph, label, cx)
}

/// Render a finding's current disposition.
pub(crate) fn effective_mark(effective: EffectiveState, cx: &App) -> Div {
    let (state, label) = effective_state(effective);
    let glyph = match effective {
        EffectiveState::Undecided => "○",
        EffectiveState::Outstanding => "●",
        EffectiveState::Fix => "✗",
        EffectiveState::NoFix | EffectiveState::Reject => "✓",
    };
    mark(state, glyph, label, cx)
}

fn mark(state: MarkState, glyph: &'static str, label: &'static str, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_color(state.color(cx))
        .child(glyph)
        .child(label)
}

/// Check that an asynchronous answer still belongs to the latest request.
pub(crate) fn is_current(current: u64, requested: u64) -> bool {
    current == requested
}
