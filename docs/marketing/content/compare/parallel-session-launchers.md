---
title: "Yach vs. Parallel Session Launchers (Conductor, claude-squad, Vibe Kanban, Superset)"
description: "Why spinning up isolated worktree sessions is only step one—and how multi-stage loop orchestration compares to single-session launchers and kanban wrappers."
---

Tools like **Conductor**, **claude-squad**, **Superset**, and **Vibe Kanban** emerged to solve an obvious pain: managing multiple coding-agent worktrees in raw terminal tabs is tedious, so wrapping them in a TUI list, sidebar, or Kanban board makes parallel sessions much easier to launch.

If all you want is a cleaner visual switcher where **one card or row equals one isolated chat session**, a parallel session launcher does that job cleanly.

Yach solves a deeper problem: **what happens inside and across the engineering loop once one piece of work needs more than a single decaying chat session.**

## The "1 card = 1 session" ceiling

Parallel session launchers organize worktrees, but they leave the actual engineering process unchanged inside each session:

1. **One marathon session still rots.** On any non-trivial feature, packing exploration, planning, implementation, build retries, and code review into one session fills the context window with tool noise until auto-compaction drops requirements. Launchers don't split a ticket into fresh stage sessions with structured state handed forward.
2. **Process still lives in prompt prose.** Moving a chat from `tmux` into a GUI sidebar doesn't stop an agent from improvising build commands on turn 6 or dumping unstructured review bullets you have to sort by hand.
3. **Sessions remain siloed.** Agents running in separate launcher panes or on different harnesses still can't coordinate directly via `@` mentions, debate architectural choices toward a role sign-off, or share cross-provider allowance pacing.
4. **Platform and vendor fragility.** Several launchers restrict where and how you work—for example, macOS-only desktop builds, paid cloud account tiers, or abandoned open-source wrappers.

## Side-by-side comparison

| Dimension | Parallel session launchers (`Conductor`, `claude-squad`, `Superset`, etc.) | Yach |
|---|---|---|
| **Core unit of work** | 1 pane / card = 1 isolated chat session | 1 ticket = 1 session (*Just do it*) **or** an ordered multi-stage pipeline (*Explore → Plan → Code → Review → Land*) |
| **Context across stages** | Single accumulating chat transcript | Fresh session per stage fed curated **Ticket Workbooks**, ordered **Tasks**, and indexed **Docs** |
| **Compounding process** | Static repo prompt files (`CLAUDE.md` / `AGENTS.md`) | **The Workshop** lab: reusable stage sets, managed builds, harness-native permission sets, room researchers, and disposable trial runs |
| **Cross-harness coordination** | Separate isolated sessions | Per-stage provider/model routing + direct cross-harness `@` agent messaging |
| **Reviews, debates & gates** | Read diff manually or run a chat prompt | Structured review schemas, per-finding decisions (`fix` / `modify` / `reject` / `noFix`), PR feedback, live multi-agent **Debate rooms**, and human or reviewer gates |
| **Usage, pace & velocity data** | None (or single-provider token counter) | 5 live local reports: *Usage by Work*, *Usage by Provider*, *Allowance Burn*, *Allowance Pace* (+ in-chat pace indicator), and *Velocity* (execution vs. gate wait) |
| **Compute & mobile reach** | Local machine only | Encrypted peer-to-peer pairing to your own remote build box and Android companion app—zero cloud server |
| **Platforms & licensing** | Varies (often macOS-only, TUI-only, or cloud-account gated) | Open-source (`Apache-2.0`) native Rust desktop app on **Linux, macOS, and Windows** + paired mobile |

## Proportional structure: as light as a launcher when you want it

You never pay multi-stage ceremony on a five-line bug fix. Opening a **Just do it** ticket in Yach feels just as fast as spinning up a session in a launcher: type what you want, let the agent work in an isolated workspace, and press **Approve**.

The difference is that when the next ticket is a 20-task subsystem change—or when you fix a flaky build step once and want every future ticket across every harness to inherit that fix—you don't hit a ceiling and fall back to manual terminal glue.

See also: [Yach vs. DIY tmux & Worktrees](/compare/tmux-and-worktrees) and [Yach vs. Single-Harness Multi-Agent Tools](/compare/single-harness-multi-agent).
