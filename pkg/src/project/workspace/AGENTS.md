# Workspace — Execution Workspaces and Landing

Owns the jj-backed execution workspace, the durable root and checkpoint records, the Parquet job records, and the commit-back service that replays archived executions as a new project ref. The workspace hook is the Aves `FlowAppWorkspaceHook` implementation driven by Flow's lifecycle callbacks.

## Ownership

This concern is implemented inside the Project bus domain, not as a separate Workspace domain or in-process backend service. Project's actor owns its configuration directory and jj settings for the later Ticket gate caller. Preserve the direct `FlowAppWorkspaceHook` integration and the binding jj/Git invariants below. Ticket will coordinate stages through Project operations.

Four concerns live in this folder:

- **Hook lifecycle** — the `FlowAppWorkspaceHook` implementation and the per-step `_inner` routines that dispatch jj-lib work. The `spawn_blocking` boundary is here.
- **jj operations** — takeoff, checkpoint, archive-landing, discard, and the recovery path. These are the only call sites for jj-lib and gix in Yach.
- **Root, checkpoint, and job records** — durable state in `workspace_roots`, `workspace_checkpoints`, and the atomic Parquet writer plus its `job_records` index row. The root record and the work-identity triple live here.
- **Commit-back** — ordered staging and create-only ref publication into the project's `.git`. The Project actor retains the marked commit-back seam for the later Ticket gate caller.

Production SQL lives in `queries/*.sql` and is bound to module-level constants with `include_str!`. The workspace `WorkspaceIntent` type is defined here; Readiness currently writes the intent row, pending its later move into Ticket.

## Binding rules

- **No git subprocess.** All Git access goes through jj-lib and gix. No `git` invocation, no fetch, no push, no temporary remote, no second repository.
- **Never touch the project's worktree, index, HEAD, or Git config.** Commit objects and jj keep refs (`refs/jj/keep/*`) are written into the project's `.git` via jj-lib's external-git backend. The project's own branch pointers, index, and working tree are never mutated.
- **Never copy the project folder and never pull in uncommitted changes.** Takeoff imports the parent commit id only. The execution root's working copy is checked out from a new working-copy commit whose tree equals the parent's tree.
- **`spawn_blocking` boundary.** jj-lib futures are not `Send` and its backend initialization is synchronous. Every jj entry point runs inside `tokio::task::spawn_blocking` and drives async jj-lib calls with `Handle::current().block_on(...)`. Do not call jj-lib directly from the Tokio foreground.
- **Owner-local SQL.** Production queries live in `queries/*.sql` and are bound to module-level constants with `include_str!`. Test-only setup SQL may stay inline.
- **No-intent no-op.** Every hook method begins with `WorkspaceIntent::load(...)` and returns immediately — no rows, no archive, no record, no cleanup — when the intent is absent. Checkpoint returns `FlowAppCheckpoint::Flow` in that case.
- **App-owned checkpoints.** The hook returns `FlowAppCheckpoint::App` whenever an intent exists and a snapshot was taken. Flow stores no checkpoint of its own.
- **Create-only ref.** Commit-back creates a new project ref with `PreviousValue::MustNotExist`. An occupied ref is never overwritten; gix failure surfaces as a commit-back error.
- **Ref name contract.** Caller-supplied names must start with `yach/`, contain no empty segments, no leading/trailing dots, no `.lock` suffix, no `..`, no `//`; each segment may contain only ASCII alphanumerics, `-`, `_` and `.`. Invalid names return `CommitBackRefInvalid`.

## Gotchas

- **jj-lib 0.45.1 API names.** The pinned version uses `tree.tree_ids_and_labels()` for tree comparison and requires `tx.repo_mut().rebase_descendants().await` before `tx.commit(...)` — skipping the rebase leaves descendant rewrites unsettled in the op log.
- **gix committer identity.** Ref creation via `repo.reference(...)` requires a committer name and email. `publish_staged_ref` sets `gix::config::tree::Committer::NAME` and `Committer::EMAIL` from `UserSettings` through `config_snapshot_mut().set_value(...)` before the reference call. gix's config snapshot is in-memory only, so `.git/config` is never written.
- **PreviousValue::MustNotExist.** The ref is create-only; passing anything else would permit overwriting an existing branch.
- **Atomic Parquet write.** `JobRecordStore::land` writes to a `.tmp` file with `create_new(true)`, calls `sync_all`, renames onto the final path, then inserts the durable row with `landing_marker = 1`. If the row insert fails after the file is on disk, no row exists and the next `land` call reuses that file and re-inserts the row. A `landing_marker = 0` row can only come from outside `land`, and `land` then refuses with `JobRecordIncompleteMarker`.
- **Unchanged checkpoint.** If `tree.tree_ids_and_labels() == parent.tree().tree_ids_and_labels()`, no commit is written and the parent identity is returned. The `workspace_checkpoints` row is still overwritten with the parent identity.
- **Abort has no archive.** `landing_inner` calls `jj::discard_workspace` (removes `.jj`), writes no archive, and lands the Parquet record with `work: None`. Commit-back later rejects it with `CommitBackNoWork`.
- **Release is idempotent and ungated.** `release_inner` deletes the Parquet file, the index row, the checkpoints row, the root rows, and the archive directory; NotFound counts as success. There is no marker and no crash guard. Calling release twice is safe.
- **Sparse patterns include .gitignore ancestors.** With a non-empty scope, `takeoff_async` adds the root `.gitignore` and every scope ancestor's `.gitignore` to the sparse set so the snapshot honors the project's own ignore rules.
- **Scope narrowing.** `RootStore::ensure_narrower(recorded, requested)` rejects a request wider than the recorded scope, including an empty request against a non-empty recorded scope. When the recorded scope is empty (a `FreshCheckout` root), any requested scope is accepted — the check only constrains a `RecordedRoot`.
- **Symlinks are tracked.** `SnapshotOptions::start_tracking_matcher` is `EverythingMatcher` so symlinks become entries in the checkpoint tree.
- **Commit-back reachability.** The commit-back entry points carry the PRD 1002 dead-code marker; only tests exercise them.

## Related

- [Workspace lifecycle](../../../../docs/engineering/architecture/workspace-lifecycle.md)
- [Workspace commit-back](../../../../docs/engineering/architecture/workspace-commit-back.md)
- [jj shared Git store](../../../../docs/engineering/concepts/jj-shared-git-store.md)
- [App-owned checkpoints](../../../../docs/engineering/concepts/app-owned-checkpoints.md)
- [Workspace root and scope](../../../../docs/engineering/concepts/workspace-root-and-scope.md)
- [Job records](../../../../docs/engineering/concepts/job-records.md)

## Engineering context lookup

For cross-cutting repository knowledge, see `docs/engineering/`. This AGENTS.md file remains the authority for local rules in this scope; the engineering docs are supporting context and must not override it.
