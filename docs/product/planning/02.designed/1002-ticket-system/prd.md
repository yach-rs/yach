---
title: 1002 Ticket system
roadmap_row: ok
depends_on: [1001]
type: guide
updated: 2026-11-09
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Designed 2026-11-06; product and design are happy with it, engineering hasn't signed off. Not implemented. Comps: [Ticket full pages](#ticket-full-pages) (six states) and [Ticket flyover](#ticket-flyover) (four views).

**Roadmap row:** OK (full build: the ticket is the product's central object; it is needed from the 5-minute story and carries every later row).

**Owner:** Yach. The backend is the proposed **Ticket domain** and the proposed **Gate domain**; the interface is a new `tickets_ui/` module.

## Purpose

A ticket belongs to a project and is the user's home for one piece of work: its workspace, sessions, decisions and results. The Ticket domain owns the ticket as a straight line of 1–5 (flow, gate) pairs, optionally ending in one publication, plus items, ticket metadata, a minimal project record, and the ticket-level record that exists from the moment the ticket is created, along with reopening a closed ticket, with Git as the fallback that always works.

The Gate domain owns the second half of every pair. A gate does no technical work of its own: it opens when the flow before it completes, or on an override signed by an authorized key, and the user or the chief of staff may require both. Declining ends the ticket's work.

The ticket full pages and ticket flyover render one ticket: its stage strip, its flow and gate selection states, the one-controller session view, Continue in ▾, and the four tabs Flows · River · Context · Terrain. The flyover is the quick inspector; the full page is the deep view.

## Requirements

### Backend (Ticket domain)

1. **A ticket refers to its project and brings together work, workspace, sessions, decisions and results.** Execution coordination is a responsibility of every ticket, not a separate object the user configures ([ORCH-01](../../../zarchives/early-iterations/orchestration.md)).
2. **The ticket-level BT is only ever a linear chain of 1–5 (flow, gate) pairs, optionally followed by one publication node at the end.** A flow and its gate always come as a pair (a **stage** in the interface), nothing branches, and no flow or gate stands alone ([ORCH-04](../../../zarchives/early-iterations/orchestration.md)).
3. **One (flow, gate) pair is the minimum ceremony and the onboarding starting point:** the Just do it ticket ([ORCH-04](../../../zarchives/early-iterations/orchestration.md); [OK story](../../../overview/03.stories/0000-onboarding/ok.md)).
4. **Each (flow, gate) pair runs whole on one machine.** Work moves between machines only as a whole pair, never part of a flow ([ORCH-04](../../../zarchives/early-iterations/orchestration.md)).
5. **A ticket's plan is broken into items,** never called tasks in the ticket; project-level tasks are a separate scheduled-timer concept ([ORCH-01](../../../zarchives/early-iterations/orchestration.md), project tasks paragraph).
6. **User-defined ticket metadata surrounds the BT,** from the plan to delivery access, including capabilities attachable to actors in flows ([ORCH-04](../../../zarchives/early-iterations/orchestration.md)).
7. **A ticket has one record from the moment it is created:** individual Parquet files with their decoding schemas, additive; each job's landing adds its file and schema, whatever the outcome, and nothing already written is rewritten ([ORCH-10b](../../../zarchives/early-iterations/orchestration.md)).
8. **A closed ticket can always be reopened; Git is the fallback that always works.** If the record, its schemas, the root's blobs or the chain are unavailable, reopening starts from the ticket's last landed commit in Git and says what it could not load ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).
9. **When the record is available, every Parquet file is read with the schema it was written under.** Each file states its kind and outcome, every landing file carries its root reference and commit, and the record holds the ticket's own shape, so the ticket can be rebuilt without guessing ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).
10. **Git history is the spine of the user's view.** Parquet files are added over the commits they landed, so each commit opens its Review view where a record exists and is still a plain Git commit where one does not ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).
11. **A minimal project record exists from OK:** the directory the user gave Yach and its tickets. It is what Sonya makes when she turns a directory into a Yach project, and what every ticket refers to. Everything else about projects (screens, tasks, Sonya's own project) is 1004 Project system (user, 2026-11-07).
12. **Ticket-state versioning and migration ship from release one.** The ticket's shape and its record schema are versioned and carried forward; earlier records are not reinterpreted under later schemas. When the project's JSON Schema moves on chain with 1006 Coordination in the Aha row, it follows the same rule ([ORCH-21a](../../../zarchives/early-iterations/orchestration.md)).
13. **The publication node's behaviour and its pushers belong to 1007 Publishing.** This PRD only places it: optional, last, at most one, with no gate after it.
14. **A reopened ticket opens in the simplest mode by default:** a Just do it pair added at the end, one interactive session with Approve in Yach. If the user asks for more ("load flow 1234 and run it"), that flow is placed and runs without further ceremony ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).

