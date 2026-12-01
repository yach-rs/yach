---
title: Sonya Content Registry
description: Compile-time registration of Yach's built-in agents, skills and Teams, supplied to Corv as an AssetLibrary.
type: concept
updated: 2026-11-23
references:
  - pkg/hades/src/utils/agents.rs
  - pkg/hades/src/app.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/canvas_context.rs
  - pkg/content/agents/chief-of-staff.md
  - pkg/content/agents/phase-researcher.md
  - pkg/content/skills/canvas-builder/SKILL.md
  - pkg/content/skills/onboarding/SKILL.md
  - pkg/hades/src/labels/content.rs
  - pkg/hades/src/labels/workshop.rs
  - pkg/content/AGENTS.md
---

Yach's embedded content is registered at compile time in `pkg/hades/src/utils/agents.rs` and supplied to Corv as an `AssetLibrary` in `backend.rs`. Custom assets, customization and the management UI are covered in [Agents and skills](agents-and-skills.md).

## Registry shape

`utils/agents.rs` holds three `LazyLock` statics and `library()`:

- `AGENTS`: `chief-of-staff` and three researchers, one per Workshop colour (`phase-`, `context-`, `machines-researcher`), each an `AgentRole::Leader`. Bodies load via `include_str!`.
- `SKILLS`: `canvas-builder`, `onboarding` and `stage-builder`, each with one `SKILL.md` bundle file.
- `TEAMS`: Sonya's Team bundles `canvas-builder` and `onboarding`; the Phase researcher's Team bundles `stage-builder`. The other researcher Teams have no skills. Current versions are declared in `utils/agents.rs`.

`library()` returns `AssetLibrary::new(&AGENTS, &SKILLS, &[], &TEAMS)`. The command slice is empty.

## Display text

Display metadata (name, job title, description; skill title and description) comes from `labels::content` for Sonya and the skills, and from `labels::workshop` for the researchers. Stable identities such as `"chief-of-staff"` stay literal in `utils/agents.rs`.

## Consumers

- `backend.rs` (`YachBackend::new`): supplies the library to Corv.
- `project/workspace/hook.rs`: at takeoff, an intent's Team is materialized into the execution root with `corv::install_team_at_root`.
- `project/canvas_context.rs`: reads the library for canvas built-ins.
- `workshop/rooms/team/`: lists built-in entries and checks intake ids against them.

## Consistency test

`catalog_contains_sonya_and_five_single_researcher_teams` in `utils/agents.rs` checks the embedded catalog, identities, versions and bundles. Update its assertions when changing the contracts it pins.

## Versioning

Bump an asset's version and its containing Team's version when its content changes so providers can reconcile installed assets. The consistency test pins current values.

## Not registered

Other files under `pkg/content/` (copied trading personas, research methods, Sluice identifiers) are migration material. Per `pkg/content/AGENTS.md`, they are not part of `library()`.

## Asset installation

- **Execution root (used by Yach):** `install_team_at_root` installs the Team into one execution's root at takeoff. It never applies stored customizations, so execution roots do not receive them (see [Agents and skills](agents-and-skills.md#customizations)).
- **Central workspace (not used at takeoff):** Corv's `InstallTeam` fallback installs into the central agents workspace for sessions without an explicit cwd.

## Accepted unresolved

- Team visibility for a chat session whose cwd is the user's project folder was not traced; only the execution-root path is verified.
- No native end-to-end run exercised Sonya's Team installation or chat.

## Related

- [Agents and skills](agents-and-skills.md): customization, custom assets, Team room and saved Responses.
- [User domain](../architecture/user-domain.md): the profile domain whose first-touch flow installs Sonya.
- [Permission sets](permission-sets.md): Workshop-owned, harness-native policies; this registry does not define them.
