use crate::application_ui::labels::{dashboard as labels, flyover};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TicketId(&'static str);

impl TicketId {
    pub(super) const fn stable_key(self) -> &'static str {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ProjectId(&'static str);

impl ProjectId {
    pub(super) const fn stable_key(self) -> &'static str {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Phase {
    Explore,
    Plan,
    Architect,
    Engineer,
    Verify,
    Document,
}

impl Phase {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Explore => labels::PHASE_EXPLORE,
            Self::Plan => labels::PHASE_PLAN,
            Self::Architect => labels::PHASE_ARCHITECT,
            Self::Engineer => labels::PHASE_ENGINEER,
            Self::Verify => labels::PHASE_VERIFY,
            Self::Document => labels::PHASE_DOCUMENT,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AgentActivity {
    Working,
    Idle,
    Waiting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct AgentDescriptor {
    pub(super) id: &'static str,
    pub(super) display_name: &'static str,
    pub(super) role: &'static str,
    pub(super) activity: AgentActivity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WaitKind {
    HumanDecision,
    Dependency,
    Informational,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SessionActivity {
    Working,
    Idle,
    Waiting { kind: WaitKind, reason: &'static str },
}

impl SessionActivity {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Working => labels::WORKING,
            Self::Idle => labels::IDLE,
            Self::Waiting { .. } => labels::WAITING,
        }
    }

    pub(super) const fn needs_human_action(self) -> bool {
        matches!(
            self,
            Self::Waiting {
                kind: WaitKind::HumanDecision,
                ..
            }
        )
    }
}

#[cfg(test)]
impl SessionActivity {
    pub(super) const fn wait_reason(self) -> Option<&'static str> {
        match self {
            Self::Waiting { reason, .. } => Some(reason),
            Self::Working | Self::Idle => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DestinationKind {
    Requirements,
    Context,
    CodeReview,
    PlanReview,
    TaskDag,
    CurrentCode,
    ExecutionNotes,
    Review,
    Findings,
    Lessons,
    DocumentReview,
    Summary,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Destination {
    pub(super) kind: DestinationKind,
    pub(super) label: &'static str,
    pub(super) available: bool,
    pub(super) state: &'static str,
    pub(super) summary: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DocumentState {
    Draft,
    Approved,
    NotCreated,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DocumentStates {
    pub(super) requirements: DocumentState,
    pub(super) plan: DocumentState,
    pub(super) context: DocumentState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ActivityTone {
    Working,
    Idle,
    HumanDecision,
    QuietWait,
}

impl SessionActivity {
    pub(super) const fn tone(self) -> ActivityTone {
        match self {
            Self::Working => ActivityTone::Working,
            Self::Idle => ActivityTone::Idle,
            Self::Waiting {
                kind: WaitKind::HumanDecision,
                ..
            } => ActivityTone::HumanDecision,
            Self::Waiting {
                kind: WaitKind::Dependency | WaitKind::Informational,
                ..
            } => ActivityTone::QuietWait,
        }
    }
}

impl Phase {
    pub(super) const fn human_action(self) -> Option<&'static str> {
        match self {
            Self::Explore => Some(labels::HUMAN_ACTION_EXPLORE),
            Self::Plan => Some(labels::HUMAN_ACTION_PLAN),
            Self::Verify => Some(labels::HUMAN_ACTION_VERIFY),
            Self::Architect | Self::Engineer | Self::Document => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct StageSummary {
    pub(super) text: &'static str,
    pub(super) attention_reason: Option<&'static str>,
    pub(super) task_counts: Option<TaskCounts>,
    pub(super) review_counts: Option<ReviewCounts>,
    pub(super) progress: Option<ProgressComposition>,
    pub(super) evidence_limits: &'static [EvidenceLimit],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TaskCounts {
    pub(super) delivered: u8,
    pub(super) running: u8,
    pub(super) waiting: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ReviewCounts {
    pub(super) raw: u8,
    pub(super) approved: u8,
    pub(super) declined: u8,
    pub(super) refused: u8,
    pub(super) approved_fixes_implemented: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProgressComposition {
    SmoothSummary,
    DestinationRow,
    EngineerSegments,
    EffectiveReview,
    None,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EvidenceLimit {
    NoLiveSessionAssociation,
    FixedIllustrativeValues,
    PriorBuildDoesNotVerifyFixes,
    NoEngineeringBuild,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Ticket {
    pub(super) id: TicketId,
    pub(super) project_id: ProjectId,
    pub(super) project_name: &'static str,
    pub(super) title: &'static str,
    pub(super) phase: Phase,
    pub(super) supervisor: AgentDescriptor,
    pub(super) subagents: &'static [AgentDescriptor],
    pub(super) activity: SessionActivity,
    pub(super) summary: StageSummary,
    pub(super) documents: DocumentStates,
    pub(super) destinations: &'static [Destination],
    pub(super) deep_destinations_navigable: bool,
    pub(super) quick_steer_recipient: &'static str,
    pub(super) chat_session_id: Option<&'static str>,
}

impl Ticket {
    pub(super) const fn displayed_activity(self) -> SessionActivity {
        if self.has_active_worker() {
            SessionActivity::Working
        } else {
            self.activity
        }
    }

    const fn subagents_have_active_worker(self) -> bool {
        let mut index = 0;
        while index < self.subagents.len() {
            if matches!(self.subagents[index].activity, AgentActivity::Working) {
                return true;
            }
            index += 1;
        }
        false
    }

    const fn has_active_worker(self) -> bool {
        matches!(self.supervisor.activity, AgentActivity::Working) || self.subagents_have_active_worker()
    }
}

const FIXED_LIMIT: &[EvidenceLimit] = &[
    EvidenceLimit::FixedIllustrativeValues,
    EvidenceLimit::NoLiveSessionAssociation,
];
const NO_SUBAGENTS: &[AgentDescriptor] = &[];
const REVIEWERS_WORKING: &[AgentDescriptor] = &[
    AgentDescriptor {
        id: "script-reviewer",
        display_name: labels::SCRIPT_REVIEWER,
        role: labels::ROLE_REVIEWER,
        activity: AgentActivity::Working,
    },
    AgentDescriptor {
        id: "platform-reviewer",
        display_name: labels::PLATFORM_REVIEWER,
        role: labels::ROLE_REVIEWER,
        activity: AgentActivity::Working,
    },
];
const VERIFY_REVIEWERS: &[AgentDescriptor] = &[AgentDescriptor {
    id: "error-reviewer",
    display_name: labels::ERROR_REVIEWER,
    role: labels::ROLE_REVIEWER,
    activity: AgentActivity::Working,
}];
const EXPLORE_DESTINATIONS: &[Destination] = &[
    Destination {
        kind: DestinationKind::Requirements,
        label: flyover::OPEN_REQUIREMENTS,
        available: true,
        state: flyover::STATE_DRAFT,
        summary: Some(flyover::EXPLORE_REQUIREMENTS_SUMMARY),
    },
    Destination {
        kind: DestinationKind::Context,
        label: flyover::OPEN_CONTEXT,
        available: true,
        state: flyover::STATE_DRAFT,
        summary: Some(flyover::EXPLORE_CONTEXT_SUMMARY),
    },
    Destination {
        kind: DestinationKind::TaskDag,
        label: flyover::TASK_DAG,
        available: false,
        state: flyover::UNCREATED,
        summary: Some(flyover::AFTER_PLANNING),
    },
    Destination {
        kind: DestinationKind::CodeReview,
        label: flyover::CODE_REVIEW,
        available: false,
        state: flyover::AFTER_ENGINEERING,
        summary: Some(flyover::AFTER_ENGINEERING),
    },
];
const PLAN_DESTINATIONS: &[Destination] = &[Destination {
    kind: DestinationKind::PlanReview,
    label: flyover::PLAN_REVIEW,
    available: true,
    state: flyover::STATE_READY_REVIEW,
    summary: None,
}];
const ARCHITECT_DESTINATIONS: &[Destination] = &[
    Destination {
        kind: DestinationKind::PlanReview,
        label: flyover::PLAN_REVIEW,
        available: true,
        state: flyover::STATE_IN_PROGRESS,
        summary: Some(labels::SUMMARY_ARCHITECT),
    },
    Destination {
        kind: DestinationKind::TaskDag,
        label: flyover::TASK_DAG,
        available: true,
        state: flyover::STATE_READY,
        summary: None,
    },
];
const ENGINEER_DESTINATIONS: &[Destination] = &[
    Destination {
        kind: DestinationKind::TaskDag,
        label: flyover::TASK_DAG,
        available: true,
        state: flyover::STATE_IN_PROGRESS,
        summary: None,
    },
    Destination {
        kind: DestinationKind::CurrentCode,
        label: flyover::CURRENT_CODE,
        available: true,
        state: flyover::STATE_IN_PROGRESS,
        summary: None,
    },
    Destination {
        kind: DestinationKind::ExecutionNotes,
        label: flyover::EXECUTION_NOTES,
        available: true,
        state: flyover::STATE_IN_PROGRESS,
        summary: None,
    },
];
const VERIFY_DESTINATIONS: &[Destination] = &[
    Destination {
        kind: DestinationKind::Review,
        label: flyover::REVIEW,
        available: true,
        state: flyover::STATE_IN_PROGRESS,
        summary: Some(labels::SUMMARY_VERIFY),
    },
    Destination {
        kind: DestinationKind::Findings,
        label: flyover::FINDINGS,
        available: true,
        state: flyover::STATE_READY_REVIEW,
        summary: Some(flyover::REVIEW_CONTEXT),
    },
    Destination {
        kind: DestinationKind::CurrentCode,
        label: flyover::CURRENT_CODE,
        available: true,
        state: flyover::STATE_READY,
        summary: None,
    },
];
const DOCUMENT_DESTINATIONS: &[Destination] = &[
    Destination {
        kind: DestinationKind::Summary,
        label: flyover::SUMMARY_DESTINATION,
        available: true,
        state: flyover::STATE_DRAFT_OUTCOME,
        summary: None,
    },
    Destination {
        kind: DestinationKind::Lessons,
        label: flyover::LESSONS,
        available: true,
        state: flyover::STATE_IN_PROGRESS,
        summary: Some(flyover::DOCUMENT_CONTEXT),
    },
    Destination {
        kind: DestinationKind::DocumentReview,
        label: flyover::DOCUMENT_REVIEW,
        available: true,
        state: flyover::STATE_READY_REVIEW,
        summary: None,
    },
];

pub(super) const FIXTURES: [Ticket; 9] = [
    Ticket {
        id: TicketId("delivery-tool-scope"),
        project_id: ProjectId("project-product"),
        project_name: labels::PROJECT_PRODUCT,
        title: labels::TICKET_TOOL_SCOPE,
        phase: Phase::Explore,
        supervisor: AgentDescriptor {
            id: "planner-scope",
            display_name: labels::PLANNER,
            role: labels::ROLE_SUPERVISOR,
            activity: AgentActivity::Waiting,
        },
        subagents: NO_SUBAGENTS,
        activity: SessionActivity::Waiting {
            kind: WaitKind::HumanDecision,
            reason: labels::ATTENTION_DIRECTION,
        },
        summary: StageSummary {
            text: labels::SUMMARY_DIRECTION,
            attention_reason: Some(labels::ATTENTION_DIRECTION),
            task_counts: None,
            review_counts: None,
            progress: Some(ProgressComposition::SmoothSummary),
            evidence_limits: FIXED_LIMIT,
        },
        documents: DocumentStates {
            requirements: DocumentState::Draft,
            plan: DocumentState::NotCreated,
            context: DocumentState::Draft,
        },
        destinations: EXPLORE_DESTINATIONS,
        deep_destinations_navigable: false,
        quick_steer_recipient: "planner-scope",
        chat_session_id: None,
    },
    Ticket {
        id: TicketId("delivery-account-boundaries"),
        project_id: ProjectId("project-product"),
        project_name: labels::PROJECT_PRODUCT,
        title: labels::TICKET_ACCOUNT_BOUNDARIES,
        phase: Phase::Explore,
        supervisor: AgentDescriptor {
            id: "planner-accounts",
            display_name: labels::PLANNER,
            role: labels::ROLE_SUPERVISOR,
            activity: AgentActivity::Working,
        },
        subagents: NO_SUBAGENTS,
        activity: SessionActivity::Working,
        summary: StageSummary {
            text: labels::SUMMARY_DISCOVERY,
            attention_reason: None,
            task_counts: None,
            review_counts: None,
            progress: Some(ProgressComposition::SmoothSummary),
            evidence_limits: FIXED_LIMIT,
        },
        documents: DocumentStates {
            requirements: DocumentState::Draft,
            plan: DocumentState::NotCreated,
            context: DocumentState::Draft,
        },
        destinations: EXPLORE_DESTINATIONS,
        deep_destinations_navigable: false,
        quick_steer_recipient: "planner-accounts",
        chat_session_id: None,
    },
    Ticket {
        id: TicketId("delivery-notification-plan"),
        project_id: ProjectId("project-product"),
        project_name: labels::PROJECT_PRODUCT,
        title: labels::TICKET_NOTIFICATIONS,
        phase: Phase::Plan,
        supervisor: AgentDescriptor {
            id: "planner-notifications",
            display_name: labels::PLANNER,
            role: labels::ROLE_SUPERVISOR,
            activity: AgentActivity::Waiting,
        },
        subagents: NO_SUBAGENTS,
        activity: SessionActivity::Waiting {
            kind: WaitKind::HumanDecision,
            reason: labels::ATTENTION_REVIEW,
        },
        summary: StageSummary {
            text: labels::SUMMARY_PLAN,
            attention_reason: Some(labels::ATTENTION_REVIEW),
            task_counts: None,
            review_counts: None,
            progress: Some(ProgressComposition::None),
            evidence_limits: FIXED_LIMIT,
        },
        documents: DocumentStates {
            requirements: DocumentState::Approved,
            plan: DocumentState::Draft,
            context: DocumentState::Approved,
        },
        destinations: PLAN_DESTINATIONS,
        deep_destinations_navigable: false,
        quick_steer_recipient: "planner-notifications",
        chat_session_id: None,
    },
    Ticket {
        id: TicketId("delivery-script-imports"),
        project_id: ProjectId("project-platform"),
        project_name: labels::PROJECT_PLATFORM,
        title: labels::TICKET_SCRIPT_IMPORTS,
        phase: Phase::Architect,
        supervisor: AgentDescriptor {
            id: "planner-scripts",
            display_name: labels::PLANNER,
            role: labels::ROLE_SUPERVISOR,
            activity: AgentActivity::Idle,
        },
        subagents: REVIEWERS_WORKING,
        activity: SessionActivity::Working,
        summary: StageSummary {
            text: labels::SUMMARY_ARCHITECT,
            attention_reason: None,
            task_counts: Some(TaskCounts {
                delivered: 2,
                running: 2,
                waiting: 0,
            }),
            review_counts: None,
            progress: Some(ProgressComposition::DestinationRow),
            evidence_limits: &[
                EvidenceLimit::NoEngineeringBuild,
                EvidenceLimit::NoLiveSessionAssociation,
            ],
        },
        documents: DocumentStates {
            requirements: DocumentState::Approved,
            plan: DocumentState::Approved,
            context: DocumentState::Approved,
        },
        destinations: ARCHITECT_DESTINATIONS,
        deep_destinations_navigable: false,
        quick_steer_recipient: "planner-scripts",
        chat_session_id: None,
    },
    Ticket {
        id: TicketId("delivery-completion-tools"),
        project_id: ProjectId("project-platform"),
        project_name: labels::PROJECT_PLATFORM,
        title: labels::TICKET_COMPLETION_TOOLS,
        phase: Phase::Engineer,
        supervisor: AgentDescriptor {
            id: "builder-tools",
            display_name: labels::BUILDER,
            role: labels::ROLE_SUPERVISOR,
            activity: AgentActivity::Idle,
        },
        subagents: NO_SUBAGENTS,
        activity: SessionActivity::Waiting {
            kind: WaitKind::Dependency,
            reason: labels::ATTENTION_DEPENDENCY,
        },
        summary: StageSummary {
            text: labels::SUMMARY_ENGINEER_DEPENDENCY,
            attention_reason: Some(labels::ATTENTION_DEPENDENCY),
            task_counts: Some(TaskCounts {
                delivered: 6,
                running: 0,
                waiting: 2,
            }),
            review_counts: None,
            progress: Some(ProgressComposition::EngineerSegments),
            evidence_limits: FIXED_LIMIT,
        },
        documents: DocumentStates {
            requirements: DocumentState::Approved,
            plan: DocumentState::Approved,
            context: DocumentState::Approved,
        },
        destinations: ENGINEER_DESTINATIONS,
        deep_destinations_navigable: false,
        quick_steer_recipient: "builder-tools",
        chat_session_id: None,
    },
    Ticket {
        id: TicketId("delivery-settings-corrections"),
        project_id: ProjectId("project-product"),
        project_name: labels::PROJECT_PRODUCT,
        title: labels::TICKET_SETTINGS,
        phase: Phase::Engineer,
        supervisor: AgentDescriptor {
            id: "builder-settings",
            display_name: labels::BUILDER,
            role: labels::ROLE_SUPERVISOR,
            activity: AgentActivity::Idle,
        },
        subagents: NO_SUBAGENTS,
        activity: SessionActivity::Idle,
        summary: StageSummary {
            text: labels::SUMMARY_IDLE,
            attention_reason: Some(labels::ATTENTION_INFORMATIONAL),
            task_counts: Some(TaskCounts {
                delivered: 10,
                running: 0,
                waiting: 0,
            }),
            review_counts: None,
            progress: Some(ProgressComposition::EngineerSegments),
            evidence_limits: FIXED_LIMIT,
        },
        documents: DocumentStates {
            requirements: DocumentState::Approved,
            plan: DocumentState::Approved,
            context: DocumentState::Approved,
        },
        destinations: ENGINEER_DESTINATIONS,
        deep_destinations_navigable: false,
        quick_steer_recipient: "builder-settings",
        chat_session_id: None,
    },
    Ticket {
        id: TicketId("delivery-typed-bus-errors"),
        project_id: ProjectId("project-platform"),
        project_name: labels::PROJECT_PLATFORM,
        title: labels::TICKET_TYPED_ERRORS,
        phase: Phase::Verify,
        supervisor: AgentDescriptor {
            id: "builder-errors",
            display_name: labels::BUILDER,
            role: labels::ROLE_SUPERVISOR,
            activity: AgentActivity::Idle,
        },
        subagents: VERIFY_REVIEWERS,
        activity: SessionActivity::Working,
        summary: StageSummary {
            text: labels::SUMMARY_VERIFY,
            attention_reason: None,
            task_counts: Some(TaskCounts {
                delivered: 10,
                running: 0,
                waiting: 0,
            }),
            review_counts: None,
            progress: Some(ProgressComposition::EffectiveReview),
            evidence_limits: FIXED_LIMIT,
        },
        documents: DocumentStates {
            requirements: DocumentState::Approved,
            plan: DocumentState::Approved,
            context: DocumentState::Approved,
        },
        destinations: VERIFY_DESTINATIONS,
        deep_destinations_navigable: false,
        quick_steer_recipient: "builder-errors",
        chat_session_id: None,
    },
    Ticket {
        id: TicketId("delivery-account-review"),
        project_id: ProjectId("project-product"),
        project_name: labels::PROJECT_PRODUCT,
        title: labels::TICKET_ACCOUNT_REVIEW,
        phase: Phase::Verify,
        supervisor: AgentDescriptor {
            id: "builder-review",
            display_name: labels::BUILDER,
            role: labels::ROLE_SUPERVISOR,
            activity: AgentActivity::Waiting,
        },
        subagents: NO_SUBAGENTS,
        activity: SessionActivity::Waiting {
            kind: WaitKind::HumanDecision,
            reason: labels::ATTENTION_DISPOSITIONS,
        },
        summary: StageSummary {
            text: labels::SUMMARY_REVIEW,
            attention_reason: Some(labels::ATTENTION_DISPOSITIONS),
            task_counts: Some(TaskCounts {
                delivered: 10,
                running: 0,
                waiting: 0,
            }),
            review_counts: Some(ReviewCounts {
                raw: 20,
                approved: 8,
                declined: 11,
                refused: 1,
                approved_fixes_implemented: 0,
            }),
            progress: Some(ProgressComposition::EffectiveReview),
            evidence_limits: &[
                EvidenceLimit::PriorBuildDoesNotVerifyFixes,
                EvidenceLimit::NoLiveSessionAssociation,
            ],
        },
        documents: DocumentStates {
            requirements: DocumentState::Approved,
            plan: DocumentState::Approved,
            context: DocumentState::Approved,
        },
        destinations: VERIFY_DESTINATIONS,
        deep_destinations_navigable: false,
        quick_steer_recipient: "builder-review",
        chat_session_id: None,
    },
    Ticket {
        id: TicketId("delivery-workflow-lessons"),
        project_id: ProjectId("project-delivery"),
        project_name: labels::PROJECT_DELIVERY,
        title: labels::TICKET_LESSONS,
        phase: Phase::Document,
        supervisor: AgentDescriptor {
            id: "builder-lessons",
            display_name: labels::BUILDER,
            role: labels::ROLE_SUPERVISOR,
            activity: AgentActivity::Idle,
        },
        subagents: &[AgentDescriptor {
            id: "writer-lessons",
            display_name: labels::WRITER,
            role: labels::ROLE_WRITER,
            activity: AgentActivity::Idle,
        }],
        activity: SessionActivity::Waiting {
            kind: WaitKind::Informational,
            reason: labels::INFORMATIONAL_WAIT,
        },
        summary: StageSummary {
            text: labels::SUMMARY_DOCUMENT,
            attention_reason: None,
            task_counts: Some(TaskCounts {
                delivered: 1,
                running: 0,
                waiting: 0,
            }),
            review_counts: None,
            progress: Some(ProgressComposition::None),
            evidence_limits: FIXED_LIMIT,
        },
        documents: DocumentStates {
            requirements: DocumentState::Approved,
            plan: DocumentState::Approved,
            context: DocumentState::Approved,
        },
        destinations: DOCUMENT_DESTINATIONS,
        deep_destinations_navigable: false,
        quick_steer_recipient: "builder-lessons",
        chat_session_id: None,
    },
];

#[cfg(test)]
mod tests {
    use super::{
        ActivityTone, AgentActivity, DestinationKind, DocumentState, FIXTURES, Phase, SessionActivity, WaitKind,
    };

    #[test]
    fn fixture_inventory_has_nine_distinct_stable_ids_and_all_phases() {
        assert_eq!(FIXTURES.len(), 9);
        for (index, ticket) in FIXTURES.iter().enumerate() {
            assert!(!ticket.id.stable_key().is_empty());
            assert!(
                FIXTURES[..index]
                    .iter()
                    .all(|earlier| earlier.id != ticket.id)
            );
        }
        for phase in [
            Phase::Explore,
            Phase::Plan,
            Phase::Architect,
            Phase::Engineer,
            Phase::Verify,
            Phase::Document,
        ] {
            assert!(FIXTURES.iter().any(|ticket| ticket.phase == phase));
        }
    }

    #[test]
    fn required_activity_cases_are_present() {
        assert!(
            FIXTURES
                .iter()
                .any(|ticket| ticket.phase == Phase::Explore && ticket.activity.needs_human_action())
        );
        assert!(FIXTURES.iter().any(|ticket| {
            ticket.phase == Phase::Explore && matches!(ticket.supervisor.activity, AgentActivity::Working)
        }));
        assert!(FIXTURES.iter().any(|ticket| {
            ticket.phase == Phase::Architect
                && matches!(ticket.supervisor.activity, AgentActivity::Idle)
                && ticket
                    .subagents
                    .iter()
                    .any(|agent| matches!(agent.activity, AgentActivity::Working))
        }));
        assert!(
            FIXTURES
                .iter()
                .any(|ticket| ticket.phase == Phase::Plan && ticket.activity.needs_human_action())
        );
        assert!(FIXTURES.iter().any(|ticket| {
            matches!(ticket.supervisor.activity, AgentActivity::Idle)
                && ticket
                    .subagents
                    .iter()
                    .any(|agent| matches!(agent.activity, AgentActivity::Working))
        }));
        assert!(FIXTURES.iter().any(|ticket| matches!(
            ticket.activity,
            SessionActivity::Waiting {
                kind: WaitKind::Dependency,
                ..
            }
        )));
        assert!(FIXTURES.iter().any(|ticket| matches!(
            ticket.activity,
            SessionActivity::Waiting {
                kind: WaitKind::Informational,
                ..
            }
        )));
        assert!(FIXTURES.iter().any(|ticket| {
            matches!(ticket.activity, SessionActivity::Idle)
                && matches!(ticket.supervisor.activity, AgentActivity::Idle)
                && ticket
                    .subagents
                    .iter()
                    .all(|agent| matches!(agent.activity, AgentActivity::Idle))
        }));
    }

    #[test]
    fn each_fixture_has_a_complete_phase_flyover_model() {
        for ticket in FIXTURES {
            assert!(!ticket.title.is_empty());
            assert!(!ticket.project_name.is_empty());
            assert!(!ticket.summary.text.is_empty());
            assert!(!ticket.quick_steer_recipient.is_empty());
            assert_eq!(ticket.quick_steer_recipient, ticket.supervisor.id);
            assert!(!ticket.destinations.is_empty());
            assert!(!ticket.deep_destinations_navigable);
            assert!(ticket.chat_session_id.is_none());
            assert_ne!(ticket.documents.requirements, DocumentState::NotCreated);
            assert_ne!(ticket.documents.context, DocumentState::NotCreated);
            for destination in ticket.destinations {
                assert!(!destination.label.is_empty());
                assert!(!destination.state.is_empty());
                assert!(destination.available || destination.summary.is_some());
            }
        }
        assert!(
            FIXTURES
                .iter()
                .filter(|ticket| ticket.phase != Phase::Explore)
                .all(|ticket| ticket.documents.plan != DocumentState::NotCreated)
        );
        for ticket in FIXTURES.iter().filter(|ticket| ticket.phase == Phase::Plan) {
            assert_eq!(ticket.documents.plan, DocumentState::Draft);
        }
        for (phase, composition) in [
            (Phase::Explore, super::ProgressComposition::SmoothSummary),
            (Phase::Plan, super::ProgressComposition::None),
            (Phase::Architect, super::ProgressComposition::DestinationRow),
            (Phase::Engineer, super::ProgressComposition::EngineerSegments),
            (Phase::Verify, super::ProgressComposition::EffectiveReview),
            (Phase::Document, super::ProgressComposition::None),
        ] {
            assert!(
                FIXTURES
                    .iter()
                    .filter(|ticket| ticket.phase == phase)
                    .all(|ticket| ticket.summary.progress == Some(composition))
            );
        }
        let review = FIXTURES
            .iter()
            .find_map(|ticket| ticket.summary.review_counts)
            .expect("review fixture");
        assert_eq!(review.raw, review.approved + review.declined + review.refused);
        assert_eq!(review.approved_fixes_implemented, 0);
    }

    #[test]
    fn active_subagent_overrides_idle_supervisor_and_idle_is_not_completion() {
        let ticket = FIXTURES
            .iter()
            .find(|ticket| ticket.phase == Phase::Architect)
            .copied()
            .expect("architect fixture");
        assert!(matches!(ticket.displayed_activity(), SessionActivity::Working));
        for idle in FIXTURES
            .iter()
            .filter(|ticket| matches!(ticket.activity, SessionActivity::Idle))
        {
            assert!(idle.summary.task_counts.is_some());
            assert_eq!(idle.activity.label(), super::labels::IDLE);
        }
        for waiting in FIXTURES
            .iter()
            .filter(|ticket| matches!(ticket.activity, SessionActivity::Waiting { .. }))
        {
            assert!(
                waiting
                    .activity
                    .wait_reason()
                    .is_some_and(|reason| !reason.is_empty())
            );
        }
    }

    #[test]
    fn dependency_wait_is_displayed_when_no_agent_is_active() {
        let dependency = FIXTURES
            .iter()
            .find(|ticket| ticket.id.stable_key() == "delivery-completion-tools")
            .expect("dependency-wait fixture");
        assert!(matches!(
            dependency.displayed_activity(),
            SessionActivity::Waiting {
                kind: WaitKind::Dependency,
                reason,
            } if !reason.is_empty()
        ));
        assert!(matches!(dependency.supervisor.activity, AgentActivity::Idle));
        assert!(
            dependency
                .subagents
                .iter()
                .all(|agent| matches!(agent.activity, AgentActivity::Idle))
        );
    }

    #[test]
    fn document_states_and_explore_destinations_are_typed_and_complete() {
        for ticket in FIXTURES {
            let (requirements, plan, context) = match ticket.phase {
                Phase::Explore => (DocumentState::Draft, DocumentState::NotCreated, DocumentState::Draft),
                Phase::Plan => (DocumentState::Approved, DocumentState::Draft, DocumentState::Approved),
                Phase::Architect | Phase::Engineer | Phase::Verify | Phase::Document => (
                    DocumentState::Approved,
                    DocumentState::Approved,
                    DocumentState::Approved,
                ),
            };
            assert_eq!(ticket.documents.requirements, requirements);
            assert_eq!(ticket.documents.plan, plan);
            assert_eq!(ticket.documents.context, context);
        }
        assert_eq!(
            FIXTURES
                .iter()
                .filter(|ticket| ticket.phase == Phase::Explore)
                .count(),
            2,
        );
        let explore = FIXTURES
            .iter()
            .filter(|ticket| ticket.phase == Phase::Explore);
        for ticket in explore {
            assert_eq!(ticket.destinations, super::EXPLORE_DESTINATIONS);
            assert_eq!(ticket.documents.requirements, DocumentState::Draft);
            assert_eq!(ticket.documents.plan, DocumentState::NotCreated);
            assert_eq!(ticket.documents.context, DocumentState::Draft);
        }
        assert_eq!(
            super::EXPLORE_DESTINATIONS
                .iter()
                .map(|destination| destination.kind)
                .eq([
                    DestinationKind::Requirements,
                    DestinationKind::Context,
                    DestinationKind::TaskDag,
                    DestinationKind::CodeReview,
                ]),
            true,
        );
        assert_ne!(DestinationKind::CodeReview, DestinationKind::Review);
    }

    #[test]
    fn activity_tones_keep_human_waits_distinct_from_informational_waits() {
        assert_eq!(SessionActivity::Working.tone(), ActivityTone::Working);
        assert_eq!(SessionActivity::Idle.tone(), ActivityTone::Idle);
        for ticket in FIXTURES {
            match ticket.activity {
                SessionActivity::Waiting {
                    kind: WaitKind::HumanDecision,
                    ..
                } => assert_eq!(ticket.activity.tone(), ActivityTone::HumanDecision),
                SessionActivity::Waiting { .. } => assert_eq!(ticket.activity.tone(), ActivityTone::QuietWait),
                SessionActivity::Working | SessionActivity::Idle => {}
            }
        }
        assert_eq!(Phase::Explore.human_action(), Some(super::labels::HUMAN_ACTION_EXPLORE));
        assert_eq!(Phase::Plan.human_action(), Some(super::labels::HUMAN_ACTION_PLAN));
        assert_eq!(Phase::Verify.human_action(), Some(super::labels::HUMAN_ACTION_VERIFY));
        assert_eq!(Phase::Engineer.human_action(), None);
        assert_eq!(Phase::Architect.human_action(), None);
        assert_eq!(Phase::Document.human_action(), None);
    }
}
