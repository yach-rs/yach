# Reviews — Ticket Review Domain

Owns reviews and findings on a ticket (PRD 1025): the `ticket_reviews` bus domain, its sequential actor, writes, decisions, revisions, finalization and reference resolution. Product rules: [PRD 1025](../../../../docs/product/planning/02.designed/1025-review-management/prd.md). Architecture: [reviews domain](../../../../docs/engineering/architecture/reviews-domain.md). Decision rules: [review decisions](../../../../docs/engineering/concepts/review-decisions.md).

## Rules

- **Local only.** `ticket_reviews` has no remote operations. Do not add review operations to the remote slice in `pkg/hades/src/app.rs`. Peer access is deferred.
- **No gate effect.** Nothing here may open, close, or read a gate or stage state. A review result never advances a stage.
- **Review trees.** An opted-in review can name one existing parent in its phase when created. Children can propose tasks but defer without adjudication or a verdict. Only the root adjudicates and gets a verdict. It can adopt a finding by reference and separately adopt a task proposal onto a root-authored or adopted finding. Only root-written and adopted proposals on Fix findings become phase tasks. Historical review references are not deferrals.
- **Attribution through the forwarder.** Agent writes are bound to a verified stage session by `forwarder.rs` and `utils/session_attribution.rs`. Do not accept caller-supplied actor names. User decisions and finalization use the user sudo service and record `ReviewActor::User`.
- **Writes go through the actor.** Each write runs in one transaction from `begin_write`, checks the binding, requires pending state where applicable, and calls `guard_ticket`. Archived or non-active tickets refuse writes. Reads are not guarded.
- **Validate references before the writer for tasks and workbooks; parent reviews inside it.** Keep this order when changing write paths.
- **Revisions answer only the latest Modify.** `revise.rs` is author-only (same provider and agent name) and writes the supplied text and the revision marker; state comes from `state.rs`. Keep the pure rules in `state.rs`, not in SQL or surfaces.
- **Reasons.** `Modify` requires a non-blank reason. Reasons on other kinds are stored as given and do not affect state.
- **Cross-domain reads only through `ReferenceLookup`.** Production uses the bus context; tests inject a fake. Do not call other domains' actors directly.
- **SQL** lives in `queries/*.sql`, bound with `include_str!`.
- **Tests** for the actor live in `actor/tests.rs`.
- **Labels.** Backend text uses `pkg/hades/src/labels/reviews.rs`.

## Verification

Run the gate through the Makefile: `direnv exec . make zedy`. Do not run bare `cargo` commands.
