---
title: "How Yach Compares"
description: "Where a loop orchestrator sits relative to coding agents, DIY tmux/worktree setups, parallel session launchers, single-harness multi-agent tools, cloud background agents, and unattended loops."
---

Yach is **not** a language model and **not** a replacement coding harness. It sits one layer above the coding harnesses you already trust—Claude Code, Codex, OpenCode, Antigravity, Grok, Goose, Pi, and any other agent that speaks the Agent Client Protocol (ACP)—and runs the engineering loop around them.

- **A model** answers one call.
- **A coding harness** runs one session: reading and editing files, calling tools, and holding short-term session memory.
- **Yach (a loop orchestrator)** coordinates as many fresh stage sessions as one ticket needs—turning how you build into reusable workflows, handing every stage exact context without raw scrollback bloat, and keeping large changes reviewable and traceable on your own machines.

## At-a-glance landscape

Engineers pushing past a single chat window usually assemble or evaluate five kinds of tools. Here is where each excels and where Yach fits:

| Approach | Examples | What it does well | Where it stops (and Yach picks up) |
|---|---|---|---|
| **[DIY multiplexers & worktrees](/compare/tmux-and-worktrees)** | `tmux`, Zellij, custom `git worktree` / `jj` scripts | Zero lock-in, full local state access, works with any CLI agent | You stay the human glue: pane stall blindness, bash script upkeep, orphaned worktrees, and process resetting every session |
| **[Parallel session launchers](/compare/parallel-session-launchers)** | `Conductor`, `claude-squad`, `Vibe Kanban`, `Superset` | Cleaner UI or TUI for spinning up isolated worktree chats | Stops at **1 card = 1 session**: no multi-stage context handoffs, no Workshop workflow lab or cross-provider usage/pace reports, no cross-harness `@` messaging or debate rooms |
| **[Single-harness multi-agent tools](/compare/single-harness-multi-agent)** | Antigravity Teams, Grok Bots, perpetual agents, `T3` | Built-in subagents or background loops inside one tool | Locked to one vendor/harness: no cross-harness coordination or per-stage model freedom, no shared Workshop builds/permissions, no permanent local ticket archives |
| **[Cloud background agents](/compare/cloud-background-agents)** | `Cursor` Cloud Agents, `Codex` Cloud, `Devin` | Offloads compute from your laptop | Uploads code to vendor VMs, lacks local `.env` / VPN / warm-cache state, spikes cloud bills, and drops large one-shot PRs instead of local interactive stages |
| **[Unattended loops & editor panels](/compare/unattended-loops)** | `Ralph` loops, `/goal`, IDE sidebar agent panels | Fast single-window edits or high raw code volume | Prompt rules decay over long runs, agents grade their own homework, and 1,500-line diffs arrive without structured review findings or task-linked provenance |

## When you don't need Yach

We build Yach for OSS maintainers, solo and founder engineers, and senior ICs on small teams who already run parallel agent sessions and care deeply about codebase quality. You likely **don't** need Yach if:

- **You mostly use inline editor autocomplete** and occasional single-file chat questions inside one IDE tab.
- **You want a cloud prompt-to-app generator** that hides Git, build systems, and code review completely.
- **You only run one short agent session at a time** and never find yourself repeating build instructions, juggling worktrees, switching harnesses on rate limits, or untangling oversized diffs.

If you *are* hitting those walls, pick the comparison below closest to how you work today.
