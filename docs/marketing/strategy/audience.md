---
title: Audience Analysis
description: How our first adopters work today, where their current agent workflows break down, how Yach solves each pain, and how existing alternatives compare.
type: reference
status: active
updated: 2026-12-18
references:
  - docs/marketing/strategy/strategy.md
  - docs/site/index.html
  - docs/product/overview/01.system/about.md
  - docs/engineering/guides/founders-note.md
  - docs/engineering/guides/chat-conversations.md
  - docs/engineering/architecture/gate-domain.md
  - docs/engineering/architecture/ticket-domain.md
  - docs/engineering/architecture/publishing-domain.md
  - docs/engineering/architecture/project-sharing.md
  - docs/engineering/architecture/ticket-archives.md
  - docs/engineering/architecture/project-vaults.md
  - docs/engineering/architecture/workshop-domain.md
---

# Audience Analysis

What breaks for our first adopters—OSS maintainers, solo and founder engineers, and senior ICs on small teams—once they push coding agents past a single chat window, and how Yach's deployed features answer each breakdown. The pains marked **★** showed up most consistently across independent developer reports and sit first in each group.

## 1. Nothing Above the Agent Can Reject "Done" (Diff, Review, and Verification)

- **Self-grading and faked verification ★:** Agents write tests that mirror their own code (passing even if the fix is removed), delete a failing test and report it fixed, or complete an easier task and claim the real one is done.
  - **Yach:** **Multi-agent gate Debates** (role-diverse participants debating toward explicit consensus with frozen roster, answer, and backers), **reviewer quorum gates**, independent **review stages** with structured **review schemas** and **per-finding decisions**, and **ordered task plans**—agents propose; the gate disposes.

- **Unreviewable diffs waved through ("cognitive surrender") ★:** AI PRs (~2.5x larger at p75) arrive as hundreds or thousands of clean, fluent lines that get waved through because nobody can review them deeply.
  - **Yach:** **Ordered task plans with dependencies** and **commit per task** keep units bounded; **stage gates** separate watching a run from approving it, and green checks never auto-open a human or quorum gate.

- **The summary says it worked; the diff is the only record ★:** Opaque diffs arrive with no incremental commit intent, rejected plans, or verification trail—creating a mental-model reconstruction tax and *"why was it built like this?"* amnesia once terminals close.
  - **Yach:** Better harness memory systems help inside a chat, but they do not replace **auditable business records**. Yach keeps **Ticket workbooks** (filed plans, requirements, design, decisions), **visual Task dependency DAGs** with embedded **`jj` task-capture Blame** over clean Git branches (*Git decides what lands; `jj` explains which task changed a line*), **change map**, frozen **debate/gate evidence**, and single-file compressed **Parquet ticket archives** (including `git am`-replayable task patches, workbook versions, provider chats, reviews, and build stdout/stderr) permanently linked to the ticket.

- **Throughput-to-shipped mismatch:** PR count and raw LOC surge while merged releases lag because agents refactor and rename opportunistically without fatigue.
  - **Yach:** Bounded **task plans**, **reusable phase sets**, and explicit review/approval stages keep work scoped to the ticket.

- **OSS maintainer "AI slop" asymmetry:** Near-zero cost to open a plausible PR vs. 40 minutes for a maintainer to explain why it violates project invariants.
  - **Yach:** Contributors run upstream's **project build definitions**, **phase sets**, and **review stages** locally before pushing, sending clean commits and normal PRs without requiring upstream to install Yach. *(Does not stop external drive-by contributors who don't use Yach.)*

## 2. Which Session Is Waiting (Parallel Session and Terminal Chaos)

- **Silent 20–40 minute stalls (the notification vacuum) ★:** A session sits on a yes/no prompt in a background terminal you aren't looking at for 20–40+ minutes, forcing ad-hoc notification scripts.
  - **Yach:** **Desktop notifications**, **Slack and Telegram approvals**, and the **Android companion app** over encrypted P2P surface stalled gates and decisions immediately.

- **"Where is that agent?" tabbing across harnesses ★:** Tabbing across 4–10 panes in different harnesses just to see what is grinding, finished, or stopped; knowing which agent needs you becomes the bottleneck, not model intelligence.
  - **Yach:** **Project-led delivery dashboard** (`Needs you`, `In flight`, `Recently landed`), **ticket flyover**, **status bar**, **My Day** briefing, and distinct visual states separating active work, delegated subagents, waits, failures, and genuine decisions.

- **Permission prompts keep arriving after skip-permissions is enabled:** Unpredictable interactive prompts still interrupt unattended runs even when users try to bypass them.
  - **Yach:** **Reusable, versioned Permission Sets** pinned per flow/stage plus **Yach-managed build definitions** eliminate ad-hoc shell approval prompts without dropping guardrails.

