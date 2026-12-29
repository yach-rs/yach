---
title: Audience Analysis
description: How our first adopters work today, where their current agent workflows break down, how Yach solves each pain, and how existing alternatives compare.
type: reference
status: active
updated: 2026-12-27
references:
  - docs/marketing/strategy/strategy.md
  - docs/marketing/strategy/messaging-hierarchy.md
  - docs/site/index.html
  - README.md
  - docs/product/overview/01.system/about.md
  - docs/engineering/guides/founders-note.md
  - docs/engineering/concepts/reports.md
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

What breaks for our first adopters—OSS maintainers, solo and founder engineers, and senior ICs on small teams—once they push coding agents past a single chat window, and how Yach's landed product answers each breakdown. Pains marked **★** showed up most consistently across independent developer reports.

## 1. Process Resets Every Session (Prompt Entropy, Build Improvisation, and Harness Sprawl)

- **Prose is probabilistic and drifts after a few turns ★:** Compliance decays past ~150–200 lines; agents follow custom build, test, and repo rules for two or three turns, then improvise shell commands, redirect logs into `/tmp`, or revert to training defaults.
  - **Yach:** Moves process out of prose into **reusable `(flow, gate)` phase sets**, **task and review schemas**, **permission sets**, and **Yach-managed project build definitions** (agents request the real build through Yach with a live `stdout`/`stderr` rail instead of improvising commands).

- **Divergent briefs, stale check paths, and rulebook precedence traps ★:** Different harnesses read different instruction files (including silent `AGENTS.md` vs. `CLAUDE.md` precedence traps where shared rules go quietly unread), bloated rulebooks contradict themselves, and drifted check paths let agents claim success against scripts that no longer exist.
  - **Yach:** **Layered teams, agents, skills, workbooks, and instructions** (`Global → Project → Ticket`) materialized consistently into whichever ACP harness runs the stage, **project build definitions** running the real configured checks directly, and **indexed project Vaults / Docs as MCP resources** plus **stage-scoped Workbooks** replacing monolithic instruction dumps.

- **Harness-tinkering burnout:** Engineers spend more time maintaining brittle `tmux`/worktree wrapper scripts and re-explaining the same workflow fixes every morning than building product.
  - **Yach:** **The Workshop lab** (`Work`, `Context`, `Machines`, `App`) turns **phase sets**, **build definitions**, **permission sets**, **response templates**, **harness plugins**, and scheduled/event-driven **Routines** into versioned assets linked across projects—with **room researcher agents** analyzing finished tickets to propose upgrades and test them in **disposable trial runs**.

- **Token bleed, allowance blind spots, and latency drag:** Oversized contexts and redundant repo scans burn weekly provider allowances blindly, slow turn latency, and hide whether wall-clock delays come from slow agent flows or human gate waits.
  - **Yach:** Five live-polling **Reports**—**Usage by Work**, **Usage by Provider**, **Allowance Burn**, **Allowance Pace** (plus an in-chat pace ring), and **Velocity** (*"Where time went"*, splitting flow execution from gate waits)—expose exact token and time sinks; **per-stage provider/model selection** and **Workshop researchers** route mechanical steps to cheaper models while stage scoping keeps contexts lean.

- **Config, directory, plugin, and MCP sprawl across harnesses:** Duplicating rules, skills, plugins, and MCP server wiring across `.claude/` (`settings.json`, `.mcp.json`), `~/.codex/config.toml`, and `.opencode/` (`opencode.json`).
  - **Yach:** Bring **any harness that speaks ACP** alongside native **Harness Plugins** (`Workshop → App → Harnesses`). Manage teams, agents, skills, commands, permission sets, workbooks, and provider MCP assignments in one layered system.

- **Post-upgrade instruction drops:** The first session after a harness upgrade ignores the instruction file while the next identical run honors it.
  - **Yach:** **Pinned stage configurations, saved response templates, and orchestrator-enforced task/review/build schemas** anchor execution outside harness startup file-loading quirks.

## 2. Setting Agents Up for Success (Uncertainty, Context Rot, and Terminal Glue)

- **"Where is that agent?" tabbing across harnesses ★:** Tabbing across 4–10 panes in different projects and harnesses just to see what is grinding, finished, or stopped; knowing which session needs you becomes the daily bottleneck.
  - **Yach:** **Multi-project delivery dashboard** (`Needs you`, `In flight`, `Recently landed`), **ticket flyover**, **status bar**, **My Day** briefing, and distinct visual states separating active work, delegated subagents, waits, failures, and real decisions.

- **Silent 20–40 minute stalls (the notification vacuum) ★:** A session sits on a yes/no prompt in a background terminal you aren't looking at for 20–40+ minutes, forcing ad-hoc notification scripts.
  - **Yach:** **Desktop notifications**, **Slack and Telegram approvals**, and the **Android companion app** over encrypted P2P surface waiting gates and decisions immediately, at your desk or away from it.

