---
title: 1004 Project system
description: Designed project pages and flyover, with ticket and task views, shared context, change history, and a conversation with Sonya.
roadmap_row: aha
depends_on: [1001, 1002, 1003]
type: guide
updated: 2026-11-10
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Designed 2026-11-06; product and design are happy with it, engineering hasn't signed off. Not implemented. Comps: [Project full pages](#project-full-pages) (six tabs) and [Project flyover](#project-flyover) (six sections).

**Roadmap row:** Aha (full build: every Aha's "after" frame is a project screen with Now plus one newly unlocked view; the whole project UI is the canvas the Aha row paints on).

**Owner:** Yach. The backend extends the Project domain scaffold from 1002 Ticket system (the project record, workspace records, typed slots, canvas scripts and permission-set overrides) with tasks and agent projects. The interface grows 1002's minimal Project view (the page shell with only the Flows tab's Tickets section active) into the full pages and flyover; `dashboard_ui/` (formerly `delivery_ui/`) already shows live tickets from 1002 and gains tasks here.

## Purpose

The project full pages and project flyover are the user's view across a whole project: what's happening, most important first (Now); where every ticket and task is (Flows); what flowed (River); what agents work from (Context); where work lives and how it moves (Terrain); and a conversation with Sonya about the project (Manage). The flyover is the project's own sidebar, always reachable. This PRD builds both, the project's scheduled tasks, and the list of agent projects that open in the same interface. The machine-facing views (the Terrain tab and the flyover's Machines and Network sections) are built by 1006 Machine; this PRD gives them their place in the shell.

## Requirements

### Full pages

1. **Project full-page shell:** toolbar (← Dashboard · Yach · Projects / *project*; right-aligned Workshop, **Just do it** (the only filled button), Commands ⌘K), the project title in Lora, six tabs in order **Now · Flows · River · Context · Terrain · Manage**, and Sonya's bar full width at the bottom.
2. **Now is Sonya's report card on the project's health:** it leads with what most needs you, then smaller stories, a facts column and an overnight-tasks strip, and she can rearrange it like bricks on request.
3. **Flows lists tickets** (flows as pills, gates as diamonds, next move with any action in place) **and, below them, Tasks**.
4. **Tasks are a project's scheduled upkeep:** a task is a timer (schedule plus retry) bound to exactly one flow, never a gate; each firing spawns a job that succeeds or fails; a task is drawn as a single pill with a clock icon; area ownership uses GitHub CODEOWNERS; where the user is a codeowner, a task on one or more of their machines can own that area, and tickets propose changes there for the task to reconcile; where a task's output can go depends on the capabilities (such as a pusher) attached to its flow; the interface says tasks and shows job identifiers only in detail ([ORCH-04](../../../zarchives/early-iterations/orchestration.md) "Project tasks").
5. **River draws `main` as a line with landings:** an approver avatar, or a clock for a task's landing; ticket branches with ahead/behind and code-face flow names; your copy; a selected change opens its Diff view or Review view.
6. **Context filters by project, ticket, step and task:** From the project (including actor roles), Knowledge base (Turbovault notes, "Open Refined Context view →"), What every ticket gets (the context each ticket receives, plus templates for run-level metadata, "Preview what an agent sees"), Added by tickets, Proposed for docs, Learned. Warm-tagged items are ready before work starts, prepared at takeoff.
7. **Manage is a conversation with Sonya about the project,** the planned home for editing project values (machines, actors, delivery), never the Workshop. First touch happens here; it is built by 1003 Onboarding sequences ([DESIGN.md](../../../../../DESIGN.md) "In design next" §1).
8. **Continue in ▾ is the one link-out control,** appearing where there is one obvious item to continue from ([DESIGN.md](../../../../../DESIGN.md) vocabulary).
9. **Builds on 1002's minimal Project view.** 1002 Ticket system builds this shell with all six tabs visible, Flows active showing only Tickets, and the other five disabled. This PRD enables the other tabs, adds the Flows filters and Tasks, and points the ticket's ↑ project link at the project flyover instead of 1002's Back to project command (1002 Ticket system, Interface (navigation); user, 2026-11-10).

### Flyover

1. **Six accordion sections, one open at a time, Sonya pinned at the bottom:** Readiness, Changes, Machines, Actors, Network, Tasks; Machines and Network are built by 1006 Machine ([DESIGN.md](../../../../../DESIGN.md) "Project flyover").
2. **Readiness is a plain checklist, checked on this machine:** local work never needs publishing; a missing pusher is a gap, not a blocker.
3. **Changes is one map of changes:** `main` with landings, tags and approver avatars; ticket branches with ahead/behind; the working copy and the guard on uncommitted files; opening a change offers the Diff view and the Review view.
4. **Actors and Tasks:** Actors lists only identities you control (you, Sonya, pushers); external-destination pushers come with 1005 Publishing, and the Yach pusher for encrypted sharing comes with 1007 Coordination. Until its owning PRD lands, each pusher remains not chosen in Readiness; Actors initially shows you and Sonya. Tasks lists scheduled upkeep with schedule, machine, last result and next run.

### Build caches

1. **The root includes the project's build caches by convention,** so work starts warm; because a (flow, gate) pair runs whole on one machine in one workspace that is not cleared until landing, the cache keeps warming as the flow builds ([ORCH-10g](../../../zarchives/early-iterations/orchestration.md)).
2. **Landing records each cache it loaded, typed so takeoff can always map it again:** for each cache (for example `.turbo`, sccache, the cargo registry), what kind it is, where it was mounted in the workspace, its `iroh-blob://` reference, and what it was keyed on (lockfile, toolchain, commit). If a cache's content is gone, takeoff still knows exactly what was loaded and rebuilds it cold from Git, saying so ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).
3. **Disk and caches (design detail, not settled).** Workspace layout must account for host disk as well as compute. Isolated source/target directories with sccache, shared caches and serialized use of a warm workspace are explored; their performance, compatibility and footprint need measurement. Rust-analyzer responsiveness and existing Cargo/target configuration matter, as do Turbo, Python, Go and Java workflows. Nix flakes, sccache and tool caches are candidates; no guaranteed cache hit, flat disk use or universal hermeticity is assumed, and shared caches can influence verified outputs.

### Session tooling and permissions

Everything here is harness-neutral, like skills: defined once and applied to whichever harness a flow uses. OpenCode is one example of a harness, not the target.

1. **Session tooling covers MCP servers, harness-native plugins (and their skills, hooks and commands where the harness has them), and command-line tools with their logins,** handled as a whole per session, not just Yach's own MCP tools ([ORCH-10d](../../../zarchives/early-iterations/orchestration.md)).
2. **A flow's permission buckets are applied to each harness through that harness's own permission settings.** The buckets themselves are harness-neutral: 1001 Application readiness defines the five platform sets, and 1002 Ticket system lets custom sets be defined globally and overridden per project. This PRD translates them for each harness ([ORCH-10d](../../../zarchives/early-iterations/orchestration.md); user, 2026-11-10).

### Agent projects (not designed yet)

1. **Sonya's own project arrives here,** built on the Project domain scaffold from 1002 Ticket system: kept in Yach's own directories, preloaded with a shelf of standalone tickets, all unstarted except Welcome, never chained; Sonya does not route between them. From here on an unlock is a gate in one of her tickets opening, and her reasons land in that ticket's record. In OK, before this exists, unlocks are tracked by the platform alone ([ORCH-05b](../../../zarchives/early-iterations/orchestration.md); user, 2026-11-07).
2. **Agent projects are listed beside the user's own:** Sonya's project and each Workshop researcher's project (stage, task, publication, context, terrain). The user can flip between their projects and agent projects at any time and open any of them in this same project interface ([ORCH-05b](../../../zarchives/early-iterations/orchestration.md)).
3. **Every agent project is always tidy whenever the user looks;** keeping it so is the agent's job, never the user's ([ORCH-05b](../../../zarchives/early-iterations/orchestration.md)).
4. **Every project is marked per machine** as either a Yach agent on this machine or a user repository on this machine.

## Screen designs

The comps are canonical design references using illustrative data, not implemented UI. Branch names (`yach/<ticket>`) and tag ownership are not settled contracts. Blue marks approval, selection and actions; cyan active work; green passed; red failed. Avatars mark identities and network peers only; checklists and machine rows stay plain, without decorative emoji. Teammates never approve your gates or act inside your flows.

### Project full pages

The six tabs have thin line icons: document (Now), o–o (Flows), wavy lines (River), layers (Context), mountain (Terrain), sliders (Manage). The active tab is underlined in blue; there are no grouping labels or dividers. Sonya's bottom bar includes her owl avatar. The Workshop toolbar action opens the separate Workshop, not a project editor.

| View | Intent | Comp |
|---|---|---|
| Now | What's happening, most important first | [Now](designs/1-now.png) |
| Flows | Every ticket and task, and who owes the next move | [Flows](designs/2-flows.png) |
| River | Changes, checks, sessions, decisions and task runs | [River](designs/3-river.png) |
| Context | What agents work from, proposals and learning | [Context](designs/4-context.png) |
| Terrain | Work on machines and movement between destinations | [Terrain](designs/5-terrain.png) |
| Manage | Sonya's conversation and planned project-value editing home | [Manage](designs/6-manage.png) |

Continue in ▾ appears on an active ticket in Flows, a selected change in River, or the lead story in Now. Its main action opens the default destination; its menu offers the same harness session, editor, forge, and "Choose where Continue goes…".

Terrain zooms between Project, Machine and Flow, placing tickets and tasks on the machine where they run, with the repository hub and delivery ports; known keys sit beyond a dashed boundary. The flyover's machine sections and Terrain content belong to 1006 Machine.

### Project flyover

The project's own sidebar opens from the project page or anything below it, including a ticket or flow, and does not change per ticket. It has a dedicated shortcut; ⌘P in the comps is a placeholder. Each section summarizes a full project view where one exists.

| Section | Intent | Comp |
|---|---|---|
| Readiness | Setup on the machine currently in use | [Readiness](designs/flyover/1-readiness.png) |
| Changes | What changed, what is in flight and where this copy stands | [Changes](designs/flyover/2-changes.png) |
| Machines | This machine and other machines carrying your authority | [Machines](designs/flyover/3-machines.png) |
| Actors | Identities acting for you in this project | [Actors](designs/flyover/4-actors.png) |
| Network | Online machines and known public keys | [Network](designs/flyover/5-network.png) |
| Tasks | Scheduled upkeep, last result and owned areas | [Tasks](designs/flyover/6-tasks.png) |

Actors is never an address book. Network shows your peer world: your machines and known, enabled public keys, including teammates. Sharing with a teammate still needs its own interface. Tasks shows schedule, machine, last result, next run, and "Your areas in CODEOWNERS"; its full page is the Tasks group below tickets in Flows. Changes opens the Diff view (commit and files) or Review view (Yach's record of sessions, tool calls, checks and decisions).

Project-value editing, sharing, moving work to another machine, full Diff/Review screens, the initial project view, and real shortcuts are outside these comps or remain open below.

## Out of scope

- Editing project values: parked as a Manage conversation; no design.
- Sharing with teammates: tabled.
- The Terrain tab and the flyover's Machines and Network sections: 1006 Machine.
- Moving a ticket's work to another machine: the Machines screen in 1011 Refined Workshop (brainstorming).
- The full Diff view and Review view screens: 1010 Refined Ticket screens (brainstorming).

## Decided at implementation

- How `dashboard_ui/` adds live task data (1002 Ticket system already relinks it to live tickets).
- How a task's job records are stored.
- Where Sonya's project lives on disk (in Yach's own directories).
- A task's run-level retry policy: Aves Flow's cron triggers carry the schedule, but no retry policy exists yet; it may be a small Flow addition.
- The brick model behind Now (a fixed library or generated, direct dragging, persistence).
- Tag ownership, and how River draws a ticket's refs (1002 Ticket system commits each opened gate's work as `yach/<ticket>/<stage number>`; the comps' `yach/<ticket>` branch is illustrative).
- The weighting model for the global orbit (1002 Ticket system counts stages completed out of all stages in flight).
- How caches are keyed and mounted per ecosystem.
- How harness configuration is materialized (never touching the user's own config), and how it coexists with repo- or user-owned harness files.
- How buckets map onto each harness's native permission model.
- How plugins and command-line tools are installed and scoped per session.

## Open questions

- Which view a project opens on once unlocked.
- Whether the project tabs' contents are canvases drawn by agent-written scripts, like the ticket tabs in 1002 Ticket system (user, 2026-11-10: "the content within the tabs is meant to be a canvas for agents to set up, on the project").
- Real shortcuts and command names.
- Where actor **roles** (identities acting for the user) finally live: Context and Terrain, or a block of their own (1008 Workshop).
- Who establishes a project's context (for example Sonya proposing it while orienting) and how warm marks are honoured.
- Whether the project's per-ticket templates (requirements, plan, landing notes) join the validator-governed project spec.
- Which gates in Sonya's tickets open on the user's actions and which on her own approval ([ORCH-05b](../../../zarchives/early-iterations/orchestration.md)).
- How OK's platform-tracked unlocks carry over into Sonya's project when it arrives.
- Where the flip to agent projects lives (proposed: a toggle in the project navigator).
- How a researcher's project shows its trials and what it has learned.
- How plugins are installed and scoped per session without touching the user's own harness configuration ([ORCH-10d](../../../zarchives/early-iterations/orchestration.md)).
