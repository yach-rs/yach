---
title: Ticket Files
description: Task evidence, four presentation modes, and bounded object-store diffs on the ticket page.
type: architecture
updated: 2026-12-22
references:
  - pkg/hades/src/ticket/files.rs
  - pkg/hades/src/ticket/record_levels.rs
  - pkg/hades/src/project/workspace/file_evidence.rs
  - pkg/hades/src/project/types.rs
  - pkg/hades/src/tasks/file_declarations.rs
  - pkg/hermes/src/store/queries.rs
  - pkg/hermes/src/store/changes.rs
  - pkg/zeus/src/ticket/files_view.rs
  - pkg/zeus/src/ticket/files_model.rs
  - pkg/zeus/src/ticket/files_review.rs
  - pkg/zeus/src/ticket/files_feedback.rs
  - pkg/zeus/src/ticket/files_overview.rs
  - pkg/zeus/src/components/project_store.rs
  - pkg/zeus/src/settings/store.rs
---

Ticket Files joins task declarations and project workspace evidence into one per-file state list, then presents it in Overview, Tree, or Feedback mode on the ticket page.

## Aggregation

`read_ticket_files` in `ticket/files.rs` runs outside the Ticket actor's mailbox. It reads Tasks declarations and Project evidence **sequentially** — declarations first, then evidence — then folds them into `TicketFilesAggregate { files, notes }`. A failure of either owner read is a typed note, not a read failure.

**Subject lookup.** The caller in `record_levels.rs` resolves the subject before `read_ticket_files` runs. If the archive status check or the ticket read fails, `read_ticket_files` is never called; the request returns the error directly. A failed live disposition lookup returns the whole read error before either owner read runs.

**Live ticket.** Only entries with execution IDs are considered; entries without an execution ID cannot produce a note. User-workspace stages become `NoRecordedEvidence` notes. Entries whose landing outcome is `Discarded` are skipped. Remaining attempts (each a `FileEvidenceAttempt { stage_number, flow_id, execution_id }`) are passed to Project's `readTicketFileEvidence`. Tasks declarations come from the Tasks sudo service; an unavailable service yields a `DeclarationsUnavailable` note.

**Archived ticket (readable artifact).** `archived_declarations` reads the archive's tasks and stage plans. Only one capture-designated field per plan is recognized — plans with zero or multiple fields produce a `DeclarationsUnavailable` note scoped to that stage. Tasks whose progress is `cancelled` or `superseded` are excluded. A task without a stage assignment produces a `DeclarationsUnavailable` note (not `CoverageUnknown`). `CoverageUnknown` is emitted when tasks or stage plans are empty, or when any archived declarations were used.

**Archived ticket (absent or unreadable artifact).** Without a readable archive artifact, Ticket uses the retained skeleton and ticket identity to ask Project for indexed accepted landings. It sends no current attempts or execution IDs; Project selects the execution IDs from its index by project and ticket. Declarations are unavailable.

## Declarations

The Tasks domain's `read_ticket_file_declarations` reads task fields through the schema's designated capture field. **Live tasks:** the review snapshot takes precedence as a whole; if the review has no capture field, no fallback to the stage schema occurs. **Archived tasks:** the code inspects `dynamic_schema` and `affixed.schema` fields on the stored plan.

`omitted_paths` counts **unsafe paths** only — paths that are empty, contain backslash or colon, or have non-normal components. It is not a declaration limit. Safe declarations are normalized by joining normal components with `/` and deduplicated within a task, without changing capture behavior or folding case.

## Project evidence

The evidence reader has an 8-second cooperative deadline, with caps of 128 candidates, 512 capture-chain visits, 100,000 tree-entry visits, and 20,000 paths across the read. `compare_trees` in `file_evidence.rs` also caps each comparison at 4,000 paths. A single blocking object read cannot be preempted.
`supported_evidence_root` in `git_reads.rs` performs an object-store preflight before the repository opens. It rejects linked Git directories, alternate object stores, and symlinks in the checked object-store entries. The preflight does not confine subsequent object opens.
**Bounded base and tip.** The recorded base comes from the association row's `base_commit`, falling back to the local root record or the frozen record. The tip is the landing work state for completed attempts or the checkpoint commit for in-progress ones. A checkpoint is only written when the flow moves between nodes. For an in-progress Git-first attempt, the tip is the commit its phase branch names whenever that commit is newer than the checkpoint, so the agent's own commits show before the node ends. Uncommitted work appears only at the next checkpoint. Trees are compared by `gix::diff::tree` with no blob data and no working-copy access.

