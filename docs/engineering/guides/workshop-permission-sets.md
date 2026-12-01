---
title: Workshop Permission Sets
description: Create, attach, save, apply and troubleshoot harness-native permission sets from the Workshop Team room.
type: guide
updated: 2026-12-01
references:
  - pkg/hades/src/workshop/permission_sets.rs
  - pkg/hades/src/workshop/policy_port.rs
  - pkg/zeus/src/workshop/permissions.rs
  - pkg/zeus/src/workshop/rooms/team/assignments.rs
---

Architecture, storage and rendering rules: [Permission sets](../concepts/permission-sets.md).

## Where

- **Create and save sets:** Workshop Permissions. The harness is fixed at creation.
- **Attach, order and apply:** the Team room's permission assignments (`pkg/zeus/src/workshop/rooms/team/`). Attaching is done on the Team tab, so the provider is known. Attach, detach, apply and reorder are privileged: only you run them.

## Sequence

1. **Create** a set for one harness. It becomes revision 1.
2. **Attach** it to a Team, to an agent globally, or to an agent in a project using the agent's *In project* control. Attach pins the latest saved revision of the set; the UI does not let you choose a revision at attach time.
3. **Save** a new revision after you edit the payload. Saving changes no assignment.
4. **Apply** the new revision explicitly. Until you apply, assignments keep their pin.
5. **Next recorded write.** Corv writes the policy the next time you install or edit that Team (the Team install or update path). Nothing is rewritten on save or apply, and running sessions are not reloaded.

| Action | Effect |
|---|---|
| Save | Stored only. |
| Attach, apply, reorder | Changes what the next Team write will render. |
| Install or edit Team | Corv renders emittable entries into agent files and reports the rest as warnings. |

## Minimal example (Claude)

Create a Claude set with this payload. It denies one tool:

```json
{"disallowedTools": ["Bash"]}
```

Attach it to one agent globally, then install or edit the Team. Team-level attachment renders nothing on any harness.

## Scopes

| Scope | Rendered? |
|---|---|
| Team | No. Reported as `PolicyLevelUnsupported`. |
| Agent global | Yes, for Claude, Grok, OpenCode and Antigravity. |
| Agent project | Yes, into that project's root, if the root is bound. |

Codex renders nothing at any scope. There is no scope workaround for it; the warning is the signal.

## Troubleshooting

Warnings are returned by the backend. Zeus shows the editor's own validation.

| Symptom | Cause | Fix |
|---|---|---|
| Editor rejects the payload | Schema check failed (unknown key, wrong type or value). | Fix the payload against the provider schema. Nothing is saved. |
| `PolicyLevelUnsupported` | Team scope on any provider (Team is never written), or a harness that does not render that level, including Codex. | Move the assignment to agent global or project. There is no workaround for Codex. |
| `PolicyTargetConflict` | The project destination exists and Yach does not own it. | Keep your file. Move it yourself if you want Yach to write there; Yach skips the target until then. Do not delete user-owned files by default. |
| `ProjectRootUnresolvable` | The project has no local root binding. | Bind a local root, then install or edit the Team again. |
| `StaleRevision` on save | Someone saved since you opened the editor. | Reload and save from the current revision. |
| `VersionNotNewer` on apply | The revision is not newer than the pin. | Save a new revision, then apply it. |
| Validation error on install | A key the renderer rejects, or a key that collides with the member's own settings. | Remove the colliding key from the payload or the member settings. |
