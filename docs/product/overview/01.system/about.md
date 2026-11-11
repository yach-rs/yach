---
title: About Yach
description: Yach's purpose, product principles, and core concepts for organizing coding work around the agents and tools people already use.
weight: 1
---

What Yach is, the principles it holds to, and the concepts it is built from. Who it's for is in the [personas](../02.personas/), how people come to it in the [onboarding stories](../03.stories/0000-onboarding/ok.md), and how it is built in the [architecture](architecture.md).

**Nothing here is implemented unless it says shipped.** Designs, stories and architecture are agreed direction, not claims that the behaviour works today.

## What Yach is

**Yach — Yet Another Coding Harness** helps people organize coding work and coordinate the agents and tools they already use, in a way that fits how they work. A ticket brings together the work, its workspace and how it runs. People can keep work interactive, delegate a build and watch it, add a decision, or compose richer flows.

Yach gives leverage over **what** gets built, **how** it gets built, and how several pieces of work move forward together, without multiplying manual supervision. The motivation is plain: **"I just want to build cool shit."** Success means making that practical across more simultaneous work, not maximizing agent counts.

It's a composable product built on Aves' Flows and Corv's ACP, not a replacement harness and not a required methodology. Lexomis is an important reference method and one possible composition. Existing harnesses, editors, commands, checks and the user's own isolation stay usable. The goal is not to teach a new methodology before people can build; it is to let them bring what they already trust and compose it into the amount of visibility and control they want.

Collaboration should feel native: people work with other people and machines, while peer-to-peer transport and collective coordination stay deep technology, discoverable when wanted, never a task to operate. **Invisible is not secret:** who can see or act on work, what a user authorizes, where work is running and what happens when a person or machine is unavailable are always explained in terms of the task. Useful local work never needs a collaborator or a second machine.

## Principles

1. **Never invade the user's disk.** Yach, Sonya and every agent only touch Yach's own directories and project directories the user gives them.
2. Multiply the user's control across tickets; never trade what-and-how leverage for activity.
3. Autonomy within defined boundaries, with deliberate human steering where the user wants it.
4. Keep parallel progress understandable without conversational bookkeeping. Watching a result never requires approving it.
5. Build on existing workflows and on Aves and Corv; never invent a second runtime or harness.
6. Start work in Yach and continue through Yach or the familiar harness and editor, keeping the ticket and its context connected.
7. Keep intended and verified separate: scope, evidence and proof points are explicit.

What must feel true to the person using it:

- **Start from existing practice.** Reuse what the person already has where integration permits; never imply every harness or configuration imports losslessly.
- **Make the next action legible.** Show what is running, what finished and what needs a decision, without status-report conversations.
- **Keep control proportional.** Work interactively, observe delegated work or add deliberate gates; approval is never mandatory for every outcome.
- **Let structure grow with the work.** Plans, items and stages help when needed and are never imposed up front.
- **Keep the user's workspace and tools useful.** Respect existing isolation and protect local work; a workspace directory is not itself a sandbox.
- **Choice with plain consequences.** Authorization is access for a person or machine, scoped to the work and actions involved; granting one kind never implies all others, and secrets are never exposed.
- **Show the truth.** Distinguish working, waiting, failed, available and genuinely decision-required. Never claim an unseen approval or imply a passed check proves correctness.
- **Progress without a network lesson.** When infrastructure fails or access is missing, explain the effect on the task and the recovery, never an invented guarantee of seamless sync.
- **Local value remains.** Someone with no collaborator or second machine can still start, inspect and continue on one machine. Upstream maintainers need not use Yach.

What we still need to learn: can each person reach their moment with their own project; do they understand what they shared and can they undo it; can they tell when a teammate, machine or work state is unavailable; is the next action clear without infrastructure jargon; and what is the smallest honest local fallback when collaboration isn't ready?

## First-release targets

The first release targets every persona's **OK** (5 minutes), **Aha** (15 minutes), and **Oh yeah** (1 hour), built in that order. These times are product goals for how long a person gives Yach, not measured outcomes or claims of implemented behavior. Each moment must be designed to land within its time.

