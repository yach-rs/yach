---
title: Application Database
description: Shared SQLite storage in yach.db, with owner-local migrations, a path-keyed connection cache, and startup and shutdown maintenance.
type: architecture
updated: 2026-12-06
references:
  - pkg/poseidon/src/desktop/application.rs
  - pkg/hades/src/utils/database.rs
  - pkg/hades/src/utils/migrations.rs
  - pkg/migrations/0085_sonya_scope_sessions.sql
  - pkg/migrations/0086_ticket_reconciliation_briefs.sql
  - pkg/migrations/0094_todo_domain.sql
  - pkg/migrations/0001_tasks.sql
  - pkg/migrations/0002_permission_sets.sql
  - pkg/migrations/0129_permission_sets.sql
  - pkg/migrations/0130_drop_legacy_permissions.sql
  - pkg/migrations/0003_session_tracker.sql
  - pkg/migrations/0004_flow_completion.sql
  - pkg/migrations/0005_job_records.sql
  - pkg/migrations/0006_workspace_roots.sql
  - pkg/migrations/0007_job_record_root_scope.sql
  - pkg/migrations/0008_workspace_intent_identity.sql
  - pkg/migrations/0009_workspace_checkpoints.sql
  - pkg/hades/src/app.rs
---

Yach keeps one SQLite database per data directory, `<data_dir>/yach.db`, shared by every Yach-owned domain through a path-keyed cache. See the [desktop storage defaults](../../../pkg/poseidon/AGENTS.md#configuration-and-logs). Configuration (Config sections) stays under the configuration root. Built-in agent repositories live under `<data_dir>/agents`, outside the cache root. The Aves database helpers (`connect_database`, `MigrationRunner`, `maintain_database`) are reused unchanged.

## Migration queue

`pkg/hades/src/utils/migrations.rs` holds an ordered `MIGRATIONS` array tracked in the `__yach_migrations` table. Versions are appended, never edited after release; owners add new tables as new versions.

| Version | Name | Owner | Source |
|---|---|---|---|
| 1 | `tasks` | `utils` | `pkg/migrations/0001_tasks.sql` |
| 2 | `permission_sets` (historical; dropped by `0130_drop_legacy_permissions.sql`) | `ticket` | `pkg/migrations/0002_permission_sets.sql` |
| 3 | `session_tracker` | `ticket` | `pkg/migrations/0003_session_tracker.sql` |
| 4 | `flow_completion` | `ticket` | `pkg/migrations/0004_flow_completion.sql` |
| 5 | `job_records` | `project/workspace` | `pkg/migrations/0005_job_records.sql` (also creates `workspace_intents`) |
| 6 | `workspace_roots` | `project/workspace` | `pkg/migrations/0006_workspace_roots.sql` |
| 7 | `job_record_root_scope` | `project/workspace` | `pkg/migrations/0007_job_record_root_scope.sql` (adds columns to `job_records`) |
| 8 | `workspace_intent_identity` | `project/workspace` | `pkg/migrations/0008_workspace_intent_identity.sql` (adds columns to `workspace_intents`) |
| 9 | `workspace_checkpoints` | `project/workspace` | `pkg/migrations/0009_workspace_checkpoints.sql` |
| 84 | `gate_instances_conversation` | `gate` | `pkg/migrations/0084_gate_instances_conversation.sql` |
| 85 | `sonya_scope_sessions` | `project` | `pkg/migrations/0085_sonya_scope_sessions.sql` (Sonya conversation associations; current scopes are application and project) |
| 86 | `ticket_reconciliation_briefs` | `ticket` | `pkg/migrations/0086_ticket_reconciliation_briefs.sql` (replaces `ticket_reconciliation_sessions`) |
| 94 | `todo_domain` | `todo` | `pkg/migrations/0094_todo_domain.sql` (todo schemas, lists, stage plans, todos, dependencies) |

Versions 10–83 are not listed here; the queue in `pkg/hades/src/utils/migrations.rs` is the full list.

Every numbered migration is a file in `pkg/migrations/NNNN_name.sql`, loaded with `include_str!` in `pkg/hades/src/utils/migrations.rs`, which assembles the queue. Migration SQL does not live in owner `queries/` folders.

## Owner-local SQL pattern

Production SQL lives in owner-local `queries/*.sql` assets bound to named module-level constants with `include_str!`. Call sites use those constants. Test-only setup and fixture SQL may be inline. Aves's `MigrationRunner` applies versions in order and skips versions already recorded in `__yach_migrations`.

## Maintenance

`pkg/hades/src/app.rs::YachBackend::new` calls `maintain_database` (best-effort WAL and free-space reclaim, non-blocking on failure) before `apply_all_migrations`. `YachBackend::shutdown` calls `maintain_database` again after `runtime.shutdown`. Failures during startup migration are typed errors; failures during maintenance are logged warnings that defer the work.

## Concurrency

`open_local_db` opens the database with `DatabaseConcurrency::MultiProcessWal` in production and `DatabaseConcurrency::SingleProcess` under `cfg(test)`. The path-keyed `LOCAL_DATABASES` cache reuses one `Database` handle per data directory; tests additionally prune entries whose parent directory no longer exists.
