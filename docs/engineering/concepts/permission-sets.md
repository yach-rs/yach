---
title: Permission Sets
description: Workshop-owned, harness-native permission payloads, pinned per assignment, emitted by Corv into each harness's own agent files.
type: concept
updated: 2026-12-01
references:
  - pkg/migrations/0129_permission_sets.sql
  - pkg/migrations/0130_drop_legacy_permissions.sql
  - pkg/hades/src/workshop/permission_sets.rs
  - pkg/hades/src/workshop/permission_store.rs
  - pkg/hades/src/workshop/policy_port.rs
  - pkg/zeus/src/workshop/permissions.rs
  - pkg/zeus/src/workshop/rooms/team/assignments.rs
---

A permission set is a named Workshop policy for one harness. Its payload is that harness's native JSON shape. Hades stores revisions and pins; Corv writes the payload into the harness's agent files. Product intent: [PRD 1036](../../product/planning/04.shipped/1036-harness-native-permission-sets/prd.md). Workflow: [Workshop permission sets guide](../guides/workshop-permission-sets.md).

## Storage

- `0129_permission_sets.sql` creates `workshop_permission_definitions` (harness fixed at create), `workshop_permission_versions` (append-only `(set_id, revision)`, `payload` checked with `json_valid`) and `workshop_permission_assignments` (`level` = `team`, `agent_global` or `agent_project`, target ids, `harness`, `set_id`, `approved_revision`, `position`).
- `0130_drop_legacy_permissions.sql` drops the earlier `permission_sets`, `flow_permission_grants`, `project_permission_sets` and capability tables. No compatibility path remains.

## Operations

Code: `pkg/hades/src/workshop/permission_sets.rs`, persistence in `permission_store.rs`.

| Operation | Privilege | Enforced in source |
|---|---|---|
| create | public | Definition and revision 1 in one `Immediate` transaction. |
| save revision | public | `expected_revision` must match current, else `StaleRevision`. Harness cannot change. |
| attach | `#[privileged]` | Harness must match the definition; revision must exist in the set's lineage. |
| apply | `#[privileged]` | New revision must be greater than the pin, else `VersionNotNewer`. |
| detach, reorder | `#[privileged]` | Reorder must cover exactly one complete target and harness scope. |

Each successful mutation sends `PermissionsChanged` on a best-effort send. Saving never moves a pin.

## Resolution

For one member on one harness, `resolve_on` builds:

- Team assignments → report entries only.
- Agent-global assignments → workspace entries.
- Agent-project assignments → one target per project: workspace entries first, then that project's entries.

Entries use the pinned revision's payload. A missing pinned revision fails resolution with `MissingApprovedRevision`; it is not skipped. `policy_port.rs` supplies this to Corv without calling Discuss. A project target with no local root fails with `ProjectRootUnresolvable`.

## Emission (Corv)

Source: `../aves/crates/corv/src/discuss/policy_emission.rs`, `teams.rs`, `plugins/*/mod.rs`.

- **When it writes.** Four Team paths render policy: InstallTeam (only when the Team root is absent), EditTeam, UpdateCustomTeam when the Team is installed, and InstallTeamAndStartSession when no working directory is given. Startup and instruction-restore paths call `reproduce`, which re-materializes persisted state without resolving policy again. Launch and reconnect inject nothing. A save or apply in Workshop writes nothing by itself.
- **Team entries** are filtered out before rendering; no harness emits Team-level policy.
- **Unsupported levels** and non-emittable levels become `POLICY_LEVEL_UNSUPPORTED` before render, so their payload keys are not validated.
- **Preflight.** Each destination is rendered into a staging directory `<parent>/.policy-preflight/<uuid>`, which is then removed. Preflight therefore writes temporary files; it does not avoid all disk writes.
- **Project conflict.** Only project targets are checked for ownership. An existing file is skipped with `POLICY_TARGET_CONFLICT` unless ownership is recorded for its (provider, path) by any installation, across Teams. Workspace targets are not checked this way. This is not a general non-overwrite guarantee. Persisted state sync (`save_and_sync_policy_emission_state`, `storage.rs`) keeps shared entries aligned.
- **Withdrawal.** Previously owned project files no longer planned are removed, unless another state owns the same provider and path. `withdraw_provider` applies the same rule to an outgoing provider.
- **Compensation.** Project files created by a failed install are removed on drop. Writes are not a cross-file transaction.
- **Warnings** are typed `CleanupWarning` values returned to the backend caller. This document does not verify how, or whether, they reach the UI.

## Per-harness rendering

| Harness | Scopes rendered | Payload keys | Composition (shared `apply_policy` or plugin) |
|---|---|---|---|
| Claude | agent-global, agent-project | `tools`, `disallowedTools`, `permissionMode` | `tools` intersection; `disallowedTools` union; one mode, must agree. |
| Grok | agent-global, agent-project | `disallowedTools` | Union. |
| OpenCode | agent-global, agent-project | ordered V2 rules | Ordered concatenation into the agent file's `permissions` frontmatter. |
| Antigravity | agent-global, agent-project | `tools`, `commandExecutionPolicy` | `tools` intersection; one mode, must agree. |
| Codex | none | — | Every level non-emittable; nothing written. |

Fail-closed points, per source:

- A key the renderer does not accept, a non-array list, or a conflicting mode returns `DiscussError::Validation`; the install fails. Claude also rejects keys that collide with the member's own settings (`ConfigSettings`).
- OpenCode rejects an agent file that already has `permission` or `permissions` set by its own settings, because policy would conflict with it.
- A missing pinned revision or unresolvable project root fails resolution.
- A project conflict is skipped, not overwritten. The policy is then not applied to that target and a warning says so.

## Limits

- Root protection is not comprehensive; path-alias cases are a known risk.
- Provider-switch cleanup is not fully compensated.
- Uninstall and withdrawal on shared targets have limited test coverage.
- Launch and reconnect inject no policy; policy changes reach files only at the next Team write above.
- Hades stores JSON only. Zeus validates against the provider's policy schema in the editor. Corv validates again by rendering each destination in preflight, so the renderer is the authority on what a harness accepts.
- There is no Yach sandbox. Policy is written into harness files; enforcement belongs to the harness.
- No native QA has run for this feature.
