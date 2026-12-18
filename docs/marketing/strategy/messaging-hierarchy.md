---
title: Messaging Hierarchy
description: Operational messaging hierarchy and channel adaptation matrix for Yach, aligned to strategy.md.
type: reference
status: active
updated: 2026-12-18
references:
  - README.md
  - docs/site/index.html
  - docs/engineering/guides/chat-conversations.md
  - docs/marketing/strategy/strategy.md
  - docs/marketing/strategy/pain.md
---

# Messaging Hierarchy

Operational messaging spine for [strategy.md](strategy.md), grounded in [pain.md](pain.md).

## 1. Master Anchor (Owned Surfaces and Catalogs)

- **Category:** Loop orchestrator (above your coding harness—not a model, not a replacement harness).
- **Primary line:** *The loop orchestrator for those who craft code.*
- **Outcome line:** *Build the right thing. The right way.*
- **One-sentence mechanical definition:** Keep any coding harness that speaks ACP (Claude Code, Codex, OpenCode, Goose, Pi); Yach runs the loop around it—isolated workspaces, managed builds, structured reviews, explicit gates, and cross-harness agent coordination.

## 2. Value Pillars (Ordered by Strategy WHYs)

### Pillar 1 — Nothing ships on "the agent said done" *(WHY #1: Trust over "done")*

- **Lead pain:** Agents delete failing tests, write tautological checks, or dump 1,000-line plausible diffs with no record of why.
- **Core message:** Agents propose; the gate disposes.
- **Deployed proof:** Ordered task plans + commit per task, Yach-managed build definitions, independent review stages with structured findings, reviewer quorum or human gates, and content-addressed Parquet ticket archives.

### Pillar 2 — Know which session needs you, across every harness *(WHY #2: Attention recovery)*

- **Lead pain:** 20–40 minute silent stalls in background `tmux` panes, tabbing across harnesses to see what stopped, and brittle wrapper-script burnout.
- **Core message:** One live view of what's running, what's waiting on you, and what landed—without terminal tetris.
- **Deployed proof:** Project-led delivery dashboard (`Needs you` / `In flight` / `Recently landed`), distinct visual states, streaming build rail, subagent inspector, desktop notifications, Slack/Telegram approvals, and Android P2P companion.

### Pillar 3 — Cross-harness agent cross-talk and continuity across limits *(WHY #3: Continuity across harnesses and compaction)*

- **Lead pain:** Carrying messages manually between sessions, hitting a rate limit and handing off via a scratch file, compaction dropping unfinished tasks, and `CLAUDE.md`/`AGENTS.md`/MCP drift across tools.
- **Core message:** Your agents talk directly to each other—even across completely different harnesses—while durable ticket state outlives any single session, compaction, or plan cap.
- **Deployed proof:** Cross-session `@` messaging between tickets/sessions on different harnesses (e.g., Claude Code, Codex, OpenCode, Goose, Pi, Gemini CLI, Antigravity), durable Ticket Workbooks, task/review records and build logs outside chat history, and unified teams/skills/MCPs across ACP harnesses.

### Pillar 4 — Your harness, your checkout, your machines *(WHY #4: Zero-risk local sovereignty)*

- **Lead pain:** Cloud lock-in, rogue `git reset --hard`, laptops pinned by parallel builds, and tools that force whole-team migration.
- **Core message:** Keep your harness, keep your checkout untouched, offload heavy builds to your own box over P2P, and adopt solo—upstream and teammates never have to install Yach.
- **Deployed proof:** Any ACP harness, isolated execution workspaces + automatic merge-back, encrypted `iroh` P2P machine pairing and remote stage placement, and `YachShare` only when teammates opt in.

## 3. Channel Adaptation

| Channel | Lead with | Never lead with |
|---|---|---|
| **Package catalogs & OS metadata** (`deb`, `rpm`, `AUR`, `winget`, `choco`, `.desktop`) | Master anchor + 1-line harness-agnostic summary | Long pain narratives |
| **`yach.fun` & `README.md`** | Master anchor → 3-layer stack → 4 Pillars (with cross-harness cross-talk + failure-mode receipts) | Unsourced telemetry claims or unshipped automation |
| **Show HN / Lobste.rs / Engineering essays** | Specific failure mode (Pillar 1–3) + real run / architecture receipt | Abstract "what is a loop orchestrator?" category pitch |
| **Reddit / X / Bluesky pain threads** | Single matching pain + 30–45s uncut clip (e.g., cross-harness cross-talk, gate rejecting a bad plan, build rail) | Generic product links or feature lists |
| **Comparison pages & GEO (`yach.fun`)** | Pillars 1–4 contrasted cleanly against `tmux`+worktrees, unattended loops, IDE-only agents, and peer multi-session wrappers (`Conductor`, `claude-squad`, `Vibe Kanban`, `Superset` — which wrap panes/worktrees without enforced stages, independent review/quorum gates, managed builds, durable archives, or cross-harness cross-talk) | Competitor bashing |
| **Co-builds & colleague shares** | Real run on readable code + `YachShare` story between existing installs | Mandated repo configs or PR badges |
