---
title: Adding a Workshop Researcher
description: Steps to add or change a Workshop room researcher across content, labels, identity, Sonya session reservation, the submission forwarder and the UI. A new room is a product decision.
type: guide
updated: 2026-11-19
references:
  - pkg/content/agents/stage-researcher.md
  - pkg/src/utils/agents.rs
  - pkg/src/application_ui/labels/workshop.rs
  - pkg/src/user/types.rs
  - pkg/src/workshop/types.rs
  - pkg/src/workshop/researchers.rs
  - pkg/src/workshop/forwarder.rs
  - pkg/src/project/sonya_session.rs
  - pkg/src/workshop_ui/mod.rs
  - pkg/src/workshop_ui/floor.rs
  - pkg/src/workshop_ui/flyovers.rs
  - pkg/src/workshop_ui/project_entry.rs
  - pkg/src/application_ui/shell/navigation.rs
---

# Adding a Workshop Researcher

Each of the five rooms has one researcher: a Corv leader agent in its own Yach agent project. The five rooms are a closed enum (`WorkshopRoom`). Adding a room changes the bill mapping, persistence strings, the unlock array and the UI, so it needs a product decision first. This guide covers changing or adding a researcher for an existing room.

## 1. Agent content

Add or edit `pkg/content/agents/<room>-researcher.md`. The five files are included with `include_str!` in `pkg/src/utils/agents.rs`.

## 2. Registration

In `pkg/src/utils/agents.rs`, the private `researchers` module lists one `researcher(id, name, job_title, description, body)` call per room, all with `AgentRole::Leader`. Its `labels` alias is the module-level `crate::application_ui::labels::workshop as labels`. Each researcher also gets a single-leader team from `researcher_team(id)`. The catalog test expects Sonya plus five single-researcher teams, so update the test with the change.

## 3. Labels

Every display string goes in `pkg/src/application_ui/labels/workshop.rs`: `<ROOM>_RESEARCHER_NAME`, `_TITLE` and `_DESCRIPTION`, plus the UI offers (`RESEARCHER_<ROOM>`) and the error texts. Do not inline text in the UI or the content module.

## 4. Agent identity and room mapping

- `pkg/src/workshop/researchers.rs` `spec(room).agent_id` must return the new agent id.
- `pkg/src/project/sonya_session.rs` `ensure_researcher_session` maps the room to `(agent_id, display name)` and to its purpose string `researcher-<room>`. Keep these in step with step 2 and with the forwarder's purpose strings.
- `WorkshopRoom::as_str` and `from_db` in `pkg/src/workshop/types.rs` hold the stable database names. `WorkshopRoom::bill` and `of_bill` in `pkg/src/user/types.rs` map the room's Bill. Do not change existing strings; they are persisted.

## 5. Reserved session and project

`BusResearcherSessions::ensure_project` asks Project for the room's researcher project (`EnsureResearcherProject`, privileged). `start_session` calls `ensure_researcher_session` with the room's provider and the tooling launch config.

There is no launch-config fallback: `ensure_session` is called with `fallback_without_config: false`, so a missing configuration fails. Errors become `WorkshopError::ResearcherUnavailable`, or `ResearcherDiscussUnavailable` when Discuss itself failed. The shell reports either as a researcher error; it does not start a different session.

## 6. Submission forwarder

Agent submissions pass the identity check in `pkg/src/workshop/forwarder.rs`:

- `expected_submitter` must have an arm for every submission operation. For a researcher-proposed operation, return `ExpectedSubmitter::Researcher(room)`.
- `reserved_sessions` matches the caller's session and agent against the reserved row for the room's purpose. The caller's agent must also equal `spec(room).agent_id`; otherwise the result is `SubmitterMismatch`.

If a new submission operation is added, its arm is required by the exhaustive match; the compiler forces the decision.

## 7. Permissions

A researcher gets only the permission sets assigned to it. Do not grant implicit pusher or credential access. Publication and Terrain researchers reach publishing and placement only through their own Workshop operations and the privileged paths those operations already use.

## 8. UI surfaces

- The floor (`workshop_ui/floor.rs`) lists researchers and calls `CallResearcher { room }` from "Call a researcher".
- The room body and locked-room view (`workshop_ui/mod.rs`) use `researcher_offer(room)` and the room index.
- Flyovers (`workshop_ui/flyovers.rs`) name the researcher (`researcher_name`, `researcher_id`) and open its project.
- Project entry (`workshop_ui/project_entry.rs`) offers the researcher per room.
- The shell (`application_ui/shell/navigation.rs`) opens the reserved session with `openResearcherSession`.

Update every `match room` in these files. The compiler reports the gaps.

## 9. Tests to add or update

- `utils/agents.rs` catalog test: agent and team counts and the new id.
- `workshop/forwarder.rs` tests: the expected submitter and a mismatch for a session that is not the room's researcher.
- `project/sonya_session.rs` tests for the new purpose string, where the module has them.
- Run validation through the Makefile targets, for example `direnv exec . make zedy`. Do not run cargo directly.

## Related

- [Workshop domain](../architecture/workshop-domain.md)
- [Workshop room Bills](../concepts/workshop-room-bills.md)
- [Adding a rule to a folder](../../../pkg/src/workshop/AGENTS.md)
