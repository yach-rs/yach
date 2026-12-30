---
title: "Fresh sessions, durable state: setting agents up across stages and harnesses"
date: 2026-12-29
description: "Long coding-agent sessions rot as tool output piles up, while fresh terminals start from zero. How stage-scoped workbooks, task graphs, and cross-harness messaging break the trade-off."
tags: [engineering, workflows, context, acp]
---

Anyone running coding agents on non-trivial work hits the context-window cliff sooner than token specs advertise.

A model may accept 200,000 or 1,000,000 tokens on paper, but usable engineering judgment starts slipping much earlier. By the time a single session has explored forty files, debated two designs, hit three compiler errors, and compacted twice, its window is packed with dead hypotheses and raw tool output. Architectural invariants agreed at the start get dropped during auto-compaction. Latency climbs, weekly provider allowances burn faster on every turn, and edits start drifting.

So experienced builders reach for the obvious fix: kill the bloated session and start a fresh one.

Except a fresh terminal starts cold. Now *you* are the context transport layer—asking the dying session to dump `plan.md` or `/tmp/handoff.txt` (`what's done, what's broken, next steps, commit hash`), opening a new pane, re-attaching docs, and hoping nothing critical fell through the seam. Worse, if you hit a rate limit mid-feature and switch from Claude Code to Codex or OpenCode, none of that session state travels cleanly with you.

You shouldn't have to choose between **context rot in one marathon session** and **amnesia every time you open a fresh one**.

## Separate the ticket's memory from the session's scrollback

The root bug is treating a single chat transcript as both the *working scratchpad* for tool calls and the *system of record* for the feature.

A harness session is great at one bounded job: exploring a subsystem, drafting a plan, implementing a set of tasks, or reviewing a diff. What it shouldn't have to carry is every dead-end grep and compiler backtrace from three phases ago.

In [Yach](/), a ticket isn't one giant session—it is an ordered sequence of **stages**, where each stage launches **one fresh harness session** backed by durable state stored on the ticket itself:

1. **Ticket Workbooks (curated documents, not raw chat logs).** During exploration or planning, the agent files structured documents—a plan, an architecture decision, requirements—into pinned workbook slots on the ticket. Each revision is versioned and size-estimated. When the next stage starts in a brand-new session (even on a completely different harness or model), Yach hands it the exact filed documents configured for that stage.
2. **Ordered Task plans with explicit dependencies.** Instead of tracking a 15-step checklist inside decaying chat prose that vanishes on compaction, planners write tasks into the ticket's task graph (`pending` → `claimed` → `submitted` → `completed`), with explicit dependencies and per-task commits. A fresh coding or rework session reads the live task graph immediately and picks up the exact next unit of work.
3. **Indexed project docs as MCP resources.** Rather than front-loading 1,500 lines of repository documentation into every startup prompt "just in case," project vaults and engineering docs are indexed and exposed on demand over MCP. Agents pull the specific architecture doc or transaction guide they need when they touch that subsystem.

![A ticket's filed Push notifications plan open directly beside the stage conversation that authored it](/marketing/receipts.png)

## Isolation without worktreejanitor duty

Starting fresh sessions across parallel tickets only works if they can't step on each other's files—or your own editor.

If two sessions share your main checkout, one branch switch drags uncommitted edits across tasks, or a confused recovery runs `git checkout -- .` and wipes an hour of work. Doing `git worktree add` by hand fixes the collision, only to leave you maintaining setup scripts for missing caches, copying `.env` files, and cleaning up 80 GB of forgotten `target/` or `node_modules/` directories a month later.

Yach gives every ticket stage an isolated Git execution workspace on a dedicated phase branch (`yach/<ticket>/<stage>`), with configured cache mappings so fresh workspaces start warm instead of redownloading and recompiling dependencies from scratch. Your working checkout stays untouched while tickets run in parallel. When a stage's gate opens, Yach handles merge-back (spinning up a dedicated conflict-recovery session if two tickets touched overlapping lines) and cleans up the execution workspace automatically.

![Ordered tasks tracked by dependency beside the agent session working through them](/marketing/tasks.png)

## Cross-harness `@` coordination without human copy-paste

Once you run more than one harness—say, one session refactoring an RPC boundary in Codex while another updates the native UI consumer in Claude Code or OpenCode—the developer usually becomes a human message bus, copying types and error messages from pane A to pane B.

Because Yach supervises every active ticket session across any harness that speaks the **Agent Client Protocol (ACP)**, sessions don't need you to ferry text between them:

- You (or an agent) can `@`-mention another ticket session directly, even when one session runs on Claude Code and the other runs on Codex, OpenCode, or Antigravity.
- Need a cheaper or faster model for mechanical file renames, a frontier reasoning model for planning, and a different provider's perspective for review? Each stage in a reusable phase set picks its own harness, model, and permission set—while the ticket's workbooks, tasks, reviews, and build logs stay unified underneath.

## What remains when the terminals close

The hidden dividend of moving state out of chat scrollback is what happens a month *after* the code lands.

When everything lived in four `tmux` panes, closing the terminal erased *why* 40 files changed; all Git remembers is the final diff. When each stage works from filed workbook plans, task-linked commits, structured review findings, and recorded build runs, archiving the ticket freezes the whole story into a single compressed local archive you can reopen anytime—or export to a collaborator over encrypted peer-to-peer links without exposing your machine or relying on a cloud server.

Give each agent session a clean window, exact inputs, and one clear job. It will spend its turns writing the code you asked for instead of archaeological digging through yesterday's scrollback.
