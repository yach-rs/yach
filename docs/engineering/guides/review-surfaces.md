---
title: Using Reviews in Chat and on the Ticket
type: guide
updated: 2026-11-26
references:
  - pkg/zeus/src/chat/reviews_rail.rs
  - pkg/zeus/src/chat/page.rs
  - pkg/zeus/src/ticket/reviews.rs
  - pkg/zeus/src/ticket/page.rs
  - pkg/zeus/src/utils/reviews.rs
  - pkg/zeus/src/components/reviews.rs
  - pkg/hades/src/reviews/messages.rs
---

# Using Reviews in Chat and on the Ticket

Reviews have two UI surfaces and one agent path. There is no native creation form: an agent creates a review, usually when the user asks for one in Chat.

## Chat rail

The stage overview in Chat has a reviews button (`chat-reviews-rail`). It toggles `ReviewsRail` for the session. Opening one rail replaces the other sidebar panel. The rail is ticket-wide, not filtered to the session.

Per review, the rail shows the request as the heading, findings with their evidence, and the actions **Fix · No fix · Reject · Modify**. Only **Modify** asks for text. Findings already decided show their decision line.

```text
[Reviews]  Review: "Check the migration against the archive guard"  — 2 of 3 decided
  F1  Missing ticket-state check        [Fix] [No fix] [Reject] [Modify]
  F2  Unclear empty-list behaviour      decided: Modify — "State the empty case"
```

Reads and writes go through `pkg/zeus/src/utils/reviews.rs`. Components in `components/reviews.rs` render only.

## Ticket Reviews tab

The ticket page has three tabs: **Flows · Context · Reviews**. The Reviews tab (`TicketReviews`) lists the ticket's reviews and opens one to show its request, included tasks and workbooks, result, findings, decisions and linked remediation. It is view-first: the user can make limited in-place changes, but it is not a request form. The Reviews tab is not part of the ticket flyover.

> **Design note.** [DESIGN.md](../../../DESIGN.md) describes the ticket full page as **Work · Context**. The implemented tabs are **Flows · Context · Reviews**. That design text predates this implementation; this guide follows the code. DESIGN.md is not changed here.

## Agent path

Agents use the `yach reviews` server through the normal bus tools. Typical sequence:

```text
createReview   { ticketId, request, tasks?, workbooks?, parentOf? }
addFindings    { reviewId, findings: [{ title, expected, actual, impact, risk, evidence }] }
decideFinding  { findingId, decision: "fix" | "noFix" | "reject" | "modify", reason? }
finalizeReview { reviewId }
```

The supervising agent may decide and finalize. The user can decide the same findings from the rail. Agent writes are attributed to the calling session; they fail if the session does not map to a ticket stage.

## Limits

- Peers on a shared ticket cannot read or write reviews.
- Reviews never open a gate.
- Native UI for reviews has not been exercised in a running app.

See [review decisions](../concepts/review-decisions.md) for result rules and [reviews domain](../architecture/reviews-domain.md) for the backend.
