---
title: About Yach
description: Why Yach, the loop orchestrator for those who craft code, exists; what it is; the principles it holds to; and the concepts it is built from.
weight: 1
---

What Yach is, the principles it holds to, and the concepts it is built from. Who it's for is in the [personas](../02.personas/), how people come to it in the [onboarding stories](../03.stories/0000-onboarding/ok.md), and how it is built in the [architecture](architecture.md).

## Why Yach

**Yach is the loop orchestrator for those who craft code.** It helps them guide their team to build the right thing… correctly.

Plenty of tools are built to write a lot of code: agent loops, Ralph and the like. Plenty more help you examine and review it: editors, diff tools, review bots.

The gap isn't the models, and it isn't the general harnesses. Both are good, and getting better fast.

The gap is orchestration: the agents, the environment, the tools and the memory, run together around the work.

There are so many ways to run a coding loop, and that's a good thing. Yach doesn't replace your loops or the systems you already use. It gives them a proper runtime.

```mermaid
flowchart TB
    orchestrator["ORCHESTRATOR<br/>──────────────<br/>one ticket → many sessions<br/>──────────────<br/>agents, instructions,<br/>skills, automations"]

    harnessA["HARNESS<br/>──────────────<br/>one session → many calls<br/>──────────────<br/>code, environment,<br/>memory, tools"]
    harnessB["HARNESS<br/>──────────────<br/>one session → many calls<br/>──────────────<br/>code, environment,<br/>memory, tools"]

    modelA["MODEL<br/>──────────────<br/>one call → one answer<br/>──────────────<br/>intelligence, logic,<br/>ability, talent"]
    modelB["MODEL<br/>──────────────<br/>one call → one answer<br/>──────────────<br/>intelligence, logic,<br/>ability, talent"]
    modelC["MODEL<br/>──────────────<br/>one call → one answer<br/>──────────────<br/>intelligence, logic,<br/>ability, talent"]

    orchestrator --> harnessA & harnessB
    harnessA & harnessB --> modelA & modelB & modelC
```

A **model** answers one question. A **harness**, the coding agent the user chats with, turns one session into many questions, reading and editing code as it goes. The **orchestrator** turns one piece of work into as many sessions as it needs, and keeps every one of them pointed at the work.

The motivation is plain: **"I just want to build cool shit."** Nobody signed up to be a project manager for robots.

### What it does for the user

Coding with agents is a constant struggle against complexity creep. The biggest thing Yach does for you is it helps you wrangle the complexity and systematize your guardrails that reduce the complexity creep.

- **Describe it once, run it forever.** The process (stages, agents, instructions, checks) is set up once and every ticket follows it. Conventions stop being a prompt the user re-types; improving the process improves every future ticket.
- **Complexity without losing control.** Work is broken into ordered pieces, agents run in parallel, builds loop until they pass, reviews and rework chain, all inside the user's guardrails: custom checks, custom reports, sign-off points and gates. Delegation keeps its speed without the quality loss of one big prompt.
- **The user stops being the glue.** Yach chains the stages, routes failures and interrupts the user only when their judgment matters. Nobody copies errors between terminals.
- **It keeps the receipts.** Every run is recorded in a tamper-proof, encrypted history on the user's own machines, shareable with teammates and recoverable after a lost machine. From a ticket the user can open the archive and see, down to the turn, why an agent built something the way it did, instead of reading a commit bundling 74 unrelated changes.
- **Agents don't grade their own homework.** A gate opens on the votes of the reviewers the user assigned, once the work in front of it has finished — not on an agent saying it's done, and not on a green build alone. The agent proposes; the gate disposes.

## What Yach is

**Bring your own harness.** Yach runs any harness that speaks the Agent Client Protocol (ACP), including Claude Code, Codex, OpenCode, Goose and Pi. **Build your processes and workflows once.** Yach connects your loops to your harness so you can reuse your skills, agents, commands and tools across harnesses.

A ticket brings together the work, its workspace and how it runs. People can keep work interactive, delegate a build and watch it, add a decision, or compose richer flows.

Yach gives leverage over **what** gets built, **how** it gets built, and how several pieces of work move forward together, without multiplying manual supervision. Success means building more of it at once, not maximizing agent counts.

It's a composable product built on Aves' Flows and Corv's ACP, not a replacement harness and not a required methodology. Lexomis is an important reference method and one possible composition. Existing harnesses, editors, commands, checks and the user's own isolation stay usable. The goal is not to teach a new methodology before people can build; it is to let them bring what they already trust and compose it into the amount of visibility and control they want.

### What comes built in

Yach is opinionated where it helps and provides defaults for everything else.

- **Agents:** a chief of staff (Sonya) who runs Yach; a PM who runs flows; and a plan builder, plan tasker and plan reviewer tuned for Yach.
- **Skills, commands and tools:** an items tool and stage management (both over MCP), model routing (a hook), flow setup, skill evolution, and harness plugin connectors.
- **Docs:** a docs system that indexes the project's docs so people and agents search them by meaning, catches docs that contradict each other, serves them as a local site, and gathers them into agent context through their frontmatter.
- **Archive:** finished tickets leave the way but are kept in full, every session, decision and turn, ready to look back at or share.

