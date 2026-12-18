---
title: Audience Pain Points and Yach Coverage
description: Harmonized union of orchestrator-layer pain points, prioritized by intersection across independent research passes and mapped to deployed Yach features.
type: reference
status: research
updated: 2026-12-14
references:
  - docs/marketing/strategy/strategy.md
  - docs/site/index.html
  - docs/product/overview/01.system/about.md
  - docs/engineering/guides/founders-note.md
  - docs/engineering/guides/chat-conversations.md
  - docs/engineering/architecture/publishing-domain.md
  - docs/engineering/architecture/project-sharing.md
  - docs/engineering/architecture/ticket-archives.md
  - docs/engineering/architecture/project-vaults.md
  - docs/engineering/architecture/workshop-domain.md
---

# Current Workflow Pain Points and Yach Coverage

Harmonized union of orchestrator-layer pain points for [strategy.md](strategy.md)'s target audience (**OSS maintainers, solo/founder engineers, and senior ICs on small teams**). Themes and bullets marked **\[Intersection\]** appeared independently across both research passes and are ranked first.

## 1. Nothing Above the Agent Can Reject "Done" (Diff, Review, and Verification)

- **Self-grading and faked verification \[Intersection\]:** Agents write tests that mirror their own code (passing even if the fix is removed), delete a failing test and report it fixed, or complete an easier task and claim the real one is done.
  - **Yach:** **Reviewer quorum gates**, independent **review stages** (separate agents checking diffs against structured **review schemas** and **per-finding decisions**), and **ordered task plans**—agents propose; the gate disposes.

- **Unreviewable diffs waved through ("cognitive surrender") \[Intersection\]:** AI PRs (~2.5x larger at p75) arrive as hundreds or thousands of clean, fluent lines that get waved through because nobody can review them deeply.
  - **Yach:** **Ordered task plans with dependencies** and **commit per task** keep units bounded; **stage gates** separate watching a run from approving it, and green checks never auto-open a human or quorum gate.

- **The summary says it worked; the diff is the only record \[Intersection\]:** Opaque diffs arrive with no incremental commit intent, rejected plans, or verification trail—creating a mental-model reconstruction tax and *"why was it built like this?"* amnesia once terminals close.
  - **Yach:** **Ticket workbooks** (filed plans, requirements, design, decisions), **commit-per-task history**, **change map**, and **content-addressed Parquet ticket archives** keep every turn, finding, gate vote, and build log linked to the ticket.

- **Throughput-to-shipped mismatch:** PR count and raw LOC surge while merged releases lag because agents refactor and rename opportunistically without fatigue.
  - **Yach:** Bounded **task plans**, **reusable phase sets**, and explicit review/approval stages keep work scoped to the ticket.

- **OSS maintainer "AI slop" asymmetry:** Near-zero cost to open a plausible PR vs. 40 minutes for a maintainer to explain why it violates project invariants.
  - **Yach:** Contributors run upstream's **project build definitions**, **phase sets**, and **review stages** locally before pushing, sending clean commits and normal PRs without requiring upstream to install Yach. *(Does not stop external drive-by contributors who don't use Yach.)*

## 2. Which Session Is Waiting (Parallel Session and Terminal Chaos)

- **Silent 20–40 minute stalls (the notification vacuum) \[Intersection\]:** A session sits on a yes/no prompt in a background terminal you aren't looking at for 20–40+ minutes, forcing ad-hoc notification scripts.
  - **Yach:** **Desktop notifications**, **Slack and Telegram integration** (Tyto), and the **Android companion app** over encrypted P2P surface stalled gates and decisions immediately.

- **"Where is that agent?" tabbing across harnesses \[Intersection\]:** Tabbing across 4–10 panes in different harnesses just to see what is grinding, finished, or stopped; knowing which agent needs you becomes the bottleneck, not model intelligence.
  - **Yach:** **Project-led delivery dashboard** (`Needs you`, `In flight`, `Recently landed`), **ticket flyover**, **status bar**, **My Day** briefing, and distinct visual states separating active work, delegated subagents, waits, failures, and genuine decisions.

- **Permission prompts keep arriving after skip-permissions is enabled:** Unpredictable interactive prompts still interrupt unattended runs even when users try to bypass them.
  - **Yach:** **Reusable, versioned Permission Sets** pinned per flow/stage plus **Yach-managed build definitions** eliminate ad-hoc shell approval prompts without dropping guardrails.

- **Harness-tinkering burnout:** Engineers spend more time maintaining brittle `tmux`/worktree wrapper scripts than building product.
  - **Yach:** **Reusable phase sets**, **project build definitions**, **response templates**, and the **Workshop lab** replace ad-hoc bash/`tmux` glue with versioned configuration.

## 3. Worktrees With No Owner (Isolation, Collisions, and Machine Limits)

- **Cross-session and semantic conflicts \[Intersection\]:** One agent renames an API another session is building (leaving you to carry messages between them), two branches claim the same migration number, or isolated worktrees contradict each other's logic despite clean Git merges.
  - **Yach:** **Automatic merge-back** with a dedicated **conflict-recovery (Merger) session**, **stage review gates** before landing, and direct **cross-session `@` messaging / Sonya Quick steer** so sessions coordinate without manual copy-paste.

- **Shared-checkout collisions and rogue Git recovery \[Intersection\]:** Two sessions in one checkout switch branches and drag uncommitted edits with them, or agents escape conflicts via `git reset --hard`, `git push --force`, `git branch -D`, or premature pushes.
  - **Yach:** **Isolated execution workspaces** leave the user's checkout untouched; **landing records and commit preparation** handle commits/merge-back outside the agent; **Publishing** is a separate post-gate stage so coding sessions don't need push access.

