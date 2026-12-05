---
title: 1042 Improve Tickets
description: The current tickes domain is a good start but needs work before it shines.
roadmap_row: aha
depends_on: []
updated: 2026-11-30
references: []
---

## To be done

* let the planning set the commit message if performed in agent workspace (use ticket workbooks and mark one entry as the template for the merge commit)
* revisit the new ticket modal. currently it doesn't create on enter (or on tabbing to create and hitting enter .... only mousedown on create button works); there's no "work to do" that we would combine with a default command from the phase set; and we have unnecessary git warnings about uncommitted changes that are unhelpful. 
* manage tags in desktop ui
* show tags in desktop and mobile ui's

## North star of agent workspaces

**Git decides what lands. jj helps explain why a line changed.** A phase works on a normal Git branch and lands that branch's history. jj captures task changes for optional Blame; missing attribution never changes what lands or blocks it.

## Takeoff

- Record the source branch and exact commit.
- Create and check out `yach/<ticket-uuid>/<phase-number>` at that commit in the agent worktree. Leave the user's checkout and source branch untouched.

## In flight

**Without task capture:** Work on the Git execution branch. Task completion creates no commit.

```mermaid
flowchart LR
    A[Takeoff commit] --> B[Git execution branch]
    B --> C[Git commits and working edits]
```

**With task capture:** Same Git workflow. On completion, jj records a task capture for Blame without advancing the Git branch or changing the files on disk.

- Commit changes only to the exact file paths in the task's capture field, including additions and deletions. No globs, directory expansion, or hunk selection.
- If no listed files changed, skip the capture.

```mermaid
flowchart LR
    A[Takeoff commit] --> B[Git execution branch]
    B --> C[Git commits and working edits]
    A --> D[jj capture — Task A files only]
    D --> E[jj capture — Task B files only]
```

## Landing

- Make the final Git commit in the agent worktree. Preserve intermediate Git commits and any rebase already done there; don't squash or reconstruct the branch from jj.
- Once the branch is safely available in the user's repository, remove the agent worktree without checking out the execution branch in the user's workspace. A local linked worktree already shares the branch.
- If merge-back is enabled, try merging the execution branch into the destination. If it succeeds, finish. If it fails, preserve the execution branch and use today's merge-back recovery. With merge-back off, leave the execution branch available without merging it.
- Keep jj captures reachable after worktree removal. When Blame can match a Git line to a capture, link to the task so the user can see why it changed. Otherwise show ordinary Git blame without guessing.

## Changes

### Takeoff

- Reuse the existing takeoff record for every agent-workspace phase. Today it records the source only for an explicit override, merge-back, or a return from the preceding phase. Record the branch and the commit actually used for takeoff.
- Replace detached Git worktree registration with checkout of the Yach phase branch at that commit. Leave the user's checkout unchanged.

### In flight

- Keep the existing task-completion trigger and pinned exact-file capture field. Use jj only for task attribution, not for tracking the overall phase or advancing the execution branch.

### Landing

- Replace snapshot-based branch reconstruction with a final Git commit in the agent worktree and hand off the execution branch tip, preserving its history.
- For merge-back, try the direct Git merge first. Keep the existing recovery sequence as a fallback only when that merge fails.
- After a successful task capture, retain one task-history ref per execution in the user's Git repository, pointing to the last jj capture. It survives removal of the agent worktree and deletion of the execution branch. Yach reads it with embedded jj; the user's checkout needs no jj setup. If there are no successful captures or no reliable line match, show ordinary Git blame.
