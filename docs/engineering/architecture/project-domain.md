---
title: Project Domain
description: Bus domain owning user-handed-over Git projects, offline JSON-Schema slots, two-layer canvas scripts and the workspace intent, roots, checkpoints and Parquet landing records that back commit-back.
type: architecture
updated: 2026-11-20
references:
  - pkg/hades/src/project/domain.rs
  - pkg/hades/src/project/handle.rs
  - pkg/hades/src/project/messages.rs
  - pkg/hades/src/project/types.rs
  - pkg/hades/src/project/actor.rs
  - pkg/hades/src/project/mod.rs
  - pkg/hades/src/project/scripts.rs
  - pkg/hades/src/project/stage_review.rs
  - pkg/hades/src/project/delegation/mod.rs
  - pkg/hades/src/project/delegation/store.rs
  - pkg/hades/src/project/delegation/results.rs
  - pkg/hades/src/project/delegation_ops.rs
  - pkg/hades/src/project/canvas/mod.rs
  - pkg/hades/src/project/canvas/version.rs
  - pkg/hades/src/project/canvas/engine.rs
  - pkg/migrations/0014_canvas_scripts.sql
  - pkg/hades/src/project/queries/write_canvas_scripts.sql
  - pkg/hades/src/project/queries/read_canvas_scripts.sql
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/jj.rs
  - pkg/hades/src/project/workspace/git_link.rs
  - pkg/hades/src/project/workspace/record.rs
  - pkg/hades/src/project/workspace/commit_back.rs
  - pkg/hades/src/project/workspace/roots.rs
  - pkg/hades/src/project/workspace/intent.rs
  - pkg/hades/src/project/workspace/AGENTS.md
  - pkg/migrations/0067_gate_quorum.sql
  - pkg/migrations/0072_project_logo.sql
  - pkg/hades/src/project/local_binding.rs
  - pkg/hades/src/project/canvas_context.rs
---

Project is the Yach bus domain for a user-handed-over Git repository and the per-project metadata that flows, gates and canvases read. It owns the project record, the offline JSON-Schema slot catalogue, the permission-set catalogue, the two-layer canvas script store (global defaults and project overrides), and the workspace intent, root, checkpoint and Parquet landing artefacts that feed commit-back.

## Concerns

Four concerns live in the domain folder and share one actor and one database:

- **Project record** — `id`, `name`, `root_path`, `created_at`. The `root_path` is the single canonical path the user explicitly handed over; it is validated, never searched.
- **Slot and permission catalogues** — `ProjectSlotDefinition { name, schema }` validated offline with `jsonschema::options().offline().build(...)` and `ProjectPermissionSet { id, name, created_at }`. Both are project-scoped.
- **Canvas scripts** — `ProjectCanvasScripts` with four tabs (`flows`, `river`, `context`, `terrain`), each a page and optional flyover. Two layers, stored in one `project_canvas_scripts` table keyed by `owner_key`: empty string for global defaults, project id for project overrides. `read_canvas_scripts.sql` resolves by `WHERE owner_key IN (?1, '') ORDER BY CASE WHEN owner_key = ?1 THEN 0 ELSE 1 END LIMIT 1`, so a project row wins when present and the global row is the fallback. `UploadTicketCanvasScripts` captures the ticket's slot values through Ticket's typed `capture_ticket_values` call for representative checking, but writes to the **project layer** — there is no ticket-level script store. A missing flyover falls back to its page script; missing everything yields `ResolvedCanvasScript::NoScript`.
- **Workspace evidence** — `WorkspaceIntent`, `RootStore`, checkpoint rows, `JobRecordStore` Parquet landing, and the commit-back seam. Implementation is in `pkg/hades/src/project/workspace/`. The archive directory is `<config_dir>/work/<execution_id>`; the `execution_root` itself is Aves-owned and passed through `FlowAppHookContext`.
- **Delegated stages** — the delegation journal, the controller-side materialization of a returned execution, and the borrowed review roots. Implementation is in `pkg/hades/src/project/delegation/`, `pkg/hades/src/project/stage_review.rs`, and `pkg/hades/src/project/delegation_ops.rs`.

