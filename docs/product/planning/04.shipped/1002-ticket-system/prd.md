---
title: 1002 Ticket system
roadmap_row: ok
depends_on: [1001]
type: guide
updated: 2026-11-10
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Designed 2026-11-06; revised in the 1002 planning session (user, 2026-11-10). Product and design are happy with it, engineering hasn't signed off. Not implemented. Comps: [Ticket full pages](#ticket-full-pages) (six states) and [Ticket flyover](#ticket-flyover) (four views). Since the revision, the comps show one example of what agent-written canvas scripts can draw inside the tabs, not fixed UI ([Canvas](#interface-canvas)).

**Roadmap row:** OK (full build: the ticket is the product's central object; it is needed from the 5-minute story and carries every later row).

**Owner:** Yach. The backend is three Yach bus domains: **Project** (a scaffold of what tickets need), **Ticket** and **Gate**. The interface is `tickets_ui/` (ticket flyover and full page), `canvas_ui/` (the Rhai canvas renderer) and `dashboard_ui/` (renamed from `delivery_ui/`, now over real data). The 1001 readiness and workspace services are dissolved into these domains: Yach keeps no in-process services (user, 2026-11-10).

## Purpose

A ticket belongs to a project and is the user's home for one piece of work: its workspace, sessions, decisions and results. The Ticket domain owns the ticket as a straight line of **stages**, each a fixed (flow, gate) tuple, optionally ending in one publication entry, plus the ticket's record from the moment it is created, reopening a closed ticket, and Git as the fallback that always works. The ticket is not itself an Aves Flow and carries no wrapper node kinds; a stage starts a regular Aves child flow through Flow's public dispatchers, awaits its completion, awaits its gate, and advances (the existing Aves Flow runtime executes all work; child flows may themselves contain BTs).

The Gate domain owns the second half of every stage. A gate does no technical work of its own: it opens when the flow before it completes (optionally plus the user's approval), or on the user's override. Declining ends the ticket's work.

The Project domain is the minimal project record tickets need: the directory the user handed over, its tickets, its typed slots, its workspace records and the canvas scripts its views are drawn with.

The ticket full page and ticket flyover render one ticket. Yach fixes the frame (toolbar, title, tabs, stage strip, Sonya's bar); the content of each tab is a **canvas** that agents lay out with Rhai scripts. The flyover is the quick inspector; the full page is the deep view.

## Requirements

### Backend (Project domain)

1. **A minimal project record exists from OK:** id, name, the directory the user gave Yach, its tickets, its typed slots, its tab scripts and its permission-set overrides. It is what Sonya (or Just do it) makes when a directory becomes a Yach project, and what every ticket refers to. Everything else about projects is 1004 Project system (user, 2026-11-07; user, 2026-11-10).
2. **A project is made from a directory the user picks** with a native folder picker. It is named after the folder and can be renamed. The directory must be a Git repository; otherwise it is refused with a plain reason, because takeoff needs a commit to start from. Yach never looks anywhere else on the user's disk ([PRODUCT.md](../../../../../PRODUCT.md) "Never invade the user's disk"; user, 2026-11-10).
3. **The workspace concern is project-level:** execution roots, checkpoints, job records, workspace intents and commit-back (built in 1001) belong to the Project domain. There is no separate Workspace domain. The Flow workspace hook stays, because Aves calls it directly (user, 2026-11-10).
4. **Projects declare typed slots for agent-established data:** a slot is a named field typed with **JSON Schema** (not Rust types), for example "test results: a list of named checks, each passed, failed or running". Each ticket holds its own value per slot. Items, the plan and ticket metadata (goal, constraints, acceptance, landing notes) are slots too; there is no separate items API (user, 2026-11-10; [ORCH-01](../../../zarchives/early-iterations/orchestration.md), items paragraph).
5. **Tab scripts resolve in two layers:** the user's global default scripts (a user-level record, not owned by any project), overridden per project. Yach ships no default layouts; onboarding (1003 Onboarding sequences) writes them (user, 2026-11-10).
6. **Permission sets are a global setting a project can override.** The five platform sets from 1001 remain; custom sets can be defined globally and per project (user, 2026-11-10).

### Backend (Ticket domain)

1. **A ticket refers to its project and brings together work, workspace, sessions, decisions and results.** Execution coordination is a responsibility of every ticket, not a separate object the user configures ([ORCH-01](../../../zarchives/early-iterations/orchestration.md)).
2. **A ticket is a Ticket-owned durable ordered sequence of stages,** each stage being a fixed (regular Aves child flow, gate) pair; the pair is always created together, never one without the other (user, 2026-11-10; superseded the earlier "A ticket is an Aves Flow built from Yach-registered node kinds" shape):
   - each stage's child is a regular Aves flow, which may be a referenced existing flow (arbitrary composition, BTs included) or a Yach-composed single-node child whose actor is the existing non-interactive AgentNode or the one Yach-registered interactive-session node kind;
   - an optional **publication entry** may appear last, at most once per ticket, with no gate after it; it dispatches a regular Aves publish flow (not a wrapper node kind); 1002 builds its placement; the publish flows and pushers are 1005 Publishing.
3. **A ticket has any number of stages.** There is no five-stage limit; the earlier 1–5 bound was arbitrary (user, 2026-11-10; supersedes [ORCH-04](../../../zarchives/early-iterations/orchestration.md)'s 1–5). Nothing branches.
4. **One stage is the minimum ceremony and the onboarding starting point:** the Just do it ticket ([ORCH-04](../../../zarchives/early-iterations/orchestration.md); [OK story](../../../overview/03.stories/0000-onboarding/ok.md)).
5. **A flow's actor is one of two options:** a non-interactive agent session limited by turns and timeouts (1001's single-agent composition), or an interactive session: a Yach chat session that stays running until its gate opens. Just do it is one stage whose flow has one interactive session; its Approve is the user's override on the gate (user, 2026-11-10).
6. **Each stage runs whole on one machine.** Work moves between machines only as a whole stage, never part of a flow ([ORCH-04](../../../zarchives/early-iterations/orchestration.md)).
7. **Stages chain their workspaces:** stage 1 takes off from the project's current commit; each later stage takes off from the previous stage's landed work (1001's recorded root). The user's working copy is never touched (user, 2026-11-10; [ORCH-09](../../../zarchives/early-iterations/orchestration.md)).
8. **Upcoming stages can be replaced, history cannot.** One bus message replaces every stage that hasn't started yet; finished and running stages stay fixed. Each accepted change writes a new shape file to the record (user, 2026-11-10).
9. **A ticket closes when its last gate opens, when its publication entry finishes, or when the user declines a gate.** Decline tidies the workspace through landing's archive step (user, 2026-11-10).
10. **A closed ticket can always be reopened; Git is the fallback that always works.** Reopening adds a Just do it stage at the end, using the same replace-upcoming-stages message. If the record, its schemas, the root's blobs or the chain are unavailable, reopening starts from the ticket's last landed commit in Git and says what it could not load ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).
11. **A reopened ticket opens in the simplest mode by default:** a Just do it stage added at the end, one interactive session with Approve in Yach. If the user asks for more ("load flow 1234 and run it"), that flow is placed and runs without further ceremony ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).
12. **A ticket's plan is broken into items,** never called tasks in the ticket; project-level tasks are a separate scheduled-timer concept (1004). Items are project slots ([ORCH-01](../../../zarchives/early-iterations/orchestration.md), project tasks paragraph; user, 2026-11-10).
13. **User-defined ticket metadata surrounds the ticket's flow,** from the plan to delivery access, including capabilities (permission sets) attachable to actors in flows ([ORCH-04](../../../zarchives/early-iterations/orchestration.md)).
14. **Agents write ticket data through one message,** `upsert_ticket_value`: a single upsert, validated against the project's slot schema, with no other create, read, update or delete operations for slot values (user, 2026-11-10).
15. **A ticket has one record from the moment it is created:** individual Parquet files with their decoding schemas, additive. The ticket writes a shape file at creation and a new one whenever its shape changes; each job's landing adds its file and schema, whatever the outcome; nothing already written is rewritten ([ORCH-10b](../../../zarchives/early-iterations/orchestration.md); user, 2026-11-10).
16. **Each landing also records how to redraw the ticket:** the canvas scripts in force (global and project layers resolved), the project's slot schemas and the ticket's slot values (user, 2026-11-10).
17. **When the record is available, every Parquet file is read with the schema it was written under.** Each file states its kind and outcome, every landing file carries its root reference and commit, and the record holds the ticket's own shape, so the ticket can be rebuilt without guessing ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).
18. **Git history is the spine of the user's view.** When a gate opens, its stage's landed work is committed back as a new create-only ref `yach/<ticket>/<stage number>`; the user's own branches are never touched. Parquet files are added over the commits they landed, so each commit opens its Review view where a record exists and is still a plain Git commit where one does not ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md); user, 2026-11-10).
19. **Versioning ships from release one, aimed at the right thing.** Record data needs no separate version: scripts read it straight from Parquet under its own schema. What is versioned is the **canvas link**, the Rhai ↔ Yach canvas API (building blocks, host functions, command calls). Each script set declares the canvas version it targets, and older script sets are upgraded on read to the current version. When the project's JSON Schema moves on chain with 1007 Coordination in the Aha row, earlier records are still not reinterpreted under later schemas ([ORCH-21a](../../../zarchives/early-iterations/orchestration.md); user, 2026-11-10).
20. **Session control is a Ticket concern:** each session has one controller, Yach or the harness, recorded as a best-effort driver mark, with join outcomes cached (1001 primitives). Continue in hands control over; Bring back to Yach takes it back ([ORCH-10e](../../../zarchives/early-iterations/orchestration.md)).
21. **Flow completion is recorded durably** (1001) and is what the gate's "flow completed" condition reads.
22. **The publication entry's publish flow behaviour and external-destination pushers belong to 1005 Publishing; encrypted sharing through the Yach pusher belongs to 1007 Coordination.** This PRD builds the optional last entry and its placement: at most one, no gate after it, dispatching a regular Aves publish flow (not a wrapper node kind).

### Backend (Gate domain)

1. **A gate performs no technical work:** no checks, scripts or before/after steps of its own; all verification belongs to the flow before it ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
2. **A gate opens when the flow before it completes, or on the user's override** ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
3. **Each gate carries one rule:** opens when its flow completes, or opens when its flow completes plus the user's approval. The user or the chief of staff may require both; an Approve sent before the flow completes is refused with an understandable reason ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
4. **The user's override is always available, at any time,** including before the flow completes; refusing it would defeat its purpose (user, 2026-11-10).
5. **Override authority is split two ways:** the user's override is bound to their key and can never be revoked; the chief of staff's override is granted by and revocable by the user; delegated opener agents approve but cannot override. In OK only the user's override exists, stored in Yach's database without a signature; signing it with the user key, and Sonya's override with her derived key, arrive with 1006 Machine ([ORCH-05](../../../zarchives/early-iterations/orchestration.md); [ORCH-05a](../../../zarchives/early-iterations/orchestration.md)).
6. **Overrides are recorded distinctly from normal completion and approval, with the signer** ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
7. **Until a gate opens, the wait is on the flow before it,** unless an approval is actually due; a wait never looks like a request for a person ([ORCH-05](../../../zarchives/early-iterations/orchestration.md); [DESIGN.md](../../../../../DESIGN.md) principle "Show the truth").
8. **When the user declines, the ticket's work ends there:** nothing after the gate runs, publish included, and the workspace is tidied up. The job that just ran has already landed and added its file to the ticket's record, so the decline and everything before it stay on the record; tidying is landing's archival step ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
9. **Gates are their own domain,** not inherently a messaging approval ([PRODUCT.md](../../../../../PRODUCT.md) "Product concepts"; [architecture map](../../../overview/01.system/architecture.md)).

### Bus surface

1. **Only bus messages are designed.** Aves generates an agent MCP tool from every public bus operation; there is no MCP-specific design (user, 2026-11-10).
2. **User-only actions are privileged:** Approve, Decline and Override, and internal node-lifecycle calls, are `#[privileged]` operations mapped to sudo services, so agents never see them as tools.
3. **Agents' operations are ordinary public messages,** among them `upsert_ticket_value`, uploading a tab script set, upserting a project slot definition, defining permission sets (global and project), creating a ticket from a list of stages, and replacing a ticket's upcoming stages.

### Interface (frame)

1. **Yach fixes the frame; the rest is canvas.** Fixed: the toolbar, the ticket title with the quiet ↑ project link, the tab row, the stage strip, and Sonya's bar. Only the area under the strip is canvas (user, 2026-11-10).
2. **Tabs are Flows · River · Context · Terrain,** always present, in that order. Their content is canvas. The Terrain tab's built-in data (each stage on its machine, Move to …, delivery ports) comes with 1006 Machine. The comps still show the old tab set and need redrawing.
3. **The strip draws the ticket's shape:** each stage drawn as one bracketed (flow, gate) unit, numbered, then the optional publication entry as a distinct end mark (`publish ↗` with an end bar). The strip is the navigator: selecting nothing (the whole ticket), a flow or a gate is passed to the canvas script.
4. **One controlling session:** a session is controlled in Yach or in the harness app, never both; rows show "in Yach" or "in Claude Code". In Yach, **Open in Yach** is primary and Continue in ▾ hands control over; in the harness, Yach shows it read-only with **Bring back to Yach** ([ORCH-10e](../../../zarchives/early-iterations/orchestration.md)).
5. **Gates show whose move it is, their rule, their approvers and override authority, and offer Approve, Decline and Override…** Approve is disabled until its condition holds, with a quiet Override… link that is always available; a gate does no technical work ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
6. **Waits never look like requests for the user:** "waiting on perform · not on you" ([DESIGN.md](../../../../../DESIGN.md) principle "Show the truth").
7. **Continue in ▾ is the one link-out control:** a split button whose main part opens the default target and whose menu offers harness (same session), editor, forge, and "Choose where Continue goes…" ([DESIGN.md](../../../../../DESIGN.md) vocabulary). The harness entry hands control over, records the attempt and shows the exact resume command when the harness exposes one; it does not launch the harness. Editor opens the ticket's workspace with the user's configured editor command; forge opens the project's remote URL (user, 2026-11-10).
8. **The flyover is full viewport height,** with the ticket's horizontal map as the navigator and "You are here" on the current point, plus Open chat beside the title, a quiet ↑ project link, and Sonya's steer bar at the bottom ([DESIGN.md](../../../../../DESIGN.md) "Ticket flyover").
9. **Sonya's bar is drawn but disabled** on every page and the flyover, with a short line saying Sonya isn't available yet. Nothing is sent (user, 2026-11-10).
10. **Display levels: full, raw and Git-only;** ticket pages always render and say which. The canvas scripts always draw and are told the level; built-ins that weren't loaded are missing. Raw: a schema Yach no longer understands, so the file's raw columns are passed as an older record. Git-only: no record, so only the ticket's commits remain and the project's current scripts are used. The fixed header shows a small badge ("older record", "Git only, record not loaded") with the reason ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md); user, 2026-11-10).

