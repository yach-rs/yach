---
title: Review Decisions and Results
type: concept
updated: 2026-11-26
references:
  - pkg/hades/src/reviews/state.rs
  - pkg/hades/src/reviews/decide.rs
  - pkg/hades/src/reviews/revise.rs
  - pkg/hades/src/reviews/finalize.rs
  - pkg/hades/src/reviews/messages.rs
  - pkg/hades/src/reviews/actor/tests.rs
---

# Review Decisions and Results

A finding's state comes from its latest decision. A review's result comes from its findings at finalization. Rules are implemented in `pkg/hades/src/reviews/state.rs`.

## Decision kinds

| Kind | Meaning | Reason |
|---|---|---|
| `Fix` | Act on the defect | Stored if given |
| `NoFix` | Acknowledge without fixing | Stored if given |
| `Reject` | The claim is unsupported | Stored if given |
| `Modify` | Ask the reviewer to revise the finding or its task | **Required**, non-blank |

Reasons on non-`Modify` decisions are stored as given and returned in decision history. Nothing reads them to change state. Surfaces display them with the decision line.

Pseudocode of the decision inputs (not compiled):

```text
decideFinding { findingId, decision: "modify", reason: "Cover the empty-list case" }
decideFinding { findingId, decision: "fix" }        // reason optional
```

## Effective state

`effective_state` reads the decision with the highest sequence:

| Latest decision | Effective state |
|---|---|
| none | `Undecided` |
| `Fix` / `NoFix` / `Reject` | `Fix` / `NoFix` / `Reject` (terminal) |
| `Modify`, not yet answered | `Outstanding` |
| `Modify`, answered by a revision | `Undecided` |

A `Modify` is answered when the finding's revision marker equals that decision's sequence. An older `Modify` superseded by a later decision no longer counts.

## Revision

`reviseFinding` is author-only: the caller must match the finding's author by provider and agent name, on a verified session for the finding's ticket. Session ids are not compared. It requires:

- the finding is `Outstanding`;
- `responds_to` equals the latest decision's sequence, and that decision is `Modify`.

A stale `responds_to` fails with `DecisionStale`; an author mismatch with `NotAuthor`. Revision takes the fields to change. Omitted fields keep their current text. Each supplied field must be non-blank (`FindingFieldEmpty` otherwise). A successful revision stamps the finding's revision marker with `responds_to`. That makes the answered `Modify` `Undecided`, so the finding is no longer `Outstanding`. The decision history is not changed.

## Finalization

`finalizeReview` (agent or user) succeeds only when every finding is terminal (`Fix`, `NoFix` or `Reject`). Otherwise it fails with `ReviewNotFinalizable`.

Result derivation (`derive_result`):

- any `Fix` finding → `Fail`;
- otherwise → `Pass`, including a review with no findings.

Finalization writes `finalized_at` on the review and its findings. Afterwards decisions and revisions are refused (`ReviewNotPending`). A finished review does not force a remediation task, and completing a task does not verify a fix; verification happens in a new review.

## Progress

`progress` counts terminal findings out of all findings. Surfaces show this as "N of M decided".

## Examples

```text
Review result: Pass   — findings: NoFix, Reject            (no Fix → Pass)
Review result: Fail   — findings: NoFix, Fix               (any Fix → Fail)
Review result: Pass   — no findings                        (empty review, after finalize)
Not finalizable       — one finding Outstanding (Modify)
```

## Related

- [Reviews domain](../architecture/reviews-domain.md) — write paths and guards.
- [Review surfaces guide](../guides/review-surfaces.md) — where users decide.