OK is unified for everyone: connect a provider, meet Sonya, open a directory, start Just do it, say hello world, Approve, earn Bill 01. The later targets differ by persona:

| Persona | Aha | Oh yeah |
|---|---|---|
| Solo builder | Approve once and ship | Heavy work leaves the laptop free |
| Conversational builder | Recover the version that worked | Lower agent spend through useful context |
| Maintainer | Release from their machine, verifiably | Lower CI costs with checks before push |
| Small team | Review with the story attached; fixes return | Docs stay current without someone assigned |
| Open-source contributor | Pass upstream's checks first try | Merge without babysitting |

Every target must be met against its own stated behavior; formal planning defines detailed acceptance and verification. The stories are design aids, not fixed journeys: Sonya suggests what helps the person and records why, without labeling them as a persona. People can take other journeys later.

## Product concepts

- A **project** is the user's connection to the outside world: the repository and remote, where work ships and who may publish it, collaborators and authorized machines. It carries the established context every ticket draws on.
- A **ticket** belongs to a project and is the user's home for one piece of work: its workspace, sessions, decisions and results. **How a user manages their tickets is their own business.**
- A ticket is a straight line of **1–5 stages**, optionally ending in one **publication**. A **stage** is a flow and its gate, built, moved and run whole on one machine. Builds, checks and interactive work are flows; an interactive session is an actor inside a flow. A ticket's plan is broken into **items**. The smallest ticket is **Just do it**: one interactive session, then one gate the user approves.
- Compositions are not product modes. *Work together* is Just do it; *build and watch* is a build whose gate opens itself when it passes; *build and decide* is a build whose gate waits for the user or a delegated agent; *delegate more* combines planning, execution, review and decisions where they add value.
- A **gate** does no technical work. It opens when the flow before it completes, or on an override signed by an authorized key; it may also require the user's approval. When the opener declines, the ticket's work ends and nothing after the gate runs.
- **Publication** is the only node that holds a pusher, one per destination (GitHub, crates.io, a Yach pusher for teammates). Agents never hold the credential. Permissions belong to flows, not agents.
- A **task** is a project-level timer bound to one flow, never a gate, for upkeep such as organizing the docs; each firing runs a job that succeeds or fails.
- **Sonya**, the chief of staff, is one supervising agent across all of the user's Yach. Every ticket's Quick steer goes to her. She has her own project, always visible, never required, always tidy.
- **Work** is the user's personal lab for how they work: processes, goals, inputs, skills, tools, configuration and learning, built in the **Workshop** with their own research agents, one per room: Stages, Tasks, Publication, Context, Terrain. A project can link a personal selection or start from another project's as a template. It stays personal, never project policy.
- Every user has a **personal chain** from first use; projects can connect collective chains. Everything is always encrypted for the user.

## Scope

The user-centred scope is nine epics: **Provider setup**, **People and machines**, **Project setup**, **Ticket work**, **Ticket composition**, **Interactive work**, **Progressing work**, **Reviewing work** and **Distribution**. Underneath them sits **product infrastructure**: identities and authority, machine capacity, collective coordination, protected content, workspace and checkpoint lifecycle, records, attribution and recovery. It is never a separate experience users must configure before useful local work.

Distribution means handing work to the user's existing review, forge and publication workflows with deliberate control over what leaves their environment. Existing local work is protected when workspaces are prepared or moved. Human review is available at meaningful checkpoints, not demanded at every one.

## Proof points, not claims

- Continuing a Yach session in the familiar harness with Yach's tools available is to be proved; OpenCode first, other harnesses need their own verification.
- Cross-machine moves, skipping remote CI and provenance are proof points, not promises.
- The workspace is not a sandbox: what an agent *can* reach still depends on the harness and the user's isolation.
- Today Yach has a fixture-backed delivery dashboard, a real chat over Corv Discuss, and an empty injected `AssetLibrary`; live ticket orchestration, composition and tool migration are not established. See [PRODUCT.md](../../PRODUCT.md) for current capabilities.