**Degraded evidence.** `ProjectFileNoteReason` maps to `TicketFileNoteKind`: `MissingObject`, `BaseUnresolved`, `RecordUnreadable`, `UnsupportedRoot`, `BrokenChain` → `EvidenceUnreadable`; `AttemptBound`, `CommitBound`, `TreeBound`, `PathBound`, `TimeBound` → `EvidenceCutShort`; `NoLocalRecord` → `NoRecordedEvidence`; `UnboundRecord`, `AssociationAbsent` → `CoverageUnknown`. A broken chain in the capture sequence stops further capture reads, but the whole-attempt paths already collected remain readable.

**Exact renames.** A deleted blob re-added with the **same object id and entry kind** is paired into one `Renamed` change.

## Fold

`fold_ticket_files` is a pure in-memory join. State belongs to the (task, path) pair, and a path named by tasks holds every state its declaring tasks are in, across every stage of the ticket: **Planned** for each `pending` task, **In progress** for each `claimed` or `submitted` task, **Completed** for each `approved` or `completed` task. A named path can therefore be in all three states at once. Evidence never changes the states of a named path. A path no task names takes its state from evidence: In progress from an unlanded checkpoint, Completed from a landing. `planned_tasks`, `in_progress_tasks` and `completed_tasks` list a named path's declaring tasks by progress; for an unnamed path the latter two hold its capture edges. Task ids in `tasks` are the deduplicated union of declaring tasks and both capture-edge sets — counts use distinct ids.

**Earlier state.** `earlier_state` is set only when the chronology graph proves one execution strictly preceded another and they disagree on state. Any ambiguity — a cycle, or multiple conflicting proofs yielding different states — returns `None`.

## Review basis

See [Ticket File Review](ticket-file-review.md) for the landed and live review basis, `compose_unit`, and object-store diffs. Ticket Files focuses on the task-evidence fold; Ticket File Review focuses on the reviewer's judgment.

## Invalidation

The Hermes held question `ticket_files` is keyed by `Scope::Ticket, ticket_id, "files"`. The review aggregate uses `FILE_REVIEW_DETAIL = "file-review"` as the detail key.

`StoreChange::TicketFiles` is the narrow Files invalidation. It is emitted by:

