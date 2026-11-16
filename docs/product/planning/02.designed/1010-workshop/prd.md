---
title: 1010 Workshop
description: Brainstorming for the user's personal Work lab, with researcher-led rooms for building reusable processes, skills, tools, and configuration.
roadmap_row: oh-yeah
depends_on: [1001, 1002, 1003, 1004, 1005, 1006, 1007, 1008]
type: guide
updated: 2026-11-15
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/zarchives/early-iterations/orchestration.md
  - pkg/src/user/types.rs
---

**Roadmap row:** Oh yeah (full build: every Oh yeah persona works with one Workshop researcher and earns that room's Bill 03).

**Owner:** Yach. The backend is the proposed **Workshop domain**; the interface is a new UI peer module (name decided at implementation). Preferences and harness configuration sit with the existing Config domain, and machine pairing with Aves Machine; the exact split is open.

## What the Workshop is

- **The user's personal Work lab, in a space of its own.** It is separate from projects and tickets. Project screens manage the project (delivery, machines, actors, network, tasks, readiness; project values edited through Manage). Ticket screens manage the ticket. The Workshop is where the user's practice is made.
- **What gets built there:** the processes, stages, tasks, skills, tools, configuration and learning the user later links or templates into projects. Work stays personal; it never becomes project policy or another user's configuration.
- **The researchers are the user's own agents, one per room,** each with only the capabilities its kind of trial needs (see *Rooms and researchers*).
- **The user is the focus.** Sonya stays reachable if needed, but she is off managing the work in projects and tickets. The Workshop has no pinned Sonya steer bar leading the space; a **Sonya flyover** can always be opened there instead.
- **Workshop and tickets (2026-11-05):** the Workshop builds reusable stages and the ticket picks and arranges them; on project screens the quick start is "New ticket" (or Just do it), not "Shape a ticket in Workshop".
- **Learning from finished tickets:** the Workshop looks at tickets after they are done, and at past task jobs, and proposes tweaks to anything in them, for example optimizing a slow build or changing a setting that would get much better results. Proposed tweaks change the user's Work, never a project's policy, and take effect only when the user accepts them.
- **The Workshop's own work runs as jobs.** Its researchers run jobs that build, test and optimize: for example rebuilding a slow `build` and testing it against finished tickets, or noticing that a gate's approvals are always rubber-stamped and proposing it open automatically on pass. Results come back as proposed tweaks for the user to accept.
- **Reached from the toolbar's Workshop button** on project pages; it opens this separate space, not a project editor.
- **Never invade the user's disk** applies here as everywhere: researchers work only in Yach's own directories and directories the user hands over.

## Rooms and researchers

A (flow, gate) pair is a **stage**: a flow and its gate, built, tuned and moved together, always run whole on one machine. A ticket is 1–5 stages, then an optional publication. The Workshop's rooms are **Stages · Tasks · Publication · Context · Terrain**. There is no separate Flows or Gates room: gate policy is a setting inside a stage.

| Room | What is built and tuned there | Researcher, and what it may do |
|---|---|---|
| **Stages** | The detail inside one stage: its actors, steps, capabilities, settings; and its gate's policy (whether the preceding flow must pass or just finish, whether the gate opens automatically or waits for an approval, who may approve, override settings). Gates do no technical work. | **Stage researcher:** reads the project's listed files, ticket records and decisions, builds, and uses decision nodes. |
| **Tasks** | One flow on a timer, no gate. Built here, then adopted at the project level, where the project's Flows tab and flyover show them. | **Task researcher:** reads past task jobs and runs a task's flow on trial timers. |
| **Publication** | Setting up the pushers (external destinations and encrypted Yach sharing, built by 1007 Publishing), one per destination; what each does there (open a PR, merge on green, release); any shepherding session. Agents never hold a pusher. | **Publication researcher:** reads ticket records and the forge's history read-only and replays publications against finished tickets (for example, would merge-on-green ever have merged something later reverted); never holds a pusher. |
| **Context** | The user's personal context sets: instructions, guidance, sources and learning agents work from. The project keeps its own **established project context** (what each actor such as a codebuilder does there, plus warm-marked items); the Workshop supplies the personal sets ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md)). | **Context researcher:** reads records and runs a harness session with no forge or network. |
| **Terrain** | Machines and network: machine setups, caches, capacity, which stages they may run, how work moves between machines, provider fallbacks, delivery edges, known keys and sharing defaults. | **Terrain researcher:** runs on the user's paired machines, reads provider limits and builds on the target machine. The only researcher with network access. |

- **Each researcher has its own project in Yach,** as Sonya does, listed with hers among the user's agent projects and opened with the same project interface as the user's own ([ORCH-05b](../../../../zarchives/early-iterations/orchestration.md)).
- **Projects link or template** what the rooms hold; the project's Machines, Context and Network views show and manage what a project actually uses. The exact boundary between tuning in the Workshop and editing on project screens is open.
- **Rooms load refined views.** Refined Context views (a project's knowledge base from Turbovault, scoped to that project) load inside the Context room, opened from the project's Context "Open Refined Context view" link. Refined Terrain screens load inside the Terrain room: the cross-project Machines screen, machine pairing and keys (from the hardware root keys PRD) and sharing with teammates. None of these is designed yet.

## Reaching researchers and unlocking rooms

- **Researchers are always reachable.** Sonya can route the user to any researcher from any Sonya box, at any time, even before that researcher's room is unlocked; her suggestion to talk with one ("talk to the terrain researcher about this") is how most intents begin.
- **The Workshop appears once all three 02 Bills are earned,** with every room visible but locked, just as project views are before their skills.
- **A room unlocks only when the user works with its researcher** on the skill it teaches, earning that room's Bill 03. The other rooms stay visible and disabled until then.
- **On the Workshop floor** (its home) the user can call any researcher directly.
- **In any room,** the user can open Sonya's flyover or that room's researcher flyover.
- **Holding any Bill 03 opens Bill 04:** Sonya drafts an invitation to someone of the next generation, earned when they reach their own OK (1003 Onboarding sequences). The platform's bill list must carry Bill 03 and Bill 04 for this to hold, and it stops at Bill 02c today ([`pkg/src/user/types.rs`](../../../../../pkg/src/user/types.rs)). The earned triggers for Bill 02r and Bill 02c, and the scheduled nudge cycle that asks for them, belong to 1017 Onboarding continued.

## Worked intents

The Workshop is shaped one user intent at a time ("I want to …"), each worked through as evidence → readiness → trial → rule → accept.

### "Move heavy builds to my build box and off my laptop" (Terrain)

1. **What's heavy** is a black box Sonya figures out over time from finished tickets and past task jobs; the user never marks anything by hand. Heaviness is judged per stage, since a stage always runs whole on one machine. Because the Workshop unlocks only after all three 02 Bills, she already has enough history to know what's heavy without asking, so the intent starts from her answer.
2. **Machine readiness:** paired, toolchain present, caches warm, free capacity; a setup job fixes gaps.
3. **Trial job** replays recent heavy work on the build box and compares time and results before anything changes.
4. **The rule lives in Terrain,** in one sentence: heavy stages run on build-box; if it is offline, wait, run here, or ask. Stages never carry the rule, so changing machines needs no per-stage edits.
5. **Accept** lands it in the user's Work; linked projects follow, templated ones are offered.
6. **See it working:** Terrain shows work going to the build box; River records where each stage ran.

### "Stop rubber-stamping approvals I always give" (Stages)

1. **Evidence:** Sonya knows which gates the user approves every time, quickly, after the flow passes (for example 23 of 23, never declined).
2. **Readiness:** the flow before the gate must have a real check, so "passed" means something; if it only finishes, the Workshop proposes adding a check first.
3. **Trial:** replay past tickets under the proposed policy and show which would have opened on their own and which would still have waited (the failed runs); nothing the user declined would have slipped through.
4. **Rule (the stage's gate policy):** opens on its own when its flow passes; failures still wait for the user; overrides unchanged.
5. **Accept** lands it in the user's Work; linked graphs follow.
6. **See it working:** River marks "opened automatically on pass"; Now shows fewer approvals due.

### "Make my agents know how this repo works without me repeating it" (Context)

1. **Evidence:** Sonya sees what the user keeps saying across tickets (repeated steers and Quick steer messages, the same agent mistakes corrected again).
2. **Readiness:** where it belongs: the user's personal context set (follows them everywhere) or the project's established context (true of this repo). The Workshop proposes which; it can be warm-marked for takeoff.
3. **Trial:** replay the opening of a past ticket with and without the new entry; did the agent avoid the mistake or need fewer steers?
4. **Rule (in Context):** one plain entry, such as "use `cargo nextest`; never edit generated files".
5. **Accept:** personal entries land in the user's Work; project entries are proposed into the project's Context, since that context belongs to the project.
6. **See it working:** "Preview what an agent sees" shows it; the repeated steer stops appearing.

### "Keep working when I'm near my provider limits" (Terrain)

1. **Evidence:** Sonya knows which flows queue on rate limits, when, and on which provider and model.
2. **Readiness:** a fallback harness or model the user already has, with the same tools and permission buckets available, so a swap changes nothing else.
3. **Trial:** rerun a recent finished flow on the fallback and compare what can be compared: checks passing, time and cost (agent output itself will differ, and the trial says so).
4. **Rule (in Terrain):** for example, when Claude is limited, builders use Codex; plan waits.
5. **Accept** lands it in the user's Work; linked projects follow.
6. **See it working:** fewer and shorter rate-limit waits; River records which model ran each stage.

### "Give me a stage that fits how this repo already builds" (Stages)

1. **Evidence:** Sonya reads the repo's own build definitions and proposes a stage from them. There are only so many ways people set up repos, and she usually runs on a model smart enough to work it out.
2. **Orientation files are declared at the project definition level:** the files she reads to orient herself, such as `.github/workflows/*`, `Makefile`, `package.json` scripts and the root `Cargo.toml`, with platform defaults per ecosystem that a project can extend. She reads only those, inside the project directory the user gave Yach, never the rest of the disk.
3. **Proposal:** a stage mirroring what CI and the local commands already do (for example `check`: fmt → clippy → test, taken from the CI workflow and `make zedy`), with its steps, actors and permission buckets filled in.
4. **Trial:** replay it against finished tickets and compare with what CI reported for the same commits.
5. **Accept** adds the stage to the user's Work; tickets and tasks can then place it.

### Every intent ends in a business result

A Bill 03 is earned by a tangible result for the person, not by finishing the steps. Each intent therefore ends in **What you won**: one headline result, a before → after line, and the Bill. Illustrative results:

| Intent | What you won |
|---|---|
| Heavy builds → build box | **Your laptop is yours again:** builds and heavy test suites stop clogging it, so you keep working at full speed (0 heavy runs on it this week, down from 11); faster builds and using idle compute are a bonus |
| Approvals I always give | **Work lands sooner:** approvals due drop from 6 a day to 1; tickets stop waiting hours on you |
| Agents know this repo | **Lower agent spend:** steers per ticket drop from 3 to 0 |
| A stage that fits this repo | **Lower CI bill:** failing PRs never reach paid CI (31 CI runs a month saved) |
| Near my limits | **Resilience:** rate-limit stalls drop from 2 h 10 min a week to none |
| Adopt a task | **Docs stay current with nobody assigned** |
| Help someone reach OK (**Bill 04**, not a 03) | **Your practice spreads** |

### What the intents say about the Workshop's shape

- **Every intent runs the same five steps:** evidence → readiness → trial → rule → accept, then see it working.
- **Sonya supplies the evidence;** the researchers run the readiness checks and trials as jobs.
- **Each rule lands in exactly one room:** heavy work and fallbacks in Terrain, approvals and stages that fit the repo in Stages, know-how in Context. The rooms are where rules live, not where the user starts.
- **The front door is a set of intents,** most of them suggested from Sonya's evidence ("things you could improve"), each worked through to an accepted rule. The rooms are where the user inspects or edits what has been accepted.

## How the rooms line up with the rest of Yach

| Workshop room | Project page | Project flyover | Ticket flyover |
|---|---|---|---|
| **Stages** | Inside Flows (ticket graphs) | — | Flows tab, flow and gate details |
| **Tasks** | Flows tab, after tickets | Tasks | — |
| **Publication** | Inside Flows (the publication node) | Actors (pushers) | Flows tab, publication |
| **Context** (personal sets) | Context tab, holding **established project context**: actor roles (what a codebuilder does here), instructions, guidance, sources, warm marks | — | Context tab, filtered to the ticket |
| **Terrain** (machines + network) | Terrain tab | Machines, Network | Machine in flow details |
| *(read, not built)* | River | Changes | River tab |
| *(Sonya's, not the Workshop's)* | Now, Manage | Readiness | — |

Actor **roles** live in project context; the flyover's **Actors** section lists the identities acting for the user (you, Sonya, pushers).

## Requirements

### Backend (Workshop domain)

1. **Five rooms with what each builds and tunes,** as in *Rooms and researchers*.
2. **One researcher per room, each with only its listed capabilities;** network access belongs to the terrain researcher only.
3. **Each researcher has its own project in Yach** ([ORCH-05b](../../../../zarchives/early-iterations/orchestration.md)).
4. **Intents run evidence → readiness → trial → rule → accept → What you won;** Sonya supplies evidence, researchers run readiness checks and trials as jobs, and each rule lands in exactly one room.
5. **Proposed tweaks change only the user's Work, and only when accepted;** they come from finished tickets and past task jobs.
6. **Bills:** each Bill 03 is earned by a tangible result; holding any Bill 03 opens Bill 04. The platform's bill list grows to carry Bill 03 and Bill 04 — it stops at Bill 02c today — and a Bill's once-only celebration state stays with it ([`pkg/src/user/types.rs`](../../../../../pkg/src/user/types.rs)).
7. **Researchers are always reachable;** a room's interface unlocks only with its Bill 03 (1003 Onboarding sequences).
8. **The Publication room sets up and tunes the pushers:** external-destination pushers and the Yach pusher for encrypted sharing, both from 1007 Publishing. It tunes what each does at its destination (open a PR, merge on green, release, share) and any shepherding session.

### Interface

1. **The Workshop appears once all three 02 Bills are earned,** every room visible but locked until its Bill 03.
2. **Seven designed views:** floor · Stages · Tasks · Publication · Context · Terrain · a room's researcher flyover.
3. **The floor (home)** holds suggested intents, finished ones, proposed tweaks and Call a researcher. There is no Researchers tab.
4. **Two flyovers in any room, as toolbar chips:** Sonya ("Open her project"; what is happening across your projects; what she suggests for this room; "Ask Sonya…") and the room's researcher ("Open its project"; what it can use; what it is running now; this week's trials; "Ask the … researcher"). Each chip opens a full-height flyover over the dimmed room.
5. **No pinned Sonya steer bar;** the user and their researchers lead here ([DESIGN.md](../../../../../DESIGN.md) vocabulary "Workshop").
6. **Rooms load refined views** (Refined Context inside Context; Refined Terrain inside Terrain).

## Screen designs

The generated comps use illustrative data and show agreed designs, not implemented UI.

### Workshop full pages

| View | Content |
|---|---|
| Floor | Suggested intents, finished ones, proposed tweaks, Call a researcher |
| Stages | Flows and their gates, built and tuned as whole pairs |
| Tasks | One flow on a timer, built here and adopted by a project |
| Publication | One pusher per destination, its actions and any shepherding session; agents never hold a pusher |
| Context | Personal context sets |
| Terrain | Machines, network and work placement |
| Room researcher flyover | The room's researcher and its work |

The full-page comps show every room unlocked. The Workshop first appears with all rooms visible but locked; that state is drawn only in the Oh yeah storyboards. Navy backgrounds vary slightly between the separately generated comps. How accepted tweaks propagate to linked projects remains open.

### Workshop flyovers

Every room has two toolbar chips opening full-height flyovers over the dimmed room, with no pinned Sonya bar:

- **Sonya:** who she is, "Open her project", what is happening across the user's projects while she manages them, what she suggests for this room, and "Ask Sonya…".
- **Room researcher:** "Open its project", what it can use, what it is running now, this week's trials, and "Ask the … researcher". The comp uses the stage researcher as its example.

## Design detail (carried from the retired proposed architecture)

These add to the requirements above. Anything marked candidate or open is not settled.

- **Work is personal.** The user's Work is not project-owned or transferable to another user. Project selections may link to an existing personal configuration or use another as a template; propagation and synchronization are open. Users, agents and gate-raising processes may update Work, with authorization and review rules to be designed. Selections live in machine-local Yach storage, intended to be `yach.db` (1001 Application readiness), and selected namespaces are delivered into the workspace.
- **Learning.** Lessons can flow from task feedback and review into future context, from plan-versus-outcome analysis into planning, and from measured workload behaviour into suggested preparation. Preserve source evidence, distinguish observations from hypotheses, honour retention and access policies, and govern any change to prompts, profiles or models. Fine-tuning and autonomous cache changes are not prerequisites.
- **Review as a composition.** Within a stage, coding, review, verification and external decisions are composable nodes; review nodes can be independent of task nodes. Reviewers receive the work order, authorized scope, baseline and actual delta, and may run behavioural checks. Parallel findings fan in for deduplication while keeping provenance, and an authorized human or delegated agent vets them; rejection returns actionable feedback to the work. A coder/Prover/editor loop is another composition, not a mandatory pipeline. Plan-wide views aggregate work without misrepresenting dependencies or order.

## Out of scope

- Preferences and harness configuration: the existing Config domain (boundary open).
- Machine pairing: Aves Machine (boundary open).
- Refined views' design: placeholders only.
- The earned triggers for Bill 02r and Bill 02c, and the scheduled Sonya nudge cycle: 1017 Onboarding continued.

## Decided at implementation

- The UI module's name and placement.
- Where the Workshop domain stores proposed tweaks and trial results.
- How proposed tweaks are applied to linked projects, and propagation for linked versus templated projects.
- How researcher capability sets and access rights are defined, granted and shown.
- Refined views' data contracts (stages, tasks, publication, context, terrain).
- The "Workshop just appeared, every room locked" state, drawn only inside the Oh yeah storyboards.

## Open questions

- What the Workshop's screens hold beyond the seven designed pages, and how they are organised.
- How the Workshop presents finished tickets for review, and how a proposed tweak is shown, accepted and then applied to future tickets.
- Which finished tickets the Workshop may read (all of the user's own, per project, opt-in), given that teammates' tickets stay outside the user's circle.
- How a project links or templates a Workshop selection, and how Yach materializes harness configuration (Claude Code, Codex, OpenCode) into the agent's starting directory, including coexistence with repo- or user-owned harness files.
- The exact boundary between tuning in the Workshop and editing on project screens.
- Whether the flyover's Actors (identities) get a room of their own or fold into Context and Terrain.
- Whether Sonya unlocks the Workshop or it is always available.

## Earlier baselines (superseded)

Five project-scoped setup-wizard concepts were drawn on 2026-11-05 and are now removed. Two ideas carry forward: "Start from a graph" (building a reusable stage graph) and "See what Yach writes" (an honest preview of the harness files Yach materializes).


## Workshop floor

**Status:** Not yet landed, 2026-11-06. Placeholder; only the fully open floor is drawn (Workshop full pages, page 1). Nothing here is implemented.

The Workshop's home. It needs the states the agreed page does not show: the first appearance after all three 02 Bills (every room visible but locked), calling a researcher, Sonya's suggested intents, proposed tweaks and how accepting one reaches linked projects, and the Bill 03 and Bill 04 moments.

Related: 1010 Workshop, its full pages and flyover · [Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md).

### Open

- How proposed tweaks are applied to projects that link or template the user's Work.
- What the floor shows when nothing is suggested.

## Refined Stages screens

**Status:** Not yet landed, 2026-11-06. Placeholder; no screens are designed. Nothing here is implemented.

The detailed screens inside the Workshop's **Stages** room, beyond the agreed overview page: building a stage (a flow and its gate, built, tuned and moved together, run whole on one machine), editing its steps and actors (sessions, scripts, decision nodes), setting its permission buckets, and setting its gate policy (pass or finish, automatic or approval, approvers, overrides). Includes the stage researcher's trials, such as proposing a stage from the files the project lists (CI workflows, Makefile, package.json, Cargo.toml) and replaying it against finished tickets.

Related: 1010 Workshop and its full pages · [Oh yeah story](../../../overview/03.stories/0000-onboarding/oh-yeah.md#lower-ci-costs) (maintainer, Bill 03 for Stages).

### Open

- How a stage is edited (graph, list, or both) and how changes are trialled before accepting.
- How permission buckets map onto each harness's settings (ORCH-10d).

## Refined Tasks screens

**Status:** Not yet landed, 2026-11-06. Placeholder; no screens are designed. Nothing here is implemented.

The detailed screens inside the Workshop's **Tasks** room: building a task (one flow on a timer, no gate), setting its schedule and retry ("weekly, when providers allow"), the areas it owns through CODEOWNERS, trialling it against past weeks with the task researcher, and adopting it into one or more projects. Each firing spawns a job; a task's history is its jobs.

Related: 1010 Workshop and its full pages · [Oh yeah story](../../../overview/03.stories/0000-onboarding/oh-yeah.md#keep-docs-current) (small team, Bill 03 for Tasks).

### Open

- Where a task's job records go, since it has no ticket.
- How adoption and un-adoption appear on the project side.

## Refined Publication screens

**Status:** Not yet landed, 2026-11-06. Placeholder; no screens are designed. Nothing here is implemented.

The detailed screens inside the Workshop's **Publication** room: choosing and connecting pushers (one per destination: GitHub, crates.io, a Yach pusher for sharing with teammates), what each does at its destination (open a PR, merge on green, cut a release), and whether a shepherd session works the result through review using pusher-backed tools. Agents never hold a pusher's credential. Includes the publication researcher's replays of past publications.

Related: 1010 Workshop and its full pages · 1007 Publishing (external-destination pushers and encrypted sharing through the Yach pusher) · [Oh yeah story](../../../overview/03.stories/0000-onboarding/oh-yeah.md#merge-without-babysitting) (open-source contributor, Bill 03 for Publication) · [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md) (ORCH-10a, ORCH-10c).

### Open

- Pusher setup and credential custody (user-level connection or per project).
- How the project flyover's Actors section links here.

## Refined Context views

**Status:** Not yet landed, 2026-11-06. Named so nothing is forgotten; no screens are designed. Nothing here is implemented.

A project's knowledge base (its Turbovault notes: standards, architecture, decisions), refined and scoped to that project. A loadable view inside the Workshop's **Context** room, opened from the project's Context tab ("Open Refined Context view →").

Related: 1010 Workshop · the project full pages in 1004 Project system · [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md) (established project context).

### Open

- What "refined" means in practice: filtered to one project, curated by the context researcher, or both.
- How warm marks on knowledge-base items are set and honoured at takeoff.

## Refined Terrain screens

**Status:** Not yet landed. No screens are designed or implemented.

Loadable views inside the Workshop's **Terrain** room (1010 Workshop), bringing together machine placement and hardware-root-key pairing.

### Machines screen

A cross-project view per machine: every project it serves and every stage approved to run on it, with its capabilities, current work, capacity and provider limits. It covers moving or opening a ticket's work on another machine ("open this ticket on my laptop"; the solo builder's "I brought the work with me"), including what happens to uncommitted local changes. A stage always moves whole, with its gate.

Starting points: the [Where the work runs concept](terrain-backlogs/project-ui-places.png) and the [machine-columns concept](terrain-backlogs/project-page-machines.png): a column per machine with running now, capacity, allowed stages, keys held, Pair another machine, known keys and provider limits. Related: [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md).

The screen shows one machine state line, and that fact is owned elsewhere: a machine's reachability is not yet known to Yach and is currently rendered as unavailable, never as online (1020 Machines and chains). The transfer underneath — moving or opening a ticket's work on another machine — also has an open size question there (1020 Machines and chains).

### Machine pairing and keys

Authorizing a machine with the user's hardware-held root key: the pairing ceremony, keys derived for the machine and for Sonya, envelope encryption for recipients, revocation and recovery after losing a machine. The research and agreed direction are in [Hardware Root Keys for Content Encryption](#hardware-root-keys-for-content-encryption); this screen is where a person does it.

Sharing with teammates (what you share with someone known by their key, encrypted for their approved machines) loads alongside these screens. Tabled.

"Recovery after losing a machine" here means the user's keys and the machines bound to them. It does not mean rebuilding a chain: the personal-chain Regenesis action was retired by the user during the 2026-11-12 Machine + Coordination session, and that retirement is recorded in 1020 Machines and chains so it is not reopened here.

### Open

- Whether pairing starts from the Machines screen, from Sonya, or both.
- How the project flyover's Machines and Network sections link into these screens.
- What a machine's reachability says on this screen when the machine has not answered for a while, and whether that is one state or two (1020 Machines and chains).

## Hardware Root Keys for Content Encryption

**Status:** Research in progress — not an approved design  
**Updated:** 2026-11-05  
**Related:** [Archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md) · 1005 Machine · [Refined Terrain screens](#refined-terrain-screens) (where machine pairing and keys are done, inside the Workshop's Terrain room)

This page records agreed product direction for envelope encryption and hardware-held root keys, with evidence gathered in the [hardware-root-keys external notes](../../../../external/hardware-keys/hardware-root-keys.md). Evidence below is summarized from that page; one scout finding was corrected after verification against Yubico's documentation. Nothing here is a verified cryptographic design.

### Problem

The orchestration PRD (ORCH-14, ORCH-15, ORCH-16, COLLECTIVE-04, COLLECTIVE-05) establishes that the user's long-term private key must not sit on an authorized machine, that the X25519 encryption identity is deterministically derived from that key, and that content must be encrypted for authorized recipients without disclosing the long-term secret. This page proposes how envelope encryption and hardware-held root keys satisfy those requirements, and what remains open.

### Agreed product direction

These points were agreed in design discussion with the user on 2026-11-05. They are product requirements, not an implemented or verified cryptographic design.

**Envelope encryption for shared content**
- One content key per piece of content; the chunks are encrypted once with that content key.
- The content key is wrapped (encrypted) separately for each recipient and stored alongside the encrypted chunks.

**Wrapping targets**
- Each of the recipient's approved machines, as recorded on the collective (chain) with the recipient's cryptographic approval of each machine.
- Any X25519 key the recipient has derived from their own root key AND certified with their Ed25519 identity and not revoked.
- Senders cannot verify derivation; they can only verify certification.

**Recipient's own key is always a recipient**
- The recipient's own root-held key is always a recipient (not optional), so no sender can create content the recipient cannot recover.
- Senders are always recipients of what they share.

**Recovery goal**
- If a user loses every machine but has cloud backups of the encrypted chunks, they decrypt with their hardware-held root and approve new machines; nothing needs re-encryption by the sharer.

**Revocation limits**
- Removing a machine stops future wraps; past access cannot be revoked by encryption.
- The product must say so plainly.

**Key custody**
- The user's long-term private key should never sit on a machine.

**Product framing**
- Users think in people, machines and keys (YubiKey, passkey); P2P and chain mechanics are discoverable, not required knowledge.

### Open questions

These questions require evidence, security review or design decisions before implementation. Do not assume answers.

**Which hardware can hold the root without export?**
- YubiKey OpenPGP or PIV applet?
- FIDO2 hmac-secret extension?
- Passkey PRF (WebAuthn PRF)?
- Evidence pending: which of these support non-exportable private keys and on-device derivation, and what are the export and backup trade-offs?

**Where does derivation happen?**
- Does the X25519 key derive on-token from the root, or does it derive once at enrollment with a certificate?
- Evidence pending: what constructions allow on-token derivation, and what are the security and usability trade-offs?

**Hardened vs public derivation risk**
- Hardened derivation prevents child-key compromise from revealing the parent; public derivation allows non-owners to derive child public keys.
- Evidence pending: which derivation mode fits the wrapping and certification model, and what are the key-compromise implications?

**Vetted construction vs custom**
- Should Yach use an existing vetted construction (e.g., age recipients and plugins, libsodium sealed boxes, HPKE) or build a custom scheme?
- Evidence pending: what constructions fit the envelope encryption and multi-recipient wrapping model, and what are their Rust crate fits?

**Multiple roots and backup tokens**
- Can a user have multiple root keys (e.g., primary YubiKey + backup token)?
- How are they reconciled on the collective, and what is the revocation model?
- Evidence pending: what hardware and ceremony designs support multiple roots without weakening key custody?

**Machine moves**
- Deferred. How does a machine transfer authorization, and what happens to past wraps?
- This is a separate design question, not part of the current root-key work.

**Fit with Rust crates**
- What existing Rust crates support the required hardware interfaces (e.g., `yubikey`, `fido-authenticator`, `webauthn-rs`) and cryptographic operations (e.g., `age`, `x25519-dalek`, `ed25519-dalek`)?
- Evidence pending: which crates are maintained, vetted and compatible with the proposed construction?

### Evidence: hardware capabilities

Source: [external notes](../../../../external/hardware-keys/hardware-root-keys.md). Checked 2026-11-05.

**Keeps the private key on the token (on-device X25519 key agreement)**
- **YubiKey OpenPGP applet, firmware 5.2.3+:** curve25519 x25519 decipher key, generated on-device and non-exportable. Verified against [Yubico's OpenPGP 3.4 page](https://developers.yubico.com/PGP/YubiKey_5.2.3_Enhancements_to_OpenPGP_3.4.html); the scout originally reported this as unsupported, which was wrong.
- **YubiKey PIV applet, firmware 5.7+:** X25519 (algorithm E1) and Ed25519 (E0) in PIV slots, non-exportable. Older PIV firmware is P-256/P-384 only.

**Derives a secret the host then sees**
- **FIDO2 hmac-secret (CTAP 2.1):** deterministic 32-byte output per (credential, salt); the credential secret stays on the token, but the output returns to the host. Supports per-purpose derivation by salt; native apps must supply their own domain separation.
- **Passkey PRF (WebAuthn L3):** the browser-facing form of hmac-secret. A native desktop app would use CTAP2 hmac-secret directly. Apple-platform support is unverified.

**What this means for the agreed direction**
- Only on-device key agreement (OpenPGP cv25519 or PIV X25519) satisfies "the long-term private key never sits on a machine" end to end. hmac-secret and PRF put derived material in host memory, even briefly.
- No token offers BIP32-style or general HKDF derivation of X25519 keys. Per-purpose keys would be separate on-token keys certified at enrollment, or hmac-secret-derived keys that touch the host.

### Evidence: constructions

- **age** (Rust `age` 0.12.1, Apache-2.0/MIT) is a vetted multi-recipient envelope: one file key, one stanza per recipient. It matches the agreed envelope shape.
- **age-plugin-yubikey** uses PIV **P-256**, not X25519, so its recipients are a different type (`age1yubikey…`). Usable as the hardware root recipient, but not as an X25519 recipient.
- **age-plugin-fido2-hmac** (experimental) wraps a software X25519 identity with hmac-secret, so the identity is decrypted on the host.
- No established format was found for certifying a derived X25519 key with an Ed25519 identity on a shared ledger; Keybase's device sigchain is the nearest precedent. This remains Yach design work.

### Evidence: Rust ecosystem

- `age` 0.12.1: X25519 recipients and the plugin protocol.
- `yubikey` 0.8.0 (BSD-2-Clause): PIV, P-256/P-384 only; X25519 not yet supported (0.9.0-rc.0 exists, unchecked).
- `openpgp-card` 0.7.0: OpenPGP card client; whether it exposes cv25519 decipher is unverified.
- `ctap-hid-fido2` 3.6.1: CTAP2 hmac-secret; license not confirmed.
- `authenticator` (Mozilla): recent release reports a failed docs.rs build.

### Evidence: recovery practice

- age and SOPS rely on multiple recipients: any one recipient can decrypt. That matches "the user's own key is always a recipient" and supports **several roots**, for example a primary and a backup token, each wrapped separately.
- Keybase used per-device keys plus a paper key, with a signed device chain. Common backups are a second hardware token or a paper key; a paper key conflicts with "never on a machine" only when it is typed back in.

### Emerging shape (for discussion, not decided)

- Root recipient: an on-token X25519 key (OpenPGP cv25519 on 5.2.3+, or PIV X25519 on 5.7+), with a second token enrolled as a backup root.
- Machine recipients: each approved machine's own X25519 key, approved on the collective.
- Certified extra keys: separate keys certified with the Ed25519 identity, not derived from the root on-token.
- hmac-secret and passkey PRF as a convenience tier only, since their output reaches the host.

### Next steps

1. Decide whether firmware 5.2.3+ (OpenPGP) or 5.7+ (PIV) is the minimum supported YubiKey, and whether passkeys are a convenience tier.
2. Verify Rust support for on-device X25519 (`openpgp-card` cv25519, `yubikey` 0.9) and Apple-platform PRF.
3. Security review of the envelope, certification and backup-root model.
4. Implementation follows only after security review and design approval.

Do not implement against this page. It is a record of product direction and evidence, not a specification.
