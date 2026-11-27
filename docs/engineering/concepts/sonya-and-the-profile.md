---
title: Sonya and the Profile
description: How Sonya's project conversation, the saved My Day briefing, the Myself trust tree, and the Bills record fit together, and what the profile honestly cannot show.
type: concept
updated: 2026-11-27
references:
  - pkg/migrations/0085_sonya_scope_sessions.sql
  - pkg/hades/src/project/sonya_session.rs
  - pkg/hades/src/project/agent_project.rs
  - pkg/hades/src/app.rs
  - pkg/hades/src/project/my_day_routine.rs
  - pkg/hades/src/user/types.rs
  - pkg/hades/src/user/actor.rs
  - pkg/zeus/src/profile/myself.rs
  - pkg/zeus/src/profile/my_day.rs
  - pkg/zeus/src/profile/all_bills.rs
---

The profile is the user's own page. It shows who they are, which machines and keys they hold, and the Bills they have earned. My Day is the global summary Sonya prepares for them. Both rest on existing owners; the profile adds no parallel subsystem.

## Sonya has her own project

Sonya, the chief of staff, has one conversation per scope, recorded in `sonya_scope_sessions` (migration `0085`): one application conversation, and one per project and per ticket. The application conversation defaults to **Chief of staff** and runs in the project of the same name at `<cache>/<data-key>/agents/chief-of-staff`. Only these built-in agent repositories are disposable. The durable association stays in the database by path. Bound project directories are user-chosen and are not under the cache. Project and ticket conversations run in the bound project directory. Onboarding and the ongoing application Sonya are the same conversation. The profile never uses the adopted `UserState.sonya_project_id`, which can hold an id imported from another machine.

Sonya must persist anything she needs to keep (decisions, briefings, notes) through Yach MCP tools, not in the repository or in provider memory. Provider session resumption after a cache purge is not evidenced, so a reopened conversation should not be assumed to remember earlier context.

Working directories, moves, and provider order are in [Ticket–Discuss integration](../architecture/ticket-discuss-integration.md#sonya-scope-conversations).

## Two kinds of Sonya work

- **Reply conversation.** The user types in My Day's reply bar. The reply continues Sonya's interactive session, with the same attach and turn rules as Chat.
- **Briefing worker.** A scheduled, non-interactive Flow runs in its own project-task workspace each morning. It reads real work, then calls `saveDayBriefing`. It is not the reply conversation.

Keeping them separate means a scheduled run never writes into the user's chat, and a reply never rewrites the saved briefing.

## The briefing is durable state, not extraction

My Day does not pick a recent chat message. Sonya writes a typed, dated briefing into the user's own state with `saveDayBriefing`, which keeps only the latest. The overlay displays that record and refreshes when user state changes.

Each waiting item names the exact ticket, stage, and execution it refers to. Approve re-reads the ticket at click time and acts only if that same stage is still current. A stale briefing shows as stale instead of approving different work.

## My Day and Now

My Day is a global summary across projects: what waits on the user, what moved, and what Sonya handled. It is not a project page and is never the opening view. A project's Now tab stays project-specific. My Day links into projects; it does not replace them.

## Myself is the user's trust tree

The Myself page shows the user's root key at the top. Each paired machine hangs from it as a certified branch, and each machine holds its own keys and its own tool logins.

- The root key certifies machines. Agent keys, such as Sonya's, are certified by the user.
- Each machine's key wrappings and tool credentials are per machine.
- Yach never holds tool credentials. It does not read them or scan the disk for them.

Rotation is one mechanism with two entry points. Settings and Myself share the wrapping-decision body, and both call the same `rotate_root`. Myself does not add a second secret-entry flow.

## Bills are the user's record

Bills are earned once and kept. Each Bill's artwork is chosen once from its immutable facts (number and earned date) and stored, so the celebration, the profile share, and the album always show the same scene. A Bill's position in the list does not affect its scene.

The album shows the fixed set of slots. Earned slots show the retained scene; unearned slots show only their number, never an invented name or scene.

## What is honestly unavailable, and why

The profile shows a fact only when its owner reports it. Otherwise it says Unavailable.

- **Remote machine lock and liveness** are not reported to this machine.
- **Remote key wrappings** cannot be read from here.
- **Tool logins** are not held by Yach. Detecting them would scan the user's disk.
- **Per-wrapping and agent-key actions** have no Enclave operation, so their controls stay visible and disabled.
- **"Show my personal chain"** is not built, because no chain viewer exists.

"No credentials" is reserved for a known-empty inventory. A failed source fails alone: an unavailable Enclave does not blank the Bills share or the identity line.

## Related

- [My Profile architecture](../architecture/my-profile.md) — the built surfaces, owners, and known gaps.
- [User domain](../architecture/user-domain.md) — Bills, scenes, and the briefing record.
- [Project routines](../architecture/project-routines.md) — the substrate behind routines.
- [Enclave domain](../architecture/enclave-domain.md) — root state and rotation.
