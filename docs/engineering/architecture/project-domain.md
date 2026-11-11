---
title: Project Domain
description: Bus domain owning user-handed-over Git projects, offline JSON-Schema slots, two-layer canvas scripts and the workspace intent, roots, checkpoints and Parquet landing records that back commit-back.
type: architecture
updated: 2026-11-11
references:
  - pkg/src/project/domain.rs
  - pkg/src/project/handle.rs
  - pkg/src/project/messages.rs
  - pkg/src/project/types.rs
  - pkg/src/project/actor.rs
  - pkg/src/project/mod.rs
  - pkg/src/project/scripts.rs
  - pkg/src/project/canvas/mod.rs
  - pkg/src/project/canvas/version.rs
  - pkg/src/project/canvas/engine.rs
  - pkg/src/project/queries/0014_canvas_scripts.sql
  - pkg/src/project/queries/write_canvas_scripts.sql
  - pkg/src/project/queries/read_canvas_scripts.sql
  - pkg/src/project/workspace/hook.rs
  - pkg/src/project/workspace/jj.rs
  - pkg/src/project/workspace/record.rs
  - pkg/src/project/workspace/commit_back.rs
  - pkg/src/project/workspace/roots.rs
  - pkg/src/project/workspace/intent.rs
  - pkg/src/project/workspace/AGENTS.md
---

Project is the Yach bus domain for a user-handed-over Git repository and the per-project metadata that flows, gates and canvases read. It owns the project record, the offline JSON-Schema slot catalogue, the permission-set catalogue, the two-layer canvas script store (global defaults and project overrides), and the workspace intent, root, checkpoint and Parquet landing artefacts that feed commit-back.

## Concerns

Four concerns live in the domain folder and share one actor and one database:

- **Project record** — `id`, `name`, `root_path`, `created_at`. The `root_path` is the single canonical path the user explicitly handed over; it is validated, never searched.
- **Slot and permission catalogues** — `ProjectSlotDefinition { name, schema }` validated offline with `jsonschema::options().offline().build(...)` and `ProjectPermissionSet { id, name, created_at }`. Both are project-scoped.
- **Canvas scripts** — `ProjectCanvasScripts` with four tabs (`flows`, `river`, `context`, `terrain`), each a page and optional flyover. Two layers, stored in one `project_canvas_scripts` table keyed by `owner_key`: empty string for global defaults, project id for project overrides. `read_canvas_scripts.sql` resolves by `WHERE owner_key IN (?1, '') ORDER BY CASE WHEN owner_key = ?1 THEN 0 ELSE 1 END LIMIT 1`, so a project row wins when present and the global row is the fallback. `UploadTicketCanvasScripts` captures the ticket's slot values through Ticket's typed `capture_ticket_values` call for representative checking, but writes to the **project layer** — there is no ticket-level script store. A missing flyover falls back to its page script; missing everything yields `ResolvedCanvasScript::NoScript`.
- **Workspace evidence** — `WorkspaceIntent`, `RootStore`, checkpoint rows, `JobRecordStore` Parquet landing, and the commit-back seam. Implementation is in `pkg/src/project/workspace/`. The archive directory is `<config_dir>/work/<execution_id>`; the `execution_root` itself is Aves-owned and passed through `FlowAppHookContext`.

## Public vs privileged operations

`ProjectSudoService` is generated from `messages::ProjectRequestPayload`. Operations split in two:

- **Public** — `createProject`, `renameProject`, `listProjects`, `getProject`, `listProjectTickets`, `upsertProjectSlotDefinition`, `listProjectSlotDefinitions`, `defineProjectPermissionSet`, `listProjectPermissionSets`, `uploadGlobalCanvasScripts`, `uploadProjectCanvasScripts`, `uploadTicketCanvasScripts`, `resolveCanvasScript`.
- **Privileged** — `ValidateProjectRoot`, `SaveWorkspaceIntent`, `SetWorkspaceCancelMode`, `CommitBackStage`, `ReadStageLanding`, `ReadWorkLocation`, `ResolveTicketCommit`, `ReadLandingColumns`, `ReadCurrentScripts`, `CheckRecordDependency`. Each is marked `#[privileged(reason = "...")]` and `#[serde(skip)]`; they are reachable only through generated sudo-service mappings from sibling domains (primarily Ticket). They are not RPC-exposed.

