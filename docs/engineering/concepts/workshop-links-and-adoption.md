---
title: Workshop Links and Adoption
description: How accepted Workshop revisions reach projects through linked or copied work, the pending and journal state machine, and the per-room appliers.
type: concept
updated: 2026-11-19
references:
  - pkg/hades/src/workshop/links.rs
  - pkg/hades/src/workshop/apply.rs
  - pkg/hades/src/workshop/apply_stages.rs
  - pkg/hades/src/workshop/apply_tasks.rs
  - pkg/hades/src/workshop/apply_publication.rs
  - pkg/hades/src/workshop/apply_context.rs
  - pkg/hades/src/workshop/apply_terrain.rs
  - pkg/hades/src/workshop/project_patch.rs
  - pkg/hades/src/workshop/queries/links_pending.sql
  - pkg/hades/src/workshop/queries/links_mark_pending.sql
  - pkg/hades/src/workshop/queries/links_success.sql
  - pkg/hades/src/project/routine_revision.rs
  - pkg/hades/src/ticket/compose.rs
---

# Workshop Links and Adoption

A **link** connects one Workshop work item to one project. A **copy** is a link whose revision is fixed. Only linked work follows new accepted revisions.

## Link modes

| Mode | Follows new revisions | Notes |
|---|---|---|
| `linked` | Yes, through pending propagation | At most one active linked or copied link per item and project |
| `copied` | No | Pinned to the revision it was applied at |

`detached` means the user removed the link. Detached links are excluded from every lookup. Copies are included in Stages, Terrain and Context lookups.

## Link row state

`workshop_links` carries: `last_applied_revision`, `pending_revision`, `pending_reason` (JSON with `code` and `text`), `journal_step`, `journal_json`, and `target_json` (the `AppliedTarget` the room installed).

- `link_work` (immediate transaction): refuses a stale expected revision, refuses an existing active link to the project, then inserts the link and applies it.
- `unlink_work`: refused while a revision is pending (`ApplicationPending`) or when already detached (`InvalidTransition`).
- `switch_work`: linked-only, not detached, not pending. In one transaction it checks the new revision, detaches the old link and inserts a new linked link to the same project.

## Propagation and catch-up

1. An accepted revision calls `mark_links_pending`. It sets `pending_revision` on each linked, non-detached link with no journal whose item revision is newer than its last applied revision. Copies are never marked.
2. `apply_link` loops: it reads the pending revision, runs the room applier, and on success writes `last_applied_revision`, clears pending and journal state, and stores the target.
3. If the item advanced while applying, the catch-up update changes a row and the loop runs again. A zero-row result ends the loop.
4. A failed applier records a failure `code` and `text` in `pending_reason` and does not advance `last_applied_revision`.
5. At startup, `resume_links` applies every non-detached link with a pending revision.

## Per-room appliers

`apply.rs` dispatches by room through `RoomApplier`, and each applier returns a typed `AppliedTarget`.

- **Stages** (`apply_stages.rs`): validates the gate (quorum selections only) and that the named permission sets exist in the project. Nothing is copied at apply time. The ticket reads linked definitions as `ChildSource::Pinned { definition, provenance }`, and `compose_child` copies the definition to a fresh FlowId at revision 1 with `automatic_enabled = false` (`ticket/compose.rs`). Stages write no launch-use rows.
- **Tasks** (`apply_tasks.rs`): the first apply attaches a project task and records its anchor at revision 1. Later applies write a `task_firing` anchor for the next revision with a journal row, then call the project `ApplyTaskRevision`. A failure restores the previous schedule through `RestoreTaskRevision` and returns `TaskRevisionNotApplied`.
- **Publication** (`apply_publication.rs`): creates a new project-scoped profile named from the item, link and revision, then assigns it to the project. It never edits a shared profile. A name collision returns `PublicationNameTaken` and leaves the previous target in place. A failed assignment deletes the new profile.
- **Context** (`apply_context.rs`): every knowledge id must exist. A truncated summary turns a miss into `KnowledgeUnavailable`. The applier materializes the revision as an immutable Discuss skill. See [Workshop Context delivery](workshop-context-delivery.md).
- **Terrain** (`apply_terrain.rs`): the machine must be an admitted remote peer. Linked placement applies to stages only; a `Tasks` scope is refused with `InvalidInput`.

## Task cutover

`project/routine_revision.rs` applies a revision in this order, so the schedule never fires against a half-written flow:

1. Read the flow revision. If it equals the expected revision, disable the cron trigger and update the flow to the next revision with `automatic_enabled = false`. If the revision already matches the target, skip the update.
2. Enable the flow.
3. Re-enable the trigger at the new revision with the new cron config.

Restore follows the same shape at the recorded revision. An expected-revision mismatch is `StaleTaskRevision` and changes nothing.

## Publication pins

`get_linked_publication_pin` returns the latest applied linked publication for a project, with the destination and the materialized pusher node. Publishing records that pin on each operation (`workshop_pin_json`, `workshop_pin_matched`; migration `0071`). See [Publishing domain](../architecture/publishing-domain.md).

## Project-owned fixes

Project-owned values are not linked. A researcher or Sonya proposes a `ProjectPatch` (task, profile, placement or context slot). The user then approves or dismisses it. `approve` re-reads the current value and refuses a stale expected value with `StaleTarget` before writing. Dismiss only records the decision.

## Related

- [Workshop domain](../architecture/workshop-domain.md)
- [Workshop trials](workshop-trials.md)
- [Workshop Context delivery](workshop-context-delivery.md)
