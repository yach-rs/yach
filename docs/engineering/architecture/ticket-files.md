---
title: Ticket Files
description: Ticket-wide file evidence aggregation, bounded project reads, and the read-only Tree and Map presentation on the ticket page.
type: architecture
updated: 2026-12-20
references:
  - pkg/hades/src/ticket/files.rs
  - pkg/hades/src/project/workspace/file_evidence.rs
  - pkg/hades/src/project/types.rs
  - pkg/hades/src/tasks/file_declarations.rs
  - pkg/hermes/src/store/queries.rs
  - pkg/hermes/src/store/changes.rs
  - pkg/zeus/src/ticket/files_view.rs
  - pkg/zeus/src/ticket/files_model.rs
  - pkg/zeus/src/components/project_store.rs
  - pkg/zeus/src/settings/store.rs
  - pkg/zeus/src/ticket/page.rs
  - pkg/hades/src/project/workspace/hook.rs
---

Ticket Files joins task declarations and project workspace evidence into one per-file state list, then presents it read-only in Tree or Map form on the ticket page.

## Aggregation

`read_ticket_files` in `ticket/files.rs` runs outside the Ticket actor's mailbox. It reads Tasks declarations and Project evidence in parallel, then folds them into `TicketFilesAggregate { files, notes }`. A failure of either owner read is a typed note, not a read failure — the disposition read can fail the entire read only when the subject itself is unreadable.

**Live ticket.** Iterates entries; user-workspace stages become `NoRecordedEvidence` notes. Entries whose landing outcome is `Discarded` are skipped. Remaining attempts (each a `FileEvidenceAttempt { stage_number, flow_id, execution_id }`) are passed to Project's `readTicketFileEvidence`. Tasks declarations come from the Tasks sudo service; an unavailable service yields a `DeclarationsUnavailable` note.

**Archived ticket.** Reads declarations from the archive's retained `stage_plans` skeleton even when the artifact is absent or unreadable. Only one capture-designated field per plan is recognized — plans with zero or multiple fields produce a `DeclarationsUnavailable` note scoped to that stage. Tasks whose progress is `cancelled` or `superseded` are excluded. `CoverageUnknown` is emitted when tasks or stage plans are empty, or when a task lacks a stage assignment.

**Legacy unindexed archive.** No declarations are available; a `DeclarationsUnavailable` note is added.

## Declarations

The Tasks domain's `read_ticket_file_declarations` reads task fields through the schema's designated capture field. The review schema's capture field precedes the stage schema's. Paths are normalized and deduplicated; paths beyond the declaration limit are counted in `omitted_paths` and surfaced as a `DeclaredPathsOmitted` note.

## Project evidence

`read_ticket_file_evidence` in `project/workspace/file_evidence.rs` reads durable execution identities and their recorded trees. It uses a `ReadBudget` with an 8-second cooperative deadline (a single blocking object read is not preempted), plus per-read caps on tree entries (100 000), paths (20 000), chain commits (512), and candidates (128). The preflight (`supported_evidence_root`) validates the project root before opening; it is a check, not a confinement of the actual tree reads.

**Bounded base and tip.** The recorded base comes from the association row's `base_commit`, falling back to the local root record or the frozen record. The tip is the landing work state for completed attempts or the checkpoint commit for in-progress ones. Trees are compared by `gix::diff::tree` with no blob data and no working-copy access.

**Degraded evidence.** `ProjectFileNoteReason` maps to `TicketFileNoteKind`: `MissingObject`, `BaseUnresolved`, `RecordUnreadable`, `UnsupportedRoot`, `BrokenChain` → `EvidenceUnreadable`; `AttemptBound`, `CommitBound`, `TreeBound`, `PathBound`, `TimeBound` → `EvidenceCutShort`; `NoLocalRecord` → `NoRecordedEvidence`; `UnboundRecord`, `AssociationAbsent` → `CoverageUnknown`.

**Identical-content renames.** A deleted blob re-added with the same object id is paired into one `Renamed` change, not separate delete + add. Rename sources and destinations are never marked `added`.

**Cut-short unpaired additions.** When the diff stops early (path, tree or time bound), an unpaired `Added` at the boundary is not marked `is_new` — it is a partial observation, not a confirmed new file.

## Fold

`fold_ticket_files` is a pure in-memory join. For each declared path, the declaration contributes to `planned_tasks` only when no strictly-later capture edge from a different task supersedes it. Capture edges contribute to `in_progress_tasks` or `completed_tasks` and observe the file's state. Task ids in `tasks` are the deduplicated union of declaring tasks and both capture-edge sets — counts use distinct ids.

