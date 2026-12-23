# Workspace — Execution Workspaces and Landing

Owns the jj-backed execution workspace, the durable root and checkpoint records, the Parquet job records, and the commit-back service that replays archived executions as a new project ref. The workspace hook is the Aves `FlowAppWorkspaceHook` implementation driven by Flow's lifecycle callbacks.

## Ownership

This concern is implemented inside the Project bus domain, not as a separate Workspace domain or in-process backend service. Preserve the direct `FlowAppWorkspaceHook` integration and the binding jj/Git invariants below. Ticket coordinates stage landing through Project operations.

Workspace concerns include:

- **Hook lifecycle** — the `FlowAppWorkspaceHook` implementation records terminal evidence and hands off landing; the serialized landing worker runs the ceremony after the decision.
- **jj operations** — takeoff, checkpoint, archive-landing, discard, and the recovery path.
- **Root, checkpoint, and job records** — durable state in `workspace_roots`, `workspace_checkpoints`, and the atomic Parquet writer plus its `job_records` index row. The root record and the work-identity triple live here.
- **Commit-back** — ordered staging and create-only ref publication into the project's `.git` during accepted landing.
- **Setup** — `setup.rs` reads `.config/yach.toml` and `.config/yach.local.toml` from the project folder on disk and runs approved commands through Aves' shell runner. Optional `background` commands run after successful takeoff without delaying the phase or landing; unapproved commands are skipped and failures only logged. Landing commands run after the capture, never before it. Its `[commits] sign` setting (personal file wins) signs the landing commit.
- **Landing commits** — `git_landing` writes the commit with the user's Git identity, never a Yach identity, and signs it through jj-lib's GPG/SSH/X.509 backends configured from the user's Git signing settings when `sign` is on. A missing identity or failed signature fails the landing.
- **Release** — release only the current execution after landing. Recover outstanding releases at startup and hourly. Persist the cleanup UUID before renaming the checkout under its recorded parent, then deregister the original worktree. Only after the root record is gone may background cleanup remove the renamed directory. Retry at startup and hourly; clear the cleanup row only after deletion succeeds or the directory is already gone.

Production SQL lives in `queries/*.sql` and is bound to module-level constants with `include_str!`. The workspace `WorkspaceIntent` type is defined here.

## Binding rules

