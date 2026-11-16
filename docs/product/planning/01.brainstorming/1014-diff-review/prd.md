---
title: 1014 Diff and Review views
description: Brainstorming for the two lenses on a change — the commit and Yach's record of how it was made — with the canvas blocks, repository read and check evidence they need.
roadmap_row: oh-yeah
depends_on: [1002, 1004]
type: guide
updated: 2026-11-15
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/zarchives/early-iterations/orchestration.md
  - docs/product/overview/03.stories/0000-onboarding/oh-yeah.md
---

**Roadmap row:** Oh yeah (scoped — the Oh yeah stories ask a person to show the diff, say which checks ran, and hand work to a reviewer with its story attached; until this lands, River's links to the two lenses stay disabled and check results reach a canvas only as slot values an agent wrote).

**Owner:** Yach. The two lenses are screens of the interfaces that open them (the ticket interface `tickets_ui/`, the project page and the project flyover), the canvas blocks belong to the versioned Rhai ↔ Yach canvas API (`canvas_ui/`), and the repository read and the check evidence come from the Project domain's Git and from the record 1002 Ticket system already writes. No new bus domain is proposed.

## Purpose

Every change in Yach has two lenses: the commit as Git sees it, and Yach's record of how the work was made. The vocabulary names them, the ticket's record holds the second one, and River draws the links — but neither lens has a screen and the links are disabled. This PRD gathers the four things the lenses need: the Diff view and Review view screens and the links that open them; the canvas blocks that let an agent draw the commit graph and a commit's diff; a canvas host function that reads repository files at a commit; and check results that reach the canvas as structured evidence instead of only as values an agent typed.

## Requirements

### The two lenses

1. **The Diff view shows the change as Git sees it:** the commit, its files and its lines ([DESIGN.md](../../../../../DESIGN.md) vocabulary "Diff view / Review view").
2. **The Review view shows Yach's record of how the change was made:** sessions, tool calls, checks and decisions, read from the ticket's record — one Parquet file plus its decoding schema per job ([DESIGN.md](../../../../../DESIGN.md) vocabulary "Diff view / Review view"; [ORCH-10h](../../../../zarchives/early-iterations/orchestration.md)).
3. **The two lenses inspect the same change from different perspectives:** what changed, and how that work happened ([DESIGN.md](../../../../../DESIGN.md) vocabulary "Diff view / Review view").
4. **Both lenses open where the change is already listed:** River in the project page and in the project flyover's Changes, the ticket's River tab, and a ticket's flow details (1002 Ticket system; 1004 Project system).
5. **River's disabled links become live:** a selected change in the project River opens its Diff view or its Review view, and the flyover's Changes offers both (1004 Project system).
6. **A commit that has a record opens its Review view; a commit without one stays a plain Git commit.** The record's Parquet files are added over the commits they landed (1002 Ticket system, Git history requirement; [ORCH-10h](../../../../zarchives/early-iterations/orchestration.md)).
7. **Both lenses render at the three display levels — full, raw and Git only — and say which.** The fixed header keeps the small badge and its reason; a script's drawing is told the level, and built-ins that were not loaded are missing (1002 Ticket system, Interface (frame); [ORCH-10h](../../../../zarchives/early-iterations/orchestration.md)).
8. **Neither lens invades the user's disk.** The Diff view reads the repository of the project directory the user handed over; the Review view reads Yach's own record ([PRODUCT.md](../../../../../PRODUCT.md) "Never invade the user's disk"; 1002 Ticket system).

### Canvas blocks

9. **Two building blocks join the canvas API: a commit graph and a diff,** so an agent-written tab script can draw River's graph and a commit's file diff (1002 Ticket system, Interface (canvas)).
10. **They are building blocks, not styling:** a script places them and the theme decides how they look; scripts never set colours, fonts or pixel sizes (1002 Ticket system; [DESIGN.md](../../../../../DESIGN.md) "Visual system").
11. **They ship as part of the versioned canvas link** — the Rhai ↔ Yach canvas API of building blocks, host functions and command calls — and older script sets are upgraded on read to the current version (1002 Ticket system, versioning requirement).

### Reading the repository from a canvas

12. **A canvas host function reads repository files at a commit.** 1002 Ticket system lists it as out of scope; this PRD owns it (1002 Ticket system, Out of scope).
13. **It reads only inside the project directory the user handed over,** and never writes to it; it reads nowhere else on the user's disk ([PRODUCT.md](../../../../../PRODUCT.md) "Never invade the user's disk"; 1002 Ticket system).

### Check evidence

14. **Check results reach the canvas as structured evidence,** not only as slot values an agent writes (1002 Ticket system, design detail "Verification evidence (the proposed Prover)").
15. **The evidence is structured:** the commands or suites and their scope, the results, the diagnostics, the runtime and policy, and the available cache or environment provenance — including incomplete or failed checks (1002 Ticket system, same design detail).
16. **A pass is never more than it is:** a compile check is not a test, a focused test is not a full suite, and a signed pass proves neither complete correctness nor reproducibility (1002 Ticket system, same design detail).
17. **What did not run stays visible as a limitation, never as a pass** — a check that was skipped or too costly says so ([Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md), open-source contributor: "the diff and the checks that actually ran").
18. **CI may reuse a check's evidence only under an explicit trust policy** that binds the actual work, the environment, the producer and the checks, with an independent run as the fallback (1002 Ticket system, same design detail).
19. **A gate performs no technical work of its own:** no checks, scripts or before/after steps; all verification belongs to the flow before it (1002 Ticket system, Gate domain).

## Out of scope

- The record's storage format and schema fields: 1002 Ticket system.
- The Workshop's rooms and their researchers (stages, tasks, publication, context, terrain): 1010 Workshop.
- Publish flows and pushers: 1007 Publishing.

## Decided at implementation

- The Diff and Review views' data shape (1002 Ticket system).
- The exact Rhai host API for building blocks, built-ins and command calls, including the commit graph, the diff and the repository-read entries (1002 Ticket system).
- How canvas script sets are upgraded on read between canvas versions (1002 Ticket system).
- Where check evidence is stored, its schema fields, and how it is bound to the work state it was produced against (1002 Ticket system, record rules).

## Open questions

- Whether the Review view is the view that shows the ticket's whole record, or River does ([ORCH-10b](../../../../zarchives/early-iterations/orchestration.md)).
- Reading a teammate's records across chains ([ORCH-10f](../../../../zarchives/early-iterations/orchestration.md)).
- How a check's result becomes evidence: which command output Yach recognises, and what a check it cannot parse shows (1002 Ticket system, where check results reach the canvas only as slot values agents write).
- Whether the commit graph and the diff are one block or two, and what each draws when the record is missing (Git-only level) (1002 Ticket system, Interface (canvas)).
- Whether the repository read is limited to the commits the ticket's record names, or also reaches the project's current commit (1002 Ticket system, Out of scope; [PRODUCT.md](../../../../../PRODUCT.md)).
