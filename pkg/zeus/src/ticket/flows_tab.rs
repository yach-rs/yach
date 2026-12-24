use gpui::{App, IntoElement, ParentElement as _, Styled as _, div, px};
use gpui_kit::component::ActiveTheme as _;

use hades::project::{ProjectTaskOutcome, ProjectTaskView};
use hades::ticket::{CurrentFactKind, EntryStatus, StageLandingState, TicketReadView};
use {crate::components::Icon, crate::labels::dashboard as task_labels, crate::labels::project_view as labels};

const CLOCK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>"#;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(crate) enum FlowsFilter {
    #[default]
    All,
    NeedsMe,
    Running,
    Landed,
}

impl FlowsFilter {
    pub(crate) fn matches_ticket(self, view: &TicketReadView) -> bool {
        match self {
            Self::All => true,
            Self::NeedsMe => matches!(view.current_fact.kind, CurrentFactKind::DecisionDue),
            Self::Running => {
                matches!(view.current_fact.kind, CurrentFactKind::ActiveWork)
                    && view
                        .ticket
                        .entries
                        .iter()
                        .any(|entry| matches!(entry.status, EntryStatus::Running))
            }
            Self::Landed => view.ticket.entries.iter().any(|entry| {
                entry
                    .sequence_state
                    .as_ref()
                    .is_some_and(|state| matches!(&state.landing, StageLandingState::Landed { .. }))
            }),
        }
    }

    pub(crate) fn matches_task(self, task: &ProjectTaskView) -> bool {
        match self {
            Self::All => true,
            Self::Landed => task.last_result.is_some(),
            Self::Running => task.is_active,
            Self::NeedsMe => false,
        }
    }
}

/// A routine row with its trigger, last result and next run as quiet facts.
pub(crate) fn task_row(task: &ProjectTaskView, cx: &App) -> impl IntoElement + use<> {
    let next_fire_at = if task.event_selector.is_none() && task.source.is_none() {
        task.next_fire_at.as_ref()
    } else {
        None
    };
    let next = next_fire_at
        .and_then(|time| serde_json::to_value(time).ok())
        .and_then(|value| value.as_str().map(str::to_owned));
    let next = next.as_deref().unwrap_or(if next_fire_at.is_some() {
        task_labels::TASK_NEXT_RUN_UNAVAILABLE
    } else {
        task_labels::TASK_NO_NEXT_RUN
    });
    let outcome = match task.last_result.as_ref().map(|result| result.outcome) {
        Some(ProjectTaskOutcome::Succeeded) => labels::TASK_SUCCEEDED,
        Some(ProjectTaskOutcome::Failed) => labels::TASK_FAILED,
        Some(ProjectTaskOutcome::Aborted) => labels::TASK_ABORTED,
        None => labels::TASK_NO_RESULT,
    };
    div()
        .flex()
        .items_center()
        .gap(px(14.0))
        .h(px(50.0))
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            Icon::default()
                .data(CLOCK_ICON)
                .text_color(cx.theme().muted_foreground),
        )
        .child(
            div()
                .w(px(230.0))
                .min_w_0()
                .truncate()
                .child(task.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .justify_end()
                .gap(px(14.0))
                .text_size(px(12.0))
                .text_color(cx.theme().muted_foreground)
                .child(match (&task.source, &task.event_selector) {
                    (Some(source), _) => {
                        task_labels::task_routine_source(source.kind, &source.receiving_machine, &source.source_display)
                    }
                    (None, Some(selector)) => task_labels::task_event_selector(&selector.domain, &selector.variant),
                    (None, None) => task_labels::task_schedule(&task.schedule),
                })
                .children(
                    task.activation_state
                        .as_ref()
                        .and_then(task_labels::task_activation_state),
                )
                .child(task_labels::task_last_result(outcome))
                .child(task_labels::task_next_run(next)),
        )
}
