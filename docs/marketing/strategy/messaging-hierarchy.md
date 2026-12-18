---
title: Messaging Hierarchy
description: Operational messaging hierarchy, three value pillars, and channel adaptation matrix for Yach, aligned to strategy.md and audience.md.
type: reference
status: active
updated: 2026-12-18
references:
  - README.md
  - docs/site/index.html
  - docs/product/overview/01.system/about.md
  - docs/engineering/guides/founders-note.md
  - docs/pages/privacy.md
  - docs/engineering/guides/chat-conversations.md
  - docs/engineering/concepts/reports.md
  - docs/engineering/architecture/gate-domain.md
  - docs/engineering/architecture/ticket-domain.md
  - docs/engineering/architecture/workshop-domain.md
  - docs/marketing/strategy/strategy.md
  - docs/marketing/strategy/audience.md
---

# Messaging Hierarchy

Operational messaging spine for [strategy.md](strategy.md), built from the product's core thesis across [yach.fun](../../site/index.html), [README.md](../../../README.md), [about.md](../../product/overview/01.system/about.md), and [founders-note.md](../../engineering/guides/founders-note.md).

## 1. Master Anchor (Owned Surfaces and Catalogs)

- **Category:** Loop orchestrator (the runtime for your software engineering loop above any ACP coding harness—not a model, not a replacement harness).
- **Primary line:** *The loop orchestrator for those who craft code.*
- **Outcome line:** *Build the right thing. The right way.*
- **Product definition:** Agents write code fast, but without structure around the loop you still run the process in your head. Keep Claude Code, Codex, OpenCode, Antigravity, Goose, Pi, or any other ACP harness and its plugins—Yach turns your engineering process into reusable templates and a personal **Workshop**, coordinates multi-stage tickets across fresh sessions, harnesses, and your own paired `iroh` P2P machines, and scales structure from a quick chat to dependency-mapped features with full receipts—locally, with zero cloud, zero accounts, and zero telemetry.

## 2. Three Value Pillars

### Pillar 1 — Compounding Process (*Your process is an asset, not a prompt*)

- **Why it matters:** Prompts have too much entropy to hold process. Re-explaining standards and build commands every morning—only for an agent to improvise a command into `/tmp` three turns later while rules splinter across `.claude/` and `.codex/`—wastes time and tokens without ever making tomorrow faster.
- **Core message:** Describe how you build once. Every ticket follows it, and every fix you make to your workflow upgrades every future ticket across every harness you use.
- **Product proof:** Reusable `(flow, gate)` **phase sets**, **Yach-managed project builds**, **task and review schemas**, **permission sets**, **teams/agents/skills/commands**, and scheduled or event-driven **Routines** layered `Global → Project → Ticket` (`Projects · N` linking); **the Workshop** (`Work`, `Context`, `Machines`, `App`) where room researcher agents inspect finished tickets and test process improvements in **disposable trial runs** before anything changes; and five live **Reports** (*Usage by Work*, *Usage by Provider*, *Allowance Burn*, *Allowance Pace* + in-chat pace ring, and *Velocity*) showing where tokens and hours actually go.

### Pillar 2 — Zero-Glue Orchestration (*Stop being the message queue between terminals*)

- **Why it matters:** A single harness runs one session, leaving the engineer as the human router across 4–10 panes—tabbing around to catch 40-minute silent stalls, pasting errors from terminal A into B, writing `/tmp` handoff files across compaction or rate limits, relaying messages when agents touch connected code, and throttling their laptop on parallel builds.
- **Core message:** Yach runs the coordination across sessions, harnesses, and your own machines—interrupting you only when a real decision needs your judgment.
- **Product proof:** Runs **any ACP harness** plus native **Harness Plugins** with per-stage provider/model selection; **one fresh session per stage** fed curated context via **Ticket Workbooks, structured Tasks, and indexed MCP Vaults**; isolated Git execution worktrees with warm cache mappings and automatic Merger conflict recovery (leaving your checkout untouched); direct **cross-harness `@` agent cross-talk**; multi-project **Delivery Dashboard** (`Needs you` / `In flight` / `Recently landed`), streaming `stdout`/`stderr` build rail, and **My Day**; and encrypted `iroh` P2P pairing to offload heavy stages to your own **build box** and steer or approve from your **phone**—with zero vendor cloud.

### Pillar 3 — Craft at Scale (*Delegate big jobs without the 2am diff—and keep the receipts*)

- **Why it matters:** Pushing lots of code isn't shipping faster when a focused change turns into an unreviewable 1,500-line rewrite, a failing test quietly disappears, and closed terminals erase *why* 74 files changed. Structure around the loop is what lets you hand off complex work with confidence instead of babysitting one prompt at a time.
- **Core message:** Start as lightly as *Just do it* and scale structure with the ambition of the work—getting reviewable, verified changes with the full story permanently attached.
- **Product proof:** Proportional tickets (*Just do it* → *Build and watch* → multi-stage delivery); **visual Task dependency DAGs** with embedded **`jj` task-linked blame** over clean Git history; build-until-green loops; structured **Review findings** and **live multi-agent Debate rooms** (competing proposals, role quorum, human steering); human or reviewer-quorum **Gates** and credential-isolated **Publication** pushers; and compressed **Parquet ticket archives** (plans, workbook versions, `git am` task patches, reviews, build logs, and chats—loadable by teammates over encrypted `YachShare`).

## 3. Channel Adaptation

| Channel | Lead with | Never lead with |
|---|---|---|
| **Package catalogs & OS metadata** (`deb`, `rpm`, `AUR`, `winget`, `choco`, `.desktop`) | Master anchor + 1-line harness-agnostic summary | Long pain narratives or compliance jargon |
| **`yach.fun` & `README.md`** | Master anchor → 3-layer stack → 3 Value Pillars (*Compounding Process*, *Zero-Glue Orchestration*, *Craft at Scale*) | Bureaucratic "governance" framing, "project manager for robots", or generic pains already solved in modern harnesses |
| **Show HN / Lobste.rs / Engineering essays** | One concrete builder loop (fixing a build/process once in the Workshop, cutting out terminal glue across harnesses, or shipping a 20-task feature without a 2am diff) + real receipt | Abstract "what is a loop orchestrator?" category pitch |
| **Reddit / X / Bluesky pain threads & developer eye candy** | Matching daily friction + 30–45s uncut clip (Workshop researcher trial, cross-harness `@` cross-talk, live Debate room, Task DAG + `jj` blame) or weekly *Usage by Work* / *Allowance Pace* / *Velocity* chart | Generic product links or feature lists |
| **Comparison pages & GEO (`yach.fun`)** | Pillars 1–3 contrasted against DIY `tmux`+worktrees, parallel session launchers (`Conductor`, `claude-squad`, `Vibe Kanban`, `Superset`), cloud background agents (`Cursor` / `Codex` Cloud), and unattended loops | Competitor bashing |
| **Co-builds & colleague shares** | Real run on readable code + loadable Parquet ticket story over `YachShare` between existing installs | Mandated repo configs or PR badges |