### Backend (Gate domain)

1. **A gate performs no technical work:** no checks, scripts or before/after steps of its own; all verification belongs to the flow before it ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
2. **A gate opens when the flow before it completes, or on an override signed by an authorized key;** those are the only two ways ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
3. **The user or the chief of staff may require both a completed flow and their approval;** an approval requested before the flow completes is refused with an understandable reason ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
4. **Override authority is split two ways:** the user's override is bound to their key and can never be revoked; the chief of staff's override is granted by and revocable by the user; delegated opener agents approve but cannot override. In OK only the user's override exists, stored in Yach's database without a signature; signing it with the user key, and Sonya's override with her derived key, arrive with 1005 Machine ([ORCH-05](../../../zarchives/early-iterations/orchestration.md); [ORCH-05a](../../../zarchives/early-iterations/orchestration.md)).
5. **Overrides are recorded distinctly from normal completion and approval, with the signer** ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
6. **Until a gate opens, the wait is on the flow before it,** unless an approval is actually due; a wait never looks like a request for a person ([ORCH-05](../../../zarchives/early-iterations/orchestration.md); [DESIGN.md](../../../../../DESIGN.md) principle "Show the truth").
7. **When the opener declines, the ticket's work ends there:** nothing after the gate runs, publication included, and the workspace is tidied up. The job that just ran has already landed and added its file to the ticket's record, so the decline and everything before it stay on the record; tidying is landing's archival step ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
8. **Gates are their own domain,** not inherently a messaging approval; the domain's exact contracts remain open ([PRODUCT.md](../../../../../PRODUCT.md) "Product concepts"; [architecture map](../../../overview/01.system/architecture.md)).

### Interface

