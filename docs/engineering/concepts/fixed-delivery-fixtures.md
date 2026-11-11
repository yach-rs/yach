---
title: Fixed Delivery Fixtures
description: Nine code-defined example tickets across six Lexomis phases, shared by the dashboard, navigator, and flyover without live orchestration.
type: concept
updated: 2026-11-03
references:
  - pkg/src/delivery_ui/fixtures.rs
  - pkg/src/application_ui/labels/dashboard.rs
  - pkg/src/application_ui/labels/flyover.rs
---

Code-defined inventory of nine illustrative deliveries across six Lexomis phases, presented by the delivery dashboard and its flyover. No live provider, chat session, or scheduling backs these tickets; they exist to demonstrate the approved composition.

## Key points

- Nine tickets, six phases (Explore×2, Plan×1, Architect×1, Engineer×2, Verify×2, Document×1), three projects (Product, Platform, Delivery).
- All tickets share one `FIXTURES` array; the dashboard reorders `TicketId` references, the flyover resolves identity by lookup, and the navigator groups them by `project_id` without duplication.
- Activity is a three-part model: supervisor agent, subagents slice, and session activity. `displayed_activity()` promotes to `Working` when any agent is working, regardless of supervisor state.
- `WaitKind::{HumanDecision, Dependency, Informational}` separates waits that need human action from legitimate dependency or informational holds.
- `chat_session_id` is always `None`; Open Chat and Quick steer Send are visibly disabled with explicit unavailability labels.
- Progress composition is phase-specific: `SmoothSummary` (Explore), `None` (Plan/Document), `DestinationRow` (Architect), `EngineerSegments` (Engineer), `EffectiveReview` (Verify).
- Review counts sum correctly: `raw=20, approved=8, declined=11, refused=1, approved_fixes_implemented=0`.

## How it works

```rust
pub(super) const FIXTURES: [Ticket; 9] = [
    Ticket {
        id: TicketId("delivery-tool-scope"),
        project_id: ProjectId("project-product"),
        phase: Phase::Explore,
        supervisor: AgentDescriptor { activity: AgentActivity::Waiting, .. },
        activity: SessionActivity::Waiting {
            kind: WaitKind::HumanDecision,
            reason: labels::ATTENTION_DIRECTION,
        },
        chat_session_id: None,
        ..
    },
    // eight more tickets across the remaining phases
];
```

Each ticket carries a `DocumentStates` struct with typed `DocumentState::{Draft, Approved, NotCreated}` for `requirements`, `plan`, and `context`, a `StageSummary` with optional `task_counts`/`review_counts`/`progress`/`evidence_limits`, a `&[Destination]` slice, and `deep_destinations_navigable: bool` (always `false` in this increment).

## Typed document states

- `DocumentState::Draft` and `DocumentState::Approved` render as enabled document buttons; clicking either one sets the flyover's `reader_unavailable = true` and reveals the "reader unavailable" notice.
- `DocumentState::NotCreated` renders the button as disabled with muted text; clicking it does not activate feedback. Explore tickets use `NotCreated` for `plan`; every other ticket has all three states set to `Approved` or `Draft`.

## Destinations and navigation

- Each `Destination` declares `available: bool`, a `state: &'static str` (for example `"Draft"`, `"Ready"`, `"In progress"`), and an optional `summary: Option<&'static str>`. The `available` flag marks fixture existence for this phase, not actual deep-page navigation capability.
- `deep_destinations_navigable` is `false` for every fixture. When a destination is `available == true` but the flyover cannot navigate, the row shows the primary color and an arrow but attaches a `DEEP_VIEW_UNAVAILABLE` tooltip on hover — the honest "no deep page exists" state, not a fake page.
- When `destination.state` equals `destination.summary`, `destination_display_state` hides the exact duplicate to avoid redundant display; distinct values are preserved.
- Twelve `DestinationKind` variants span all phases: `Requirements`, `Context`, `CodeReview`, `PlanReview`, `TaskDag`, `CurrentCode`, `ExecutionNotes`, `Review`, `Findings`, `Lessons`, `DocumentReview`, `Summary`. Explore fixtures always share one `EXPLORE_DESTINATIONS` slice with `Requirements` + `Context` available (Draft), `TaskDag` unavailable ("After planning"), and `CodeReview` unavailable ("After engineering").

## Activity tone classification

- `ActivityTone::{Working, Idle, QuietWait, HumanDecision}` drives color. `Working` uses `primary`, `Idle` and `QuietWait` use `muted_foreground`, `HumanDecision` uses the warning color.
- `SessionActivity::Waiting { kind: WaitKind::HumanDecision, .. }` maps to `HumanDecision` and triggers the phase-named human-action button on the row. `WaitKind::Dependency` and `WaitKind::Informational` map to `QuietWait`; they display as waiting but do not request human intervention.

## Known pitfalls

- **Activity promotion**: a supervisor marked `Idle` with a working subagent still displays as `Working` at the session level. The dashboard row shows "Supervisor idle; subagent working" in this case.
- **Human action is not completion**: `needs_human_action()` returns true only for `WaitKind::HumanDecision`. Dependency and informational waits display as waiting but do not request intervention.
- **Idle does not mean complete**: tickets marked `SessionActivity::Idle` carry an explicit label: "Idle does not mean complete or accepted."
- **Evidence limits are declarative**: `EvidenceLimit` variants (`FixedIllustrativeValues`, `NoLiveSessionAssociation`, `PriorBuildDoesNotVerifyFixes`, `NoEngineeringBuild`) flag what the scene does not prove; they are not runtime checks.
- **No live session association**: all tickets have `chat_session_id: None`; Open Chat remains disabled regardless of phase.
- **Available does not mean navigable**: a destination with `available: true` exists for this phase, but with `deep_destinations_navigable: false` the flyover shows it with a tooltip rather than faking navigation.

## Related

- [Delivery dashboard architecture](../architecture/delivery-dashboard.md) — how the dashboard, navigator, and flyover present this inventory.
- [Delivery UI local rules](../../../pkg/src/delivery_ui/AGENTS.md) — module ownership and extension points.
