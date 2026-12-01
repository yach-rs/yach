---
title: Workspace Commit-Back
description: Validation, staging, and create-only ref publication for archived executions, without changing the project's working tree or Git configuration.
type: architecture
updated: 2026-12-01
references:
  - pkg/hades/src/project/workspace/commit_back.rs
  - pkg/hades/src/project/workspace/task_attribution.rs
  - pkg/hades/src/project/workspace/task_capture.rs
  - pkg/hades/src/project/workspace/jj.rs
  - pkg/hades/src/project/workspace/record.rs
  - pkg/hades/src/project/workspace/roots.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/hades/src/project/workspace/mod.rs
  - pkg/hades/src/project/actor.rs
---

Commit-back converts a sequence of archived job executions into a new Git ref in the project's own repository. It writes no push, no fetch, no temporary remote, and no second Git repository. The project worktree, index, HEAD, and Git config are never touched.

## Entry point

Project owns the configuration directory and jj settings used by its commit-back implementation. The Project actor's commit-back seam runs three stages: validate, stage, publish. Two callers reach it: the accepted-landing path in `hook_landing.rs`, which commits back the landed execution under the ticket's `yach/<ticket>/<stage>` ref, and the privileged `CommitBackStage` operation, which commits back one landed stage under that same ref name.

## Validation

`load_validated_jobs` rejects the whole call before any write:

- `CommitBackEmpty` — no execution ids supplied.
- `CommitBackDuplicate` — a repeated execution id in the list.
- `CommitBackReleased` — the archive directory under `<data_dir>/work/<execution_id>/` is missing or the durable row is gone.
- `JobRecordIncompleteMarker` — the `job_records` row exists but `landing_marker != 1` (a row at marker `0` can only come from outside `land`).
- `CommitBackRecordInvalid` — the record's `record_location` does not match the expected canonical path, or the Parquet schema is wrong.
- `CommitBackNoWork` — `work_state_id` is null, meaning the job landed without a work identity (aborted run).
- `JobRecordExecutionMismatch` — Parquet `execution_id`/`flow_id` disagree with the durable row.
- `CommitBackProjectMismatch` — the archive's `root.project_root` does not match the caller-authorized project path.
- `CommitBackIdentityMismatch` — archive `landing.json` disagrees with the Parquet `work_logical_id` / `work_state_id` / `work_physical_id`.

Validation opens each archive's `landing.json` and the Parquet record, compares identities, and confirms the archive is still on disk.

## The ordered series

`stage_series` replays the validated commits in the caller-supplied order inside the first archived jj workspace:

1. Open the first archive's repo via `load_workspace_for_landing`.
2. Start a transaction; fetch the first commit; confirm its `change_id` matches the archive; `ensure_no_conflicts` rejects `CommitBackConflict`.
3. For each subsequent job: `import_head_commits` brings its commit into the shared Git store; if its `parent_ids()` contains the current series tip (i.e. it is a direct child), use it as-is; otherwise `CommitRewriter::new(...).rebase()` rewrites it onto the current tip.
4. After the loop, `rebase_descendants` is awaited **before** `transaction.commit(...)` — required by jj-lib 0.47.1 to settle descendant rewrites in the transaction log.
5. Returns `StagedSeries { commits, final_commit_id }`.

No working-copy snapshot or checkout happens during staging. All transaction writes go to the project's shared Git object store via jj's external-git backend.

## Ref creation

`publish_staged_ref` runs inside `spawn_blocking`:

1. Re-canonicalize the project path; confirm it is a directory.
2. `gix::open(&project)`; set `Committer::NAME` and `Committer::EMAIL` from `UserSettings` via `config_snapshot_mut().set_value(...)` — gix requires a committer identity for the ref-log entry. gix's config snapshot is in-memory only, so `.git/config` is never written.
3. Resolve the final commit as a `gix::ObjectId`; verify it is present in the project's store.
4. Create the ref:

```rust
repo.reference(
    "refs/heads/yach/<name>",
    commit,
    PreviousValue::MustNotExist,
    "commit back ordered executions",
)
```

`PreviousValue::MustNotExist` makes the ref **create-only**. If the ref already exists, gix returns an error; commit-back then checks the existing ref — a ref already pointing at the same commit is idempotent and reported as `already_done`, a ref pointing elsewhere is refused with `CommitBackRefOccupied`. An occupied ref is never overwritten.

The ref name defaults to `yach/commit-back/<id>`, where `<id>` is the ASCII-hex encoding of `execution_id.to_string()`; a caller-supplied name must start with `yach/`, contain no empty or dot-leading segments, contain no `..` or `//`, and each segment may contain only ASCII alphanumerics, `-`, `_` and `.`.

## What is written to the user's .git

- Commit objects for the rebased series, imported through the jj external-git backend.
- jj keep refs (`refs/jj/keep/*`) written by jj-lib as part of transaction settlement.
- The new `refs/heads/yach/...` ref and its ref-log entry.

## What is NOT written

- No change to the project worktree, `.git/index`, HEAD, `.git/config`, or branch pointers.
- No push, no fetch, no temporary remote, no second Git repository.
- No Git subprocess — all writes go through gix and jj-lib.

## Retention bound

Commit-back is possible only while the archive directory under `<data_dir>/work/<execution_id>/` and the durable `job_records` row both exist. `FlowAppWorkspaceHook::release_artifacts` deletes both at Flow's retention cleanup. After release, `load_validated_jobs` returns `CommitBackReleased`. There is no separate marker and no crash guard: release is idempotent and already-gone counts as success. Deregistering a linked worktree does not affect this: archived `.jj` backends point at the project's main Git directory.

## Reachability

Commit-back is reachable from production: the workspace hook's accepted-landing path commits back the landed execution, and the privileged `CommitBackStage` operation commits back a single landed stage. Both use the same validation, staging, and publication code; the actor's operation requires the execution's landing state to be `Landed` and refuses a released record with `CommitBackReleased`.

## Task-history retention

`commit_back.rs::retain_task_history` retains one execution's closed capture head without changing the commit-back series or the `yach/<ticket>/<stage>` ref.

- Ref: `refs/heads/yach/task-history/<ticket>/<stage>/<execution-id>`. The execution id is in the name, so a reopened stage gets its own ref.
- Create-only: `PreviousValue::MustNotExist`. The same commit is tolerated; a different commit returns `CommitBackRefOccupied`.
- Not published: no push, no publishing provider reads it.
- Maintenance coupling: the writer builds the name `yach/task-history/…` and validates it, and `task_attribution.rs::annotate` reads `refs/heads/yach/task-history/` plus the same suffix. Change both together. Deleting a retained ref makes blame fail soft (every line unattributed). It does not affect released landed-file reads: those read the landed commit's blob and need only the association's head, the current execution, and the landed work identity. They keep working while the landed blob and those bindings exist.

## Related

- [Workspace lifecycle](workspace-lifecycle.md)
- [Job records](../concepts/job-records.md)
- [jj shared Git store](../concepts/jj-shared-git-store.md)
- [Takeoff, landing and the linked worktree](../concepts/takeoff-landing-jj-git-worktrees.md)
- [Project workspace rules](../../../pkg/hades/src/project/workspace/AGENTS.md)
