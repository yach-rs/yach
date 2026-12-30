---
title: "Where the tokens and hours actually go when you run parallel coding agents"
date: 2026-12-30
description: "Provider dashboards show total burn, not which workflow steps waste tokens or whether wall-clock delays come from slow agents or waiting human approvals. Here is what changes when you measure by ticket, stage, and gate."
tags: [engineering, workflows, reports, velocity]
---

Once you run three or four coding-agent sessions in parallel across a couple of providers, intuition about cost and speed breaks down fast.

At the end of the week, two frustrations show up together:

1. You hit a weekly or rolling 5-hour provider allowance limit on Thursday afternoon with no clear idea which work ate it.
2. You shipped plenty of lines of code, yet multi-stage features still took two days of wall-clock time—and you can't tell whether the agents were slow, the builds were slow, or the tickets spent nineteen hours sitting silently on an approval prompt while you were looking at another window.

Provider usage pages can't answer either question. A provider only sees raw API calls and session totals inside its own silo. It doesn't know which sessions belonged to which ticket, which turns were exploration versus mechanical rework, how another harness shared the load, or how long work sat idle between stages waiting on a human decision.

While building [Yach](/) with Yach, we built five live local reports—**Usage by Work**, **Usage by Provider**, **Allowance Burn**, **Allowance Pace**, and **Velocity**—paired with Workshop researcher agents that inspect finished tickets. Looking at agent work through that lens exposes three patterns almost immediately.

## 1. Unattributed and bloated sessions hide inside provider totals

If you only look at aggregate daily tokens, a high-output day shipping three core features looks identical to a day where one stuck session re-read the entire repository twelve times in a retry loop.

Attributing every session back to **Work**—project → ticket → stage (plus merge-back sessions and out-of-ticket exploratory chats)—separates productive burn from workflow leaks:

- **Cached-read ratio exposes cold-context waste.** When stage context is clean and bounded, cached reads carry the bulk of prompt volume. When an agent repeatedly scans unrelated directories or restarts cold without curated workbooks and indexed docs, fresh input tokens spike while output tokens stay flat.
- **Stage-level attribution catches mismatched models.** You don't need your most expensive frontier model running mechanical file renames, formatting cleanups, or boilerplate test wiring. Seeing token volume broken down by stage makes it obvious where per-stage provider and model routing pays back immediately.
- **Zero-yield steps stand out.** Some workflow habits feel responsible when you invent them—like running an automated prose review stage on every tiny documentation tweak—until finished ticket history shows you rejected 100% of its findings for two straight weeks while paying for every run.

## 2. Allowance limits are a pacing problem, not a post-mortem

Most flat-rate and tiered coding subscriptions enforce rolling windows (5-hour bursts alongside 7-day caps). Running out of headroom mid-afternoon forces an unplanned harness switch right in the middle of a complex change.

Knowing *"you have used 68% of your weekly window"* means completely different things on Tuesday morning versus Friday afternoon. What actually matters during the workday is **Allowance Pace**: where your burn sits relative to elapsed time in each active window, and when that window resets.

Surfacing pace both as a cross-provider report and as a quiet live indicator right inside the chat view changes behavior before you hit a wall:

- When your primary provider is running hot ahead of pace on Tuesday, you route routine implementation or background upkeep stages to a second ACP harness *before* getting cut off mid-session.
- When a window is under-paced heading into a reset, you know you have headroom to kick off deeper refactors, multi-agent debates, or backlog maintenance routines.

## 3. Wall-clock velocity splits into execution time vs. gate wait

Ask an engineer why an agent-assisted ticket took six hours from kickoff to merge, and the default assumption is that the agent churned on builds or needed lots of rework.

When you measure **Velocity** accurately—recording actual stage execution intervals separately from **gate wait** intervals (the gap between a flow finishing its work and a human or reviewer gate opening)—the bottleneck is often the exact opposite:

- The Explore, Plan, and Code+Review flows ran for **22 minutes combined**.
- The ticket spent **5 hours and 15 minutes** parked at `Waiting for approval` between stages because nobody noticed the terminal finished, or because reviewing an unstructured 1,200-line diff felt heavy enough to put off until after dinner.

Splitting flow execution from gate waits tells you which problem to solve:

- **High flow time** means agents are fighting cold build caches, guessing repo conventions, or running heavyweight builds on a throttled laptop instead of a paired build machine.
- **High gate wait** means either notifications aren't reaching you where you are (desktop, Needs-you dashboard, Slack/Telegram, or paired phone companion), or diffs and reviews are arriving too large and unstructured to approve quickly with confidence.

## Closing the loop in the Workshop

Metrics alone don't make tomorrow faster if acting on them means hand-editing brittle wrapper scripts.

In Yach's **Workshop**, room researcher agents (like Vera for phases and builds) read finished tickets on your project and propose concrete, evidence-backed adjustments—adding a dependency cache mapping that saves four minutes per build, dropping a review step whose findings you never accept on docs changes, or routing a mechanical stage to a lighter model.

![The Workshop phase editor alongside Vera proposing three concrete workflow improvements from finished tickets](/marketing/describe.png)

You can test a proposed stage change in a **disposable trial run** without touching your live project setup, inspect every versioned revision, and approve, tweak, or dismiss it yourself. Nothing changes silently behind your back—and every improvement you accept compounds across every ticket you open next week.

All five reports run 100% locally over your own database, with zero cloud accounts and zero telemetry leaving your machine. Install Yach via the [installation guide](/engineering/guides/install-yach), run a few real tickets through your favorite coding agents, and see where your tokens and hours are actually going.