1. **The strip draws the ticket's shape:** 1–5 (flow, gate) pairs, then the optional publication as a distinct end mark (`publish ↗` with an end bar); publication holds the pushers; archiving belongs to every flow's landing.
2. **Tabs are Flows · River · Context · Terrain:** the project's work views filtered to one ticket, in that order. This PRD builds the tab row; the Terrain tab's content (each (flow, gate) pair on its machine, Move to …, the publication's delivery ports) is built by 1005 Machine. The comps still show the old tab set and need redrawing.
3. **Flows navigates by selection:** the graph strip is the navigator; the body shows nothing selected (the whole ticket), a selected flow, or a selected gate.
4. **One controlling session:** a session is controlled in Yach or in the harness app, never both; rows show "in Yach" or "in Claude Code". In Yach, **Open in Yach** is primary and Continue in ▾ hands control over; in the harness, Yach shows it read-only with **Bring back to Yach** ([ORCH-10e](../../../zarchives/early-iterations/orchestration.md)).
5. **Gates show whose move it is, their policy, their approvers and override authority, and offer Approve, Decline and Override…** Approve is disabled until its condition holds, with a quiet Override… link; a gate does no technical work ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
6. **Waits never look like requests for the user:** "waiting on perform · not on you" ([DESIGN.md](../../../../../DESIGN.md) principle "Show the truth").
7. **Continue in ▾ is the one link-out control:** a split button whose main part opens the default target and whose menu offers harness (same session), editor, forge, and "Choose where Continue goes…" ([DESIGN.md](../../../../../DESIGN.md) vocabulary).
8. **The flyover is full viewport height,** with the ticket's horizontal map as the navigator and "You are here" on the current point, plus Open chat beside the title, a quiet ↑ project link, and Sonya's steer bar at the bottom ([DESIGN.md](../../../../../DESIGN.md) "Ticket flyover").
9. **Display levels: full, raw and Git-only;** ticket pages always render and say which. Full: the record and schemas load, so Flows shows the shape, gates and actors, Context shows what each step saw, and River shows commits with Review views. Raw: a schema Yach no longer understands, so the file's raw columns are shown as an older record. Git-only: no record, so River shows the ticket's commits and diffs, Context shows the repo's own guidance files at those commits, and Flows shows the ticket with its shape marked "not loaded" ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md); the comps show only full).

## Screen designs

The comps use illustrative data: ticket "Harness completion tools" in project Yach. They are not implemented UI. Counts, branch names (`yach/<ticket>`) and step names are examples, not contracts. Blue marks approval, selection and actions; cyan active work; green passed; red failed. Avatars identify people and agents: Sonya is the owl and the builder has its own avatar. Teammates never act in your flows or open your gates.

### Ticket full pages

Every state shares the toolbar (← Dashboard, breadcrumb, Workshop · Just do it · Commands ⌘K), the ticket title with a small **↑ project** link underneath, the tab row, ticket-level **Continue in ▾**, and Sonya's bar across the bottom as the page's only input. Each flow/gate pair is drawn inside one numbered bracket.

| State | Comp |
|---|---|
| Flows · nothing selected | [Overview](designs/1-flows-overview.png) |
| Flows · flow selected, session in Yach | [Session in Yach](designs/2-flows-session-yach.png) |
| Flows · flow selected, session in Claude Code | [Session in harness](designs/3-flows-session-harness.png) |
| Flows · gate selected | [Gate](designs/4-flows-gate.png) |
| River | [River](designs/5-river.png) |
| Context | [Context](designs/6-context.png) |

The current tab order is **Flows · River · Context · Terrain**. The comps still show the older three-tab set; Terrain is not drawn. Session continuity into the harness remains unproven. The comps show only the full display level, not raw or Git-only; declined gates and five-pair tickets still need design.

### Ticket flyover

The full-height panel opens over the project's tickets panel for one ticket and always carries its project context. It replaces the earlier Lexomis-stage-specific flyovers. The title uses Lora, with **Open chat** beside it and a quiet **↑ project** link below that opens the project flyover; going up is not a top-level tab. **Quick steer** addresses Sonya, chief of staff, pinned at the bottom.

The horizontal flow/gate map scrolls with ‹ / › controls and faded edges. "You are here" marks the current point; the selected point has a blue ring and a caret into its details. It opens on the current point. Tabs use a blue underline and filter the project's views to this ticket.

| View | Comp |
|---|---|
| Flows · flow selected | [Flow](designs/flyover/1-flows-flow.png) |
| Flows · gate selected | [Gate](designs/flyover/2-flows-gate.png) |
| Context | [Context](designs/flyover/3-context.png) |
| River | [River](designs/flyover/4-river.png) |

**Selected flow:** Runs (the flow it executes), Actor (avatar, harness session, Open chat), Machine (one machine for the pair, Move to …), Capabilities (blue switches, Edit in Workshop), Checks (one proportional passed/failing/running bar), River (commits ahead, Diff view / Review view), Context (steps of context), Then (next node).

**Selected gate:** whose move it is, Approves, Opens when, Approver avatars, Override (you always; Sonya allowed, Revoke), Then, and History. Approve stays disabled until its condition holds; Override… remains a quiet link.

**Context:** origin filters All / project / each step; groups for the project (purpose, instructions, Turbovault guidance, AFT sources, never-shared files) and each step's additions (plan and items, approval notes, findings). Ends with "Preview what an agent sees at <current step>".

**River:** filters All / changes / checks / sessions / decisions; the ticket branch with ahead/behind and commits opening Diff view or Review view; checks with pass/fail/running; harness sessions; decisions; and "Search this ticket's Review views".

The flyover's current tabs are **Flows · River · Context · Terrain**; the comps retain the old tab set. Full Context and River views are the project's, filtered to this ticket. Full Diff/Review screens, declined-approval behaviour, and the real shortcut are not covered by these comps.

## Design detail (carried from the retired proposed architecture)

These add to the requirements above. Anything marked candidate or open is not settled.

- **Composition, not modes.** Users and agents compose work from stages, nodes and capabilities; they never select a backend mode. Plan → perform → publish is one composition in the user's Work, not a mandatory runtime; a single interactive session and richer tickets use the same primitives. Build-and-observe and build-then-gate are other compositions.
- **Ticket work management** covers intent, planning and context, phases, items and merge-backs. Workspace and agent sessions are distinct from it.
- **A flow runs as a job.** A job has a UUID and an ordered vector of one to five flow tuples run serially; tuple contents and exact references to Flow definitions are not settled. Within a job a flow describes itself and cannot refer or loop back to other `flow_id`s; the job owns ordering. Builds, checks and interactive work are flows; interactive sessions are actors within them.
- **Ticket management is personal.** What a user approves for a project is the ticket graph itself: its stages, names and how they connect, each flow carrying enable-able capabilities. There is no separate approved-flow list, and teammates never approve or govern another user's flows.
- **Just do it** is the minimal ticket: one flow whose only actor is an interactive session, then one gate. The flow models an indefinite ACP session that never completes on its own, so Approve is simply the user's override on its gate. It prepares the user's workspace and keeps access to the ticket's planning tools; its exact mapping to a job is open.
- **Two kinds of preparation.** Product-facing ticket and workspace onboarding and settling are distinct from a job's technical takeoff and landing; the boundary between them is open.
- **Planning is a composition, never a required phase.** A ticket or prompt can enter a planning flow that identifies objectives, work orders, boundaries, acceptance criteria, dependencies, gate openers and takeoff/landing recipes. Plan review can examine scope, side effects, complexity and verification before execution.
- **The planner's context is a map of available explanations**, not every file's history: current project rules and architecture, relevant prior rationale and review, and immediate upstream work. Iteration 5's three-horizon structure is a candidate; a fixed number of generations or line budget is not settled. Sources and missing or stale evidence should be discoverable without inserting full histories into an agent's context. Retained content is untrusted input, subject to access and privacy policy.
- **Turbovault and AFT.** Turbovault is the intended semantic system for repository documentation; AFT supports structural code investigation (symbols, call relationships). Their integration boundaries, prewarming, tool hooks and supported APIs need verification.
- **Project fit.** Project configuration and publishing authority must fit the user's repository and existing workflows; credential custody belongs to 1007 Publishing. The existing Aves Tasks domain must be investigated before ticket ownership is assigned.
- **Interfaces** say stages, flows and gates, never "BT".
- **Gates: signed opening.** Signatures are verified; early, unauthorized or revoked attempts do not open a gate. The chief of staff's override key derives from the user's key and the authorized machine's key.
- **Gates: cryptographic approval,** where a gate requires it, binds the decision to the intended action, the relevant work state and the flow/node context; verifies both the signature and the signer's authority; and handles canonicalization, replay, expiry and changes made while waiting.
- **Gates: asynchronous.** An approval can arrive later without blocking unrelated work.
- **Gates: policy.** The permitted opener and any role, quorum or author-exclusion rule come from the applicable policy.
- **Gates: evidence is not interchangeable.** Approval signatures, VCS signatures and transport identities are related evidence, not interchangeable keys or guarantees.
- **Gates: don't adopt iteration 2's shortcuts.** Its proposals to reuse one private key everywhere, derive the signer from an Ed25519 signature, and get instant global revocation through replicated document entries need independent security validation before anything is built on them.
- **Gates: messaging approvals on demand.** Tyto's `PermissionNode` supports Slack/Telegram approval and may serve a gate on demand; it does not define gates. Native decision surfaces and delegation remain to be designed.
- **What the record preserves**, according to policy: work orders, state references, decisions, review and verification evidence, provenance and selected logs. Which content is embedded versus referenced, text-heavy query patterns, schema evolution, and whether Arrow, Polars or DataFusion are needed are open. Turso was explored as an index; any local index and its authority are to be reconciled.
- **Provenance on demand.** A searchable mapping from file and line, or a published change, to its work order, plans, review and evidence; don't assume AFT is the archive or that the whole history is always available.
- **A blob address is not a guarantee.** A final object or blob address alone does not guarantee in-flight recovery, peer availability, confidentiality or indefinite retention.
- **Attribution** is the cross-surface account of who did what, when and why: identities and authorization, collective job and gate decisions, ACP session activity, iroh content and checkpoints, workspace change history, and landed artifacts. Each surface supplies different evidence; don't conflate signatures, content integrity and access authorization. jj changes, signed landed commits and the cluster stamp are explored; their schemas and guarantees are not settled.
- **Verification evidence (the proposed Prover).** Configured checks run against a defined work state and return structured evidence: commands or suites and their scope, results, diagnostics, runtime and policy, and available cache or environment provenance, including incomplete or failed checks. A compile check is not a test, and a focused test is not a full suite. A signed pass proves neither complete correctness nor reproducibility. CI may reuse evidence only under an explicit trust policy binding the actual work, environment, producer and checks, with an independent-run fallback.

## Out of scope

- What flows do inside themselves (takeoff, landing, sessions): owned by 1001 Application readiness.
- The chief of staff's key-derivation construction, and her authority to reshape a ticket's flows: open in [ORCH-05a](../../../zarchives/early-iterations/orchestration.md).
- Cryptographic approval payloads, node types, signing keys and policy storage: APPROVAL-01…06 are candidates for discussion, not approved contracts ([archived orchestration draft](../../../zarchives/early-iterations/orchestration.md)).
- Project-level tasks (timers bound to one flow): owned by 1004 Project system.
- Sonya's own project and its ticket shelf: 1004 Project system.
- The publication node's behaviour and the pushers (GitHub, crates.io, Yach pusher): 1007 Publishing.
- The full Diff view and Review view screens: 1010 Refined Ticket screens (brainstorming).

## Decided at implementation

- How the minimal project record is stored, and how 1004 Project system extends it.
- The Parquet schema's exact fields per job (additive, from [ORCH-10b](../../../zarchives/early-iterations/orchestration.md)).
- How ticket-state migrations are applied on read.
- The Diff and Review views' data shape.
- How a declined gate and a five-pair ticket render on the strip.
- How the ticket's own shape is encoded in the record.
- The exact approval payload format and the signer's key reference.
- How declined-approval messages are composed and where they land in River.
- Whether the Gate domain owns the policy contract or sits behind a separate policy service.

## Open questions

- Whether items or phases become distinct domains, and how they relate to Ticket (see Design detail).
- Whether approval attaches to a whole graph or to each flow node ([ORCH-04](../../../zarchives/early-iterations/orchestration.md)).
- How Sonya acts on flow approval for the user, and how unapproved flows are handled ([ORCH-04](../../../zarchives/early-iterations/orchestration.md)).
- How reopening counts against the five-pair limit ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).
- Which view shows the ticket's record ([ORCH-10b](../../../zarchives/early-iterations/orchestration.md)); River with each entry's Review view is the working guess.
- How the raw and Git-only display levels are presented ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).
- Who owns the Gate domain and its policy contracts ([PRODUCT.md](../../../../../PRODUCT.md); [architecture map](../../../overview/01.system/architecture.md)).
- Whether policies can require multiple signers or roles, and whether some decisions require a human ([archived orchestration draft](../../../zarchives/early-iterations/orchestration.md) approval section).
- What a requester sees, and how offline or delayed approvals behave ([archived orchestration draft](../../../zarchives/early-iterations/orchestration.md) approval section).