## Public vs privileged operations

`ProjectSudoService` is generated from `messages::ProjectRequestPayload`. The authoritative public/privileged boundary is each variant's own attributes on that enum: a variant with `#[operation(...)]` is public, and a variant with `#[privileged(reason = "...")]` plus `#[serde(skip)]` is internal — reachable only through the generated sudo-service mapping from a sibling domain, and never RPC-exposed. Read that enum for the complete set rather than a list restated here.

Selected examples, **not an exhaustive inventory**:

- **Public** — project records (`createProject`, `registerKnownProject`, `renameProject`, `listProjects`, `getProject`, `listProjectTickets`), machine pairing and certificates (`readPairingBundle`, `applyMachineUnbinding`, `applyRotatedCertificates`), delegation and transfer (`fetchRepositoryPack`, `delegateFlow`, `readDelegation`, `acknowledgeDelegationResult`, `interruptDelegation`, `landDelegation`), project routines (`attachProjectRoutine`, `adoptProjectRoutine`, `listProjectRoutines`), execution records (`listExecutionRecords`, `openExecutionRecord`, `listDelegatedExecutionRecords`, `openDelegatedExecutionRecord`), project history and canvas context (`readProjectGitHistory`, `getProjectCanvasContext`, `compareProjectTicketRef`, `readProjectDirtyCount`, `compareProjectUserCopy`), slots and permission sets, and the canvas script store.
- **Privileged** — `ValidateProjectRoot`, `SaveWorkspaceIntent`, `SetWorkspaceCancelMode`, `CommitBackStage`, `PrepareStageReviewWorkspace`, `ReadStageLanding`, `ReadWorkLocation`, `ResolveTicketCommit`, `ReadLandingColumns`, `ReadCurrentScripts`, `CheckRecordDependency`, plus the delegation operations `LaunchDelegatedStage`, `LandDelegatedStage`, `InterruptDelegatedStage`, `ReadDelegationReview`, and `ReadDelegationForFlow`.

The privileged surface is where Ticket writes per-run workspace state and reads back durable landing evidence. Public operations are not workspace-free: a delegated launch and a delegation landing can create workspace effects on the executor, and those operations carry their own authorization and validation — the requester or controller must equal `AuthProjection.issuer`, and the delegation must match its frozen grant. What the privileged surface adds is Ticket's *internal* per-run intent and landing authority, which no public caller can exercise.

`SaveWorkspaceIntent` carries an `if_absent` flag. With it set, the intent is created only when absent — the atomic insert never replaces an existing row — and the retained row is checked against the requested project, owner, controller, and review parent; a mismatch is refused. This is how a controller holds its stage's original intent before a remote dispatch, and how a missing intent is repaired without disturbing a materialized one.

## Actor mailbox and capture spawn

The actor owns `mpsc::Receiver<ProjectRequest>`, `mpsc::Sender<ProjectBroadcast>`, a `ServiceReader<dyn TicketSudoService>`, and a `BusRpcContext`. One request path does not complete synchronously: `UploadTicketCanvasScripts` must capture the ticket's current slot values through Ticket's typed `capture_ticket_values` before the representative check can run.

`handle_message` recognises this variant, clones the `BusRpcContext` and `ServiceReader<dyn TicketSudoService>`, then **spawns** a capture task into a `JoinSet<(ProjectRequest, Capture)>` where `Capture = Result<(Ticket, BTreeMap<String, Value>), ProjectError>`. Inside the spawned task (`pkg/hades/src/project/actor.rs:622-644`): `dispatch_get_ticket` runs through the cloned context, validates project membership (`ticket.project_id == project_id`), then calls `capture_ticket_values` through the cloned service reader. The actor loop is free while these cross-domain calls complete. `run_actor` multiplexes with `tokio::select!` between the request channel and `captures.join_next()`, so new requests keep flowing while outstanding captures complete. The capture outcome is fed back through `finish_capture`, which runs the script upload and — only on success — sends `ProjectBroadcast::ProjectChanged`. This is the only request in the domain that spawns a parallel task; every other variant is handled inline in `handle_payload`.

