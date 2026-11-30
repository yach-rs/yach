---
title: 1037 Task commits
description: Keep focused jj task commits inside Yach, land one clean Git commit per phase, and explain who last changed a line and why.
depends_on: [1019]
type: guide
updated: 2026-11-30
references:
  - pkg/hades/src/project/workspace/jj.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/hades/src/project/workspace/commit_back.rs
  - pkg/hades/src/tasks/types.rs
---

**Status:** In discussion. Product direction agreed; no UI design or implementation yet.

**Owner:** Yach Project owns jj workspace operations and landing. Tasks retain the links from work to its commits; the file viewer presents provenance.

## Purpose

Keep Git history concise without losing the history of how a phase was built. Today a jj checkpoint captures the whole workspace, and landing can take another whole-workspace snapshot. Neither operation says which edits belong to a task or who made them.

## Requirements

1. **Do a task, commit its changes, then take the next ready task.** In an agent-workspace phase, the agent explicitly commits selected changes for a task. Use its affected-files list as a starting point, not proof of ownership. Show the selected diff; leave other edits in the workspace. Finish and commit one task before starting another that touches the same files. Tasks that produce no code need no commit.
2. **Land only the task commits.** Keep whole-workspace recovery checkpoints separate. Show changes that haven't been included in a task commit; exclude them from the landed result, including unwanted new files. No destructive clean is needed before landing. Squash the selected task stack into one ordinary Git commit for the phase. Existing gate decisions still control landing; task state does not.
3. **Put provenance in the jj commit itself.** Retain the jj task changes after workspace cleanup. Each task commit has a subject that explains why the change was made and consistent `Agent`, `Ticket` and `Task` trailers populated from verified attribution and recorded IDs. `jj file annotate` identifies the last change to a line; any jj client with access to that revision can read the commit message without Yach.
4. **Start from the file the user is reading.** Record the link from the squashed Git commit to the retained jj task tip. From a line in a landed file, Yach resolves the corresponding revision and uses embedded jj to annotate it. Yach then turns the commit's metadata into clickable agent, ticket, task and focused-diff details. No separate checkout, manual history browsing or jj installation is required. If another task changed the line later, name that task. If merge-back or a later edit changed the line and its origin can't be established, leave it unattributed rather than guessing.
5. **Make task history available without Yach when explicitly shared.** The normal Git branch still contains one squashed commit per phase; Git-only users and GitHub see the same branch history, diffs and blame as today. Publish the retained task tip on a separate ref keyed by the squashed commit ID, so the link travels with the repository. A user with jj can fetch that ref and read the original task commits and their messages without Yach. An editor integration must follow the ref convention to annotate the task revision starting from a line in the squashed checkout; jj does the annotation without switching the checkout. Sharing the ref is explicit because it exposes intermediate diffs as well as commit messages.

The embedded jj backend already writes task-workspace commits as ordinary Git objects into the project's `.git` object store. Its internal `refs/jj/keep/*` refs keep local objects from being collected; they are not the sharing interface. The proposed sharing ref is a separate named pointer: its name identifies the squashed commit, while its target is the last task commit. Ordinary Git push and fetch of that ref carry the task tip and its reachable history; the remote needs neither jj nor Yach. Pushing or pulling only the squashed branch does not carry that history.

## Decided at implementation

How to retain task changes after landing, name and publish the separate ref, and resolve a landed file and line against the retained revision. A dedicated branch is the most interoperable ref; a custom namespace keeps it out of branch lists but depends on remote support. Prove the path first with sequential tasks in one agent workspace, including two tasks editing the same file and an unwanted uncommitted file. Verify that native jj annotation identifies the task commit with readable provenance, that Yach resolves it from the landed Git revision, and that a fresh jj checkout can fetch the explicitly shared history without changing the normal Git branch.

**Out of scope:** User-workspace phases, automatic commits on task completion, changing gate rules, and putting individual task commits on the normal Git branch.
