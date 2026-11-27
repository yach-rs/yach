---
title: 1027 Ticket Landing and Fan-in
description: Bring a ticket's work back to the user's intended line of work without leaving branch management and commit messages as manual chores.
updated: 2026-11-27
---

## Status

In discussion; not yet designed. This captures concerns and examples, not an approved solution.

## Problem

Yach fans work out to ticket execution workspaces, but landing leaves the user with branches to reconcile and manage. Rebasing within an execution directory and then again after landing has been observed; why the first rebase did not have the expected effect remains unverified. A pleasant fan-in should make bringing work back easy without hiding conflicts or leaving a trail of opaque branches.

## What we know

- Land one ticket at a time, never a group of tickets as one landing. A ticket can isolate work across phases, and fan-in can happen at the end of one or more phases—not necessarily only at the end of the ticket.
- Starting point and landing destination are independent. Examples include taking off from `main` and landing on a feature branch, or taking off from a feature branch. Do not assume either is the currently checked-out branch.
- Account for several patterns: returning to the user's directory on a temporary branch to consolidate for a next phase; returning because the work is done; and returning while handling a messy rebase. These are examples to design for, not prescribed separate modes.
- Consider rebasing and conflict resolution in the gate and landing ceremony, including what happens when the result changes. The details of review, approval and conflict handling remain open.
- Phase branches currently accumulate with UUIDs and phase identifiers that do not readily tell the user what the work is for. Make the lifecycle understandable and address unnecessary branches without losing work or disrupting branches still in use. Exact naming, retention and cleanup are open.
- Landing should figure out meaningful commit messages that follow the user's commit requirements. Today the ticket phase message is mechanically formed from the ticket title and phase name; it is not tailored to those requirements. How requirements are supplied and messages prepared or reviewed remains open.

## Current context

For an isolated first phase, takeoff uses the project checkout's committed HEAD. A subsequent isolated phase normally starts from the previous phase's recorded landing; a user-folder phase and certain unlanded predecessors follow different paths. Accepted local ticket phases create `yach/<ticket>/<stage>` refs without updating the project checkout or its branch. An optional publication can push configured refs; it is separate from local landing. See [Workspace lifecycle](../../../../engineering/architecture/workspace-lifecycle.md), [Landing ceremony](../../../../engineering/architecture/landing-ceremony.md), and [Workspace commit-back](../../../../engineering/architecture/workspace-commit-back.md).

The execution directory has a linked Git worktree with detached HEAD at takeoff; jj owns the execution work, and Git HEAD and index are not synchronized with later jj checkpoints. This is relevant to the observed rebase issue, but does not establish its cause. See [Takeoff and landing across jj, Git and the linked worktree](../../../../engineering/concepts/takeoff-landing-jj-git-worktrees.md).

## Open design questions

- How are the starting point and destination chosen and made clear, including when either changes?
- How does one landing experience accommodate continuation, completion, and conflicts while protecting the user's existing work?
- What is presented at a gate when integration or conflict resolution changes the result?
- How are intermediate branches named, surfaced, retained and safely cleaned up?
- How does landing learn and satisfy the user's commit-message requirements?
- What caused the observed need for a second rebase? Investigate separately; no cause has been established.