The broadcast send is best-effort (the return is ignored with `let _ =`). Persistence is authoritative; the broadcast is a notification. An observer that misses the notification sees the new state on its next read.

## Cross-domain seams

- **Ticket** — `facade.reader::<dyn TicketSudoService>()` is taken at construction and stored on the actor. Project calls the typed operations `list_project_ticket_ids`, `dispatch_get_ticket`, and `capture_ticket_values`. The workspace hook also receives the same reader via `hook.set_ticket_reader(tickets.clone())` and uses its typed `capture_landing` call to collect ticket values, project scripts and slot schemas at landing time.
- **Workspace hook** — `Arc<YachWorkspaceHook>` is taken from `facade.input` at construction. The hook implements Aves's `FlowAppWorkspaceHook` and is the boundary where Flow's lifecycle drives Project's takeoff, checkpoint, restore, landing and release_artifacts. Project owns the config directory and jj `UserSettings` the hook reads.

## Borrowed roots and delegated stages

A reviewer — an agent review flow — works in the stage's own root, borrowed rather than copied. Sonya reconciliation no longer launches a session in that root; it is a brief delivered into Sonya's conversation (see [Ticket–Discuss integration](ticket-discuss-integration.md)). The borrow is durable: a gate-review workspace intent records the review parent (project, stage flow, stage execution, root id), and the takeoff hook returns that root instead of creating a workspace.

For a stage that ran on another machine, `PrepareStageReviewWorkspace` resolves the delegation by execution id and requires the fetched result to be `done`. It then validates the frozen terminal evidence — flow id, execution id, and every lifecycle correlation must match the requested stage run — and imports the result commit as **objects only, without publishing a ref**: into the bound project when it has a local root (`GitCommit` intent source), otherwise into the transfer store (`TransferCommit`). The delegation's existing columns carry the local materialization phase (`absent` → `prepared` → `ready`) and the ready root id; the result effect stays `pending`/`done` and is not repurposed. A `ready` root is reused exactly as it is, so reviewer edits are never reset.

## Project logo and read checks

**Logo.** The logo is a machine-local fact stored in `project_local_bindings.logo_path` (migration `0072`). The privileged `setProjectLogo { project_id, logo_path }` resolves the one explicitly chosen absolute file, including symlinks and paths outside the project. It accepts static PNG, JPEG, GIF and WebP, reusing Profile's bounded regular-file read and image normalization to write a PNG in the configuration directory before storing that path. The resolved file is opened without following a replacement symlink. Profile itself remains limited to PNG and JPEG. Refusal leaves the previous selection intact; `None` clears it. The native single-file chooser does not scan directories, and cancel makes no change.

**Load.** The masthead (`dashboard/masthead.rs`) reads the config-owned copy through `confined_logo` on refresh; it never rereads the selected source. Existing paths under the bound project root remain readable without importing or scanning them. The confined walk refuses symlinks, requires a regular file, caps bytes, and decodes one bounded frame. Missing, unsafe or undecodable images fall back to the monogram.

**`readProjectChecks { project_id }`** returns `ProjectChecksRead { readiness, pushers, branch, comparison_base }`, assembled in `canvas_context.rs`. Each check is derived from its own source, not from the canvas context's hard-coded values:

- **Project root, comparison base, machine:** local-root validation, the persisted base, and a successful `readMachineStatus`.
- **Network:** `Available` only when the Machine peer input exists, the native peer connectivity gate is on, and the published transport carries a gossip handle. This shows only that this machine's transport is up. It never implies peer reachability or internet access.
- **Pusher:** from the project's linked publishing profiles. `Unavailable` when the read fails, a profile is unavailable, or its facts do not match. `NotChosen` only when the read succeeded and no profile is linked. Otherwise `Available`. This is configuration only; credentials are not checked.
- **Branch:** `checked_out_branch`, read only when the root is available. The comparison base is returned separately and is never shown as the branch.

