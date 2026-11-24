# Todo Domain Rules

This folder holds the Todo bus domain: project-defined todo schemas, predefined todo lists, and each ticket stage's pinned todo plan with its todos and dependencies. Architecture is in [the Todo domain page](../../../../docs/engineering/architecture/todo-domain.md).

## Rules

- Bus identity is `todo` (`TodoDomain`, `TodoRequestPayload` → `TodoResponse`, errors `TodoError`). Its only broadcast is `TodoBroadcast::TodosChanged`, relayed as `YachBroadcast::Todo`.
- Every operation is public. The domain has no sudo service and no `#[privileged]` operations. Its routes are local MCP only: `remote_operations()` in `app.rs` returns no operations for `todo`.
- Todos never gate anything. No gate, publication, or landing decision may read todo progress, and `setTodoProgress` only communicates state.
- The seam helpers in `seam.rs` (`attach_stage_todos`, `take_stage_todos`, `restore_stage_todos`, `detach_stage_todos`, `reset_stage_todos`) are the writers Ticket uses for `todo_stage_plans`. They run on the caller's transaction and make no bus calls. Ticket calls the seam helpers directly. Workshop uses only the `StageTodoSetup` value and the public `checkTodoSetupEligibility` operation, never the seam. Do not wrap the seam in another bus operation.
- The user-domain adoption reset (`user/queries/adoption_reset.sql`) also deletes todo rows. It is the only writer outside this domain and the Ticket seam calls.
- Any code path that deletes `ticket_stages` rows must call `detach_stage_todos` (or `take_stage_todos`) in the same transaction first. Do not rely on foreign-key cascades.
- Ticket owns `ticket_stages`; Todo owns only its own tables. Todo never edits stage rows.
- SQL lives in `queries/` as `include_str!` constants. Prefixes: `seam_` for transaction helpers used by Ticket and Workshop, `catalog_` for schemas and lists, `runtime_` for the actor's own reads and writes. Migration SQL stays in `pkg/migrations/`.
- Payload fields typed `BTreeMap<String, Value>` go through the `TodoPayload` alias in `messages.rs`. The `bus_requests` attribute does not parse a comma inside an inline generic argument list.
- Backend user-facing text comes from `pkg/hades/src/labels/`; UI text belongs to Zeus. Do not add inline display strings.
- Tests for the actor live in `actor/tests.rs`. Tests in other domains build the un-exported types from JSON fixtures; do not add test-only re-exports.
- Run the tests with `direnv exec . make test`. The Makefile `test` target takes no selector, so a filtered run such as `todo::actor::tests` is not available through make; run the full target.