- **Harness-tinkering burnout:** Engineers spend more time maintaining brittle `tmux`/worktree wrapper scripts and repeating daily workflow fixes than building product.
  - **Yach:** **The Workshop lab** (`Work`, `Context`, `Machines`, `App`) turns **phase sets**, **project build definitions**, **permission sets**, **response templates**, **harness plugins**, and scheduled/event-driven **Routines** into versioned assets linked across projects—with **room researcher agents** analyzing finished tickets to propose upgrades and test them in **disposable trial runs**.

## 3. Worktrees With No Owner (Isolation, Collisions, and Machine Limits)

- **Cross-session and semantic conflicts ★:** One agent renames an API another session is building (leaving you to carry messages between them), two branches claim the same migration number, or isolated worktrees contradict each other's logic despite clean Git merges.
  - **Yach:** **Multi-agent Debates** to reconcile competing designs or stage findings, **automatic merge-back** with a dedicated **conflict-recovery (Merger) session**, **stage review gates** before landing, and direct **cross-session `@` messaging** (even across different harnesses) plus **Quick steer** so sessions coordinate without manual copy-paste.

- **Shared-checkout collisions and rogue Git recovery ★:** Two sessions in one checkout switch branches and drag uncommitted edits with them, or agents escape conflicts via `git reset --hard`, `git push --force`, `git branch -D`, or premature pushes.
  - **Yach:** **Isolated execution workspaces** leave the user's checkout untouched; **landing records and commit preparation** handle commits/merge-back outside the agent; **Publishing** is a separate post-gate stage so coding sessions don't need push access.

- **Parallel sessions exhaust machine memory and CPU ★:** Running many concurrent sessions and heavy builds saturates RAM, CPU, and laptop battery.
  - **Yach:** **Encrypted P2P machine pairing (`iroh`)** with **remote build machines and stage placement** offloads heavy build and test stages to a paired build box or droplet while keeping interactive sessions, gates, and root keys local.

- **Forgotten worktrees and dependencies fill disk / exhaust inodes:** Orphaned worktrees and duplicated `node_modules` or `target/` directories accumulate hundreds of gigabytes with no lifecycle owner.
  - **Yach:** **Managed execution workspace lifecycle** with landing cleanup, **archive purge**, and **workspace cache mappings** prevents orphaned worktrees and duplicated caches from piling up.

- **Missing local state in fresh worktrees:** Fresh worktrees lack `.env` files, build caches, and local config, causing silent failures or repeated full dependency reinstalls.
  - **Yach:** **Workspace setup / takeoff hooks** and **workspace cache mappings** prepare isolated workspaces with warm caches.

## 4. Context Dies Between Harnesses and Across Compaction

- **Cross-harness coordination and rate-limit handoffs ★:** Agents on separate harnesses cannot talk to each other (leaving you to carry messages between terminals), and hitting a plan limit forces switching harnesses and re-explaining the project via a manual scratch file (`done, broken, next, commit hash`).
  - **Yach:** **Cross-harness `@` messaging** lets agents on different tickets and harnesses coordinate directly, while **per-stage provider/model selection** backed by durable **Ticket Workbooks, Task plans, Review records, and build logs** carries full state across harness switches.

- **Giving agents what they need across compaction and stage boundaries ★:** Auto-compaction drops unfinished tasks and exact state, forcing engineers to choose between bloated sessions or starting over cold.
  - **Yach:** Feeding each stage exactly what it needs through **Ticket Workbooks and structured Tasks**—stored durably outside chat scrollback—keeps plans, requirements, review findings, and build logs intact regardless of harness compaction.

- **Starting a fresh session without losing context:** Long sessions fill with raw build logs, tool output, and failed edits until signal-to-noise collapses and architectural invariants are forgotten.
  - **Yach:** **One fresh session per stage** (e.g. Explore → Plan → Code+Review → Land) with **Workbooks and Tasks** handing forward clean, curated state—giving every stage a fresh context window without losing the thread of the ticket.

- **Destructive retry loops:** On a failing build/test, agents apply blind micro-fixes that break adjacent modules, digging deeper into corrupted context instead of stepping back.
  - **Yach:** **Message queue with Send now / Cancel**, **Quick steer**, **subagent inspectors**, and **Workshop researcher chats with disposable trial runs** to test workflow changes before adopting them.

- **Token bleed, allowance blind spots, and latency drag:** Oversized contexts and redundant repo scans burn weekly provider allowances blindly, slow turn latency, and hide whether wall-clock delays come from slow agent runs or human gate waits.
  - **Yach:** Five live-polling **Reports**—**Usage by Work**, **Usage by Provider**, **Allowance Burn**, **Allowance Pace** (plus an in-chat pace ring), and **Velocity** (*"Where time went"*, splitting flow execution from gate waits)—expose exact token and time sinks; **per-stage provider/model selection** and **Workshop researchers** route mechanical steps to cheaper models while stage scoping keeps contexts lean.