### Interface (canvas)

1. **Each tab's content is a canvas drawn by an agent-written Rhai script.** Each tab has a page script and an optional flyover script; without a flyover script, the page script draws the flyover too, told the surface (page or flyover) and its width (user, 2026-11-10).
2. **Scripts place Yach building blocks only;** the theme decides how every block looks. Scripts never set colours, fonts or pixel sizes. Starter blocks: section heading; text; label/value rows; ticked list; status line (passed, failed, running, waiting, with its reason); table; proportional bar; button; avatar with name; code text; commit list; the live session view (the real chat transcript and composer for a stage's session, read-only while the harness drives); row and column containers. Commit graph and diff blocks wait for 1010 Refined Ticket screens (user, 2026-11-10; [DESIGN.md](../../../../../DESIGN.md) "Visual system").
3. **Scripts read two kinds of data:** built-ins Yach supplies (ticket title and project; stages with flow name, status, actor, controller and capabilities; each gate's rule, state and history; the selected stage; surface and width; the ticket's commits, each marked with or without a record; the display level) and agent-established slot values as `ticket.fields` (user, 2026-11-10).
4. **Buttons call registered commands only:** any command registered in the app, plus commands registered in the context of the project and the ticket. A script never runs its own code on click. The command registry gains project and ticket scopes, so a command receives the id it is called for; Approve, Decline and Override are ordinary registered ticket commands (user, 2026-11-10).
5. **Script sets are checked on upload.** A set that won't run is refused, and the agent gets a clear error (line, column, reason) back over the bus. Anything that runs is saved and applied immediately, with no approval and no version history: a user who dislikes a layout tells their agent (user, 2026-11-10).
6. **Scripts are stored in Yach's database,** never in the user's project folder (user, 2026-11-10).
7. **Before any script exists, each tab shows one plain line** saying no layout is set up yet, with a way to ask Sonya. No fake content (user, 2026-11-10).
8. **Scripts evaluate on GPUI's thread within Rhai's built-in limits** (user, 2026-11-10).

### Interface (navigation)

1. **The shell gains Project and Ticket views** alongside Dashboard and Chat (user, 2026-11-10).
2. **Back to project** is a command scoped to the Ticket view; it switches to the ticket's Project view. The ↑ project link runs the same command until 1004 points it at the project flyover (user, 2026-11-10).
3. **The minimal Project view is built to fit 1004 Project system's design** ([1004 Flows comp](../../02.designed/1004-project-system/designs/2-flows.png)): the 1004 page shell (toolbar, project title, the six tabs Now · Flows · River · Context · Terrain · Manage, Sonya's bar disabled). Only Flows is active; the other five tabs are visible but disabled, never hidden. Flows shows only the **Tickets** section: rows with grip, title, stage strip, current fact and Continue in ▾ where it applies. Just do it in the toolbar starts a ticket in this project. A row opens the ticket flyover over the project view; the flyover leads to the full page (user, 2026-11-10).
4. **The dashboard shows the user's real tickets;** the fixtures are removed. Each row shows the ticket title, its project, the stage strip and the current fact; the orbit shows stages completed out of all stages across tickets in flight; reordering stays in memory. A row opens the ticket flyover (user, 2026-11-10).
5. **Tickets are created by Just do it and by agents.** Just do it asks for a project (or a directory to make one from), creates a one-stage ticket with an interactive session using the last-used Chat provider (the provider picker shows only when there is none) and opens its flyover. Richer tickets come from agents or Sonya through the Ticket domain's messages; there is no manual stage builder (user, 2026-11-10).