**Handler layout.** `project/actor.rs` holds the actor loop and the request router. Operation bodies are `impl Actor` methods in sibling files, for example `local_binding.rs` (logo) and `canvas_context.rs` (read checks).

## Terminal does not mean landed

`ReadStageLanding` returns `ProjectLandingState::Landed { landing }`, `NotLanded { reason }`, or `Unavailable`. The `reason` is `Option<String>`; it is populated only when the read path knows why the state is not `Landed` and is `None` when the read path cannot say. A Flow reaching a terminal status does not produce a `Landed` state — `landing` runs after the durable terminal snapshot, writes the Parquet record, and archives the workspace. The archive is physically created before or alongside the Parquet record; the durable `Landed` record and index row are required before commit-back will serve it, even if the archive directory already exists on disk. `CommitBackStage` rejects any execution whose state is not `Landed` with `CommitBackReleased`. Ticket must distinguish "Flow finished" from "evidence is durable and replayable" through this call; the two are not the same event.

## River joins gate evidence by exact match

The project's change map joins gate evidence to its landings by **exact matching**, never by proximity: an opening is matched only when its ticket id and stage number equal the landing's, its execution id resolves, and the landing's commit matches that execution's landed work. The matched opening carries the counted votes frozen with the quorum proof — policy revision, per-rule counts, and the counted vote ids — and a matching approval decision is the fallback when no opening matches. A landing with no matching evidence says so explicitly rather than implying a decision.

## No mutation of the project's Git working state

- The project's worktree, index, HEAD and Git config are never mutated. The one exception is an admin entry under `.git/worktrees/` added by a fresh takeoff's linked-worktree registration; see [takeoff, landing and the linked worktree](../concepts/takeoff-landing-jj-git-worktrees.md). Commit-back writes only Git objects and creates refs of the form `yach/<ticket>/<stage>` with `PreviousValue::MustNotExist` into the project's `.git` via jj-lib's external-git backend.
- Reading is allowed: `takeoff_inner` reads the project's HEAD commit via `git_head(&path)` for the initial parent commit, and `read_work_location` reads the origin fetch URL via `repo.try_find_remote("origin")`. These are read-only Git operations.
- `HandedOverProjectRoot::validate` canonicalizes only the supplied path and opens it with `gix::open`; it never searches parent directories. Absence of a Git repository is `ProjectError::NotGitRepository`, not a fallback.
- Workspace evidence under the configuration directory (intent rows, root records, checkpoint rows, Parquet records in `job_records/`, landing archives under `work/`) is Yach-owned and is mutated by the domain.

## Broadcasts

`ProjectBroadcast` exposes four events: `ProjectCreated`, `ProjectRenamed`, `ProjectChanged` (emitted after successful slot, permission-set, project-canvas and ticket-canvas uploads), and `GlobalCanvasChanged` (emitted after `uploadGlobalCanvasScripts`). The capture task path does not emit broadcasts until `finish_capture` succeeds. Broadcast sends are best-effort — a dropped send does not roll back the persisted state.

## Related

- [Workspace lifecycle](workspace-lifecycle.md) — intent-driven takeoff, checkpoint, restore, landing and release_artifacts.
- [Workspace commit-back](workspace-commit-back.md) — validation, staging and create-only ref publication.
- [Flow workspace hook](flow-workspace-hook.md) — Aves's `FlowAppWorkspaceHook` trait and Yach's answers.
- [jj shared Git store](../concepts/jj-shared-git-store.md) — how execution workspaces attach to the project's Git store.
- [Takeoff, landing and the linked worktree](../concepts/takeoff-landing-jj-git-worktrees.md) — fresh takeoff registration, release and discard.
- [App-owned checkpoints](../concepts/app-owned-checkpoints.md) — why Flow stores no checkpoint of its own when an intent exists.
- [Job records](../concepts/job-records.md) — the Parquet v6 record Project lands for each archived execution.
- [Permission sets](../concepts/permission-sets.md) — project-local capability definitions.
- [Project sharing](project-sharing.md) — collective binding, shared stories and received-story pins.