- **Config, directory, plugin, and MCP sprawl across harnesses:** Duplicating rules, skills, plugins, and MCP server wiring across `.claude/` (`settings.json`, `.mcp.json`), `~/.codex/config.toml`, and `.opencode/` (`opencode.json`).
  - **Yach:** Bring **any harness that speaks ACP** alongside native **Harness Plugins** (`Workshop → App → Harnesses`). Manage teams, agents, skills, commands, permission sets, workbooks, and provider MCP assignments in one layered system (Global → Project → Ticket).

## 5. One Repo, Two Briefs (Instruction and Rule Drift)

- **Silent `AGENTS.md` vs. `CLAUDE.md` precedence trap ★:** Claude Code reads `AGENTS.md` only when no `CLAUDE.md` exists in the directory or any parent directory, leaving shared rules silently inactive.
  - **Yach:** **Layered teams, agents, skills, workbooks, and instructions** (Global → Project → Ticket) managed in one place and materialized consistently into whichever harness runs the stage.

- **Divergent briefs, stale check paths, and rulebook contradictions ★:** Claude and Codex point at different instruction files (including non-existent model names), bloated rulebooks contradict themselves, and drifted check paths let agents keep "approving" against scripts that no longer exist.
  - **Yach:** **Project build definitions** run the real configured checks directly (never trusting prose paths), **indexed project Vaults and Docs as MCP resources** plus **stage-scoped Workbooks** replace monolithic instruction dumps, and Yach manages provider/model configs centrally.

- **Prose is probabilistic and drifts after a few turns ★:** Compliance decays roughly linearly past ~150–200 lines; agents follow custom build/test/search rules briefly, then revert to training defaults.
  - **Yach:** Moves process out of prose into **enforced stage sequences (flow + gate)**, **task and review schemas**, **permission sets**, and **Yach-managed build runs** (live Stdout/Stderr rail, clean logs).

- **Post-upgrade instruction drops:** The first session after a harness upgrade ignores the instruction file while the next identical run honors it.
  - **Yach:** **Pinned stage configurations, saved response templates, and orchestrator-enforced task/review/build schemas** anchor execution outside harness startup file-loading quirks.

## 6. Team and Colleague Handoffs

- **Broken colleague handoffs:** Sharing work-in-progress means dumping a raw diff, screenshot, or giant chat transcript instead of intent, changes, and verification evidence together.
  - **Yach:** **YachShare and collaborator archive exports** deliver encrypted ticket stories (intent, diffs, review findings, verification logs) over peer-to-peer collective chains (`iroh`) without exposing your machine or forcing the team to migrate.

## 7. Competitor and Alternative Landscape

First adopters are already combining or evaluating four classes of alternatives. Each solves one slice of the workflow while leaving the core orchestrator gap open:

| Alternative class | Representative tools | What they solve | Where they break (Yach's wedge) |
|---|---|---|---|
| **DIY multiplexers & worktrees** | `tmux`, Zellij, manual `git worktree` / `jj` scripts | Zero lock-in, local state access, works with any CLI harness | Alert blindness across panes, brittle bash-glue maintenance, orphaned worktree disk bloat, laptop RAM/CPU saturation, and zero review gates or durable records |
| **Parallel session launchers** | `Conductor`, `claude-squad`, `Vibe Kanban`, `Superset` (*Paradev*) | Cleaner UI or TUI for launching multiple isolated worktree sessions | Stop at **1 card/pane = 1 isolated session**: no multi-stage `(flow, gate)` pipelines, no **Workbooks + Task DAGs** feeding fresh stages without context rot, no **cross-harness agent cross-talk** or **Debates**, no **Workshop** compounding loop or cross-provider **Allowance Pace / Velocity** instrumentation, and real platform/vendor fragility (`Conductor` macOS-only + paid cloud tiers; `Vibe Kanban` corporate shutdown; `claude-squad` TUI stall blindness) |
| **Managed cloud background agents** | `Cursor` Cloud Agents, `Codex` Cloud, `Devin` | Offload parallel execution from laptop hardware | Fail the **local-state bootstrap problem** (blind to uncommitted state, local services, private registries/VPNs), ship repo snapshots to third-party cloud VMs, spike usage bills, and worsen review bottlenecks with un-gated PRs |
| **Unattended loops & IDE panels** | `Ralph` loops, `/goal`, `Cursor` / `Windsurf` / `Zed` agent panels | Fast single-window interactive edits or high raw LOC output | Either lock you into one editor or let agents grade their own homework through probabilistic prose and self-written tests, with no independent governance layer or auditable business records |