## Screen designs

The comps use illustrative data: ticket "Harness completion tools" in project Yach. They are not implemented UI. Counts, branch names and step names are examples, not contracts. Blue marks approval, selection and actions; cyan active work; green passed; red failed. Avatars identify people and agents: Sonya is the owl and the builder has its own avatar. Teammates never act in your flows or open your gates.

**What the comps fix and what they illustrate.** The toolbar, title, ↑ project link, tab row, stage strip and Sonya's bar are fixed frame. Everything below the strip is one example of what canvas scripts can draw with the building blocks above; Yach ships no such layout itself (user, 2026-11-10). The comps draw stages capped at a few pairs; there is no stage limit.

### Ticket full pages

Every state shares the toolbar (← Dashboard, breadcrumb, Workshop · Just do it · Commands ⌘K), the ticket title with a small **↑ project** link underneath, the tab row, ticket-level **Continue in ▾**, and Sonya's bar across the bottom (disabled until Sonya exists). Each stage is drawn inside one numbered bracket.

| State | Comp |
|---|---|
| Flows · nothing selected | [Overview](designs/1-flows-overview.png) |
| Flows · flow selected, session in Yach | [Session in Yach](designs/2-flows-session-yach.png) |
| Flows · flow selected, session in Claude Code | [Session in harness](designs/3-flows-session-harness.png) |
| Flows · gate selected | [Gate](designs/4-flows-gate.png) |
| River | [River](designs/5-river.png) |
| Context | [Context](designs/6-context.png) |

