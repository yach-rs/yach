use std::rc::Rc;

use gpui::{App, AssetSource as _, Div, Entity, ParentElement as _, Styled as _, Window, div};
use gpui_kit::assets::{IconName, icon_assets};
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _,
    button::{ButtonGroup, ButtonVariants as _},
};
use hades::reviews::{
    DecisionKind, EffectiveState, Finding, ReviewActor, ReviewFieldKind, ReviewFieldValue, ReviewResult, ReviewSchema,
    ReviewSummary,
};

use crate::components::marks::MarkState;
use crate::components::rail::RailRow;
use crate::components::{Button, Icon, Input, InputState};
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
                        ReviewFieldValue::GalleryImages(_) => String::new(),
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

/// The finding's decision selector. Selection follows the saved decision or open Modify draft.
pub(super) fn decision_selector(
    selected: Option<DecisionKind>,
    disabled: bool,
    on_decision: DecisionCallback,
) -> ButtonGroup {
    let mut group = ButtonGroup::new("finding-decisions");
    for (id, label, decision) in [
        ("fix", labels::FIX, DecisionKind::Fix),
        ("no-fix", labels::NO_FIX, DecisionKind::NoFix),
        ("reject", labels::REJECT, DecisionKind::Reject),
        ("modify", labels::MODIFY, DecisionKind::Modify),
    ] {
        let callback = on_decision.clone();
        let active = selected == Some(decision);
        let button = Button::new(id)
            .label(label)
            .selected(active)
            .disabled(disabled)
            .on_click(move |_, window, cx| callback(decision, window, cx));
        group = group.child(if active { button.primary() } else { button.outline() });
    }
    group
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

icon_assets!(FindingIcons, [Wrench, CircleMinus]);

/// The finding's disposition label, separate from a review's verdict.
pub(super) fn finding_label(effective: EffectiveState) -> &'static str {
    match effective {
        EffectiveState::Undecided => labels::UNDECIDED,
        EffectiveState::Outstanding => labels::OUTSTANDING,
        EffectiveState::Fix => labels::FIX,
        EffectiveState::NoFix => labels::NO_FIX,
        EffectiveState::Reject => labels::REJECTED,
    }
}

pub(super) fn mark_finding(row: RailRow, effective: EffectiveState, cx: &App) -> RailRow {
    let (name, color) = match effective {
        EffectiveState::Undecided => return row.mark(MarkState::Waiting),
        EffectiveState::Outstanding => return row.mark(MarkState::DecisionDue),
        EffectiveState::Reject => return row.mark(MarkState::Failed),
        EffectiveState::Fix => (IconName::Wrench, MarkState::Landed.color(cx)),
        EffectiveState::NoFix => (IconName::CircleMinus, MarkState::DecisionDue.color(cx)),
    };
    let icon = FindingIcons.load(name.path().as_ref()).ok().flatten();
    match icon {
        Some(data) => row.mark_icon(Icon::default().data(&data).text_color(color)),
        None => row,
    }
}
/// Check that an asynchronous answer still belongs to the latest request.
pub(crate) fn is_current(current: u64, requested: u64) -> bool {
    current == requested
}