**No emitted `at_ms`.** An edge without a verified capture timestamp means the planned and observed states coexist; the file keeps both `planned` and `in_progress`/`completed`.

**Earlier state.** `earlier_state` is set only when the chronology graph proves one execution strictly preceded another and they disagree on state. A contradictory cycle returns `None`.

## Invalidation

The Hermes held question `ticket_files` is keyed by `Scope::Ticket, ticket_id, "files"`. It receives the desktop `TicketSudoService` explicitly — agents never reach it.

`StoreChange::TicketFiles` is the narrow Files invalidation, emitted only on `ProjectBroadcast::TicketEvidenceChanged` — fired after a workspace checkpoint, capture or purge in `hook.rs`, and after a successful landing capture in `landing_worker.rs`. Normal `StoreChange::Ticket` (from `TicketBroadcast`) and `StoreChange::TicketQueries` also notify Files units, as does a full reload. Tasks and Ticket broadcasts alone do not emit `TicketFiles`.

## Zeus presentation

The Files tab is the second tab on the ticket page, before Context (`Tab::Files` before `Tab::Context` in `page.rs`). `FilesView` is created lazily on first open and is page-only — no flyover and no mobile surface.

**Read-only.** Both Tree and Map are display-only; there is no edit, add, or remove action on files.

**Tree.** A virtualized `uniform_list` over `visible_nodes`, bounded to `min(rows, 12) × 32px`. The model caps paths at `MAX_PATH_DEPTH = 64` segments and `MAX_NODES = 100 000`; excess entries set `omitted` and are skipped. Single-child folder chains are compressed into one row. The cached model is rebuilt only on aggregate or collapse changes.

**Map.** `layout_map` produces `MapFrame`s with fractional extents; all cells in shown frames are mounted (no virtualization). A "Show more" link reveals the next 24 frames; keyboard navigation auto-expands. There is no Map scroll-to-focus — the view grows `map_shown` to include the focused frame instead.

**Keyboard.** Tree: up/down (or j/k) move focus, right expands a folder, left collapses or moves to parent, enter toggles. Map: arrow keys move to the nearest item by center distance within a row, or the nearest row vertically; enter toggles folders/segments.

**State cues.** Each file row shows tint marks for Planned (upcoming), InProgress (running) and Completed (passed check). Opacity scales with task count (`opacity_step`, clamped 1–5). `is_new` shows a green `+`. The map cell's left band shows the proven `earlier_state` when present.

**Empty and partial.** An empty files list with no notes shows `FILES_EMPTY`. Notes are summarized as "Evidence unavailable" with a tooltip listing each note. Omitted entries show a muted line above the content.

## Remembered state

`TicketFilesState { mode, collapsed }` is persisted in the Config `ticket_files` section (`settings/store.rs`). The store remembers at most `TICKET_FILES_LIMIT = 200` tickets, evicting the oldest by `last_written`. A default state removes the entry. Saves are serialized through a single mutex.

## Usage

```text
Ticket page → Files tab
  Tree view: ↑/↓ navigate, ←/→ collapse/expand, Enter toggle
  Map view:  arrow keys navigate, Enter toggle folder/segment
  Segmented control switches Tree ↔ Map
```

## Components

| Layer | File | Role |
|---|---|---|
| Aggregate | `ticket/files.rs` | Off-mailbox fold of declarations and evidence |
| Declarations | `tasks/file_declarations.rs` | Schema-designated capture field, path normalization |
| Evidence | `project/workspace/file_evidence.rs` | Bounded git-tree diff with cooperative budget |
| Types | `project/types.rs` | `TicketFileEvidence`, `ProjectFileChange`, `ProjectTaskEdge` |
| Held question | `hermes/store/queries.rs` | `ticket_files` keyed by ticket + `"files"` |
| Invalidation | `hermes/store/changes.rs` | `TicketEvidenceChanged` → `StoreChange::TicketFiles` |
| Broadcast | `project/workspace/hook.rs` | `notify_ticket_evidence` after checkpoint/capture/purge |
| View | `zeus/ticket/files_view.rs` | Retained view, keyboard, Tree and Map render |
| Model | `zeus/ticket/files_model.rs` | Pure tree build, map layout, visible rows |
| Store watch | `zeus/components/project_store.rs` | `watch_ticket_files` unit, `notify_ticket_files` |
| Config | `zeus/settings/store.rs` | `TicketFilesState`, 200-entry LRU |

## Related

- [Ticket domain](ticket-domain.md)
- [Ticket archives](ticket-archives.md)
- [Tasks domain](../../../pkg/hades/src/tasks/AGENTS.md)
- [Workspace rules](../../../pkg/hades/src/project/workspace/AGENTS.md)
