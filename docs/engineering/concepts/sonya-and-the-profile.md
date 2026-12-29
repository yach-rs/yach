---
title: Sonya and the Profile
description: How Sonya's project conversation, the Myself trust tree, the Sticky Notes flyover, and the Bills record fit together, and what the profile honestly cannot show.
type: concept
updated: 2026-12-29
references:
  - pkg/migrations/0085_sonya_scope_sessions.sql
  - pkg/hades/src/project/sonya_session.rs
  - pkg/hades/src/project/agent_project.rs
  - pkg/hades/src/app.rs
  - pkg/hades/src/user/types.rs
  - pkg/hades/src/user/actor.rs
  - pkg/hades/src/user/mod.rs
  - pkg/zeus/src/profile/myself.rs
  - pkg/zeus/src/profile/sticky_notes.rs
  - pkg/zeus/src/profile/all_bills.rs
---

The profile is the user's own page. It shows who they are, which machines and keys they hold, and the Bills they have earned. Both rest on existing owners; the profile adds no parallel subsystem.

## Sonya has her own project

Sonya, the chief of staff, has one conversation per scope, recorded in `sonya_scope_sessions` (migration `0085`): one application conversation, and one per project and per ticket. The application conversation defaults to **Chief of staff** and runs in the project of the same name at `<data_dir>/agents/chief-of-staff`. Built-in agent repositories are profile data, not disposable cache. Yach resolves their durable project association by path. Project and ticket conversations run in the bound project directory. Onboarding and the ongoing application Sonya are the same conversation. The profile never uses the adopted `UserState.sonya_project_id`, which can hold an id imported from another machine.

Working directories, moves, and provider order are in [Ticket–Discuss integration](../architecture/ticket-discuss-integration.md#sonya-scope-conversations).

## Workshop App Sonya is independent

The application Sonya conversation lives in Workshop → App. The Sticky Notes flyover is a personal note surface with no Sonya conversation of its own. The two are separate: opening Sticky Notes does not start, resume, or reference a Sonya session, and the application Sonya conversation is reached through Workshop.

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
- [User domain](../architecture/user-domain.md) — Bills, scenes, and the opaque briefing field.
- [Project routines](../architecture/project-routines.md) — the substrate behind routines.
- [Enclave domain](../architecture/enclave-domain.md) — root state and rotation.
