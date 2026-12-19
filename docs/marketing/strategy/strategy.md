---
title: Yach User Acquisition Strategy
description: How Yach reaches engineers who craft code—product conception, first adopters, readiness and conversion, four audience WHYs, three operating HOWs, and metrics.
type: concept
status: resolved
updated: 2026-12-18
references:
  - README.md
  - docs/site/index.html
  - docs/marketing/strategy/messaging-hierarchy.md
  - docs/marketing/strategy/audience.md
  - docs/marketing/strategy/discovery.md
  - docs/marketing/campaigns/awesome-lists.md
  - docs/product/overview/01.system/about.md
  - docs/engineering/guides/founders-note.md
  - docs/engineering/concepts/reports.md
  - docs/pages/privacy.md
  - docs/engineering/guides/install-yach.md
  - docs/engineering/guides/packaging-coverage.md
  - docs/engineering/architecture/publishing-domain.md
  - docs/engineering/architecture/ticket-archives.md
---

# Yach User Acquisition Strategy

Coding agents push lots of code, [not faster shipping](../../engineering/guides/founders-note.md)—because without structure within and around the loop, every session starts from zero, the developer becomes the human glue between terminals, and ambitious tasks drift into building the wrong thing (or the right thing the wrong way).

Yach is an open-source, native desktop (and paired mobile) **loop orchestrator** that sits above the coding harnesses an engineer already uses—[any harness that speaks ACP works](../../product/overview/01.system/about.md) (Claude Code, Codex, OpenCode, Antigravity, Grok, Goose, Pi), alongside native harness plugins. Where a model answers one call and a harness runs one session, Yach gives the whole engineering loop a proper runtime:

- **Reusable, compounding process (`Workshop`, `Builds`, `Routines`, `Reports`):** Phases, Yach-managed build commands, task and review schemas, permission sets, teams, skills, and scheduled/event-driven upkeep routines are defined once, layered `Global → Project → Ticket`, measured through live **Usage, Allowance Pace, and Velocity** reports, and refined with **Workshop** researcher agents and disposable trial runs.
- **Zero-glue multi-session execution (`Tickets`, `Workbooks`, `Chat`, `Machines`):** One ticket orchestrates as many fresh stage sessions as the work needs—handing clean state forward via **Workbooks, Tasks, and MCP Vaults** in isolated Git worktrees (leaving the working checkout untouched), letting agents coordinate directly via **cross-harness `@` cross-talk**, offloading heavy builds to paired `iroh` P2P machines, and surfacing what `Needs you` across desktop, Slack/Telegram, and the P2P phone companion.
- **Proportional structure for ambitious work (`Tasks`, `Debates`, `Gates`, `Archives`):** Work starts as lightly as *Just do it* (one chat, one approval) and scales to **visual Task dependency DAGs** with `jj` task-linked blame, build-until-green loops, structured reviews, **live multi-agent Debates**, human or quorum **Gates**, credential-isolated pushers, and shareable **Parquet ticket archives**.

## First adopters

- **Who:** OSS maintainers, solo/founder engineers, and senior ICs on small teams (≤10) with local tool autonomy.

- **Signal:** Already running parallel agent sessions and repo rules; bottlenecked on process repetition, multi-session coordination, and diff quality rather than raw generation speed.

- **Agreed Not-Audience:** IDE-autocomplete-only users, non-technical prompt-to-app users, enterprise seats behind IT procurement.

## Readiness and install conversion

- **Harness gate (complete).** Outreach can begin now over the shipping install paths in [install-yach.md](../../engineering/guides/install-yach.md) (Homebrew tap, Nix and Cachix, signed APT/DNF feeds, and GitHub Releases).

- **Install conversion (as we go).** macOS notarization, Windows installer signing, and the upstream catalog submissions in [packaging coverage](../../engineering/guides/packaging-coverage.md) (`nixpkgs`, `homebrew-cask`, the AUR, `winget`, and Flathub) tighten conversion alongside outreach rather than blocking it—several catalogs require user and star traction we only earn by beginning.

## Their WHYs

Experienced engineers don't adopt a daily tool for "governance"—they adopt it to build ambitious software faster without babysitting terminals or re-teaching agents how they work every morning. Grounded in [audience.md](audience.md), [founders-note.md](../../engineering/guides/founders-note.md), and the landed product, four motivations pull them in and keep them:

1. **Stopping Groundhog Day—fixing how you work once so every future ticket inherits it:** Prompts have too much entropy to hold engineering process. Engineers explain their standards and build commands for the 200th time, only to watch an agent improvise a command into `/tmp` three turns later while rules and MCPs splinter across `.claude/`, `.codex/`, and `.opencode/`. When you fix how a build, review, or stage runs in Yach—or tune token burn and model routing with **Workshop** researchers, trial runs, and **Usage / Allowance Pace / Velocity** reports—you never have to explain that fix again tomorrow.
2. **Getting out of terminal-glue duty—knowing "where are we?" and moving work across sessions and harnesses cleanly:** Once four to ten sessions run across repositories and tools, the engineer becomes the message queue: tabbing across panes to find out which session stalled forty minutes ago, pasting errors from terminal A into B, writing `/tmp` handoff notes across compaction or rate limits, and relaying changes when two agents touch connected code. Yach gives one honest `Needs you` view from desk to phone, **fresh stage sessions** fed exact context through **Workbooks and Tasks**, and direct **cross-harness `@` agent cross-talk**.
3. **Delegating bigger jobs without getting 2am slop diffs back:** Pushing raw LOC doesn't make you faster if a focused fix balloons into a 1,500-line rewrite, a failing test quietly disappears, and closed terminals wipe out *why* 74 files changed. Structure inside the loop—ordered **Task dependency graphs**, build-until-green loops, structured reviews, **multi-agent Debates**, human/quorum **Gates**, task-linked `jj` blame, and permanent **Parquet stories**—is what lets an engineer hand off multi-hour work with confidence and still trace every decision months later.
4. **Owning the whole setup—your harnesses, your local state, and your own paired machines:** Builders refuse to give up the harnesses and plugins they already trust, upload private repos and local state (`.env`, tunnels, registries) to vendor cloud VMs just to un-throttle their laptop, or adopt a platform that forces teammates and upstream maintainers to switch first. Yach runs over any ACP harness locally, leaves the working checkout untouched, offloads heavy builds to the user's own paired box and puts chat/approvals on their phone over encrypted `iroh` P2P, and works solo on day one with strict disk boundaries, zero accounts, and zero telemetry ([privacy.md](../../pages/privacy.md)).

## Our HOWs

Mapped to [discovery.md](discovery.md), three operating motions turn those WHYs into repeatable distribution:

### 1. Lead with specific failure-mode proof, not category pitches

Open with the exact moment they hit yesterday—explaining a build command for the fifth time only for the agent to dump output to `/tmp`, a 40-minute silent stall in a background pane, two agents on different harnesses coordinating directly without copy-paste, a Workshop researcher cutting wasted review tokens from real ticket history, or a 20-task feature landing cleanly without a 2am diff—and show a 45-second uncut clip or real-repo teardown, backed by public dogfooding in `yach-rs/yach` and practitioner co-builds.

- **Channels:** Show HN, Lobste.rs, non-launch engineering essays, short silent clips in Reddit/X/Bluesky pain threads, practitioner co-builds, senior-heavy newsletters (*Console.dev*, *This Week in Rust*, *Changelog*), and 5-minute meetup lightning talks.

### 2. Capture active evaluators at the moment of harness and worktree friction

Meet engineers the moment they search for fixes to `tmux` + worktrees, parallel session launchers, cross-harness handoffs, or multi-provider allowance burn.

- **Channels:** Honest comparison pages and problem guides on `yach.fun` (capturing both human search and LLM recommendations), backed by [awesome lists](../campaigns/awesome-lists.md) for any ACP harness (tightest audience first) and official ACP/MCP directories.

### 3. Seed organic spread from single-player use

Top-of-funnel outreach is linear; compounding relies on turning unilateral solo usage into non-imposing second-order introductions:

- **Colleague pull:** Direct teammate and former-coworker recommendations after a real win, over-the-shoulder / screen-share visibility of the native UI in standups and pairing calls, and voluntary small-team expansion via `YachShare` and loadable Parquet ticket stories ([publishing-domain.md](../../engineering/architecture/publishing-domain.md), [ticket-archives.md](../../engineering/architecture/ticket-archives.md)).
- **Developer eye candy and public wins on social:** Sharing real data, wins, and visually distinct native screens—weekly *Usage by Work*, *Allowance Pace*, and *Velocity* (*"Where time went"*) charts, visual Task dependency graphs, live multi-agent Debate rooms, and Workshop researcher findings—that make other engineers ask what tool ran it.
- **Passive repo and setup footprint:** Readable, opt-in artifacts left where engineers already browse—dotfiles and `/uses` pages today, plus committed repo configs (`.config/yach.toml`, like `flake.nix` or `mise.toml`) as supported—introducing Yach to cloners without requiring anyone else to install it.
- **Single user home:** One low-noise public home (**GitHub Discussions** by default—searchable by web and LLMs, zero extra account for OSS engineers) where active users share Workshop phase/build setups, real runs, and weekly *Usage by Work* reports, turning early adopters into repeaters.

## Metrics and feedback loops

Without cloud accounts or telemetry, raw GitHub stars are vanity noise. Strategy self-corrects on three observable signals, logged weekly (before GitHub's 14-day traffic window expires) and reviewed every 30/60 days to double down on winning channels or cut dead ones:

- **Real install pull (primary quantitative):** Release asset downloads, `apt.yach.fun` / `yum.yach.fun` Cloudflare traffic, Homebrew tap clones/updates, and Cachix / package-catalog pulls—correlated against specific drops to see which HOWs actually put binaries on disk.
- **Non-maintainer usage signal:** Issues, Discussions, and workflow questions opened by external users (especially real harness, stage, and Workshop edge cases), indicating active daily use rather than drive-by bookmarking.
- **Direct qualitative loop:** Short conversations with new users (how they found Yach, which pain triggered the install, what stuck or bounced) used to refine our WHYs and cut channels that generate clicks without installs.