The privileged surface is where Ticket writes per-run workspace state and reads back durable landing evidence. Public operations do not touch workspace state.

## Actor mailbox and capture spawn

The actor owns `mpsc::Receiver<ProjectRequest>`, `mpsc::Sender<ProjectBroadcast>`, a `ServiceReader<dyn TicketSudoService>`, and a `BusRpcContext`. One request path does not complete synchronously: `UploadTicketCanvasScripts` must capture the ticket's current slot values through Ticket's typed `capture_ticket_values` before the representative check can run.

`handle_message` recognises this variant, clones the `BusRpcContext` and `ServiceReader<dyn TicketSudoService>`, then **spawns** a capture task into a `JoinSet<(ProjectRequest, Capture)>` where `Capture = Result<(Ticket, BTreeMap<String, Value>), ProjectError>`. Inside the spawned task (`pkg/src/project/actor.rs:622-644`): `dispatch_get_ticket` runs through the cloned context, validates project membership (`ticket.project_id == project_id`), then calls `capture_ticket_values` through the cloned service reader. The actor loop is free while these cross-domain calls complete. `run_actor` multiplexes with `tokio::select!` between the request channel and `captures.join_next()`, so new requests keep flowing while outstanding captures complete. The capture outcome is fed back through `finish_capture`, which runs the script upload and — only on success — sends `ProjectBroadcast::ProjectChanged`. This is the only request in the domain that spawns a parallel task; every other variant is handled inline in `handle_payload`.

The broadcast send is best-effort (the return is ignored with `let _ =`). Persistence is authoritative; the broadcast is a notification. An observer that misses the notification sees the new state on its next read.

## Cross-domain seams

- **Ticket** — `facade.reader::<dyn TicketSudoService>()` is taken at construction and stored on the actor. Project calls the typed operations `list_project_ticket_ids`, `dispatch_get_ticket`, and `capture_ticket_values`. The workspace hook also receives the same reader via `hook.set_ticket_reader(tickets.clone())` and uses its typed `capture_landing` call to collect ticket values, project scripts and slot schemas at landing time.
- **Workspace hook** — `Arc<YachWorkspaceHook>` is taken from `facade.input` at construction. The hook implements Aves's `FlowAppWorkspaceHook` and is the boundary where Flow's lifecycle drives Project's takeoff, checkpoint, restore, landing and release_artifacts. Project owns the config directory and jj `UserSettings` the hook reads.

## Terminal does not mean landed

`ReadStageLanding` returns `ProjectLandingState::Landed { landing }`, `NotLanded { reason }`, or `Unavailable`. The `reason` is `Option<String>`; it is populated only when the read path knows why the state is not `Landed` and is `None` when the read path cannot say. A Flow reaching a terminal status does not produce a `Landed` state — `landing` runs after the durable terminal snapshot, writes the Parquet record, and archives the workspace. The archive is physically created before or alongside the Parquet record; the durable `Landed` record and index row are required before commit-back will serve it, even if the archive directory already exists on disk. `CommitBackStage` rejects any execution whose state is not `Landed` with `CommitBackReleased`. Ticket must distinguish "Flow finished" from "evidence is durable and replayable" through this call; the two are not the same event.

## No mutation of the project's Git working state

- The project's worktree, index, HEAD and Git config are never mutated. Commit-back writes only Git objects and creates refs of the form `yach/<ticket>/<stage>` with `PreviousValue::MustNotExist` into the project's `.git` via jj-lib's external-git backend.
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
- [App-owned checkpoints](../concepts/app-owned-checkpoints.md) — why Flow stores no checkpoint of its own when an intent exists.
- [Job records](../concepts/job-records.md) — the Parquet v5 record Project lands for each archived execution.
- [Permission sets](../concepts/permission-sets.md) — project-local capability definitions.
