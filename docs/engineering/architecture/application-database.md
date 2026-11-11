---
title: Application Database
description: Shared SQLite storage in yach.db, with owner-local migrations, a path-keyed connection cache, and startup and shutdown maintenance.
type: architecture
updated: 2026-11-10
references:
  - pkg/src/utils/database.rs
  - pkg/src/utils/queries/0001_tasks.sql
  - pkg/src/ticket/queries/0002_permission_sets.sql
  - pkg/src/ticket/queries/0003_session_tracker.sql
  - pkg/src/ticket/queries/0004_flow_completion.sql
  - pkg/src/project/workspace/queries/0005_job_records.sql
  - pkg/src/project/workspace/queries/0006_workspace_roots.sql
  - pkg/src/project/workspace/queries/0007_job_record_root_scope.sql
  - pkg/src/project/workspace/queries/0008_workspace_intent_identity.sql
  - pkg/src/project/workspace/queries/0009_workspace_checkpoints.sql
  - pkg/src/backend.rs
---

Yach keeps one SQLite database per configuration directory, `<config_dir>/yach.db`, shared by every Yach-owned domain through a path-keyed cache. The Aves database helpers (`connect_database`, `MigrationRunner`, `maintain_database`) are reused unchanged.

## Migration queue

`pkg/src/utils/database.rs` holds an ordered `MIGRATIONS` array tracked in the `__yach_migrations` table. Versions are appended, never edited after release; owners add new tables as new versions.

| Version | Name | Owner | Source |
|---|---|---|---|
| 1 | `tasks` | `utils` | `utils/queries/0001_tasks.sql` |
| 2 | `permission_sets` | `readiness` | `readiness/queries/0002_permission_sets.sql` |
| 3 | `session_tracker` | `readiness` | `readiness/queries/0003_session_tracker.sql` |
| 4 | `flow_completion` | `readiness` | `readiness/queries/0004_flow_completion.sql` |
| 5 | `job_records` | `workspace` | `workspace/queries/0005_job_records.sql` (also creates `workspace_intents`) |
| 6 | `workspace_roots` | `workspace` | `workspace/queries/0006_workspace_roots.sql` |
| 7 | `job_record_root_scope` | `workspace` | `workspace/queries/0007_job_record_root_scope.sql` (adds columns to `job_records`) |
| 8 | `workspace_intent_identity` | `workspace` | `workspace/queries/0008_workspace_intent_identity.sql` (adds columns to `workspace_intents`) |
| 9 | `workspace_checkpoints` | `workspace` | `workspace/queries/0009_workspace_checkpoints.sql` |

Each SQL asset is loaded via `include_str!` into a module-level `const` at its owner and assembled into the queue in `utils/database.rs`. Readiness and workspace import their constants through crate-root re-exports (`readiness::{PERMISSION_SETS_SQL, SESSION_TRACKER_SQL, FLOW_COMPLETION_SQL}`, `workspace::{JOB_RECORDS_SQL, WORKSPACE_ROOTS_SQL, JOB_RECORD_ROOT_SCOPE_SQL, WORKSPACE_INTENT_IDENTITY_SQL, CHECKPOINTS_SQL}`).

## Owner-local SQL pattern

Production SQL lives in owner-local `queries/*.sql` assets bound to named module-level constants with `include_str!`. Call sites use those constants. Test-only setup and fixture SQL may be inline. Aves's `MigrationRunner` applies versions in order and skips versions already recorded in `__yach_migrations`.

## Maintenance

`pkg/src/backend.rs::YachBackend::new` calls `maintain_database` (best-effort WAL and free-space reclaim, non-blocking on failure) before `apply_all_migrations`. `YachBackend::shutdown` calls `maintain_database` again after `runtime.shutdown`. Failures during startup migration are typed errors; failures during maintenance are logged warnings that defer the work.

## Concurrency

`open_local_db` opens the database with `DatabaseConcurrency::MultiProcessWal` in production and `DatabaseConcurrency::SingleProcess` under `cfg(test)`. The path-keyed `LOCAL_DATABASES` cache reuses one `Database` handle per configuration directory; tests additionally prune entries whose parent directory no longer exists.
