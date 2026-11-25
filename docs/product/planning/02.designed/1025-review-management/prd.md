---
title: 1025 Review Management
description: Ticket review requests, findings and decisions, with a review surface on the ticket and a decision sidebar in Chat.
roadmap_row: oh-yeah
depends_on: []
type: guide
updated: 2026-11-25
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/overview/03.stories/0000-onboarding/oh-yeah.md
---

## Purpose

A review asks someone to examine work on a ticket. It may reference tasks, workbooks and other reviews. Each review owns its own findings; a parent’s findings are its synthesis, never an automatic roll-up. Users and agents can contribute without creating a special session or flow. Peers on shared tickets have read-only access to reviews in this release. Ordinary agent CRUD operations suffice. Git diff screens, repository reads for canvases and CI evidence reuse are not part of this PRD.

## Review records

| Record | Fields |
|---|---|
| Review | `ticket`, `request`, required `result` (`Pending`, `Pass`, `Fail`), optional lists `tasks`, `workbook`, `findings`, and `parent_of`, `requested_at`, optional `finalized_at`. The request identifies the review in both interfaces. Review has no requester or reviewer field. |
| Finding | `actor`, `title`, `expected`, `actual`, `impact`, `risk`, `evidence`, `decisions`, optional `remediation_task`, `requested_at`, optional `finalized_at`. Impact is the consequence when the defect occurs; risk is the exposure if it stays unfixed. |
| Decision | `actor`, `decision` (`Fix`, `NoFix`, `Reject`, `Modify`), optional `reason`, `decided_at`. Only `Modify` requires and uses the reason. |

Findings carry their own attribution and decision history. There is no submission, assignment, round, suggested correction, related-finding or verification record. A finding links at most one remediation task; the task carries the fix instructions.

## Agent workflow

Lexo is a worked example, not a required workflow. An ordinary session can request independent reviews of the same or different tasks with relevant workbooks. Reviewers add attributed findings, and a reviewer who finds nothing does not invent a finding. When a reviewer reports completion, the supervising agent can finalize the review. An empty review stays Pending until finalized, then becomes Pass. No separate verdict or user approval is required.

A supervisor may create a review that references other reviews through `parent_of`. It challenges their evidence and writes only its own findings; child findings and results stay inspectable and do not roll up. The supervisor can adjudicate; the user may take a final pass. `Modify` asks for a revision to the same finding or its remediation instructions. `Reject` dismisses the claim; `NoFix` acknowledges the defect without commissioning work.

Remediation follows the finding actually decided as `Fix`, not every child claim. A new review can examine that remediation task without reopening the original review. That connection is through the task, not `parent_of`. A whole-delivery review can reference the original requirements workbook. Neither review activity nor its result controls a gate.

## Chat Reviews sidebar — approved design

Reviews opens in Chat’s supplemental rail beside Tasks and Workbooks, not in the transcript. It covers the ticket, not just the current session. The selector identifies each review by its request. Once selected, the upper list pairs every finding title with its reviewer and direct **Fix · No fix · Reject · Modify** buttons. Users need not open evidence before deciding. The pinned lower inspector switches between finding evidence and the full review context: request, tasks, workbooks and child reviews. Selecting a finding is not a decision.

| Approved comp | Behavior |
|---|---|
| [1 · No review selected](designs/chat-reviews-1-overview.png) | Choose a request; never mix findings across reviews. With no reviews on the ticket, show an empty state and no decision controls. |
| [2 · Selected, none decided](designs/chat-reviews-2-selected.png) | Keep the request visible, show the undecided findings, and show review context before a finding is selected. |
| [3 · Mid-sweep](designs/chat-reviews-3-sweep.png) | Keep earlier decisions visible while inspecting another claim’s expected and actual behavior, risk, impact and evidence. |
| [4 · Modify](designs/chat-reviews-4-modify.png) | Keep the finding and evidence visible. Require a reason; Send records Modify. Cancel leaves the decision and count unchanged. Only Modify asks for text. |
| [5 · Finalized](designs/chat-reviews-5-final.png) | Show the result separately from progress. Inspect each recorded decision, its actor and the finding’s single optional remediation task. A finalized review with no findings reads **Finalized · Pass — No findings**, distinct from a pending review with no findings yet. |

Counts and names are illustrative. A review starts Pending. An undecided finding or an outstanding Modify keeps it Pending. At finalization, ignore rejected findings: any Fix yields Fail; otherwise the result is Pass, including when there are no findings. Finalization freezes the verdict, findings and decisions; a linked remediation task continues independently. A review result is not a ticket gate decision.

## Ticket Reviews — approved design

[Approved ticket comp: request list and detail](designs/ticket-reviews-list-detail.png)

Keep the ticket’s review requests visible on the left, identified by request text. Selecting one updates the detail on the right: request and result, reviewed tasks and workbooks, then the review’s own findings, decisions and linked remediation. Source reviews appear separately; their findings are not appended to the selected review.

The ticket surface is for reading what was requested, examined, found and decided, with limited in-place adjudication. It is not a request wizard. Keep a review’s own findings distinct from the child reviews it references. Follow remediation through its task into any subsequent review of that task.
