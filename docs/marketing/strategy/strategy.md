---
title: Distribution strategy
description: Resolved distribution strategy. Target, readiness and conversion, audience WHYs, four operating HOWs, organic spread loops, and metrics.
type: concept
status: resolved
updated: 2026-12-18
references:
  - README.md
  - docs/marketing/strategy/messaging-hierarchy.md
  - docs/marketing/strategy/pain.md
  - docs/marketing/strategy/discovery.md
  - docs/marketing/campaigns/awesome-lists.md
  - docs/product/overview/01.system/about.md
  - docs/engineering/guides/install-yach.md
  - docs/engineering/guides/packaging-coverage.md
  - docs/engineering/architecture/publishing-domain.md
  - docs/engineering/architecture/ticket-archives.md
---

# Distribution strategy

Yach sits above the harness someone already uses. [Any harness that speaks ACP works](../../product/overview/01.system/about.md), with or without a specialized Corv integration.

## Target

- **Who:** OSS maintainers, solo/founder engineers, and senior ICs on small teams (≤10) with local tool autonomy.

- **Signal:** Already running parallel agent sessions and repo rules; bottlenecked on verification and diff quality, not generation speed.

- **Agreed Not-Audience:** IDE-autocomplete-only users, non-technical prompt-to-app users, enterprise seats behind IT procurement.

## Readiness and install conversion

- **Harness gate (complete).** Claude Code and Codex were the two onboarding checks for the 5-minute OK, not a limit on which harnesses we support. Outreach can begin now over the shipping install paths in [install-yach.md](../../engineering/guides/install-yach.md) (Homebrew tap, Nix and Cachix, signed APT/DNF feeds, and GitHub Releases).

- **Install conversion (as we go).** macOS notarization, Windows installer signing, and the upstream catalog submissions in [packaging coverage](../../engineering/guides/packaging-coverage.md) (`nixpkgs`, `homebrew-cask`, the AUR, `winget`, and Flathub) tighten conversion alongside outreach rather than blocking it—several catalogs require user and star traction we only earn by beginning.

## Their WHYs

Grounded in [pain.md](pain.md), three pain triggers drive adoption and one veto-remover unlocks the install:

1. **Trust over "done" (pain trigger):** Plausible 1,000-line diffs, deleted or tautological tests, and mental-model reconstruction overhead create demand for a layer above the agent that enforces bounded tasks, real checks, and explicit sign-off.
2. **Attention recovery (pain trigger):** Juggling 4–10 sessions across panes and harnesses turns knowing which agent is waiting into the real bottleneck, while brittle `tmux`/worktree glue scripts cause burnout.
3. **Continuity across limits and harnesses (pain trigger):** Compaction drops unfinished tasks, rate limits force manual scratch-file handoffs between harnesses, `CLAUDE.md`/`AGENTS.md`/MCP configs drift across tools, and agents in separate sessions cannot coordinate directly across harnesses.
4. **Zero-risk local sovereignty (veto-remover):** Keeping their existing harness, keeping their checkout untouched, running locally without cloud lock-in, and adopting unilaterally without forcing teammates or upstream to migrate removes the reason to say no.

## Our HOWs

Mapped to [discovery.md](discovery.md), four operating motions turn those WHYs into repeatable distribution:

### 1. Lead with specific failure-mode proof, not category pitches

Open with the exact failure they hit yesterday—a deleted failing test, a 40-minute silent stall, two sessions colliding in a checkout, an unreviewable diff, or agents on different harnesses coordinating directly without you copying messages—and show a 45-second uncut clip or teardown of Yach handling it.

- **Channels:** Show HN, Lobste.rs, non-launch engineering essays, short silent clips in Reddit/X/Bluesky pain threads, senior-heavy newsletters (*Console.dev*, *This Week in Rust*, *Changelog*), and 5-minute meetup lightning talks.

### 2. Capture active evaluators at the moment of harness and worktree friction

Meet engineers the moment they search for fixes to `tmux` + worktrees, `CLAUDE.md` vs. `AGENTS.md` drift, or rate-limit handoffs between harnesses.

- **Channels:** Honest comparison pages and problem guides on `yach.fun` (capturing both human search and LLM recommendations), backed by [awesome lists](../campaigns/awesome-lists.md) for any ACP harness (tightest audience first) and official ACP/MCP directories.

### 3. Put the proof on a repo they can already read

A teardown we publish is still our claim. What this audience checks is a run on code they can open: Yach's own history in public, or a practitioner's release, check, or build-box loop published by them. The offer to a busy maintainer or senior IC is concrete: a 45-minute pairing session on the exact repo pain they posted, wiring up their stages and builds, with a public write-up only if it genuinely improved their loop.

- **Channels:** Public dogfooding in `yach-rs/yach`. A co-build that starts with someone already posting the pain, and ends as their account of their loop.

### 4. Seed organic spread from single-player use

Top-of-funnel outreach is linear; compounding relies on turning unilateral solo usage into non-imposing second-order introductions:

- **Colleague pull:** Direct teammate and former-coworker recommendations after a real win, over-the-shoulder / screen-share visibility of the native UI in standups and pairing calls, and voluntary small-team expansion via `YachShare` and collaborator archive exports ([publishing-domain.md](../../engineering/architecture/publishing-domain.md), [ticket-archives.md](../../engineering/architecture/ticket-archives.md)).
- **Passive repo and setup footprint:** Readable, opt-in artifacts left where engineers already browse—dotfiles and `/uses` pages today, plus committed repo configs (`.config/yach.toml`, like `flake.nix` or `mise.toml`) as supported—introducing Yach to cloners without requiring anyone else to install it.
- **Single user home:** One low-noise public home (**GitHub Discussions** by default—searchable by web and LLMs, zero extra account for OSS engineers) where active users share stage/build setups, real runs, and weekly *Usage by Work* reports, turning early adopters into repeaters.

## Metrics and feedback loops

Without cloud accounts or telemetry, raw GitHub stars are vanity noise. Strategy self-corrects on three observable signals, logged weekly (before GitHub's 14-day traffic window expires) and reviewed every 30/60 days to double down on winning channels or cut dead ones:

- **Real install pull (primary quantitative):** Release asset downloads, `apt.yach.fun` / `yum.yach.fun` Cloudflare traffic, Homebrew tap clones/updates, and Cachix / package-catalog pulls—correlated against specific drops to see which HOWs actually put binaries on disk.
- **Non-maintainer usage signal:** Issues, Discussions, and workflow questions opened by external users (especially real harness/stage edge cases), indicating active daily use rather than drive-by bookmarking.
- **Direct qualitative loop:** Short conversations with new users (how they found Yach, which pain triggered the install, what stuck or bounced) used to refine our WHYs and cut channels that generate clicks without installs.
