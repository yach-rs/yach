---
title: 1027 Ticket Landing and Fan-in
description: Bring a ticket's work back to the user's intended line of work without leaving branch management and commit messages as manual chores.
updated: 2026-11-28
---

## Status

In discussion; not yet designed. Decisions below are settled so far; the remaining experience and details are open.

## Problem

Yach fans work out to ticket execution workspaces, but landing leaves the user with branches to reconcile and manage. A pleasant fan-in should make bringing work back easy without hiding conflicts or leaving unnecessary branches behind.

## What we know

- Land one ticket at a time, never a group of tickets as one landing. A ticket can isolate work across phases, and fan-in can happen at the end of one or more phases—not necessarily only at the end of the ticket.
- Starting point and landing destination are independent. Examples include taking off from `main` and landing on a feature branch, or taking off from a feature branch. Do not assume either is the currently checked-out branch.
- Account for several patterns: returning to the user's directory on a temporary branch to consolidate for a next phase; returning because the work is done; and returning while handling a messy rebase. These are examples to design for, not prescribed separate modes.
- Phase branches currently accumulate. Their existing naming and presentation are fine; remove the flow's branches after successful merge back.
- Landing should figure out meaningful commit messages that follow the user's commit requirements. Today the ticket phase message is mechanically formed from the ticket title and phase name; it is not tailored to those requirements. How requirements are supplied and messages prepared or reviewed remains open.

## Landing and merge back

**Phase landing** preserves the approved phase result and makes it available to subsequent work. **Merge back** brings that result into a chosen branch; not every phase landing includes it.

The phase set determines what approval initiates: land only, as today, or land and merge back. For merge back, the user chooses the destination at the time: the takeoff branch or another branch they specify.

Merge back lands the phase into its UUID branch, rebases that work onto the selected destination, then merges it into that branch. If the rebase conflicts, stop and hand the existing Git state to the configured custom agent and prompt; Git carries the conflict state. Once merge back succeeds, clean up all branches created by the flow. Keep them until then.

## Current context

For an isolated first phase, takeoff uses the project checkout's committed HEAD. A subsequent isolated phase normally starts from the previous phase's recorded landing; a user-folder phase and certain unlanded predecessors follow different paths. Accepted local ticket phases create `yach/<ticket>/<stage>` refs without updating the project checkout or its branch. An optional publication can push configured refs; it is separate from local landing. See [Workspace lifecycle](../../../../engineering/architecture/workspace-lifecycle.md), [Landing ceremony](../../../../engineering/architecture/landing-ceremony.md), and [Workspace commit-back](../../../../engineering/architecture/workspace-commit-back.md).

## Non-goal

Protecting or managing the user's existing work in their directory is outside this work. Users can manage their work with Git as they choose.

## Open questions for planning and design

- How is the starting point chosen and made clear, including when it changes?
- How does one landing experience accommodate continuation, completion, and conflicts?
- How is the custom agent and prompt configured, and how is its work presented when it resolves a conflict?
- How does landing learn and satisfy the user's commit-message requirements?
