---
title: 1036 Permission sets
description: Define reusable native harness policies and apply them to teams, agents, and agents in individual projects.
depends_on: []
type: guide
updated: 2026-11-30
references:
  - docs/product/planning/04.shipped/1016-harness-configuration/prd.md
  - pkg/hades/src/ticket/capabilities.rs
  - pkg/hades/src/ticket/session_tooling.rs
  - pkg/zeus/src/workshop/permissions.rs
---

## Purpose

Yach's permission sets offer whole-operation Read, Write and Execute rules. They can't express a policy such as allowing one test command without approving every shell command, denying reads of sensitive paths, or restricting a particular MCP tool. 

The Workshop editor exposes that limitation; changing the UI alone won't solve it. This PRD revisits the rule model from [1016 Harness configuration](../../04.shipped/1016-harness-configuration/prd.md), not the rest of its launch configuration.

## Product direction

- **Keep named, reusable permission sets.** Each set targets one harness and stores its native policy as a JSON payload. JSON is the storage format, not a universal permission language or a requirement that the harness consume JSON. Yach owns sets and assignments; Corv applies the payload in the native format of the selected harness. No translation or validation across harnesses.
- **Assign explicitly at three levels.** Attach or remove multiple sets at each level. Nothing is assigned automatically. When there is no applicable Yach policy, leave the harness's own configuration alone.

| Assignment | Applies to |
|---|---|
| Team | The team on its installed harness. |
| Agent globally | That agent across projects when it runs on the matching harness. Do the assignment on the Team tab from the UI perspective, so we know which provider we're talking about. |
| Agent in a project | That agent in one project. Use the existing per-project multi-select in the agent detail. Same as above from a UI perspective, remove the system in the current agent tab and instead use the Team tab so we know which provider to pull the options from. |

Workshop lets users create and edit sets, shows their target harness, and distinguishes direct assignments from policy that applies through another level. Today the backend supports project-scoped agent and team assignments, not the broader assignments above. Saving permission sets and editing should NOT be privileged, but assigning them to a team or agent IS privileged. 

## Native controls to preserve

| Harness | Native controls |
|---|---|
| [OpenCode](https://opencode.ai/docs/permissions/) | Ordered action/resource rules for paths, commands, URLs, skills, subagents and MCP tools. Last matching rule wins. |
| [Claude Code](https://code.claude.com/docs/en/permissions) | Tool and target rules, approval modes and separate sandbox settings. Deny outranks Ask, which outranks Allow. |
| [Codex](https://developers.openai.com/codex/permissions) | Filesystem and network permission profiles, a separate approval policy, and [command-prefix rules](https://developers.openai.com/codex/agent-configuration/rules) for out-of-sandbox execution. These aren't a general per-tool policy. Native configuration uses TOML and, for local command rules, Starlark. |
| [Grok Build](https://docs.x.ai/build/features/permissions) | Tool and pattern rules, separate approval modes and sandbox settings. Deny beats Allow. Project configuration cannot set the default approval mode. Native rules use TOML or per-invocation flags. |

## Open decisions

- **Composition.** A project assignment does not automatically override a denial. If a combination can't be applied, surface the problem rather than silently dropping or weakening a set. Ordering is left to the user, and conflict resolution is left to he harness.
- **Delivery.** Verify which native controls Corv can apply to the intended team or agent, including reconnects. Prove that different launches on a shared harness don't pick up one another's policy. Native CLI support alone doesn't prove adapter support.
- **Migration.** The existting system hasn't been shipped. We can full scale remove it and here are no migration concerns.

**Out of scope:** Yach bus and MCP authorization, a new Yach sandbox, and portable policies across harnesses.
