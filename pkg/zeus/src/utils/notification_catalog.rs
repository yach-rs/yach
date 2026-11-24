//! Every desktop notification Yach can send. Adding a notification is one entry here; Settings builds its
//! switches from this list.

use crate::labels::notifications as labels;
use crate::settings::store::NotificationRouteSettings;

/// The Settings category a route sits in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NotificationGroup {
    NeedsYou,
    Tickets,
    Problems,
    Flows,
}

impl NotificationGroup {
    pub(crate) const ALL: [Self; 4] = [Self::NeedsYou, Self::Tickets, Self::Problems, Self::Flows];

    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::NeedsYou => labels::GROUP_NEEDS_YOU,
            Self::Tickets => labels::GROUP_TICKETS,
            Self::Problems => labels::GROUP_PROBLEMS,
            Self::Flows => labels::GROUP_FLOWS,
        }
    }
}

/// One user-switchable notification.
#[derive(Debug)]
pub struct NotificationRoute {
    /// Stable settings key; never translated.
    pub(crate) id: &'static str,
    pub(crate) group: NotificationGroup,
    pub title: &'static str,
    pub(crate) description: &'static str,
    pub(crate) default_on: bool,
    /// Shown as urgent: it waits on the user.
    pub urgent: bool,
}

impl NotificationRoute {
    /// The user's choice, or the route's default when they never changed it.
    pub fn enabled(&self, settings: &NotificationRouteSettings) -> bool {
        settings
            .routes
            .get(self.id)
            .copied()
            .unwrap_or(self.default_on)
    }
}

const fn route(
    id: &'static str,
    group: NotificationGroup,
    (title, description): (&'static str, &'static str),
    default_on: bool,
) -> NotificationRoute {
    NotificationRoute {
        id,
        group,
        title,
        description,
        default_on,
        urgent: matches!(group, NotificationGroup::NeedsYou),
    }
}

pub const PERMISSION: NotificationRoute = route(
    "discuss.permission_requested",
    NotificationGroup::NeedsYou,
    (labels::PERMISSION_TITLE, labels::PERMISSION_DESCRIPTION),
    true,
);
pub const QUESTION: NotificationRoute = route(
    "discuss.question_asked",
    NotificationGroup::NeedsYou,
    (labels::QUESTION_TITLE, labels::QUESTION_DESCRIPTION),
    true,
);
pub const APPROVAL: NotificationRoute = route(
    "gate.approval_due",
    NotificationGroup::NeedsYou,
    (labels::APPROVAL_TITLE, labels::APPROVAL_DESCRIPTION),
    true,
);
pub const SETUP: NotificationRoute = route(
    "ticket.setup_approval_due",
    NotificationGroup::NeedsYou,
    (labels::SETUP_TITLE, labels::SETUP_DESCRIPTION),
    true,
);
pub const REVIEW_BLOCKED: NotificationRoute = route(
    "gate.review_blocked",
    NotificationGroup::NeedsYou,
    (labels::REVIEW_BLOCKED_TITLE, labels::REVIEW_BLOCKED_DESCRIPTION),
    true,
);
pub const PHASE_STARTED: NotificationRoute = route(
    "ticket.phase_started",
    NotificationGroup::Tickets,
    (labels::PHASE_STARTED_TITLE, labels::PHASE_STARTED_DESCRIPTION),
    false,
);
pub const PHASE_FINISHED: NotificationRoute = route(
    "ticket.phase_finished",
    NotificationGroup::Tickets,
    (labels::PHASE_FINISHED_TITLE, labels::PHASE_FINISHED_DESCRIPTION),
    false,
);
pub const TICKET_CLOSED: NotificationRoute = route(
    "ticket.closed",
    NotificationGroup::Tickets,
    (labels::TICKET_CLOSED_TITLE, labels::TICKET_CLOSED_DESCRIPTION),
    false,
);
pub const PHASE_FAILED: NotificationRoute = route(
    "ticket.phase_failed",
    NotificationGroup::Problems,
    (labels::PHASE_FAILED_TITLE, labels::PHASE_FAILED_DESCRIPTION),
    true,
);
pub const SESSION_FAILED: NotificationRoute = route(
    "discuss.session_failed",
    NotificationGroup::Problems,
    (labels::SESSION_FAILED_TITLE, labels::SESSION_FAILED_DESCRIPTION),
    true,
);
pub const FLOW_SUCCEEDED: NotificationRoute = route(
    "flow.succeeded",
    NotificationGroup::Flows,
    (labels::FLOW_SUCCEEDED_TITLE, labels::FLOW_SUCCEEDED_DESCRIPTION),
    false,
);
pub const FLOW_FAILED: NotificationRoute = route(
    "flow.failed",
    NotificationGroup::Flows,
    (labels::FLOW_FAILED_TITLE, labels::FLOW_FAILED_DESCRIPTION),
    true,
);

/// The complete catalog, in Settings order.
pub(crate) const ROUTES: [&NotificationRoute; 12] = [
    &PERMISSION,
    &QUESTION,
    &APPROVAL,
    &SETUP,
    &REVIEW_BLOCKED,
    &PHASE_STARTED,
    &PHASE_FINISHED,
    &TICKET_CLOSED,
    &PHASE_FAILED,
    &SESSION_FAILED,
    &FLOW_SUCCEEDED,
    &FLOW_FAILED,
];

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::ROUTES;

    #[test]
    fn route_keys_are_unique() {
        let keys: HashSet<_> = ROUTES.iter().map(|route| route.id).collect();
        assert_eq!(keys.len(), ROUTES.len());
    }
}
