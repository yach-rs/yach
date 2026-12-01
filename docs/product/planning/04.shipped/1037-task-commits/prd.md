---
title: 1037 Task commits
description: Capture each completed task's whole files as internal jj history, land one ordinary Git commit per phase, and link a landed line to the task that last changed it.
depends_on: []
type: guide
updated: 2026-12-01
references:
  - pkg/hades/src/tasks/runtime.rs
  - pkg/hades/src/tasks/capture_ingress.rs
  - pkg/hades/src/project/workspace/task_capture.rs
  - pkg/hades/src/project/workspace/task_attribution.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/hades/src/project/workspace/landing_worker.rs
  - pkg/hades/src/project/workspace/commit_back.rs
  - pkg/zeus/src/components/file_viewer.rs
  - pkg/migrations/0128_task_captures.sql
---

## Status

Shipped contract as read from source on 2026-12-01. This file was rewritten in Land. Explore settled the superseding contract: the original agent-driven commit flow, diff previews, excluded-edit display and per-line explanations are superseded and no longer exist.

Not verified in this pass: the full `make zedy` gate, native UI QA, and an end-to-end run of the two-task acceptance scenario. Source tests exist for capture, close and attribution helpers; they were not run here.

## Requirements (settled)

1. **Designate one field.** The user marks one FileList field of a task schema revision as the capture field through the user-only privileged operations. Designation is pinned to that exact revision. A later revision does not inherit it. No designation, or an empty list, means no capture.
2. **Capture is mechanical.** The existing transition to `Completed` triggers capture. Agents do their normal work and see no new action, confirmation, preview or capture state.
3. **Landing uses the capture tree.** With successful captures, the phase lands the last capture's cumulative tree as one ordinary Git commit with today's message. Edits outside it are not landed. With no captures, landing is today's behaviour.
4. **Blame is user-only.** The shared viewer's Blame toggle attributes lines of a Phase file. Clicking an attributed line’s gutter mark opens the existing task: on the full Ticket page it opens the stage's Flows task detail beneath the graph; in Chat it opens the task in the linked session's task rail, and only when the file's ticket is the session's linked ticket. There is no separate explanation panel.
5. **Capture never gates.** Task progress, capture success and capture failure do not decide or block landing.

## Usage example

Schema `build` has fields `files` (FileList) and `owner` (Agent). Before the stage is pinned, the user sets `files` as the capture field for the current revision.

- Task A, "Add parser", `files: ["src/parse.rs"]`. The agent sets it to `Completed`. Capture 1 holds `src/parse.rs` whole, on top of the takeoff base.
- Task B, "Fix parser", `files: ["src/parse.rs", "src/lib.rs"]`. Completed. Capture 2 holds both files whole, on top of capture 1.
- The agent also creates `notes.txt`, a new untracked file that no capture names.
- The phase lands one commit whose tree has `src/parse.rs` and `src/lib.rs`. `notes.txt` is absent from that tree because no capture named it, not because it was excluded.
- After normal cleanup, Blame on a landed line of `src/parse.rs` opens the task that last changed it, if the line is unchanged since landing.

## Sampling boundary

A capture reads each named file when the workspace worker processes it, in admission order. There is no wait for the worker, and no snapshot is taken at completion time. Even for sequential completions, an edit made after task A completed can appear in A's capture if the worker reads the file late. Captures are therefore precise only in the sense that each one records the named files whole, at its processing time.

## Blame rules

- The stage's current execution must match the association, and the landed commit must match the landing. Otherwise every line is unattributed.
- Both hosts supply attribution, but scoped. The Ticket page supplies it for Phase files. Chat supplies it only when the file's ticket is the linked ticket of the open session; other Chat files get no Blame.
- Only lines unchanged since landing are matched. Edited or inserted lines stay unattributed.
- Attribution reads the retained chain with jj annotate and resolves each origin's task id from its capture description.

## Known limitations

- **Dedupe across executions.** A task id is captured once for all time (`task_captures.task_id` is the primary key, with `ON CONFLICT DO NOTHING`). A task completed again after a stage reopen is not recaptured, and no error is shown.
- **Ignore patterns not applied.** The plan promised that paths excluded by `.yach-flow-ignore` would be skipped. `task_capture.rs` does not do that. It checks only the recorded scope and the `workflow` and `artifacts` prefixes. A named file inside scope is captured.
- **No fallback for zero-capture landings.** Association rows without a head disable released landed-file reads and blame for that stage.
- **Windows executable bit.** Capture records non-executable on non-Unix platforms.
- **Special files.** Captures read files serially on the landing worker. A special file in a named path can delay later landing work. Treat file-list values as untrusted input.
- **Delegated delivery.** A peer failure drops that capture silently; nothing retries it. Delivery is one in-flight request per execution. No integration test proves delegated admission end to end.
- **Ref-name coupling.** The retention ref name is written in `commit_back.rs` and read in `task_attribution.rs`. See [workspace commit-back](../../../../engineering/architecture/workspace-commit-back.md#task-history-retention).

## Decided during implementation

- Designation uses the Task domain's first `#[privileged]` operations, not Config. Config sections are published to agent MCP.
- The migration is 0128. The plan's 0127 was already taken.
- The controller resolves a stage's execution directly from `ticket_stages`.
- Attribution binds to the current execution and the landed commit before any line matching.

## Related

- [Task domain](../../../../engineering/architecture/tasks-domain.md#completion-capture-edge)
- [Landing ceremony](../../../../engineering/architecture/landing-ceremony.md#task-capture-landing)