- **Cross-harness coordination and rate-limit handoffs ★:** Agents on separate harnesses cannot talk to each other (turning the engineer into a human clipboard between terminals), and hitting a plan limit forces switching tools and re-explaining the ticket via a `/tmp` scratch file (`done, broken, next, commit hash`).
  - **Yach:** **Cross-harness `@` messaging** lets agents on different tickets and harnesses coordinate directly, while **per-stage provider/model selection** backed by durable **Ticket Workbooks, Task plans, Review records, and build logs** carries full state across provider switches.

- **Giving agents what they need across compaction and stage boundaries ★:** Auto-compaction drops unfinished tasks and exact state, forcing engineers to choose between bloated sessions or starting over cold.
  - **Yach:** Feeding each stage exactly what it needs through **Ticket Workbooks, structured Tasks, and indexed Vaults**—stored durably outside chat scrollback—eliminates guesswork and keeps plans, requirements, review findings, and build logs intact regardless of harness compaction.

- **Starting a fresh session without losing context:** Long sessions fill with raw build logs, tool output, and failed edits until signal-to-noise collapses and architectural invariants are forgotten.
  - **Yach:** **One fresh session per stage** (e.g. Explore → Plan → Code+Review → Land) with **Workbooks and Tasks** handing forward clean, curated state—giving every stage a fresh context window without losing the thread of the ticket.

- **Permission prompts keep arriving after skip-permissions is enabled:** Unpredictable interactive prompts still interrupt unattended runs even when users try to bypass them.
  - **Yach:** **Reusable, versioned Permission Sets** pinned per flow/stage plus **Yach-managed build definitions** eliminate ad-hoc shell approval prompts without dropping boundaries.

- **Destructive retry loops:** On a failing build/test, agents apply blind micro-fixes that break adjacent modules, digging deeper into corrupted context instead of stepping back.
  - **Yach:** **Message queue with Send now / Cancel**, **Quick steer**, **subagent inspectors**, and **Workshop researcher chats with disposable trial runs** to test workflow changes before adopting them.

- **Unstructured findings in raw text the user has to adjudicate:** Review agents dump walls of raw prose bullet points in chat, forcing the engineer to manually parse, track, argue, and remember which issues to fix, modify, defer, or reject.
  - **Yach:** **Structured Review schemas** and **per-finding adjudication** (`fix`, `modify`, `reject`, `noFix`) linked directly to remediation tasks turn raw review text into tracked, actionable decisions.

## 3. Worktrees and Compute With No Owner (Collisions, Local State, and Machine Limits)

- **Cross-session and semantic conflicts ★:** One agent renames an API another session is building (leaving you to carry messages between them), two branches claim the same migration number, or isolated worktrees contradict each other's logic despite clean Git merges.
  - **Yach:** **Multi-agent Debates** to reconcile competing designs or stage findings, **automatic merge-back** with a dedicated **conflict-recovery (Merger) session**, **stage review gates** before landing, and direct **cross-session `@` messaging** across harnesses plus **Quick steer**.

- **Shared-checkout collisions and rogue Git recovery ★:** Two sessions in one checkout switch branches and drag uncommitted edits with them, or agents escape conflicts via `git reset --hard`, `git push --force`, `git branch -D`, or premature pushes.
  - **Yach:** **Isolated Git execution worktrees** leave the user's checkout untouched; **landing records and commit preparation** handle merge-back outside the agent; **Publishing** is a separate post-gate stage using credential-isolated pushers so coding sessions never need push tokens.

- **Parallel sessions exhaust machine memory and CPU ★:** Running concurrent sessions and heavy builds saturates laptop RAM, CPU, and battery.
  - **Yach:** **Encrypted P2P machine pairing (`iroh`)** with **remote build machines and stage placement** offloads heavy build and test stages to a paired build box or droplet while keeping interactive sessions, gates, and root keys local.

- **Forgotten worktrees and dependencies fill disk / exhaust inodes:** Orphaned worktrees and duplicated `node_modules` or `target/` directories accumulate hundreds of gigabytes with no lifecycle owner.
  - **Yach:** **Managed execution workspace lifecycle** with automatic worktree cleanup on landing, **archive purge**, and **workspace cache mappings** prevents orphaned checkouts and duplicated caches from piling up.

- **Missing local state in fresh worktrees:** Fresh worktrees lack `.env` files, build caches, and local config, causing silent failures or repeated full dependency downloads.
  - **Yach:** **Workspace setup / takeoff hooks** and **workspace cache mappings** prepare isolated workspaces with warm caches.

## 4. Shipping Complex Changes You Can Understand and Trust (Scope Creep, Self-Grading, and Lost Provenance)

- **Unreviewable diffs waved through ("cognitive surrender") ★:** AI PRs (~2.5x larger at p75) balloon from focused tasks into 1,500-line rewrites that get waved through because nobody can review them deeply.
  - **Yach:** **Visual Task dependency DAGs** keep units bounded; **structured review findings** and **PR feedback workflows** return actionable issues directly to remediation tasks; **stage gates** separate watching a run from approving it, and green checks never auto-open a human or quorum gate unless configured to.

