---
title: Operational and Tactical Next Steps
description: Sequenced execution roadmap moving from the locked Yach User Acquisition Strategy into alignment, artifacts, campaigns, and routines.
type: plan
status: active
updated: 2026-12-30
references:
  - docs/marketing/strategy/strategy.md
  - docs/marketing/strategy/audience.md
  - docs/marketing/strategy/messaging-hierarchy.md
  - docs/marketing/strategy/discovery.md
  - docs/marketing/campaigns/awesome-lists.md
  - docs/marketing/campaigns/proof-clips.md
  - docs/marketing/campaigns/tactics.md
  - docs/marketing/content/blog/index.md
  - docs/marketing/content/compare/index.md
  - pkg/poseidon/packaging/linux/desktop/qa-showcase.sh
  - pkg/poseidon/packaging/linux/desktop/qa-clips.sh
  - docs/site/index.html
  - README.md
---

# Operational and Tactical Next Steps

Sequenced workstreams turning the locked [Yach User Acquisition Strategy](strategy/strategy.md) and [Messaging Hierarchy](strategy/messaging-hierarchy.md) into concrete execution. Order: **1 → 2 → 3 → 4** (**1** and **2** completed; **3** is next).

---

## Completed Foundation

### 1. Messaging Hierarchy Alignment *(Completed)*

Owned surfaces and package metadata are aligned with the Master Anchor, the 3 Value Pillars (*Compounding Process*, *Set Up Agents for Success*, *Craft at Scale*), and jargon-free customer-facing product linkage:

- **Web & repository home:** Updated [docs/site/index.html](../site/index.html) (`yach.fun`), [docs/pages/index.md](../pages/index.md), and [README.md](../../README.md) with the concise hero lede, 3 Value Pillars, newly landed proof (multi-agent debate rooms, structured review findings + PR feedback, file impact heat maps, task-linked blame, external-event routines, fresh session per stage, in-chat allowance pace, Usage / Allowance Pace / Velocity reports, full-length RSS & Atom blog), and `/compare/` + `/feed.xml` navigation.
- **Package & OS metadata:** Kept short summary/tagline fields strictly at `The loop orchestrator for those who craft code` across `../yach-brew`, `.desktop`, `AUR`, `winget`, `choco`, and `flake.nix`, and aligned extended descriptions across `deb`, `rpm`, `snap`, `winget`, `choco`, and `flake.nix`.
- **Visual & social brand assets:** Refreshed all landing screenshots via `make qa-showcase` ([qa-showcase.sh](../../pkg/poseidon/packaging/linux/desktop/qa-showcase.sh)) and generated X/Twitter profile assets ([twitter-header.png](../design/shipped/marketing/twitter-header.png), [twitter-avatar-orange.png](../design/shipped/marketing/twitter-avatar-orange.png), [twitter-avatar-black-orange.png](../design/shipped/marketing/twitter-avatar-black-orange.png), [twitter-avatar-ring.png](../design/shipped/marketing/twitter-avatar-ring.png)).

### 2. Artifacts Development *(Completed)*

Durable destinations and proof assets are built, verified, and wired into `seite` (`make build_site`, full-length RSS/Atom, and `/llms.txt`):

- **Yach Blog essays (`docs/marketing/content/blog/`):**
  - [2026-12-27-hello-world.md](content/blog/2026-12-27-hello-world.md) (`/blog/hello-world`)
  - [2026-12-28-prompts-cannot-hold-process.md](content/blog/2026-12-28-prompts-cannot-hold-process.md) (`/blog/prompts-cannot-hold-process`)
  - [2026-12-29-clean-stage-context-across-harnesses.md](content/blog/2026-12-29-clean-stage-context-across-harnesses.md) (`/blog/clean-stage-context-across-harnesses`)
  - [2026-12-30-where-tokens-and-hours-actually-go.md](content/blog/2026-12-30-where-tokens-and-hours-actually-go.md) (`/blog/where-tokens-and-hours-actually-go`)
