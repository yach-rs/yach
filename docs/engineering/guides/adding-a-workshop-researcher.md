---
title: Adding a Workshop Researcher
description: Steps to change a Workshop researcher, or add one for a new tab colour, across content, labels, identity, session reservation, the submission forwarder and the UI. A new researcher is a product decision.
type: guide
updated: 2026-11-23
references:
  - pkg/content/agents/phase-researcher.md
  - pkg/hades/src/utils/agents.rs
  - pkg/hades/src/labels/workshop.rs
  - pkg/hades/src/user/types.rs
  - pkg/hades/src/workshop/types.rs
  - pkg/hades/src/workshop/researchers.rs
  - pkg/hades/src/workshop/forwarder.rs
  - pkg/hades/src/project/sonya_session.rs
  - pkg/hades/src/project/actor.rs
  - pkg/zeus/src/workshop/manage.rs
  - pkg/zeus/src/application/shell/navigation.rs
---

# Adding a Workshop Researcher

The Workshop has one researcher per tab colour, each a Corv leader agent in its own Yach agent project:

| Researcher | Colour | Rooms it serves |
|---|---|---|
| `phase-researcher` | green | Team, Stages, Tasks, Publication |
| `context-researcher` | yellow | Context |
| `machines-researcher` | cyan | Terrain (the Machines tab) |

Rooms (`WorkshopRoom`) and researchers (`Researcher`, both in `pkg/hades/src/user/types.rs`) are separate: rooms decide payloads, appliers, trials and room Bills; `WorkshopRoom::researcher()` names the researcher behind a room. Adding a researcher is a product decision because it adds a Manage tab and a colour.

## 1. Agent content

Edit `pkg/content/agents/<id>.md`. The files are included with `include_str!` in `pkg/hades/src/utils/agents.rs`.

## 2. Registration

In `pkg/hades/src/utils/agents.rs`, the private `researchers` module lists one `researcher(id, version, name, job_title, description, body)` call per researcher, all `AgentRole::Leader`. Each researcher gets a single-leader team; the Phase researcher's team bundles `stage-builder`. Bump the agent and team versions when content changes so installed copies refresh. The catalog test counts Sonya plus the researcher teams.

## 3. Labels

Display strings go in `pkg/hades/src/labels/workshop.rs`: `<NAME>_RESEARCHER_NAME`, `_TITLE` and `_DESCRIPTION`. Do not inline text.

## 4. Identity and mapping

`Researcher` in `pkg/hades/src/user/types.rs` is the single mapping. Each variant carries:

- `agent_id()`: the agent ID and the agent project root.
- `display_name()`: the session and project display name.
- `purpose()`: the reserved session purpose, `researcher-<name>`.
- `home_room()`: the `workshop_researchers` row its project registration is stored under. Rooms sharing a researcher share that row, project and session.

`ensure_researcher_session`, Project's `EnsureResearcherProject`, `workshop/researchers.rs` and the forwarder all read from it. `WorkshopRoom::as_str`/`from_db` hold persisted room names; do not change them.

## 5. Reserved session and project

`BusResearcherSessions::ensure_project` asks Project for the researcher's project (`EnsureResearcherProject`, privileged); `start_session` calls `ensure_researcher_session`. There is no launch-config fallback: a missing configuration fails as `WorkshopError::ResearcherUnavailable`, or `ResearcherDiscussUnavailable` when Discuss itself failed.

Replacing a researcher needs a migration that removes the old `workshop_researchers` rows and `project_sonya_sessions` reservations (see `0093_workshop_researcher_per_colour.sql`).

## 6. Submission forwarder

- Proposals and suggestions use `ExpectedSubmitter::VerifiedAgent`: any verified agent session may submit.
- Trial comparisons use `ExpectedSubmitter::Researcher(room)`. The caller must be the room's researcher agent in its reserved session; otherwise the result is `SubmitterMismatch`.

## 7. Permissions

A researcher receives policy only from agent-global or agent-project assignments. Team assignments are not emitted, and Workshop does not grant launch permissions. Do not grant implicit credential access. See [Permission sets](../concepts/permission-sets.md). Placement work reaches machines only through Workshop operations and the privileged paths they already use.

## 8. UI surfaces

- Manage (`workshop/manage.rs`) shows one tab per researcher (`RESEARCHERS`), open once any room it serves is unlocked, with that researcher's suggestions from all its rooms.
- The shell (`application/shell/navigation.rs`) opens a room's researcher with `openResearcherSession { room }`; the backend resolves the room to its researcher.

## 9. Tests

- `utils/agents.rs` catalog test: agent and team counts and IDs.
- `workshop/actor/tests.rs` forwarder tests: the expected submitter, rooms sharing a researcher, and a mismatch for another researcher's session.
- Validate through `make zedy`. Do not run cargo directly.

## Related

- [Workshop domain](../architecture/workshop-domain.md)
- [Workshop room Bills](../concepts/workshop-room-bills.md)
