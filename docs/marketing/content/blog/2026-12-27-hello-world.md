---
title: "Hello, world: why we're writing here"
date: 2026-12-27
description: "Why we built Yach, what we're going to share on this blog, and how we're building a loop orchestrator in the open."
tags: [yach, engineering, workflows]
---

Coding agents already push a lot of code. What they don't do on their own is run the work around the code.

Without structure around the loop, every session starts from zero. You explain your coding standards and build commands for the hundredth time, only for an agent to improvise a command three turns later. Agents waste turns guessing how a project fits together, stall silently in a background terminal while waiting on a yes or no, or hand back a thousand-line diff with no record of why anything was built that way.

We built [Yach](/) to fix that layer. Yach sits above the coding agents you already use—Claude Code, Codex, OpenCode, Antigravity, Grok, Goose, Pi, and any other agent that speaks ACP—and gives the engineering loop a real runtime:

- **Your process becomes an asset, not a prompt.** Define your stages, real build commands, review rules, and recurring upkeep once. When you improve how something runs today, every future ticket inherits the fix.
- **Agents are set up to succeed before they write a line.** Each stage starts fresh with the exact plans, docs, and tasks it needs—no digging through bloated chat history, no pasting errors between terminals.
- **Bigger work stays understandable.** Start with a quick chat for small fixes and scale up to ordered tasks, structured review findings, multi-agent debates, and permanent records as the job grows—all running locally on your own machines, with no cloud or accounts.

## What we'll write about here

We use Yach every day to build Yach. This blog is where we'll share what actually happens when you do that—without launch hype or vague category pitches:

- **Real workflow teardowns:** What broke in a multi-stage run, why a prompt-only rule drifted, and how moving a step into a reusable stage or managed build fixed it.
- **Numbers from real work:** What our own usage, allowance pace, and velocity reports show across hundreds of tickets—where tokens and wall-clock time actually go.
- **Architecture and engineering notes:** How we build a native desktop and mobile app in Rust, how isolated workspaces and task-linked blame fit together, and how peer-to-peer machine pairing works without a central server.

## Try it with your own agent

If you're already running parallel coding-agent sessions and want less glue work and cleaner results, you can install Yach in a couple of minutes using the [installation guide](/engineering/guides/install-yach) and point it at a repository you already have.

More soon—with real diffs and real runs.
