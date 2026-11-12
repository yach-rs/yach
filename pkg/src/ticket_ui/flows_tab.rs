use gpui::{IntoElement, ParentElement as _, Styled as _, div};

use crate::application_ui::{
    components::Icon,
    labels::{dashboard as task_labels, project_view as labels},
};
use crate::project::{ProjectTaskOutcome, ProjectTaskView};
use crate::ticket::{CurrentFactKind, EntryStatus, StageLandingState, TicketReadView};

const CLOCK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>"#;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum FlowsFilter {
    #[default]
    All,
    NeedsMe,
    Running,
    Landed,
    Tasks,
}

impl FlowsFilter {
    pub(super) fn matches_ticket(self, view: &TicketReadView) -> bool {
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
            Self::Tasks => false,
        }
    }

    pub(super) fn matches_task(self, task: &ProjectTaskView) -> bool {
        match self {
            Self::All | Self::Tasks => true,
            Self::Landed => task.last_result.is_some(),
            Self::Running => task.is_active,
            Self::NeedsMe => false,
        }
    }
}

pub(super) fn task_row(task: &ProjectTaskView) -> impl IntoElement + use<> {
    let next = task
        .next_fire_at
        .as_ref()
        .and_then(|time| serde_json::to_value(time).ok())
        .and_then(|value| value.as_str().map(str::to_owned));
    let next = next.as_deref().unwrap_or(if task.next_fire_at.is_some() {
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
        .gap_3()
        .border_1()
        .rounded_md()
        .p_2()
        .child(Icon::default().data(CLOCK_ICON))
        .child(task.name.clone())
        .child(task_labels::task_schedule(&task.schedule))
        .child(task_labels::task_last_result(outcome))
        .child(task_labels::task_next_run(next))
}
