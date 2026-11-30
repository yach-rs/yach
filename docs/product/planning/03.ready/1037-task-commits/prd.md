---
title: 1037 Task commits
description: Keep focused jj task commits inside Yach, land one clean Git commit per phase, and explain who last changed a line and why.
depends_on: []
type: guide
updated: 2026-11-30
references:
  - pkg/hades/src/project/workspace/jj.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/hades/src/project/workspace/commit_back.rs
  - pkg/hades/src/tasks/types.rs
---

## Purpose

Keep Git history concise without losing the history of how a phase was built. Today a jj checkpoint captures the whole workspace, and landing can take another whole-workspace snapshot. Neither operation says which edits belong to a task or who made them.

## Requirements

1. **Do a task, commit its changes with jj, then take the next ready task.** In an agent-workspace phase, the agent explicitly creates a jj task commit from selected changes. Use the task's affected-files list as a starting point, not proof of ownership. Show the selected diff; leave other edits in the workspace. Create the jj task commit before starting another task that touches the same files. Tasks that produce no code need no jj task commit.
2. **Use today's landing flow.** The only change is what goes into it: use the tree from the last jj task commit instead of taking a final whole-workspace snapshot. Show edits left outside the jj task commits, but don't land them or delete them to prepare for landing. Whole-workspace jj recovery checkpoints stay separate. The existing flow still produces one ordinary Git commit for the phase. Existing gate decisions still control landing; task state does not.
3. **Put provenance in each jj task commit.** Retain the jj task commits after workspace cleanup. Each has a subject that explains why the change was made and consistent `Agent`, `Ticket` and `Task` trailers populated from verified attribution and recorded IDs.
4. **Explain lines in Yach's file browser.** Add a **Blame** toggle at the top of the file browser, alongside the **Line numbers** toggle. When Blame is on, Yach follows the pointer from the landed Git commit to the retained jj task history and uses embedded jj to identify which jj task commit last changed a line. Show the commit's explanation and links to the task and ticket. Leave lines unattributed when they can't be matched reliably.

## Decided at implementation

How to retain jj task commits after landing and resolve a line from the landed Git commit against the retained jj revision. Prove the path first with sequential tasks in one agent workspace, including two tasks editing the same file and an unwanted file left out of the jj task commits. Verify that Yach can explain the line from the landed Git commit using embedded jj.

**Out of scope:** User-workspace phases, automatically creating jj commits on task completion, changing gate rules, publishing jj task history, editor integrations, and putting individual jj task commits on the normal Git branch.
