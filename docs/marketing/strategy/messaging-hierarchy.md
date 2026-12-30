---
title: Messaging Hierarchy
description: Operational messaging hierarchy, three value pillars, and channel adaptation matrix for Yach, aligned to strategy.md and audience.md.
type: reference
status: active
updated: 2026-12-29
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

- **Category:** Loop orchestrator (the layer above your coding agents—not a model, not a replacement harness).
- **Primary line:** *The loop orchestrator for those who craft code.*
- **Outcome line:** *Build the right thing. The right way.*
- **Product definition:** Keep the coding agents you already trust. Yach runs the work around them—giving agents the context and structure to execute cleanly, turning how you build into reusable workflows that improve over time, and keeping every change reviewable and traceable on your own machines, with no cloud or accounts.

## 2. Three Value Pillars

*All customer-facing fields below (Value statement, Why it matters, Core message, and User-facing product linkage) stay strictly jargon-free. Product proof is internal reference.*

### Pillar 1 — Compounding Process

- **Value statement:** *Your process is an asset, not a prompt.*
- **Why it matters:** Writing rules in prompts doesn't stick. Re-explaining your standards and build commands every morning—only for an agent to improvise a command three turns later—burns time and tokens without ever making tomorrow faster.
- **Core message:** Describe how you build once, measure it, and evolve it over time. Every ticket follows it, and every improvement you make upgrades every future ticket across every coding agent you use.
- **User-facing product linkage:** Save your stages, real build commands, permissions, and recurring upkeep tasks once and reuse them across projects. Test workflow changes safely before applying them, see where your tokens and hours actually go, and let built-in research agents suggest fixes from your finished work.
- **Product proof (internal):** Reusable `(flow, gate)` **phase sets**, **Yach-managed project builds**, **task and review schemas**, **permission sets**, **teams/agents/skills/commands**, and scheduled or event-driven **Routines** layered `Global → Project → Ticket` (`Projects · N` linking); **the Workshop** (`Work`, `Context`, `Machines`, `App`) with room researcher agents and **disposable trial runs**; and five live **Reports** (*Usage by Work*, *Usage by Provider*, *Allowance Burn*, *Allowance Pace* + in-chat pace ring, and *Velocity*).

### Pillar 2 — Set Up Agents for Success

- **Value statement:** *Give every agent the exact context and structure it needs to work efficiently and effectively.*
- **Why it matters:** Coding agents burn turns, drift off course, and stall when they have to guess how a project works, dig through bloated chat history, or wait on you to copy errors and updates between terminals.
- **Core message:** Remove the guesswork before an agent writes a line of code—handing every step clean context, clear tasks, and real build commands while letting agents coordinate directly and interrupting you only when your judgment matters.
- **User-facing product linkage:** Start each stage with a fresh session handed the exact plans, docs, and tasks it needs—never raw scrollback. Let agents across different coding tools message each other directly, run heavy builds on your own paired machine while leaving your checkout untouched, and see what actually needs you from your desk or phone.
- **Product proof (internal):** Runs **any ACP harness** with per-stage provider/model selection; **one fresh session per stage** fed curated context via **Ticket Workbooks, structured Tasks, and indexed MCP Vaults**; **Yach-managed build definitions** with streaming `stdout`/`stderr` rail; isolated Git worktrees with warm cache mappings and automatic Merger conflict recovery; direct **cross-harness `@` agent cross-talk**; multi-project **Delivery Dashboard** (`Needs you` / `In flight` / `Recently landed`) and **My Day**; and encrypted `iroh` P2P pairing to your own **build box** and **Android companion app**—with zero vendor cloud.

### Pillar 3 — Craft at Scale

- **Value statement:** *Take on bigger, harder work without losing control of your codebase.*
- **Why it matters:** Pushing lots of code isn't shipping faster when a focused change turns into a 1,500-line rewrite, review feedback arrives as raw text you have to sort by hand, a failing test disappears, and closed terminals erase *why* files changed.
- **Core message:** Keep small fixes effortless and add real structure only as the job grows—so large changes land cleanly, reviews are actionable, and you can always trace why a line was built that way.
- **User-facing product linkage:** Start with a simple chat for quick fixes or break big features into ordered steps with clear dependencies. Turn messy agent reviews into structured findings you can approve or send back, let multiple agents debate tricky choices before code lands, inspect file impact at a glance, and keep a permanent, shareable record of every plan, review, and decision.
- **Product proof (internal):** Proportional tickets (*Just do it* → *Build and watch* → multi-stage delivery); **visual Task dependency DAGs** with embedded **`jj` task-linked blame** over clean Git history; **file impact heat maps**; build-until-green loops; structured **Review findings** and per-finding adjudication + PR feedback workflows; **live multi-agent Debate rooms** (proposals, role quorum, human steering); human or reviewer-quorum **Gates** and credential-isolated **Publication** pushers; **external-event Routines**; and compressed **Parquet ticket archives** (`git am` task patches, workbook versions, reviews, build logs, chats—loadable by teammates over encrypted `YachShare`).

## 3. Channel Adaptation

| Channel | Lead with | Never lead with |
|---|---|---|
| **Package catalogs & OS metadata** (`deb`, `rpm`, `AUR`, `winget`, `choco`, `.desktop`) | Master anchor + 1-line harness-agnostic summary | Long pain narratives or compliance jargon |
| **`yach.fun` & `README.md`** | Master anchor → 3-layer stack → 3 Value Pillars (*Compounding Process*, *Set Up Agents for Success*, *Craft at Scale*) | Bureaucratic "governance" framing, "project manager for robots", or internal jargon |
| **Yach Blog / Show HN / Lobste.rs** | Deep engineering breakdown of one builder loop (fixing a build/process once, setting agents up with clean stage context, or shipping a 20-task feature with structured reviews) + real receipt | Abstract "what is a loop orchestrator?" category pitch |
| **Reddit / X / Bluesky pain threads & developer eye candy** | Matching daily friction + 30–45s uncut clip (Workshop researcher trial, fresh-stage context handoff, cross-harness `@` cross-talk, live Debate room, file impact heat map) or weekly *Usage by Work* / *Allowance Pace* / *Velocity* chart | Generic product links or feature lists |
| **Comparison pages & GEO (`yach.fun`)** | Pillars 1–3 contrasted against DIY `tmux`+worktrees, parallel session launchers (`Conductor`, `claude-squad`, `Vibe Kanban`, `Superset`), pure-harness multi-agent tools (`Antigravity Teams`, `Grok Bots`, `T3`), cloud background agents (`Cursor` / `Codex` Cloud), and unattended loops | Competitor bashing |
| **Co-builds & colleague shares** | Real run on readable code + loadable ticket story shared directly between existing installs | Mandated repo configs or PR badges |