Collaboration should feel native: people work with other people and machines, while peer-to-peer transport and collective coordination stay deep technology, discoverable when wanted, never a task to operate. **Invisible is not secret:** who can see or act on work, what a user authorizes, where work is running and what happens when a person or machine is unavailable are always explained in terms of the task. Useful local work never needs a collaborator or a second machine.

## Principles

1. **Never invade the user's disk.** Yach, Sonya and every agent only touch Yach's own directories and project directories the user gives them.
2. Multiply the user's control across tickets; never trade what-and-how leverage for activity.
3. Autonomy within defined boundaries, with deliberate human steering where the user wants it.
4. Keep parallel progress understandable without conversational bookkeeping. Watching a result never requires approving it.
5. Enhance the user's loops, never replace them: build on existing workflows and on Aves and Corv, and never invent a second runtime or harness.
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
- A **ticket** belongs to a project and is the user's home for one piece of work, from "fix the login bug" to "migrate the whole auth system": its workspace, sessions, decisions and results. Work runs under jj: each flow in its own isolated copy of the repository, each item in its own commit, and each commit says what was done and why. The user's own checkout stays where they left it. Each flow gets one session and one session directory (notes, plan, items, screenshots, build logs) in Yach's own directories, never in the project. **How a user manages their tickets is their own business.**
- A ticket is a straight line of **one or more stages**, optionally ending in one **publication**. A **stage** is a flow and its gate, built, moved and run whole on one machine. Builds, checks and interactive work are flows; an interactive session is an actor inside a flow. A ticket's plan is broken into **items**. The smallest ticket is **Just do it**: one interactive session, then one gate the user approves.
- Compositions are not product modes. *Work together* is Just do it; *build and watch* is a build whose gate opens on its reviewers' votes, with no action of the user's; *build and decide* is a build whose gate waits for the user or a delegated agent; *delegate more* combines planning, execution, review and decisions where they add value.
- A **gate** does no technical work. It opens when the user opens it, or when the reviewers of a configured quorum vote yes once the work before it has finished; the user may also overrule it at any time. A "no" is a vote, not an ending: it withdraws that reviewer's possible approval, and only a policy that can no longer be satisfied holds the stage for the chief of staff to reconcile. The ticket stays open until the gate opens or the user cancels it.
- **Publication** is the only node that holds a pusher, one per destination (GitHub, crates.io, a Yach pusher for teammates). Agents never hold the credential. Permissions belong to flows, not agents.
- A **task** is a project-level timer bound to one flow, never a gate, for upkeep such as tidying the docs nightly or refreshing dependencies weekly; each firing runs a job in its own copy of the project, like a stage, and succeeds or fails.
- Project and ticket tabs are **canvases**: agents lay them out from Yach's own building blocks, styled by the theme, to show what matters for that project. Every button runs a registered Yach command, never code the agent wrote.
- **Sonya**, the chief of staff, is one supervising agent across all of the user's Yach. Every ticket's Quick steer goes to her. She has her own project, always visible, never required, always tidy.
- **Work** is the user's personal lab for how they work: processes, goals, inputs, skills, tools, configuration and learning, built in the **Workshop** with their own research agents, one per room: Stages, Tasks, Publication, Context, Terrain. Skills and agents are layered global → project → ticket and adaptable at each level, with a per-ticket allow-list or templated text; use the built-ins or build your own. A project can link a personal selection or start from another project's as a template. Work is personal by default, layered into projects and tickets when you choose. The research agents read finished tickets and propose evidence-backed changes, each linked to the tickets it came from: cache the dependencies every build re-downloads, drop a review step whose findings are never accepted, fix a step that only passes on retry, fold items the planner always writes into the template, route trivial steps to a cheaper model. The user approves, changes or dismisses each; nothing changes without them.
- The **archive** is content-addressed: finished sessions and their details leave the hot path but are kept in full and searchable, linked from the ticket that produced them, and can be shared with teammates.
- Every user has a **personal chain** from first use: a tamper-proof record of every run, kept on their own machines. Projects can connect collective chains to bring teammates in. A lost machine is recovered from the machines the user still has. Everything is always encrypted for the user.
- **Machines** pair with each other so heavy flows run on the one with room for them. Gates stay with the user on the machine they're at, and paired machines work under their own certified keys without ever holding the user's root key.

## Scope

The user-centred scope is nine epics: **Provider setup**, **People and machines**, **Project setup**, **Ticket work**, **Ticket composition**, **Interactive work**, **Progressing work**, **Reviewing work** and **Distribution**. Underneath them sits **product infrastructure**: identities and authority, machine capacity, collective coordination, protected content, workspace and checkpoint lifecycle, records, attribution and recovery. It is never a separate experience users must configure before useful local work.

Distribution means handing work to the user's existing review, forge and publication workflows with deliberate control over what leaves their environment. Existing local work is protected when workspaces are prepared or moved. Human review is available at meaningful checkpoints, not demanded at every one.

## Proof points, not claims

- Continuing a Yach session in the familiar harness with Yach's tools available needs separate verification for each harness.
- Cross-machine moves, skipping remote CI and provenance are proof points, not promises.
- The workspace is not a sandbox: what an agent *can* reach still depends on the harness and the user's isolation.