- `ProjectBroadcast::TicketEvidenceChanged` — emitted by Project after a checkpoint save (workspace hook), a captured-commit persistence (landing worker, via the hook's broadcast sender), or a successful preserved-source purge (actor dispatch). The Hermes `apply_event` handler marks both `FILES_DETAIL` and `FILE_REVIEW_DETAIL` queries stale for the named ticket.
- `mark_all_queries` (in `queries.rs`) — marks held queries stale and re-announces `StoreChange::TicketFiles` only for tickets that have a held Files or FileReview query; invalidation is scoped, not a full reset.

Normal `StoreChange::Ticket` (from `TicketBroadcast`) and `StoreChange::TicketQueries` also notify Files units, as does a full reload. Tasks and Ticket broadcasts alone do not emit `TicketFiles`.

## Zeus presentation

Files sits between Work and Context and is created lazily on first open. Live Files renders only on the desktop ticket page, not the flyover. The archived ticket frame hosts Files even without an archived canvas capture. There is no mobile Files surface.

**Read-only.** Underlying files are read-only; landed review actions in Overview and Tree write review records, not files. Feedback owns the draft note input and accept/submit actions.

**Three modes.** The segmented control switches between Overview, Tree, and Feedback, opening on Overview. Mode is persisted in `TicketFilesState` alongside `collapsed` folders. The Map mode was removed; a saved `Map` reads as Overview.

**Overview.** `render_overview` in `files_overview.rs` shows a summary line over one list of buckets, one per file kind (via `file_viewer::language`) plus attribute groups, sharing one tree, selection, and landed review basis with the Tree. Bucket rows carry the multi-state line but no tint. Each bucket row has **Accept all** (opens inline optional note and confirmation) when landed; Space selects files, Enter expands the bucket. A notes section appears below on a landed basis.

**Tree.** A virtualized `uniform_list` over `visible_nodes`, with 48px rows (the Overview's row height) and a minimum of `min(rows, 12) × 48px`. A row's task count opens that row's tasks in the task flyover; folder and Overview bucket rows open the tasks of every file they cover. The model caps paths at `MAX_PATH_DEPTH = 64` segments and `MAX_NODES = 100 000`; excess entries set `omitted` and are skipped. Single-child folder chains are compressed into one row. The tree is built once per new aggregate; `visible_nodes` recomputes on collapse changes.

**Feedback.** See [Ticket File Review § Feedback pane](ticket-file-review.md#feedback-pane) for the feedback lifecycle.

**Follow live.** Follow live switches to checkpoint content and hides landed actions while retaining the landed basis.

**Keyboard.** Tree: up/down (or j/k) move focus, right expands a folder, left collapses or moves to parent, enter toggles.

**State cues.** Planned is a solid dot using Upcoming (theme magenta); In progress is a solid dot using Running (theme cyan); Completed is an unringed ✓ in the primary color (ApprovalDue), representing accepted work, not a check result. A file weighs its tasks per state: the number of its tasks in each state it holds, and one for each state an unnamed file shows from evidence. File rows in Tree and Overview blend translucent tint layers, stacked Planned, In progress, Completed. Within a layer, a weight of one uses step 1 and five or more use step 5. File rows have no bottom line. Folders, Overview buckets, and the Overview summary have no tint; their bottom lines use the summed weights of their files, so a task naming three files counts three times. The summary's per-state counts are files holding that state, so a file can count under more than one. `is_new` shows a green `+` — a "new" indicator, not a passing mark.

**Empty and partial.** An empty files list with no notes shows `FILES_EMPTY`. Notes are summarized as `FILES_EVIDENCE_UNAVAILABLE` with a tooltip listing each note. Omitted entries show `FILES_ENTRIES_OMITTED`. A load failure shows `FILES_LOAD_FAILED` with Retry.

## Task detail

A verified hunk-header task link opens existing task detail in a right flyover over the diff.

## Known limits

- Overlapping `read_ticket_files` calls for the same ticket are not deduplicated; each refresh triggers a new aggregate read.
- Large views (>100k nodes) set `omitted` and skip excess entries; the tree is not virtualized beyond the visible window.
- Feedback pane: Shift+A with no note text succeeds without a scoped count; abandoned diff reads can overlap.
- Backend frozen coverage does not fold UI model omissions.

## Remembered state

`TicketFilesState { mode, collapsed }` is persisted in Config `ticket_files`. The store remembers at most 200 tickets, evicting the oldest by `last_written` (oldest-write, not LRU). Saves are serialized through a single mutex.

## Usage

```text
Ticket page → Files tab
  Segmented control: Overview | Tree | Feedback
  Tree:  ↑/↓ navigate, ←/→ collapse/expand, Enter toggle
  Follow live toggle appears when landed basis + running flow
```

## Components

| Layer | File | Role |
|---|---|---|
| Subject | `ticket/record_levels.rs` | Subject resolution, archive status check |
| Aggregate | `ticket/files.rs` | Off-mailbox fold of declarations and evidence |
| Declarations | `tasks/file_declarations.rs` | Schema-designated capture field, unsafe-path count |
| Evidence | `project/workspace/file_evidence.rs` | Bounded git-tree diff with cooperative budget |
| Held question | `hermes/store/queries.rs` | `ticket_files`, `ticket_file_review` keyed by ticket |
| Invalidation | `hermes/store/changes.rs` | `TicketEvidenceChanged` → `StoreChange::TicketFiles` |
| Broadcast | `project/workspace/hook.rs`, `landing_worker.rs` | `notify_ticket_evidence` after checkpoint/capture/purge |
| View | `zeus/ticket/files_view.rs` | Retained view, three modes, Follow live |
| Feedback | `zeus/ticket/files_feedback.rs` | Draft note input, accept/submit |
| Overview | `zeus/ticket/files_overview.rs` | Summary line, one bucket per file kind, plus attribute groups |
| Model | `zeus/ticket/files_model.rs` | Tree build per aggregate |
| Store watch | `zeus/components/project_store.rs` | `watch_ticket_files` unit |
| Config | `zeus/settings/store.rs` | `TicketFilesState`, 200-entry eviction |

## Related

- [Ticket file review](ticket-file-review.md)
- [Ticket domain](ticket-domain.md)
- [Tasks domain](../../../pkg/hades/src/tasks/AGENTS.md)
