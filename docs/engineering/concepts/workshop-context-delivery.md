---
title: Workshop Context Delivery
description: How accepted Context revisions become immutable Corv custom skills, how project teams are composed at launch, and how delegated stages receive frozen Context.
type: concept
updated: 2026-11-19
references:
  - pkg/hades/src/workshop/context_materialize.rs
  - pkg/hades/src/workshop/apply_context.rs
  - pkg/hades/src/workshop/actor.rs
  - pkg/hades/src/workshop/types.rs
  - pkg/hades/src/workshop/messages.rs
  - pkg/hades/src/ticket/interactive_node.rs
  - pkg/hades/src/project/delegation/mod.rs
  - pkg/hades/src/app.rs
  - pkg/hades/src/utils/agents.rs
---

# Workshop Context Delivery

Context is the Workshop room that gives a project's agents instructions, guidance and knowledge. Delivery is by Corv custom skills and teams, created through the Discuss operations registered in the backend.

## Skills are immutable

Each accepted Context revision becomes one skill, `workshop-context-<work item>-r<revision>`, with a single `SKILL.md` built from the payload. `ensure_skill` checks for the skill first and creates it only when absent, so a revision's skill never changes. Trial skills use `workshop-trial-<trial>` under the same rule.

Discuss operations are looked up by name through `discuss_context_operation` (`backend.rs`), which searches the Discuss descriptor list. A missing operation is `ContextUnavailable`.

## Team composition at launch

Team composition is per launch, not per ticket:

1. `get_linked_context_team` reads the current linked and copied skills for the project. Linked work and copies are both included; detached or unapplied links are not.
2. No skills means no team; the launch runs with its base leader.
3. Otherwise `ensure_context_team` derives a leader id `workshop-<base>-<first 8 project chars>`, creates it from the base leader's catalog entry if absent, and creates or updates a custom team. Followers are the base team's other members. Skills are the base team's skills plus the linked skills, de-duplicated.

Because composition reads the current links, a ticket launched after a new Context revision uses it. The design does not pin Context per ticket.

## Interactive stages

`start_local_team` (`ticket/interactive_node.rs`) runs inside the interactive Flow node, not in Ticket's mailbox:

1. Ask Workshop for the linked team. If there is one, set the session's leader override to the composed leader.
2. Record the launch uses (`RecordContextLaunch`, one row per skill, with the stage and execution).
3. Start the session.
4. Record the session id against the launch (`RecordContextLaunchSession`) only when Context applied.

A plain-provider stage has no linked team and therefore no Context. The UI says so.

## Delegated stages

`DelegationManifest.context` (`project/delegation/mod.rs`) carries a `DelegatedContext { leader_base, skills }`, where each `DelegatedContextSkill` includes its full `ContextPayload`. Flow calls `MaterializeDelegatedContext` (privileged, Flow-only) on the executing machine. The actor:

- rejects an empty skill list,
- checks each work item id, revision (positive), payload version and the expected `workshop-context-…-r…` skill id,
- materializes each skill locally before the delegated session starts, and
- fails the call if the materialized id differs from the expected one.

The remainder of that path (recording uses and composing the leader) continues in `actor.rs` after `materialize_delegated_context`; this page does not describe it further.

## Errors

`ContextCompositionError` has three variants: `Dispatch` (a Discuss call failed), `Response` (its reply did not decode) and `MissingTeam` (the base team or its leader member is absent). All three present the same unavailable label; the source is kept for diagnostics.

## Known limitations

- Corv has no unsupported-provider signal, so a provider that cannot carry custom skills is only detected through a failed call.
- Delegated sweeps and launch-time composition run inline in the Workshop actor; this is a recorded decision.

## Related

- [Workshop domain](../architecture/workshop-domain.md)
- [Workshop links and adoption](workshop-links-and-adoption.md)
- [Workshop room Bills](workshop-room-bills.md) — Context evidence uses the recorded launch uses.
