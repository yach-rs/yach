---
title: Sonya Content Registry
description: Compile-time registration of Yach's embedded chief-of-staff agent, the canvas-builder skill, and Sonya's Team, supplied to Corv as an AssetLibrary.
type: concept
updated: 2026-11-12
references:
  - pkg/src/utils/agents.rs
  - pkg/src/backend.rs
  - pkg/content/agents/chief-of-staff.md
  - pkg/content/skills/canvas-builder/SKILL.md
  - pkg/src/application_ui/labels/content.rs
  - pkg/content/AGENTS.md
---

Yach's embedded content — the chief-of-staff agent (Sonya), the canvas-builder skill, and Sonya's Team — is registered at compile time and supplied to Corv as an `AssetLibrary`. The registry lives in `pkg/src/utils/agents.rs` and is injected into Corv's `DiscussBootOptions` at `pkg/src/backend.rs:188`.

## Registry shape

`pkg/src/utils/agents.rs` holds three `LazyLock` statics and a `library()` function:

- `AGENTS: LazyLock<Vec<AgentDefinition>>` — one entry: `chief-of-staff`, `AgentRole::Leader`, version `0.1.0`, body loaded from `pkg/content/agents/chief-of-staff.md` via `include_str!`.
- `SKILLS: LazyLock<Vec<SkillDefinition>>` — one entry: `canvas-builder`, version `0.1.0`, with one bundle file (`SKILL.md` from `pkg/content/skills/canvas-builder/SKILL.md`).
- `TEAMS: LazyLock<Vec<TeamDefinition>>` — one entry: `leader = chief-of-staff`, `followers = []`, `skills = [canvas-builder]`, version `0.2.0`.

`library()` returns `AssetLibrary::new(&AGENTS, &SKILLS, &[], &TEAMS)`. The third argument is the command catalog, which is empty — Yach registers only agents, skills, and teams.

## Display text

Display-only metadata (`name`, `job_title`, `description` for the agent; `title` and `description` for the skill) come from `crate::application_ui::labels::content`, not from stored text. The labels catalog is the single source for every application-authored string; stable machine identities (the agent id `"chief-of-staff"`, the skill id `"canvas-builder"`) remain non-translatable in `utils/agents.rs`.

## Consumer

`library()` is called from three sites:

- `pkg/src/backend.rs:188` — supplies the library to Corv when constructing the backend.
- `pkg/src/project/workspace/hook.rs:194` — the workspace hook calls `library()` to install the Team into the execution root at takeoff when an intent carries a Team.
- `pkg/src/project/actor.rs:912` — the project actor reads the library to surface Sonya's identity in canvas built-ins.

The backend injection is the registration point; the other two are runtime consumers that read the same static catalog.

## Consistency test

`utils/agents.rs:51-84` asserts the catalog contains exactly one agent (`chief-of-staff`, Leader, v0.1.0, body matching the included file), one Team whose leader is that agent and whose version is v0.2.0, one skill (`canvas-builder`, v0.1.0, bundle matching), and zero commands. Changing any content id, version or bundle without updating the test fails the build.

## Team versioning

The Team is currently at version `0.2.0`. The version is bumped when content changes so providers can reconcile installed assets. The consistency test guards against accidental version drift.

## What is not registered

The trading-persona stubs, research methods and Sluice identifiers present under `pkg/content/` are migration material, not an approved Yach catalog. Per `pkg/content/AGENTS.md`, they are deliberately excluded from `library()`. Only Sonya's team is registered.

## Asset installation

Team assets are installed in two contexts:

1. **Execution workspace** — when a ticket or task takes off with a Team intent, `workspace/hook.rs` calls `corv::install_team_at_root(&provider, library, &execution_root, &leader)`, which materializes the Team's agents and skills into the execution root's `.opencode/` directory. This is per-execution, not central. The harness session reads these from its cwd.
2. **Central workspace** — Corv's `InstallTeam` bus operation installs Team assets into its central agents workspace (`discuss.agents_workspace`). This is the fallback when a session has no explicit cwd.

The Yach workspace hook uses the first mechanism, not the second. Each execution gets its own isolated Team installation in its own root.

## Accepted unresolved

- Team asset visibility for a chat session whose cwd is the user's project folder is not verified here. Only the execution-root path (`install_team_at_root` at takeoff) is source-verified; the central `InstallTeam` path was not traced to a non-central cwd.
- No native end-to-end run exercised Sonya's Team installation or chat (native QA stopped at the provider screen), and no accomplishment pass was run.

## Related

- [User domain](../architecture/user-domain.md) — the profile domain whose first-touch flow installs Sonya.
- [Chat session lifecycle](../architecture/chat-session-lifecycle.md) — session start paths that carry the Team setup.
- [Permission sets](permission-sets.md) — the harness-neutral sets Sonya can attach to flows she creates.
