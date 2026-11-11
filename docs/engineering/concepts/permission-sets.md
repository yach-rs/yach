---
title: Permission Sets
description: Harness-neutral permission definitions and per-flow grants stored by Yach, separate from enforcement and harness-specific translation.
type: concept
updated: 2026-11-10
references:
  - pkg/src/ticket/capabilities.rs
  - pkg/src/ticket/queries/0002_permission_sets.sql
  - pkg/src/application_ui/labels/ticket.rs
---

Harness-neutral permission definitions stored by Yach. Like skills, they describe capability categories without prescribing how any specific harness enforces them.

## Seeded defaults

Migration `0002_permission_sets.sql` seeds five stable ids:

| Id | Display name (from labels) |
|---|---|
| `read-only` | Read only |
| `build` | Build |
| `forge-write` | Forge write |
| `registry-publish` | Registry publish |
| `destructive-git` | Destructive Git |

All five are marked `is_platform_default = 1`. Display names come from `application_ui::labels::readiness`, not from stored text — the stored `name` column is the id for defaults and the user-chosen name for custom sets.

## Per-flow grants

`flow_permission_grants` is keyed by `(flow_id, permission_set_id)` with a `granted` boolean. A flow grants or withholds each set as a unit. `FlowId` is a typed Aves identity; grants are stored with its string representation and parsed back into `FlowId` on read. An unparseable flow id surfaces as `ReadinessError::InvalidFlowPermissionGrant`.

The API is `set_flow_permission_grant` (explicit granted/withheld), with convenience wrappers `grant_permission_set_to_flow` and `withhold_permission_set_from_flow`. Each grant call verifies the Flow exists via `dispatch_list_flows` and the permission set exists via a database lookup before writing.

## Storage only

The service stores and assigns permission sets. It does not:

- Enforce permissions against tool calls or agent actions.
- Translate sets into harness-specific settings (environment variables, capability lists, sandbox configs).
- Publish sets over MCP or the bus.

Applying permission sets to a harness runtime is PRD 1004 work.

## User-defined sets

`add_permission_set` inserts a non-default set with a caller-chosen id and name. The migration's `ON DELETE CASCADE` from `flow_permission_grants` to `permission_sets` keeps grants consistent when a set is removed at the database level.

## Related

- [Readiness service](../architecture/readiness-service.md)
