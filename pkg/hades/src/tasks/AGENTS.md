# Task Domain Rules

This folder holds the Task bus domain: global task schemas, predefined task lists, and each ticket stage's pinned task plan with its tasks and dependencies. Projects use schemas through phase sets. Architecture is in [the Task domain page](../../../../docs/engineering/architecture/tasks-domain.md).

## Rules

- Bus identity is `ticket_tasks` (`TaskDomain`, `TaskRequestPayload` → `TaskResponse`, errors `TaskError`). Its broadcasts are `TaskBroadcast::TasksChanged` (a ticket's tasks) and `TaskBroadcast::SchemasChanged` (a task schema or task list), relayed as `YachBroadcast::Task`.
- Every operation is public except the two capture-designation operations, `SetTaskSchemaCaptureField` and `ListTaskSchemaCaptureFields`. Those are `#[privileged]`, `#[serde(skip)]`, and exposed through `TaskSudoService`; no agent wire form exists. Capture designation is never read through an agent-readable projection. Routes are local MCP only: `remote_operations()` in `app.rs` returns no operations for `task`.
- `AttributedCompletion` is `#[serde(skip)]` and built only by `capture_ingress.rs` from the verified caller identity. Never accept completer identity from a request payload.
- Completion capture is a best-effort edge: `set_task_progress_attributed` queues a capture only on a real transition to `Completed`, after the ordinary write and broadcast. Failures are tracing-only and never change the task response. Capture is a separate tree input: a successful capture can change the landed tree, but no decision reads it, and a failed or missing capture never blocks landing.
- `TaskFieldKind::Workbooks` holds a list of workbook ids. `getStageTask` reads the task and its phase's `globalWorkbooks` (from the stage's pinned definition in `ticket_stages`, read-only) on the actor's mailbox, then resolves off it in a spawned task: dynamic tasks resolve global and project workbooks through Project's `resolveWorkbooks` and the ticket workbook through Documents' `resolveTicketWorkbook`; list tasks resolve global workbooks only. A resolution failure returns the task without that text; it is never an error.
- Tasks never gate anything. No gate, publication, or landing decision may read task progress. `setTaskProgress` communicates state; its Completed edge additionally requests the best-effort capture above.
- The seam helpers in `seam.rs` (`attach_stage_tasks`, `take_stage_tasks`, `restore_stage_tasks`, `detach_stage_tasks`, `reset_stage_tasks`) are the writers Ticket uses for `todo_stage_plans`. They run on the caller's transaction and make no bus calls. Ticket calls the seam helpers directly. Workshop uses only the `StageTaskSetup` value and the public `checkTaskSetupEligibility` operation, never the seam. Do not wrap the seam in another bus operation.
- The user-domain adoption reset (`user/queries/adoption_reset.sql`) also deletes task rows. It is the only writer outside this domain and the Ticket seam calls.
- Any code path that deletes `ticket_stages` rows must call `detach_stage_tasks` (or `take_stage_tasks`) in the same transaction first. Do not rely on foreign-key cascades.
- Ticket owns `ticket_stages`; Task owns only its own tables. Task never edits stage rows.
- SQL lives in `queries/` as `include_str!` constants. Prefixes: `seam_` for transaction helpers used by Ticket and Workshop, `catalog_` for schemas and lists, `runtime_` for the actor's own reads and writes. Migration SQL stays in `pkg/migrations/`.
- Payload fields typed `BTreeMap<String, Value>` go through the `TaskPayload` alias in `messages.rs`. The `bus_requests` attribute does not parse a comma inside an inline generic argument list.
- Backend user-facing text comes from `pkg/hades/src/labels/`; UI text belongs to Zeus. Do not add inline display strings.
- Tests for the actor live in `actor/tests.rs`. Tests in other domains build the un-exported types from JSON fixtures; do not add test-only re-exports.
- Run the tests with `direnv exec . make test`. The Makefile `test` target takes no selector, so a filtered run such as `task::actor::tests` is not available through make; run the full target.