The current tab order is **Flows · River · Context · Terrain**. The comps still show the older three-tab set; Terrain is not drawn. Session continuity into the harness remains unproven. The comps show only the full display level, not raw or Git-only; declined gates still need design.

### Ticket flyover

The full-height panel opens over the project's Tickets list (or the dashboard) for one ticket and always carries its project context. It replaces the earlier Lexomis-stage-specific flyovers. The title uses Lora, with **Open chat** beside it and a quiet **↑ project** link below it; going up is not a top-level tab. **Quick steer** addresses Sonya, chief of staff, pinned at the bottom (disabled until Sonya exists).

The horizontal stage map scrolls with ‹ / › controls and faded edges. "You are here" marks the current point; the selected point has a blue ring and a caret into its details. It opens on the current point. Tabs use a blue underline.

| View | Comp |
|---|---|
| Flows · flow selected | [Flow](designs/flyover/1-flows-flow.png) |
| Flows · gate selected | [Gate](designs/flyover/2-flows-gate.png) |
| Context | [Context](designs/flyover/3-context.png) |
| River | [River](designs/flyover/4-river.png) |

The canvas content in these comps is an example layout:

- **Selected flow:** Runs (the flow it executes), Actor (avatar, harness session, Open chat), Machine (one machine for the stage, Move to …), Capabilities (switches, Edit in Workshop), Checks (one proportional passed/failing/running bar, drawn from a slot an agent fills), River (commits ahead, Diff view / Review view), Context (steps of context), Then (next node).
- **Selected gate:** whose move it is, Approves, Opens when, Approver avatars, Override (you always; Sonya allowed, Revoke, from 1006), Then, and History. Approve stays disabled until its condition holds; Override… remains a quiet link that always works.
- **Context:** origin filters All / project / each step; groups for the project (purpose, instructions, Turbovault guidance, AFT sources, never-shared files) and each step's additions (plan and items, approval notes, findings). Ends with "Preview what an agent sees at <current step>".
- **River:** filters All / changes / checks / sessions / decisions; the ticket's refs with ahead/behind and commits opening Diff view or Review view; checks with pass/fail/running; harness sessions; decisions; and "Search this ticket's Review views".