- **No git subprocess in native Project code, except the merge-back direct path.** Project's Git access goes through jj-lib and gix in process. Native Project code never runs a fetch, push, temporary remote, or second repository. The one exception is the eligible merge-back direct path in `merge_back.rs` (direct merge, `prepare_linked_fallback`, managed worktree create and remove, and phase-ref delete), which runs the user's `git` CLI with a 120-second deadline per call. Legacy merge-back (`prepare`, `cleanup`) stays in process. Do not extend CLI use beyond the eligible merge-back path without an explicit user ruling. Commands the user configures for merge-back, and the recovery agent or session, sit outside this rule.
- **Never touch the project's worktree, index, HEAD, Git config, or destination branch.** Commit objects and jj keep refs (`refs/jj/keep/*`) are written into the project's `.git` via jj-lib's external-git backend. Workspace and landing code never mutates the project's own branch pointers, index, or working tree. The one bounded exception is merge-back, below.
- **User branch actions are separate.** `project/branches.rs` lets the user check out a local branch, start a new one from a branch's tip and check it out (`git checkout -b`), or delete one, from the change map. Both are privileged, so only the user reaches them, never an agent. They go through gix with no subprocess and never push. Check out refuses unless the project folder has no uncommitted or untracked changes; a new branch started from the checked-out branch changes no files, so it carries uncommitted work along, while one started from another branch needs the same clean folder. Delete never removes the checked-out branch or the base. Git config is still never written.
- **Linked worktree ordering.** A fresh takeoff registers the empty execution directory as a Git linked worktree before the jj checkout, then builds the Git index once after it. A registered or non-empty directory is cleared only through the strict canonical path guard.
- **Registration writes.** Registration may add an admin entry under the project's `.git/worktrees/`. It never writes the project's index, HEAD or Git config. Committer and relative-path settings are open-time config overrides, not written to any config file.
- **Merge-back Git boundary.** Eligible (Git-first) executions first complete release, then run one direct merge into the destination. The location is the primary checkout when it holds the destination and is safe. When it holds the destination but is unsafe, the attempt refuses. A Project-managed linked worktree at `<managed parent>/<worktree id>`, the id the ticket's merge-back reserved and kept across reruns, is used only when another branch or a detached HEAD is checked out in the primary. Conflicts abort the merge, leave the original destination commit, and hand off to recovery in that same location. The execution branch is never discarded. An unsafe primary checkout that holds the destination is refused, not replaced by a managed fallback. Legacy attempts check out the landed phase branch in the user's folder (no worktree), as before; the configured script and both recovery paths share that checkout, and retries preserve its in-progress rebase. The script rebases against the named destination branch. Project writes attempt context in the Git directory, verifies completion against the destination tip, and compare-and-deletes only the recorded phase ref if it hasn't moved and isn't checked out. Git config is never written. A verified eligible attempt may release its managed worktree; cleanup never removes the project checkout.
- **Never copy the project folder and never pull in uncommitted changes.** Takeoff imports the parent commit id only. The execution root's working copy is checked out from a new working-copy commit whose tree equals the parent's tree.
- **`spawn_blocking` boundary.** jj-lib futures are not `Send` and its backend initialization is synchronous. Every jj entry point runs inside `tokio::task::spawn_blocking` and drives async jj-lib calls with `Handle::current().block_on(...)`. Do not call jj-lib directly from the Tokio foreground.
- **Owner-local SQL.** Production queries live in `queries/*.sql` and are bound to module-level constants with `include_str!`. Test-only setup SQL may stay inline.
- **No-intent no-op.** Every hook method begins with `WorkspaceIntent::load(...)` and returns immediately — no rows, no archive, no record, no cleanup — when the intent is absent. Checkpoint returns `FlowAppCheckpoint::Flow` in that case.
- **App-owned checkpoints.** The hook returns `FlowAppCheckpoint::App` whenever an intent exists and a snapshot was taken. Flow stores no checkpoint of its own.
- **Create-only ref.** This applies to commit-back only; other Project ref updates follow the rules named here. Commit-back creates a new project ref with `PreviousValue::MustNotExist`. An occupied ref is never overwritten; gix failure surfaces as a commit-back error. The only overwrite is `PreviousValue::Any` in `git_link.rs::create_phase_ref`, which replaces the generated `yach/<ticket>/<stage>` ref at a first Git-first takeoff. It must stay limited to that generated ref and is refused when any worktree has it checked out. Retries never replace it.
- **Git-first roots** (`RootAssemblyRecord.phase_branch` set) skip `commit_back`. Landing verifies the branch tip instead. Release verifies the tip while the root exists and releases the root last. Release must be complete before any merge-back touches the phase branch.
- **Preserved-source staging is gated by the archive index.** `release_execution` gates only on the releasing execution's items and defers while a relevant item remains pending. A verified-unavailable source becomes `absent`; an ambiguous one stays pending. Sweep treats an indexed ticket as settled (`is_indexed`), purge refuses before the index exists, and writes after the `preserved_source_purged` tombstone are rejected. See [ticket archives](../../../../../docs/engineering/architecture/ticket-archives.md).
- **No tests spawn system Git or external processes for the merge-back direct path.** This is an explicit user rule. Test that path through in-process fixtures and trait seams instead.
- **Ref name contract.** Caller-supplied names must start with `yach/`, contain no empty segments, no leading/trailing dots, no `.lock` suffix, no `..`, no `//`; each segment may contain only ASCII alphanumerics, `-`, `_` and `.`. Invalid names return `CommitBackRefInvalid`.

## File split

- The workspace hook's peer files sit directly under `workspace/`, and the rules here cover them. Do not create a `hook/` subdirectory for them.
- `landing.rs` is the separate landing-state module. It is not part of the hook split.
- Landing and release logic belongs in `hook_landing.rs` and `hook_release.rs`, not `hook.rs`. Hook tests stay under `hook/tests.rs`.
- Every production file in this scope stays within the root 1,500-line hard cap. Move code into a peer file before crossing it, and do not widen visibility to do so.

## Managed execution parent

The Config section `execution_workspace` holds `{ "parent": "/absolute/path" }`. `utils/config.rs` loads and saves it through the Config section API (`load_execution_workspace_settings`, `save_execution_workspace_settings`).

