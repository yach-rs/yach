---
title: Agents and Skills
description: How Yach's built-in agents, skills and Teams reach Corv, how users customize and import their own, and how the Team room and saved Responses manage them.
type: concept
updated: 2026-11-21
references:
  - pkg/hades/src/utils/agents.rs
  - pkg/hades/src/app.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/workshop/mod.rs
  - pkg/zeus/src/workshop/rooms/team/mod.rs
  - pkg/zeus/src/workshop/rooms/team/library.rs
  - pkg/zeus/src/workshop/rooms/team/builtin.rs
  - pkg/zeus/src/workshop/rooms/team/editor.rs
  - pkg/zeus/src/workshop/rooms/team/intake.rs
  - pkg/zeus/src/workshop/rooms/team/import.rs
  - pkg/zeus/src/workshop/rooms/team/markdown.rs
  - pkg/zeus/src/workshop/rooms/team/responses.rs
  - pkg/hades/src/user/messages.rs
  - pkg/hades/src/user/actor.rs
  - pkg/migrations/0090_responses.sql
  - pkg/zeus/src/chat/composer/responses.rs
  - pkg/zeus/src/chat/composer/queue.rs
  - Cargo.toml
---

# Agents and Skills

Yach ships built-in agents, skills and Teams and lets users add their own. Corv (the sibling `../aves` repository, consumed read-only here) owns custom asset storage, provider installation and materialization. Yach owns the built-in catalog, the Team room and saved Responses.

## Built-in catalog

`pkg/hades/src/utils/agents.rs::library()` compiles the embedded content and passes it to Corv as the `AssetLibrary` (`backend.rs`).

| Kind | Count | Contents |
|---|---|---|
| Agents | 4 | `chief-of-staff` (Sonya, leader) and three Workshop researchers, one per colour: `phase-`, `context-`, `machines-researcher` |
| Skills | 2 | `canvas-builder`, `onboarding` |
| Teams | 6 | Sonya's Team (leader plus both skills) and one single-researcher Team per researcher |
| Commands | 0 | none registered |

Built-ins are never replaced. A custom agent or skill that reuses a built-in id fails with `CustomAssetIdCollision`. At takeoff, `project/workspace/hook.rs` installs an intent's Team into the execution root only.

## Custom content (Corv)

Corv exposes custom agents and skills as bus operations: `listCustomAgents`, `listCustomSkills`, `getCustomAgent`, `getCustomSkill`, `createCustom*`, `updateCustom*`, `deleteCustom*`, and `installCustomAgent` / `installCustomSkill` per provider. `listProviders` and `listProviderInstalledAssets` report providers and recorded installs.

URL import is a privileged `DiscussStreamingService` call (`import_custom_agent_from_url`, `import_custom_skill_from_url`): one fetch-and-persist mutation with no preview. An agent is one Markdown document; a skill is one document or a GitHub directory bundle. Without an explicit id, the id is the URL's last non-empty path segment minus `.md`. Create rejects an existing custom id.

## Customizations

Users append instructions to a built-in agent or skill ("Your customizations"). Corv's handling (`../aves/crates/corv/src/discuss/assets.rs` and `teams.rs`, read-only here):

- **Storage:** instructions are one row keyed by the provider plugin's installed physical path, so providers that share a path share one customization.
- **Save:** `installed_asset_instructions` always upserts that row. It rewrites the installed asset immediately only when `installed_asset_settings` finds a recorded Team installation, for a provider in the same scope, that contains the asset. Otherwise the change waits for the next materialization.
- **Apply:** `apply_asset_instructions`, called from `materialize_member`, `materialize_skill` and `install_builtin_team`, appends the stored non-empty instructions for that path into whichever root is being materialized. This includes session roots: a TeamAtRoot session (`sessions.rs`, `setup` = `TeamAtRoot`, e.g. Sonya's) calls `materialize_custom_team_at_root` (`teams.rs`), which only loads the team's installation row, then installs through `install_builtin_team` or `materialize_custom_team`. Stored customizations are therefore appended in session roots, and no installation claim is recorded.
- **Team room:** does not gate customization on installation claims. `team/builtin.rs` reads `listProviderInstalledAssets` only to choose the default provider: the selected provider, else one with a recorded install of the selected entry, else the first provider. Save is blocked only by in-flight or failed state and by an entry missing from the built-in list.

**Current limitation:** execution workspaces do not receive customizations. Yach's `project/workspace/hook.rs` calls the free function `corv::install_team_at_root` (`plugins/mod.rs`), which installs the Team's members directly with default settings and never calls `apply_asset_instructions`. Customizations reach central installs and session roots, not ticket or task execution roots.

New sessions pick up a customization; running sessions keep the one they started with.

## Team room

`WorkshopDestination::Team(TeamSegment)` (`workshop/mod.rs`) is a UI destination, not a room: it has no Bill, no researcher and no domain operations. Segments are Agents, Skills and Responses.

- **Built-in entries** (`builtin.rs`) show the read-only prompt, a customizations editor and a provider popover.
- **Own agents** (`editor.rs`) edit the Markdown body plus name, description and job title, saved through `updateCustomAgent`. **Own skills** edit bundle files, including `SKILL.md`; add-file validates the path. `markdown.rs` parses `SKILL.md` frontmatter in memory with `yaml_serde` (pinned `=0.10.7` in `Cargo.toml`), saved through `updateCustomSkill`.
- **Intake** (`intake.rs`, `import.rs`): the typed id is checked with Corv's `AgentId` / `SkillId`, rejected if it names a built-in, then checked against the custom list. An existing id requires replacement confirmation. Fresh ids create, confirmed existing ids update, and a URL runs the privileged import with the explicit id.
- **Save** writes first, then installs; success is shown only after install. A retry reuses a completed write only while the form and provider are unchanged.
- `team/mod.rs` holds the shared `dispatch` helper and the typed `TeamError`. Corv does not export its custom-asset input types, so the room defines local request structs with the same bus payload shape.

## Saved Responses

A Response is a reusable message in a machine-local personal library owned by the User domain.

- Stored in `saved_responses` (`pkg/migrations/0090_responses.sql`) and reached through the public User operations `listSavedResponses`, `createSavedResponse`, `updateSavedResponse` and `deleteSavedResponse`, so agents can manage Responses over RPC and MCP. Details: [User domain](../architecture/user-domain.md#saved-responses).
- **Chat:** the **Respond** picker and the **Command** control sit in the composer footer's right action group, beside Attach and Send. Enter inserts at the caret; ⌘Enter sends only the Response, as a standalone queue entry that never touches the draft (`composer/responses.rs`, `composer/queue.rs`).
- **Save as response** (☆, message actions) saves a writable user turn. Assistant turns have no save action. **Manage** in Workshop → Team opens Team on Responses from any chat surface.

## Known gaps

- ⌘Enter send, the own-asset editor Save and the import Save were not exercised in native QA.
- Save as response appears only on writable user turns (not assistant turns, not read-only sessions).