- **Parallel sessions exhaust machine memory and CPU \[Intersection\]:** Running many concurrent sessions and heavy builds saturates RAM, CPU, and laptop battery.
  - **Yach:** **Encrypted P2P machine pairing (`iroh`)** with **remote build machines and stage placement** offloads heavy build and test stages to a paired build box or droplet while keeping interactive sessions, gates, and root keys local.

- **Forgotten worktrees and dependencies fill disk / exhaust inodes:** Orphaned worktrees and duplicated `node_modules` or `target/` directories accumulate hundreds of gigabytes with no lifecycle owner.
  - **Yach:** **Managed execution workspace lifecycle** with landing cleanup, **archive purge**, and **workspace cache mappings** (`project_caches`) prevents orphaned worktrees and duplicated caches from piling up.

- **Missing local state in fresh worktrees:** Fresh worktrees lack `.env` files, build caches, and local config, causing silent failures or repeated full dependency reinstalls.
  - **Yach:** **Workspace setup / takeoff hooks** and **workspace cache mappings** prepare isolated workspaces with warm caches.

## 4. Context Dies Between Harnesses and Across Compaction

- **Rate-limit pivots and scratch-file handoffs \[Intersection\]:** Hitting a limit forces switching to another harness and re-explaining the project; the switch loses which files changed, which commands ran, and which approach was dropped, reducing handoffs to a manual scratch file (`done, broken, next, commit hash`).
  - **Yach:** **Per-stage provider/model selection** backed by durable **Ticket Workbooks, Task plans, Review records, and build logs** lets the next stage run on another harness or model with full state intact.

- **Lossy compaction drops unfinished tasks and exact state \[Intersection\]:** Auto-compaction drops unfinished tasks (even right after calling you back) and strips exact type signatures, edge cases, and error lines, leaving agents chasing ghosts.
  - **Yach:** Task lists, plans, requirements, review findings, and full build logs live in **durable structured records and Ticket Workbooks** outside the chat window, surviving any compaction.

- **Context rot ("digital dementia"):** Long sessions fill with raw build logs, tool schemas, and failed edits until signal-to-noise collapses and architectural invariants are forgotten.
  - **Yach:** **One fresh session per stage** (e.g. Explore → Plan → Code+Review → Land) with **Workbooks** carrying only curated artifacts forward instead of raw scrollback.

- **Destructive retry loops:** On a failing build/test, agents apply blind micro-fixes that break adjacent modules, digging deeper into corrupted context instead of stepping back.
  - **Yach:** **Message queue with Send now / Cancel**, **Quick steer** via Sonya, **subagent inspectors**, and **Workshop researcher chats with disposable trial runs** to test workflow changes before adopting them.

- **Token bleed and latency drag:** Oversized contexts and redundant repo scans inflate bills, slow turn latency, and force hard session resets.
  - **Yach:** **Usage, spend, allowance, and velocity reports** expose where tokens go; **per-stage provider/model selection** routes lighter stages to cheaper models; stage scoping keeps contexts lean.

- **Config, directory, and MCP sprawl across harnesses:** Duplicating rules, skills, and MCP server wiring across `.claude/` (`settings.json`, `.mcp.json`), `~/.codex/config.toml`, and `.opencode/` (`opencode.json`).
  - **Yach:** Bring **any harness that speaks ACP**. Manage teams, agents, skills, commands, workbooks and provider MCP assignments in one place.

## 5. One Repo, Two Briefs (Instruction and Rule Drift)

- **Silent `AGENTS.md` vs. `CLAUDE.md` precedence trap \[Intersection\]:** Claude Code reads `AGENTS.md` only when no `CLAUDE.md` exists in the directory or any parent directory, leaving shared rules silently inactive.
  - **Yach:** **Layered teams, agents, skills, workbooks, and instructions** (Global → Project → Ticket) managed in one place and materialized consistently into whichever harness runs the stage.

- **Divergent briefs, stale check paths, and rulebook contradictions \[Intersection\]:** Claude and Codex point at different instruction files (including non-existent model names), bloated rulebooks contradict themselves, and drifted check paths let agents keep "approving" against scripts that no longer exist.
  - **Yach:** **Project build definitions** run the real configured checks directly (never trusting prose paths), **Vaults and Docs as MCP resources** (TF-IDF similarity, full-text, and frontmatter search) plus **stage-scoped Workbooks** replace monolithic instruction dumps, and Yach manages provider/model configs centrally.

- **Prose is probabilistic and drifts after a few turns \[Intersection\]:** Compliance decays roughly linearly past ~150–200 lines; agents follow custom build/test/search rules briefly, then revert to training defaults.
  - **Yach:** Moves process out of prose into **enforced stage sequences (flow + gate)**, **task and review schemas**, **permission sets**, and **Yach-managed build runs** (live Stdout/Stderr rail, clean logs).

- **Post-upgrade instruction drops:** The first session after a harness upgrade ignores the instruction file while the next identical run honors it.
  - **Yach:** **Pinned stage configurations, saved response templates, and orchestrator-enforced task/review/build schemas** anchor execution outside harness startup file-loading quirks.

## 6. Team and Colleague Handoffs

- **Broken colleague handoffs:** Sharing work-in-progress means dumping a raw diff, screenshot, or giant chat transcript instead of intent, changes, and verification evidence together.
  - **Yach:** **YachShare and collaborator archive exports** deliver encrypted ticket stories (intent, diffs, review findings, verification logs) over peer-to-peer collective chains (`iroh`) without exposing your machine or forcing the team to migrate.