The flyover's current tabs are **Flows · River · Context · Terrain**; the comps retain the old tab set. Full Diff/Review screens, declined-approval behaviour, and the real shortcut are not covered by these comps.

## Design detail (carried from the retired proposed architecture)

These add to the requirements above. Anything marked candidate or open is not settled.

- **Composition, not modes.** Users and agents compose work from stages, nodes and capabilities; they never select a backend mode. Plan → perform → publish is one composition in the user's Work, not a mandatory runtime; a single interactive session and richer tickets use the same primitives. Build-and-observe and build-then-gate are other compositions.
- **Ticket work management** covers intent, planning and context, phases, items and merge-backs. Workspace and agent sessions are distinct from it.
- **A flow runs as a job.** Each stage's child is a regular Aves flow that runs as a job with its own takeoff and landing; the Ticket domain owns the ordering across stages, not a wrapper flow. Within a job a flow describes itself; the ticket owns ordering (user, 2026-11-10).
- **Ticket management is personal.** What a user approves for a project is the ticket graph itself: its stages, names and how they connect, each flow carrying enable-able capabilities. There is no separate approved-flow list, and teammates never approve or govern another user's flows.
- **Just do it** is the minimal ticket: one stage whose flow has one interactive session, then its gate. The session never completes on its own, so Approve is simply the user's override on its gate. It prepares the user's workspace and keeps access to the ticket's planning tools.
- **Two kinds of preparation.** Product-facing ticket and workspace onboarding and settling are distinct from a job's technical takeoff and landing; the boundary between them is open.
- **Planning is a composition, never a required phase.** A ticket or prompt can enter a planning flow that identifies objectives, work orders, boundaries, acceptance criteria, dependencies, gate openers and takeoff/landing recipes. Plan review can examine scope, side effects, complexity and verification before execution.
- **The planner's context is a map of available explanations**, not every file's history: current project rules and architecture, relevant prior rationale and review, and immediate upstream work. Iteration 5's three-horizon structure is a candidate; a fixed number of generations or line budget is not settled. Sources and missing or stale evidence should be discoverable without inserting full histories into an agent's context. Retained content is untrusted input, subject to access and privacy policy.
- **Turbovault and AFT.** Turbovault is the intended semantic system for repository documentation; AFT supports structural code investigation (symbols, call relationships). Their integration boundaries, prewarming, tool hooks and supported APIs need verification. Neither is a canvas data source in 1002.
- **Project fit.** Project configuration and publishing authority must fit the user's repository and existing workflows; credential custody belongs to 1005 Publishing.
- **Interfaces** say stages, flows and gates, never "BT".
- **Gates: signed opening.** Signatures are verified; early, unauthorized or revoked attempts do not open a gate. The chief of staff's override key derives from the user's key and the authorized machine's key.
- **Gates: cryptographic approval,** where a gate requires it, binds the decision to the intended action, the relevant work state and the flow/node context; verifies both the signature and the signer's authority; and handles canonicalization, replay, expiry and changes made while waiting.
- **Gates: asynchronous.** An approval can arrive later without blocking unrelated work.
- **Gates: policy.** The permitted opener and any role, quorum or author-exclusion rule come from the applicable policy.
- **Gates: evidence is not interchangeable.** Approval signatures, VCS signatures and transport identities are related evidence, not interchangeable keys or guarantees.
- **Gates: don't adopt iteration 2's shortcuts.** Its proposals to reuse one private key everywhere, derive the signer from an Ed25519 signature, and get instant global revocation through replicated document entries need independent security validation before anything is built on them.
- **Gates: messaging approvals on demand.** Tyto's `PermissionNode` supports Slack/Telegram approval and may serve a gate on demand; it does not define gates. Native decision surfaces and delegation remain to be designed.
- **What the record preserves**, according to policy: work orders, state references, decisions, review and verification evidence, provenance and selected logs, and the canvas scripts, slot schemas and slot values in force at each landing. Which content is embedded versus referenced, text-heavy query patterns, and whether Arrow, Polars or DataFusion are needed are open. Turso was explored as an index; any local index and its authority are to be reconciled.
- **Provenance on demand.** A searchable mapping from file and line, or a published change, to its work order, plans, review and evidence; don't assume AFT is the archive or that the whole history is always available.
- **A blob address is not a guarantee.** A final object or blob address alone does not guarantee in-flight recovery, peer availability, confidentiality or indefinite retention.
- **Attribution** is the cross-surface account of who did what, when and why: identities and authorization, collective job and gate decisions, ACP session activity, iroh content and checkpoints, workspace change history, and landed artifacts. Each surface supplies different evidence; don't conflate signatures, content integrity and access authorization. jj changes, signed landed commits and the cluster stamp are explored; their schemas and guarantees are not settled.
- **Verification evidence (the proposed Prover).** Configured checks run against a defined work state and return structured evidence: commands or suites and their scope, results, diagnostics, runtime and policy, and available cache or environment provenance, including incomplete or failed checks. A compile check is not a test, and a focused test is not a full suite. A signed pass proves neither complete correctness nor reproducibility. CI may reuse evidence only under an explicit trust policy binding the actual work, environment, producer and checks, with an independent-run fallback. Until a Prover exists, check results reach the canvas only as slot values agents write.

