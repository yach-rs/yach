---
title: "Yach vs. DIY tmux, Zellij, and Git Worktrees"
description: "How Yach compares to running parallel coding-agent sessions by hand across terminal multiplexers and custom git worktree scripts."
---

For many experienced engineers, the natural starting point for parallel agentic coding is `tmux` (or Zellij), a handful of `git worktree` aliases, and a carefully maintained `AGENTS.md` or `CLAUDE.md`.

That setup has real virtues—which is why Yach is designed to preserve everything good about it rather than lock you into a walled garden.

## What DIY `tmux` + worktrees gets right

- **Zero harness lock-in.** You can run Claude Code in pane 1, Codex in pane 2, and OpenCode in pane 3.
- **Direct local state.** Everything runs on your machine against your real compilers, `.env` files, SSH keys, and local services.
- **No cloud accounts or middleman servers.** Your repository stays on your disk.

If you run two lightweight sessions occasionally and enjoy maintaining your own shell glue, `tmux` + `git worktree` is hard to beat.

## Where the DIY setup breaks down

Once you run 4–10 concurrent tickets across multiple repositories and providers, *you* become the orchestrator runtime:

1. **"Which pane is waiting on me?"** You tab across eight panes trying to spot which agent is still compiling, which finished twenty minutes ago, and which has been stalled for forty minutes on an interactive yes/no prompt in a hidden window.
2. **Process resets to prose every morning.** Shell scripts create folders, not engineering workflows. When an agent ignores `AGENTS.md` on turn 5 and improvises a build command into `/tmp`, fixing your prompt doesn't enforce the build command tomorrow.
3. **Cold worktrees and disk bloat.** Fresh worktrees miss build caches (`target/`, `node_modules/`) and local setup, forcing repeated full rebuilds that peg laptop CPU/RAM and leave tens of gigabytes of forgotten worktrees scattered across disk.
4. **Manual handoffs across compaction and rate limits.** When a session bloats or hits a provider allowance cap, you manually ask for a `/tmp/handoff.md` summary and paste errors or API changes from terminal A into terminal B.
5. **Closed terminals erase provenance.** Once you merge a branch and close the `tmux` window, the plan, rejected options, review notes, and build logs vanish—leaving only a raw Git diff.

## Side-by-side comparison

| Capability | DIY `tmux` + `git worktree` | Yach |
|---|---|---|
| **Supported coding agents** | Any CLI harness | Any harness that speaks ACP (Claude Code, Codex, OpenCode, Antigravity, Grok, Goose, Pi, etc.) |
| **Knowing what needs you** | Manual pane tabbing or custom bell hooks | Unified **Needs you / In flight** dashboard, desktop notifications, Slack/Telegram, and P2P phone companion |
| **Worktree & cache lifecycle** | Manual creation, cold caches, manual cleanup | Automatic isolated stage workspaces, warm cache mappings, automatic merge-back, and cleanup on landing |
| **Build command enforcement** | Prompt instructions agents drift away from | Managed project build definitions + harness-native permission sets; live streaming `stdout`/`stderr` rail |
| **Context across stages** | One decaying chat window or manual `/tmp` scratch files | Fresh session per stage handed exact filed **Workbooks**, ordered **Tasks**, and indexed **Docs** |
| **Cross-harness coordination** | Copy-pasting between terminal panes | Direct `@` messaging between sessions across different harnesses |
| **Offloading heavy builds** | Manual `ssh` / `rsync` scripts | Encrypted peer-to-peer pairing to your own build machine |
| **Code review & provenance** | Reading raw diffs and chat scrollback | Structured review findings, per-finding decisions, live multi-agent debate rooms, file impact overview, task-linked blame, and permanent local archives |
| **Built-in terminal** | Native `tmux` / terminal emulator | Full built-in terminal workspace + "Continue in your editor" anytime |

## Switching without giving up local control

Adopting Yach doesn't mean abandoning your CLI tools, dotfiles, or local privacy:

- **Same harnesses, zero vendor cloud.** Yach runs locally over your existing agent subscriptions with strict disk boundaries (touching only Yach's folders and the project roots you explicitly add), zero accounts, and zero telemetry.
- **Start in five minutes.** You don't have to design multi-stage pipelines on day one. Point Yach at a repo, open a **Just do it** ticket (one chat, one approval), and promote repeated workflow steps into reusable Workshop stages, builds, and permissions only when manual glue gets old.

See also: [Yach vs. Parallel Session Launchers](/compare/parallel-session-launchers) and [Yach vs. Unattended Loops](/compare/unattended-loops).
