---
title: Reviews Domain
type: architecture
updated: 2026-11-26
references:
  - pkg/hades/src/reviews/mod.rs
  - pkg/hades/src/reviews/domain.rs
  - pkg/hades/src/reviews/actor.rs
  - pkg/hades/src/reviews/messages.rs
  - pkg/hades/src/reviews/forwarder.rs
  - pkg/hades/src/reviews/state.rs
  - pkg/hades/src/reviews/decide.rs
  - pkg/hades/src/reviews/revise.rs
  - pkg/hades/src/reviews/finalize.rs
  - pkg/hades/src/reviews/references.rs
  - pkg/hades/src/reviews/queries/ticket_guard.sql
  - pkg/hades/src/utils/session_attribution.rs
  - pkg/hades/src/documents/forwarder.rs
  - pkg/hades/src/app.rs
  - pkg/migrations/0107_reviews.sql
  - pkg/hermes/src/store/changes.rs
---

# Reviews Domain

The `ticket_reviews` bus domain (PRD 1025) stores reviews and their findings on a ticket. It is local-only, it has no gate effect, and it has no native creation form. Agents create and update records through the bus; the user acts through Chat's Reviews rail and the ticket's Reviews tab.

Product rules: [PRD 1025](../../product/planning/02.designed/1025-review-management/prd.md). Decision semantics: [review decisions](../concepts/review-decisions.md). Surfaces: [review surfaces guide](../guides/review-surfaces.md).

## Ownership

| Piece | Location |
|---|---|
| Domain marker, bus target `ticket_reviews` | `pkg/hades/src/reviews/domain.rs` |
| Sequential actor and handle | `pkg/hades/src/reviews/actor.rs`, `handle.rs` |
| Request payloads and operation names | `pkg/hades/src/reviews/messages.rs` |
| Pure state rules | `pkg/hades/src/reviews/state.rs` |
| Writes: create/update, findings, decide, revise, finalize | `write_review.rs`, `write_findings.rs`, `decide.rs`, `revise.rs`, `finalize.rs` |
| Reference validation and resolution | `pkg/hades/src/reviews/references.rs` |
| Agent attribution forwarder | `pkg/hades/src/reviews/forwarder.rs` |
| SQL | `pkg/hades/src/reviews/queries/*.sql` |
| Schema | `pkg/migrations/0107_reviews.sql` |

Shared session attribution lives in `pkg/hades/src/utils/session_attribution.rs`. The Documents forwarder uses the same helper, and so does Ticket's public `myWork` query (`pkg/hades/src/ticket/my_work.rs`), which tells a verified agent its project, ticket, phase, workspace and approved builds, or which kind of session it is when it has no phase.

## Request path

```
agent (bus RPC) ──► forwarder ──► ReviewsActor (sequential writes)
user (sudo service) ─────────────► ReviewsActor
```

- **Forwarder** (`forwarder.rs`) runs outside the actor. For agent writes (create, update, add findings, decide, revise, link remediation, finalize) it resolves the caller's verified session to a ticket and stage through `resolve_session_binding`, then sends an `AttributedWrite` carrying a `ReviewBinding` to the actor. Reads and user operations pass through unattributed.
- **Actor** (`actor.rs`) runs one write at a time. Each write opens a transaction, checks the binding, requires the review to be pending where relevant, and calls `guard_ticket`.
- **Ticket guard** (`queries/ticket_guard.sql`) refuses writes when the ticket is archived (`TicketArchived`) or its state is not `active` (`TicketNotActive`). Reads are not guarded.
- **Broadcast**: after each committed write the actor emits `ReviewBroadcast::ReviewsChanged { ticket_id }`. `pkg/hades/src/app.rs` publishes it through the shared `YachBroadcast::Reviews` channel.

Attribution is the verified session, not a caller-supplied name. Sessions that do not resolve to a stage are rejected with `SessionUnresolved(class)`. Documents uses the same resolution, so both domains classify sessions the same way.

## Local-only transport

`pkg/hades/src/app.rs` publishes `yach reviews` as an agent-facing server. `remote_operations()` returns an empty slice for `ticket_reviews`, so no peer receives review operations. `reviews_sudo_service()` exposes only `DecideFindingAsUser` and `FinalizeReviewAsUser` to user-only callers. The test `reviews_are_published_locally_but_not_remotely` in `app.rs` asserts the local-only publication.

Publication registration is unconditional. Session availability is a separate per-session flag, `application_mcp_enabled`. An explicit value overrides the default. When it is unset, Corv falls back to the agent spec's `application_mcp_enabled()` (Corv `discuss/session_launch.rs`, lines 283–285, in `../aves`). Flow agents pass `sluice_mcp_enabled` from their agent config (`pkg/hades/src/ticket/compose.rs`). Interactive sessions in `pkg/hades/src/ticket/interactive_node.rs` pass `None`, so they use the agent spec default.

## Reference resolution

Create and update validate the supplied tasks and workbooks before the writer opens. Remediation linking validates only its task, before the writer. Parent reviews are validated inside the writer transaction, so the same-ticket and cycle checks read the state they write over. Reads resolve references for display only.

- **Tasks**: each distinct task is loaded through `ReferenceLookup`. A missing task fails the write with `TaskUnavailable`; a task on another ticket fails with `TaskWrongTicket`. Reads show a missing task as `Unavailable` with its id.
- **Workbooks**: a link resolves when it is the ticket's own workbook (level `Ticket`), a global workbook, or a project workbook of the ticket's project. Other ids are `Unavailable`. A write containing an unavailable workbook fails with `WorkbookUnavailable`. Workbook order is preserved.
- **Parent reviews** (`parent_of`): must belong to the same ticket (`ParentInvalid` otherwise). Self-links and cycles are rejected inside the writer transaction; the ancestor walk is capped at 10,000 entries.

`ReferenceLookup` is the seam: `BusRpcContext` implements it in production, and tests inject their own implementation.

## Authorization

- Agent writes require a verified stage session (forwarder).
- User decisions and finalization use the sudo service. They record `ReviewActor::User`.
- Revision requires the same provider and agent name as the finding's author, on a verified session bound to the finding's ticket (`NotAuthor` otherwise). Session ids are not compared.
- Shared-ticket peers cannot read or write reviews in this release.

## No gate effect

`pkg/hades/src/reviews` contains no gate, stage-launch, or landing code. A review result or finding decision never opens a gate and never changes stage state. Gate behavior is owned by [gate domain](gate-domain.md) and [ticket domain](ticket-domain.md).

## Invalidation in Hermes

`pkg/hermes/src/store/changes.rs` maps `ReviewBroadcast::ReviewsChanged { ticket_id }` to the same ticket-scoped path used for tasks and documents. It marks the ticket's held queries stale and announces `StoreChange::Ticket { ticket_id, project_id }`. Surfaces subscribed to that ticket re-read; other tickets are untouched.

## Related

- [Documents domain](documents-domain.md) — the other user of shared session attribution.
- [Tasks domain](tasks-domain.md) — remediation tasks referenced by findings.
