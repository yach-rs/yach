---
title: 1036 Permission sets
description: Define reusable native harness policies and apply them to teams, agents, and agents in individual projects.
depends_on: []
type: guide
updated: 2026-12-01
references:
  - docs/engineering/concepts/permission-sets.md
  - docs/engineering/guides/workshop-permission-sets.md
  - pkg/migrations/0129_permission_sets.sql
  - pkg/migrations/0130_drop_legacy_permissions.sql
  - pkg/hades/src/workshop/permission_sets.rs
  - pkg/hades/src/workshop/policy_port.rs
  - pkg/zeus/src/workshop/permissions.rs
  - pkg/zeus/src/workshop/rooms/team/assignments.rs
---

## Purpose

Yach's earlier permission sets offered whole-operation Read, Write and Execute rules. They can't express a policy such as allowing one test command without approving every shell command, denying reads of sensitive paths, or restricting a particular MCP tool. 

The Workshop editor exposes that limitation; changing the UI alone won't solve it. This PRD revisits the rule model from 1016 Harness configuration (its PRD is not present in this repository), not the rest of its launch configuration.

## Product direction

- **Keep named, reusable permission sets.** Each set targets one harness and stores its native policy as a JSON payload. JSON is the storage format, not a universal permission language or a requirement that the harness consume JSON. Yach owns sets and assignments; Corv applies the payload in the native format of the selected harness. No translation or validation across harnesses.
- **Assign explicitly at three levels.** Attach or remove multiple sets at each level. Nothing is assigned automatically. When there is no applicable Yach policy, leave the harness's own configuration alone.

| Assignment | Applies to |
|---|---|
| Team | The team on its installed harness. |
| Agent globally | That agent across projects when it runs on the matching harness. Do the assignment on the Team tab from the UI perspective, so we know which provider we're talking about. |
| Agent in a project | That agent in one project. Use the existing per-project multi-select in the agent detail. Same as above from a UI perspective, remove the system in the current agent tab and instead use the Team tab so we know which provider to pull the options from. |

Workshop lets users create and edit sets, shows their target harness, and distinguishes direct assignments from policy that applies through another level. Current source: storage and operations support team, agent-global and agent-project levels. The original sentence described the pre-1036 backend. Saving permission sets and editing should NOT be privileged, but assigning them to a team or agent IS privileged. 

## Native controls to preserve

| Harness | Native controls |
|---|---|
| [OpenCode](https://opencode.ai/docs/permissions/) | Ordered action/resource rules for paths, commands, URLs, skills, subagents and MCP tools. Last matching rule wins. |
| [Claude Code](https://code.claude.com/docs/en/permissions) | Tool and target rules, approval modes and separate sandbox settings. Deny outranks Ask, which outranks Allow. |
| [Codex](https://developers.openai.com/codex/permissions) | Filesystem and network permission profiles, a separate approval policy, and [command-prefix rules](https://developers.openai.com/codex/agent-configuration/rules) for out-of-sandbox execution. These aren't a general per-tool policy. Native configuration uses TOML and, for local command rules, Starlark. |
| [Grok Build](https://docs.x.ai/build/features/permissions) | Tool and pattern rules, separate approval modes and sandbox settings. Deny beats Allow. Project configuration cannot set the default approval mode. Native rules use TOML or per-invocation flags. |

## Open decisions

- **Composition (settled in source; historical wording replaced).** Per-harness composition is in the [concept](../../../../engineering/concepts/permission-sets.md): Claude and Antigravity intersect `tools`, Claude unions `disallowedTools`, and modes must agree. Invalid combinations fail the install; project conflicts are skipped with a warning.
- **Delivery (open).** Policy reaches files only at the next Team install or edit. Launch and reconnect inject nothing. Cross-launch isolation on a shared harness is not proven end to end. Native CLI support alone does not prove adapter support. See the concept's limits.
- **Migration.** The existting system hasn't been shipped. We can full scale remove it and here are no migration concerns. Delivered as `0129_permission_sets.sql` (new tables) and `0130_drop_legacy_permissions.sql` (drops the earlier tables).

**Out of scope:** Yach bus and MCP authorization, a new Yach sandbox, and portable policies across harnesses.

## Implementation status

Implemented in source (verify against code, not this list):

- Storage: `pkg/migrations/0129_permission_sets.sql`; legacy tables dropped by `pkg/migrations/0130_drop_legacy_permissions.sql`. Store: `pkg/hades/src/workshop/permission_store.rs`.
- Operations and privilege: `pkg/hades/src/workshop/messages.rs`. Attach, detach, apply and reorder are `#[privileged]`; create and save are not.
- Resolution: `pkg/hades/src/workshop/permission_sets.rs`, consumed by `pkg/hades/src/workshop/policy_port.rs` for Corv.
- Editor: `pkg/zeus/src/workshop/permissions.rs`, `pkg/zeus/src/workshop/rooms/team/assignments.rs`.
- Emission: Corv policy emission in `../aves/crates/corv`. Claude, Grok, OpenCode and Antigravity have emittable levels; Codex emits nothing; no harness emits Team-level policy.

See the [concept](../../../../engineering/concepts/permission-sets.md) and the [workflow guide](../../../../engineering/guides/workshop-permission-sets.md).

Tests exist in source for the renderers, editor and actor. They were not run for this documentation update, and no final green gate is recorded. Not verified:

- No native QA has run.
- Reconnect and launch isolation on a shared harness are not proven end to end.
- Uninstall and withdrawal on shared targets have limited test coverage.
- Writes are not atomic across files; a failed write compensates only the files it created.

## Reference comps

Approved design references, in `designs/`:

- [comp-01 long roster](designs/comp-01-long-roster.png)
- [comp-02 agent expanded](designs/comp-02-agent-expanded.png)
- [comp-03 project picker](designs/comp-03-project-picker.png)
- [comp-04 empty project](designs/comp-04-empty-project.png)
- [comp-05 approve version](designs/comp-05-approve-version.png)
- [comp-06 new set](designs/comp-06-new-set.png)
- [comp-07 invalid value](designs/comp-07-invalid-value.png)
- [comp-08 version history](designs/comp-08-version-history.png)
- [comp-09 team permissions placement](designs/comp-09-team-permissions-placement.png)
