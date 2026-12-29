---
title: Operational and Tactical Next Steps
description: Sequenced execution roadmap moving from the locked Yach User Acquisition Strategy into alignment, artifacts, campaigns, and routines.
type: plan
status: active
updated: 2026-12-29
references:
  - docs/marketing/strategy/strategy.md
  - docs/marketing/strategy/audience.md
  - docs/marketing/strategy/messaging-hierarchy.md
  - docs/marketing/strategy/discovery.md
  - docs/marketing/campaigns/awesome-lists.md
  - docs/marketing/campaigns/tactics.md
  - docs/site/index.html
  - README.md
---

# Operational and Tactical Next Steps

Sequenced workstreams turning the locked [Yach User Acquisition Strategy](strategy/strategy.md) and [Messaging Hierarchy](strategy/messaging-hierarchy.md) into concrete execution. Recommended order: **1 → 2 → 3 → 4**.

## 1. Messaging Hierarchy Alignment *(Owned surfaces first)*

Bring every owned landing surface into alignment with the locked 3 Value Pillars (*Compounding Process*, *Set Up Agents for Success*, *Craft at Scale*) and jargon-free customer-facing product linkage before driving external traffic:

- Audit and update [docs/site/index.html](../site/index.html) (`yach.fun`) and [README.md](../../README.md) against [messaging-hierarchy.md](strategy/messaging-hierarchy.md).
- Surface recently landed capabilities in plain terms (Debate rooms, structured review findings + PR feedback, file impact heat maps, external-event Routines, Allowance Pace / Velocity reports, full-length RSS/Atom blog).
- Align package catalog descriptions and OS metadata (`deb`, `rpm`, `AUR`, `winget`, `choco`, `.desktop`) with the tightened Master Anchor.

## 2. Artifacts Development *(Proof and destinations campaigns link to)*

Build the durable assets our three HOWs point to:

- **Yach Blog essays (`docs/marketing/content/blog/`):** Draft 2–3 problem-first engineering posts built for Hacker News, Lobste.rs, newsletters, and search—for example:
  - Why prompt prose fails at holding build and review process.
  - Setting agents up with clean stage context across harnesses (eliminating guessing and context assembly).
  - What real *Usage*, *Allowance Pace*, and *Velocity* data shows from building Yach with Yach.
- **Comparison and problem pages on `yach.fun`:** Honest side-by-side pages capturing both human search and LLM recommendations—contrasting Yach against DIY `tmux` + worktrees, parallel session launchers (`Conductor`, `claude-squad`, `Vibe Kanban`, `Superset`), pure-harness multi-agent tools (Antigravity Teams, Grok Bots, perpetual agents, `T3`), cloud background agents (`Cursor` / `Codex` Cloud), and unattended loops (`Ralph`, `/goal`).
- **Failure-mode proof clips and developer eye candy:** Storyboards and 30–45s uncut recordings isolating one concrete moment (Workshop researcher trial, fresh-stage context handoff, cross-harness `@` cross-talk, live Debate room, file impact heat map) plus weekly *Usage by Work* / *Allowance Pace* / *Velocity* chart shares (see [tactics.md](campaigns/tactics.md)).

## 3. Campaign Development *(Active outreach in `docs/marketing/campaigns/`)*

Turn the discovery map ([discovery.md](strategy/discovery.md)) into runnable, scoped campaigns:

- **Shelves and directories:** Prioritized PR wave across [awesome-lists.md](campaigns/awesome-lists.md) (ACP, harness, and orchestrator lists first) plus official ACP/MCP directories.
- **Blog / HN / Lobste.rs / Newsletter drops:** Sequenced release of the first Yach Blog essays paired with uncut clips and submissions to *Console.dev*, *This Week in Rust*, and *Changelog*.
- **Pain-thread and social playbook:** Reusable reply + clip templates for Reddit, X, and Bluesky pain threads, plus seeding **GitHub Discussions** as the single low-noise user home.
- **Ecosystem and co-builds:** Ghostty/Zed-style public changelog cadence, upstream visibility across `gpui`/`jj`/`iroh`/ACP, and practitioner co-build outreach.

## 4. Routines Development *(Repeatable cadence and measurement)*

Make measurement and recurring publishing low-overhead (using Yach Routines where appropriate):

- **Weekly metrics capture** (logged before GitHub's 14-day traffic window expires): Release asset downloads, `apt.yach.fun` / `yum.yach.fun` Cloudflare traffic, Homebrew tap and Cachix pulls, `yach.fun` / Yach Blog site analytics, and external user Issues/Discussions.
- **Recurring content and changelog cadence:** Drafting public changelogs from landed work and Friday *Usage by Work* / *Velocity* wrap-ups.
- **30/60-day strategy review loop:** Correlating specific drops against real binary install pull and direct new-user conversations to double down on winning channels and cut dead ones.
