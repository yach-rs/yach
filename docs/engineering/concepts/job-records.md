---
title: Job Records
description: Self-describing Parquet records and database index rows for landed executions, including work identity, commit-back, and retention.
type: concept
updated: 2026-11-10
references:
  - pkg/src/project/workspace/record.rs
  - pkg/src/project/workspace/queries/0005_job_records.sql
  - pkg/src/project/workspace/queries/job_landing_insert.sql
  - pkg/src/project/workspace/queries/job_landing_get.sql
---

Each landed Flow execution produces one self-describing Parquet record and one database index row. The Parquet file is the durable work product; the row is the index that commit-back and retention use.

## Work identity

`WorkIdentity` has three distinct fields:

| Field | Meaning | Source |
|---|---|---|
| `logical` | jj change id — stable across rewrites | `JjLanding::change_id.hex()` |
| `state` | jj commit id — one per snapshot | `JjLanding::commit_id.hex()` |
| `physical` | execution id — the run that produced it | `execution_id.to_string()` |

The three are written into three nullable Parquet columns: `work_logical_id`, `work_state_id`, `work_physical_id`. All three are null when the execution has no work identity.

## Aborted runs

On abort, `landing_inner` calls `jj::discard_workspace` and lands with `work: None`. The Parquet row is written with all three work columns null and `outcome = "Aborted"`. Commit-back rejects the record with `CommitBackNoWork` when it later encounters a null `work_state_id`.

## Parquet schema

`write_record_file` writes one row with these columns:

- `schema_version` — currently `"4"`, set in Parquet metadata as `yach.job_record.schema_version`.
- `execution_id`, `flow_id`, `outcome` (one of `Succeeded`, `Failed`, `Aborted`, `Active`, `Aborting`).
- `agents` — JSON of `Vec<AgentIdentity>`.
- `agent_identity_available` — bool flag.
- `node_correlations` — JSON of `Vec<NodeCorrelation>`.
- `root_record` — JSON of the full `RootAssemblyRecord`.
- `root_id`, `root_mount`, `root_kind` (`FreshCheckout` | `RecordedRoot`), `root_commit`.
- `work_logical_id`, `work_state_id`, `work_physical_id` — nullable.
- `scope` — JSON array of paths.

Compression is Zstd. File layout: `<config_dir>/job_records/<id>.parquet`, where `<id>` is the ASCII-hex encoding of `execution_id.to_string()`.

## Agent identity

`AgentIdentity` carries provider and agent names plus correlated `NodeCorrelation { flow_node_id, node_execution_id }` tuples. These are **agent and node identities, not session ids** — the record deliberately does not reference chat or discuss session state.

## Atomic write

`JobRecordStore::land` writes in three stages:

1. Preflight the durable row via `GET_JOB_LANDING_SQL`. If `landing_marker == 1`, the record is already landed — return `Ok(())`. If the row exists with marker `0`, return `JobRecordIncompleteMarker` (a prior write was interrupted).
2. Write the Parquet file to a `.tmp` file in `job_records/` (created with `OpenOptions::new().create_new(true)`), `sync_all()` it, then `rename()` atomically onto the final path.
3. Insert the index row via `INSERT_JOB_LANDING_SQL` with `landing_marker = 1` as the final step. If the row insert fails after the file is on disk, no row exists and the next `land` call reuses that file (`record.rs:100-105`) and re-inserts the row. A `landing_marker = 0` row can only come from outside `land`, and `land` then refuses with `JobRecordIncompleteMarker`.

## Index row

`job_records` table (migration 0005, extended by 0007):

```sql
CREATE TABLE job_records (
    execution_id TEXT PRIMARY KEY NOT NULL,
    flow_id TEXT NOT NULL,
    record_location TEXT NOT NULL,   -- absolute path to the Parquet file
    landing_marker INTEGER NOT NULL DEFAULT 0 CHECK (landing_marker IN (0, 1)),
    landed_at INTEGER,
    root_id TEXT NOT NULL DEFAULT '',
    scope_json TEXT NOT NULL DEFAULT '[]',
    root_kind TEXT NOT NULL DEFAULT 'FreshCheckout',
    root_mount TEXT NOT NULL DEFAULT '',
    root_commit TEXT NOT NULL DEFAULT ''
);
```

## Related

- [Workspace lifecycle](../architecture/workspace-lifecycle.md)
- [Workspace commit-back](../architecture/workspace-commit-back.md)
- [App-owned checkpoints](app-owned-checkpoints.md)
- [Project workspace rules](../../../pkg/src/project/workspace/AGENTS.md)