- Unset means `<data_dir>/flows/executions`.
- `app.rs` `start` reads the parent before the runtime starts. A relative value fails startup with `JobRecordPathInvalid`. The parent is created if missing and canonicalized once. A changed setting applies at the next startup.
- A created root's `managed_parent` is stored in its root record at takeoff. Later decisions use that recorded value, not the current setting.
- The only managed root is the exact direct child `<parent>/<execution_id>` (`managed_root`). Its canonical child path must not overlap the project root in either direction, and symlinks are refused.
- Destructive work on a managed root validates the recorded parent. A missing parent refuses destruction. A root without a recorded parent (legacy) is refused for destructive work with `JobRecordPathInvalid`.
- Discard and lost-workspace cleanup use `cleanup_execution_workspace`; normal release validates both the original child and its reserved cleanup sibling with the same canonical-child rule. Takeoff recovery of an incomplete directory uses `clear_incomplete_takeoff` under that rule. A fresh takeoff that fails at any step rolls back in `rollback_takeoff`: it removes the worktree registration and directory, releases the root record, and returns the generated phase ref to its previous target (deleting it if it was new), only while the ref still holds the takeoff's parent. Explicit, borrowed and Flow-owned roots keep their existing paths.

## Standing project root repair

- `WorkspaceIntent::repair_project_root` is the scoped repair of a standing project root.
- It updates only the `project_root` of an existing `Project`-sourced intent, and only when the stored raw string differs from the caller's canonical root. It does not load or validate the old path.
- An absent intent is created. A recorded-root intent, an equal root, and every other field are left unchanged.
- Callers hold the owning serialization lock. The My Day ensure holds `SYSTEM_TASK_LOCK`.
- Use it only for standing project roots. Other intent writes use `save` or `ensure`.

## Gotchas

- **jj-lib 0.47.1 API names.** The pinned version uses `tree.tree_ids_and_labels()` for tree comparison and requires `tx.repo_mut().rebase_descendants().await` before `tx.commit(...)` — skipping the rebase leaves descendant rewrites unsettled in the op log.
- **gix committer identity.** Ref creation via `repo.reference(...)` requires a committer name and email. `publish_staged_ref` sets `gix::config::tree::Committer::NAME` and `Committer::EMAIL` from `UserSettings` through `config_snapshot_mut().set_value(...)` before the reference call. gix's config snapshot is in-memory only, so `.git/config` is never written.
- **PreviousValue::MustNotExist.** The ref is create-only; passing anything else would permit overwriting an existing branch.
- **Atomic Parquet write.** `JobRecordStore::land` writes to a `.tmp` file with `create_new(true)`, calls `sync_all`, renames onto the final path, then inserts or updates the row with `landing_marker = 1`. A retry reuses an existing file and completes the marker; the marker alone does not mean the ceremony is done.
- **Unchanged checkpoint.** If `tree.tree_ids_and_labels() == parent.tree().tree_ids_and_labels()`, no commit is written and the parent identity is returned. The `workspace_checkpoints` row is still overwritten with the parent identity.
- **Discard follows the decision.** The worker records `work: None` and removes the execution workspace and checkpoint for a Discarded decision. An aborted ticket-stage flow can instead be Accepted when its gate opens.
- **Release is gated and idempotent.** Release refuses an incomplete landing, validates the frozen result, and requires controller acknowledgement for delegated work. It removes local artifacts safely on retry; the completed landing row remains.
- **Sparse patterns include .gitignore ancestors.** With a non-empty scope, `takeoff_async` adds the root `.gitignore` and every scope ancestor's `.gitignore` to the sparse set so the snapshot honors the project's own ignore rules.
- **Scope narrowing.** `RootStore::ensure_narrower(recorded, requested)` rejects a request wider than the recorded scope, including an empty request against a non-empty recorded scope. When the recorded scope is empty (a `FreshCheckout` root), any requested scope is accepted — the check only constrains a `RecordedRoot`.
- **Symlinks are tracked.** `SnapshotOptions::start_tracking_matcher` is `EverythingMatcher` so symlinks become entries in the checkpoint tree.

## Related

- [Workspace lifecycle](../../../../../docs/engineering/architecture/workspace-lifecycle.md)
- [Landing ceremony](../../../../../docs/engineering/architecture/landing-ceremony.md)
- [Workspace commit-back](../../../../../docs/engineering/architecture/workspace-commit-back.md)
- [jj shared Git store](../../../../../docs/engineering/concepts/jj-shared-git-store.md)
- [App-owned checkpoints](../../../../../docs/engineering/concepts/app-owned-checkpoints.md)
- [Workspace root and scope](../../../../../docs/engineering/concepts/workspace-root-and-scope.md)
- [Job records](../../../../../docs/engineering/concepts/job-records.md)

## Engineering context lookup

For cross-cutting repository knowledge, see `docs/engineering/`. This AGENTS.md file remains the authority for local rules in this scope; the engineering docs are supporting context and must not override it.
