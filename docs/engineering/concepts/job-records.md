---
title: Job Records
description: Self-describing Parquet records and database index rows for landed executions, including work identity, commit-back, and retention.
type: concept
updated: 2026-11-17
references:
  - pkg/hades/src/project/workspace/record.rs
  - pkg/migrations/0005_job_records.sql
  - pkg/hades/src/project/workspace/queries/job_landing_insert.sql
  - pkg/hades/src/project/workspace/queries/job_landing_get.sql
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/landing.rs
  - pkg/hades/src/project/workspace/publish.rs
  - pkg/hades/src/project/workspace/retention.rs
  - pkg/hades/src/project/stage_review.rs
---

An execution with a workspace intent produces a self-describing Parquet record during Project landing. The `job_records` row tracks the ceremony and frozen result; the published encrypted record can outlive the local Parquet preparation file. See [Landing ceremony](../architecture/landing-ceremony.md).

## Work identity

`WorkIdentity` has three distinct fields:

| Field | Meaning | Source |
|---|---|---|
| `logical` | jj change id — stable across rewrites | `JjLanding::change_id.hex()` |
| `state` | jj commit id — one per snapshot | `JjLanding::commit_id.hex()` |
| `physical` | execution id — the run that produced it | `execution_id.to_string()` |

The three are written into three nullable Parquet columns: `work_logical_id`, `work_state_id`, `work_physical_id`. All three are null when the execution has no work identity.

## Discarded runs

Discarded runs are recorded with `work: None` and null work columns, regardless of terminal outcome. An Aborted run whose gate opens can instead be Accepted and retain work.

## Where the record comes from

The record is written by the landing ceremony from the execution's own workspace and the frozen capture. For a stage that ran on another machine, the ceremony runs on the **controller**, over the controller's copy of the imported result: the record therefore describes the corrected work under the original stage execution, not the executor's older result and not a fabricated local snapshot. A reviewer working in a borrowed root produces no record of its own — only the stage's landing does.

## Parquet schema

`write_record_file` writes one row with these columns:

- `schema_version` — currently `"6"`, also set in Parquet metadata as `yach.job_record.schema_version`.
- `execution_id`, `flow_id`, `outcome` (`Succeeded`, `Failed`, or `Aborted`; nonterminal records are refused).
- `agents` — JSON of `Vec<AgentIdentity>`.
- `agent_identity_available` — bool flag.
- `node_correlations` — JSON of `Vec<NodeCorrelation>`.
- `root_record` — JSON of the full `RootAssemblyRecord`.
- `root_id`, `root_mount`, `root_kind` (`FreshCheckout` | `RecordedRoot`), `root_commit`.
- `work_logical_id`, `work_state_id`, `work_physical_id` — nullable.
- `scope` — JSON array of paths.
- Capture status and absence reason; canvas scripts, slot schemas, ticket values, project and ticket IDs, stage number, project schema revision, and ticket shape where available.

Compression is Zstd. File layout: `<config_dir>/job_records/<id>.parquet`, where `<id>` is the ASCII-hex encoding of `execution_id.to_string()`.

## Agent identity

`AgentIdentity` carries provider and agent names plus correlated `NodeCorrelation { flow_node_id, node_execution_id }` tuples. These are **agent and node identities, not session ids** — the record deliberately does not reference chat or discuss session state.

## Atomic write

`JobRecordStore::land` writes in three stages:

1. Check the execution's row and Flow identity. A marker of `1` means the Parquet preparation is already complete, not that the ceremony is done.
2. Write a create-new temporary file in `job_records/`, sync it, then rename it onto the final path. An existing regular file is reused on retry.
3. Set the record location and completion marker in the row. The ceremony separately freezes the encrypted publication and landing result before marking `done`.

## Index row

The row includes record location, marker, root information, landing phase and decision, frozen capture and record, publication descriptor, result, association, and discard deadline. Expiry clears payload fields for discarded records but keeps the completed landing tombstone.

## Related

- [Workspace lifecycle](../architecture/workspace-lifecycle.md)
- [Landing ceremony](../architecture/landing-ceremony.md)
- [Workspace commit-back](../architecture/workspace-commit-back.md)
- [App-owned checkpoints](app-owned-checkpoints.md)
- [Project workspace rules](../../../pkg/hades/src/project/workspace/AGENTS.md)
