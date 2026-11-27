# Task Domain Rules

This folder holds the Task bus domain: project-defined task schemas, predefined task lists, and each ticket stage's pinned task plan with its tasks and dependencies. Architecture is in [the Task domain page](../../../../docs/engineering/architecture/tasks-domain.md).

## Rules

- Bus identity is `ticket_tasks` (`TaskDomain`, `TaskRequestPayload` → `TaskResponse`, errors `TaskError`). Its broadcasts are `TaskBroadcast::TasksChanged` (a ticket's tasks) and `TaskBroadcast::SchemasChanged` (a task schema, task list or schema attachment), relayed as `YachBroadcast::Task`.
- Every operation is public. The domain has no sudo service and no `#[privileged]` operations. Its routes are local MCP only: `remote_operations()` in `app.rs` returns no operations for `task`.
- `TaskFieldKind::Workbooks` holds a list of workbook ids. `getStageTask` reads the task and its phase's `globalWorkbooks` (from the stage's pinned definition in `ticket_stages`, read-only) on the actor's mailbox, then resolves off it in a spawned task: dynamic tasks resolve global and project workbooks through Project's `resolveWorkbooks` and the ticket workbook through Documents' `resolveTicketWorkbook`; list tasks resolve global workbooks only. A resolution failure returns the task without that text; it is never an error.
- Tasks never gate anything. No gate, publication, or landing decision may read task progress, and `setTaskProgress` only communicates state.
- The seam helpers in `seam.rs` (`attach_stage_tasks`, `take_stage_tasks`, `restore_stage_tasks`, `detach_stage_tasks`, `reset_stage_tasks`) are the writers Ticket uses for `todo_stage_plans`. They run on the caller's transaction and make no bus calls. Ticket calls the seam helpers directly. Workshop uses only the `StageTaskSetup` value and the public `checkTaskSetupEligibility` operation, never the seam. Do not wrap the seam in another bus operation.
- The user-domain adoption reset (`user/queries/adoption_reset.sql`) also deletes task rows. It is the only writer outside this domain and the Ticket seam calls.
- Any code path that deletes `ticket_stages` rows must call `detach_stage_tasks` (or `take_stage_tasks`) in the same transaction first. Do not rely on foreign-key cascades.
- Ticket owns `ticket_stages`; Task owns only its own tables. Task never edits stage rows.
- SQL lives in `queries/` as `include_str!` constants. Prefixes: `seam_` for transaction helpers used by Ticket and Workshop, `catalog_` for schemas and lists, `runtime_` for the actor's own reads and writes. Migration SQL stays in `pkg/migrations/`.
- Payload fields typed `BTreeMap<String, Value>` go through the `TaskPayload` alias in `messages.rs`. The `bus_requests` attribute does not parse a comma inside an inline generic argument list.
- Backend user-facing text comes from `pkg/hades/src/labels/`; UI text belongs to Zeus. Do not add inline display strings.
- Tests for the actor live in `actor/tests.rs`. Tests in other domains build the un-exported types from JSON fixtures; do not add test-only re-exports.
- Run the tests with `direnv exec . make test`. The Makefile `test` target takes no selector, so a filtered run such as `task::actor::tests` is not available through make; run the full target.