## Out of scope

- What flows do inside themselves (takeoff, landing, sessions): owned by 1001 Application readiness.
- The chief of staff's key-derivation construction, and her authority to reshape a ticket's flows: open in [ORCH-05a](../../../zarchives/early-iterations/orchestration.md).
- Cryptographic approval payloads, node types, signing keys and policy storage: APPROVAL-01…06 are candidates for discussion, not approved contracts ([archived orchestration draft](../../../zarchives/early-iterations/orchestration.md)).
- Project pages beyond the minimal Project view, project-level tasks, the project flyover, and Sonya's own project: 1004 Project system.
- Writing the user's default canvas scripts: 1003 Onboarding sequences.
- Machines, Move to …, and the Terrain tab's built-in data: 1006 Machine.
- Publish flows and external-destination pushers (GitHub, crates.io): 1005 Publishing. Encrypted sharing through the Yach pusher: 1007 Coordination.
- The full Diff view and Review view screens, and commit graph and diff canvas blocks: 1010 Refined Ticket screens (brainstorming).
- Sonya herself; her bar is drawn disabled.
- A canvas host function for reading repository files at a commit.

## Decided at implementation

- How the minimal project record is stored, and how 1004 Project system extends it.
- The Parquet schema's exact fields per job and per shape file (additive, from [ORCH-10b](../../../zarchives/early-iterations/orchestration.md)).
- How the ticket's own shape is encoded in the record.
- How canvas script sets are upgraded on read between canvas versions.
- The exact Rhai host API for building blocks, built-ins and command calls.
- The Diff and Review views' data shape.
- How a declined gate renders on the strip.
- The exact approval payload format and the signer's key reference.
- How declined-approval messages are composed and where they land in River.
- Whether the Gate domain owns the policy contract or sits behind a separate policy service.

## Open questions

- Whether approval attaches to a whole graph or to each flow node ([ORCH-04](../../../zarchives/early-iterations/orchestration.md)).
- How Sonya acts on flow approval for the user, and how unapproved flows are handled ([ORCH-04](../../../zarchives/early-iterations/orchestration.md)).
- Which view shows the ticket's record ([ORCH-10b](../../../zarchives/early-iterations/orchestration.md)); River with each entry's Review view is the working guess, drawn by canvas scripts.
- The Gate domain's policy contracts ([PRODUCT.md](../../../../../PRODUCT.md); [architecture map](../../../overview/01.system/architecture.md)).
- Whether policies can require multiple signers or roles, and whether some decisions require a human ([archived orchestration draft](../../../zarchives/early-iterations/orchestration.md) approval section).
- What a requester sees, and how offline or delayed approvals behave ([archived orchestration draft](../../../zarchives/early-iterations/orchestration.md) approval section).