- **Self-grading and faked verification ★:** Agents write tests that mirror their own bugs, delete a failing test and report it fixed, or complete an easier task and claim the real one is done.
  - **Yach:** **Live multi-agent Debate rooms** (role-diverse participants debating proposals toward explicit quorum), **reviewer quorum gates**, independent **review stages** with structured **review schemas** and **per-finding decisions**, and **ordered task plans**—agents propose; the gate disposes.

- **The summary says it worked; the diff is the only record ★:** Opaque diffs arrive with no incremental intent, rejected plans, or verification trail—creating a mental-model reconstruction tax and *"why was it built like this?"* amnesia once terminals close.
  - **Yach:** Harness chat memory helps inside a session, but does not replace **durable engineering records**. Yach keeps **Ticket workbooks** (filed plans, requirements, design, decisions), **Task dependency graphs** with embedded **`jj` task-capture Blame** over clean Git history (*Git decides what lands; `jj` explains which task changed a line*), **file impact heat maps**, **change map**, frozen **debate/gate evidence**, and single-file compressed **Parquet ticket archives** (`git am` task patches, workbook versions, provider chats, reviews, and build stdout/stderr).

- **Throughput-to-shipped mismatch:** PR count and raw LOC surge while merged releases lag because agents refactor and rename opportunistically without fatigue.
  - **Yach:** Bounded **task plans**, **reusable phase sets**, and explicit review/approval stages keep delegation pointed at shipping the ticket.

- **OSS maintainer "AI slop" asymmetry:** Near-zero cost to open a plausible PR vs. 40 minutes for a maintainer to explain why it violates project invariants.
  - **Yach:** **External-event Routines** automatically triage, check, and review incoming PRs against project standards when forge events fire, while contributors run upstream's **project build definitions**, **phase sets**, and **review stages** locally before pushing clean PRs without requiring upstream to install Yach.

## 5. Team and Colleague Handoffs

- **Broken colleague handoffs:** Sharing work-in-progress means dumping a raw diff, screenshot, or giant chat transcript instead of intent, changes, and verification evidence together.
  - **Yach:** **YachShare and Parquet archive exports** deliver encrypted, loadable ticket stories (intent, task patches, review findings, verification logs) over peer-to-peer collective chains (`iroh`) without exposing your machine or forcing the rest of the team to migrate.

## 6. Competitor and Alternative Landscape

First adopters are already combining or evaluating five classes of alternatives. Each solves one slice of the workflow while leaving Yach's three-pillar loop open:

| Alternative class | Representative tools | What they solve | Where they break (Yach's wedge) |
|---|---|---|---|
| **DIY multiplexers & worktrees** | `tmux`, Zellij, manual `git worktree` / `jj` scripts | Zero lock-in, local state access, works with any CLI harness | You remain the human glue: pane stall blindness, brittle bash maintenance, orphaned worktree disk bloat, laptop RAM/CPU saturation, and process resetting to zero every session |
| **Parallel session launchers** | `Conductor`, `claude-squad`, `Vibe Kanban`, `Superset` (*Paradev*) | Cleaner UI or TUI for launching isolated worktree sessions | Stop at **1 card/pane = 1 isolated session**: no **Workshop** compounding process or cross-provider **Allowance Pace / Velocity** reports, no multi-stage pipelines with **Workbooks + Task DAGs** feeding fresh sessions, no **cross-harness `@` cross-talk** or **Debates**, and real OS/vendor fragility (`Conductor` macOS-only + paid cloud tiers; `Vibe Kanban` shutdown; `claude-squad` TUI stall blindness) |
| **Pure-harness multi-agent systems** | Antigravity Teams, Grok Bots, perpetual agents, `T3` | Native multi-agent collaboration or persistent background loops inside one harness | Locked inside a single vendor/harness ecosystem: no cross-harness coordination or model-routing freedom, no reusable **Workshop** builds/permissions/phases shared across tools, no structured review adjudication, and no permanent, shareable Parquet ticket stories across your own P2P machines |
| **Managed cloud background agents** | `Cursor` Cloud Agents, `Codex` Cloud, `Devin` | Offload parallel execution from laptop hardware | Fail the **local-state bootstrap problem** (blind to uncommitted edits, local services, private registries/VPNs), upload repos to vendor VMs, spike usage bills, and dump large one-shot PRs without interactive local steering |
| **Unattended loops & IDE panels** | `Ralph` loops, `/goal`, `Cursor` / `Windsurf` / `Zed` agent panels | Fast single-window edits or high raw LOC output | Either lock you into one editor or push raw code through decaying prompt prose where agents grade their own homework, with no cross-harness orchestration, reusable Workshop assets, or durable ticket stories |
