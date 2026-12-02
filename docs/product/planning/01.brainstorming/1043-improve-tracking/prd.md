---
title: 1043 Improve Tracking
description: Track agent phases from takeoff through landing.
roadmap_row: aha
depends_on: []
updated: 2026-12-03
references: []
---

## Takeoff

- Record the source branch and exact commit.
- Create and check out `yach/<ticket-uuid>/<phase-number>` at that commit in the agent worktree. Leave the user's checkout and source branch untouched.

## In flight

**Without task capture:** Keep today's jj workspace checkpoints. Task completion creates no commit.

```mermaid
flowchart LR
    A[Takeoff commit] --> B[jj workspace checkpoint]
    B --> C[jj workspace checkpoint]
    C --> D["@ — current edits"]
```

**With task capture:** On completion, make a jj commit directly under `@`, visible in `jj log`. No separate task chain.

- Commit changes only to the exact file paths in the task's capture field, including additions and deletions. No globs, directory expansion, or hunk selection.
- Leave all other edits in `@` (the working copy). If no listed files changed, skip the commit.

```mermaid
flowchart LR
    A[Takeoff commit] --> B[jj commit — Task A files only]
    B --> C[jj commit — Task B files only]
    C --> D["@ — remaining edits"]
```

## Landing

- Make the final Git commit in the agent worktree. Preserve intermediate Git commits and any rebase already done there; don't squash or reconstruct the branch from jj. With task capture enabled, don't sweep uncaptured edits into the final commit.
- Keep the jj task commits themselves in the execution branch's Git history, not just their file changes. Blame follows that history directly.
- Make the execution branch available in the user's repository without checking it out there. A local linked worktree already shares the branch.
- If merge-back is enabled, try merging the execution branch into the destination. If it succeeds, finish. If it fails, preserve the execution branch and use today's merge-back recovery. With merge-back off, leave the execution branch available without merging it.

## Changes

### Takeoff

- Reuse the existing takeoff record for every agent-workspace phase. Today it records the source only for an explicit override, merge-back, or a return from the preceding phase. Record the branch and the commit actually used for takeoff.
- Replace detached Git worktree registration with checkout of the Yach phase branch at that commit. Keep jj workspace setup and the user's checkout unchanged.

### In flight

- Keep the existing task-completion trigger and pinned capture field. Replace the separate capture chain with a jj commit directly under `@`, using the listed paths only and keeping the remaining edits in `@`.
- Leave the checkpoint path unchanged for phases without task capture.

### Landing

- Replace snapshot-based branch reconstruction with a final Git commit in the agent worktree and hand off the execution branch tip, preserving its history.
- For merge-back, try the direct Git merge first. Keep the existing recovery sequence as a fallback only when that merge fails.
- Stop writing Yach's `refs/heads/yach/task-history/*` refs for new landings; the branch history already reaches the task commits. Keep existing refs and their Blame lookup for older landings. Leave jj's own `refs/jj/keep/*` housekeeping unchanged.