- **Comparison hub & 5 competitor-class pages (`/compare/`):**
  - [index.md](content/compare/index.md) (`/compare/`)
  - [tmux-and-worktrees.md](content/compare/tmux-and-worktrees.md) (`/compare/tmux-and-worktrees`)
  - [parallel-session-launchers.md](content/compare/parallel-session-launchers.md) (`/compare/parallel-session-launchers`)
  - [single-harness-multi-agent.md](content/compare/single-harness-multi-agent.md) (`/compare/single-harness-multi-agent`)
  - [cloud-background-agents.md](content/compare/cloud-background-agents.md) (`/compare/cloud-background-agents`)
  - [unattended-loops.md](content/compare/unattended-loops.md) (`/compare/unattended-loops`)
- **Headless proof-clip recorder & 6 rendered MP4 clips (`make qa-clips`):**
  - Storyboards & weekly chart playbook in [proof-clips.md](campaigns/proof-clips.md); 24-fps H.264 recorder in `yach qa` (`record-start` / `record-stop`, `wait`, smooth pointer + click ring) driven by [qa-clips.sh](../../pkg/poseidon/packaging/linux/desktop/qa-clips.sh):
    1. [01-managed-builds.mp4](../design/shipped/marketing/clips/01-managed-builds.mp4)
    2. [02-clean-stage-context.mp4](../design/shipped/marketing/clips/02-clean-stage-context.mp4)
    3. [03-cross-harness-crosstalk.mp4](../design/shipped/marketing/clips/03-cross-harness-crosstalk.mp4)
    4. [04-structured-reviews-and-gates.mp4](../design/shipped/marketing/clips/04-structured-reviews-and-gates.mp4)
    5. [05-file-impact-and-tasks.mp4](../design/shipped/marketing/clips/05-file-impact-and-tasks.mp4)
    6. [06-workshop-researcher.mp4](../design/shipped/marketing/clips/06-workshop-researcher.mp4)

---

## Up Next

### 3. Campaign Development *(Next — Active outreach in `docs/marketing/campaigns/`)*

Turn [discovery.md](strategy/discovery.md) and the completed artifacts above into runnable, scoped campaigns:

- **Shelves and directories:** Prioritized PR wave across [awesome-lists.md](campaigns/awesome-lists.md) (ACP, harness, and orchestrator lists first, followed by Rust/`gpui`/`jj`/`iroh` ecosystem lists) plus official ACP/MCP directories, with exact per-repo entry copy matching each list's contribution rules.
- **Blog / HN / Lobste.rs / Newsletter drops:** Sequenced release schedule pairing the 3 problem-first Yach Blog essays with Clips `01`–`06`, submission titles and starter comments for Hacker News and Lobste.rs, and tailored pitches for *Console.dev*, *This Week in Rust*, and *Changelog*.
- **Pain-thread and social playbook:** Reusable non-promotional reply templates paired with Clips `01`–`06` and `/compare/` links for Reddit (`r/ClaudeAI`, `r/ExperiencedDevs`, `r/rust`, `r/NixOS`, `r/neovim`, `r/LocalLLaMA`), X, Bluesky, and Mastodon—plus category structure and pinned starter threads to seed **GitHub Discussions** as the single low-noise user home.
- **Ecosystem and co-builds:** Ghostty/Zed-style public changelog format, upstream visibility across `gpui`/`jj`/`iroh`/ACP adapters, and practitioner co-build outreach list and brief.

### 4. Routines Development *(Repeatable cadence and measurement)*

Make measurement and recurring publishing low-overhead (using Yach Routines where appropriate):

- **Weekly metrics capture** (logged before GitHub's 14-day traffic window expires): Release asset downloads and repo traffic, `apt.yach.fun` / `yum.yach.fun` Cloudflare traffic, Homebrew tap and Cachix pulls, `yach.fun` / Yach Blog site analytics, and external non-maintainer Issues/Discussions.
- **Recurring content and changelog cadence:** Workflow and templates for drafting public changelogs from landed tickets and Friday *Usage by Work* / *Allowance Pace* / *Velocity* wrap-ups (per [proof-clips.md](campaigns/proof-clips.md) and [tactics.md](campaigns/tactics.md)).
- **30/60-day strategy review loop:** Structured review checklist correlating specific drops against binary install pull and direct new-user conversations to double down on winning channels and cut dead ones.
