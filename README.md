<p align="center">
  <img src="docs/design/shipped/brand/yach_mark_dark.svg" alt="Yach" width="112">
</p>

<h1 align="center">Yach</h1>

<p align="center">
  <strong>The loop orchestrator for those who craft code.</strong>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#a-tour-of-yach">Tour</a> ·
  <a href="https://yach.fun/compare/">Compare</a> ·
  <a href="#what-is-yach">Product</a> ·
  <a href="https://yach.fun/blog/">Blog</a> ·
  <a href="#contributing">Contributing</a>
</p>

---

**Build the right thing. The right way.** Keep the coding agents you already trust—Claude Code, Codex, OpenCode, Antigravity, Grok, Goose, Pi, or any other harness that speaks the Agent Client Protocol (ACP). Yach runs the work around them: giving agents the context and structure to execute cleanly, turning how you build into reusable workflows that improve over time, and keeping every change reviewable and traceable on your own machines, with no cloud or accounts.

## Install

Follow the [installation guide](docs/engineering/guides/install-yach.md) for macOS, Linux, Windows, or the [Android companion](docs/engineering/guides/install-yach.md#android-arm64).

## Quick start

1. Launch Yach and pick the coding harness you already use.
2. Tell Sonya, Yach's chief of staff, which project folder to open.
3. Open the **Just do it** ticket she creates and say hello.
4. When your agent answers, press **Approve** to finish the ticket.

Add more harnesses anytime under **Workshop** → **App** → **Providers**.

## Agents write the code. You still run the process.

You've got four panes open in tmux.

- In the first, you're explaining your coding standards for the 200th time.
- In the second, a login fix has turned into a rewrite of authentication.
- The third agent has spent 40 minutes waiting for you to say yes.
- The fourth says “done.” The build is green. Where did the failing test go?

You didn't sign up to be the glue between terminals. You signed up to build cool shit.

## What is Yach?

Yach is a **loop orchestrator**. Here's where it fits:

- A **model** answers a question.
- A **harness** calls the model repeatedly, reading and editing code throughout a session.
- **Yach** coordinates as many sessions as one ticket needs.

Take that login fix. Have one agent make the change and another review the diff. Run your project's checks. Keep the final decision for yourself. A green build alone doesn't open the gate.

```mermaid
flowchart TB
    yach["YACH<br/>──────────────<br/>one ticket → many sessions<br/>──────────────<br/>agents, instructions,<br/>skills, automations"]

    harnessA["HARNESS<br/>──────────────<br/>one session → many calls<br/>──────────────<br/>code, environment,<br/>memory, tools"]
    harnessB["HARNESS<br/>──────────────<br/>one session → many calls<br/>──────────────<br/>code, environment,<br/>memory, tools"]

    modelA["MODEL<br/>──────────────<br/>one call → one answer<br/>──────────────<br/>intelligence, logic,<br/>ability, talent"]
    modelB["MODEL<br/>──────────────<br/>one call → one answer<br/>──────────────<br/>intelligence, logic,<br/>ability, talent"]
    modelC["MODEL<br/>──────────────<br/>one call → one answer<br/>──────────────<br/>intelligence, logic,<br/>ability, talent"]

    yach --> harnessA & harnessB
    harnessA & harnessB --> modelA & modelB & modelC
```

## Why Yach?

### Compounding Process — *Your process is an asset, not a prompt.*

Writing rules in prompts doesn't stick. Re-explaining your standards and build commands every morning—only for an agent to improvise a command three turns later—burns time and tokens without making tomorrow faster. Save your stages, real build commands, permissions, and recurring upkeep tasks once and reuse them across projects. Test workflow changes safely in disposable trials before applying them, see where your tokens, weekly allowance pace, and hours actually go, and let built-in Workshop research agents suggest fixes from your finished work.

### Set Up Agents for Success — *Give every agent the exact context and structure it needs.*

Coding agents burn turns, drift off course, and stall when they have to guess how a project works, dig through bloated chat history, or wait on you to copy errors between terminals. Start each stage with a fresh session handed the exact plans, indexed docs, and tasks it needs—never raw scrollback. Let agents across different coding tools message each other directly, run heavy builds on your own paired machine while leaving your checkout untouched, and see what actually needs you from your desk, Slack, Telegram, or phone.

### Craft at Scale — *Take on bigger, harder work without losing control of your codebase.*

Start with a simple chat for quick fixes and add structure only as the job grows. Break complex features into ordered steps with clear dependencies, turn messy agent reviews into structured findings you can approve, revise, or send straight back as fixes (including pull request feedback), let multiple agents debate tricky choices before code lands, inspect file impact heat maps at a glance, and keep a permanent, shareable record of every plan, review, and decision.

## A tour of Yach

### Projects: where work lives

A project connects your repository to its remote, publishing destinations, real build definitions, and authorized publishers. Keep your coding standards, architecture decisions, and conventions here for every ticket to use.

Run **routines** on a schedule (tidy docs nightly, refresh dependencies weekly) or trigger them from **external repository events** (such as triaging and checking incoming pull requests). Each run gets its own isolated copy of the project.

### Tickets: where work happens

A ticket tracks one piece of work, from a quick bug fix to an authentication overhaul. It brings code changes, fresh stage sessions, task plans, reviews, debates, and results together.

Each **stage** pairs work with a gate. After the last gate, you can publish the approved work.

| Part | What it does |
|---|---|
| **Stage work** | Runs a fresh session with exact context: a chat, an unattended agent run, a managed build, or a test loop. |
| **Reviews & debates** | Turns agent reviews into structured findings you can approve or send back as fixes, or opens a live multi-agent debate room on tricky decisions. |
| **Gate** | Opens on your approval or when enough assigned reviewers sign off. You can override any gate. |
| **Publication** | Optionally opens a pull request, pushes changes, or cuts a release with isolated credentials. |

Ask Sonya to set up the loop you want:

- **Just do it.** One chat, one approval.
- **Build and watch.** Let your reviewers decide when to move on.
- **Build and decide.** Inspect the result, file impact heat map, and structured findings, and decide for yourself.
- **Hand off more.** Chain planning, ordered task execution, build-until-green, review, debate, and rework.

### Set up your process once

1. **Name the stages.** Start with plan, code, and review, or define your own sequence.
2. **Define the work.** Configure real project builds once so agents run your exact checks instead of improvising commands. Let planners break big features into ordered tasks with clear dependencies.
3. **Pick the agents.** Use a built-in agent, adapt one, or write your own. Choose its harness, model, skills, and reusable permission set per stage.
4. **Set the gates.** Decide where you want the final say and where reviewer sign-off can move work forward.

Use the ticket workbook to hand clean plans, instructions, and decisions into each fresh stage session. See [how to set up flows](docs/product/overview/03.stories/0001-setup/flows.md).

### Chat with your agents

Switch conversations with `Ctrl+Tab`, queue follow-ups with **Send now**, watch your live allowance pace right in chat, or `@`-mention another ticket session so agents coordinate directly—even across different harnesses. Close a tab without losing the conversation. Removing a conversation requires separate confirmation. See the [chat guide](docs/engineering/guides/chat-conversations.md).

### The Workshop & reports: a lab for how you work

Use the Workshop to measure and refine the skills, agents, builds, permissions, and stages your tickets use.

Start with personal defaults, adapt them for a project, then narrow them for a ticket. See [skills and agents](docs/product/overview/03.stories/0001-setup/skills-and-agents.md).

Track where tokens, weekly allowance pace, and wall-clock hours actually go across five live reports (*Usage by Work*, *Usage by Provider*, *Allowance Burn*, *Allowance Pace*, and *Velocity*). Work with the Workshop's room researchers to study finished tickets, draft improvements, and test changes in **disposable trial runs** before applying them to live projects. Every revision is versioned—you approve, change, or dismiss it. Nothing about your process changes without you.

### Docs your agents can find

Yach indexes your project docs so you and your agents can search them directly as MCP resources. Find related decisions, spot conflicting guidance, and serve the docs as a local site.

### Revisit finished work & work across your own machines

Inspect file impact heat maps, trace any changed line back to the exact task that touched it, or reopen an archived ticket to inspect its full history—plans, review findings, debate records, build logs, and conversations—and share it directly with a teammate. Pair your phone or offload heavy builds to your own remote machine over encrypted peer-to-peer links, with no central server.

## Goals

In priority order:

1. **Never wander your disk.** Yach, Sonya and every agent touch only Yach's own folders and the projects you hand over.
2. **Improve how you work, never replace it.** Bring what you already trust; Yach builds on it.
3. **More work moving, less babysitting.** You stay in charge without watching every session.
4. **Control without ceremony.** Steer whenever you want. Approve only where you choose to.
5. **Show the truth.** "Should work" and "checked and works" never look the same.
6. **Great on your own.** One person on one machine gets the full product.

## Non-Goals

What we're not trying to do with Yach:

1. Replace your coding harness — bring the ones you already trust
2. Train or host models — use whichever providers and models you want
3. Build a cloud company — been there; done that
4. See your data — don't care; we have too much of our own data

## Status

Yach is early-stage software, used every day to build itself. Read engineering notes and workflow teardowns on the [Yach Blog](https://yach.fun/blog/) (full-length [RSS](https://yach.fun/feed.xml) and [Atom](https://yach.fun/atom.xml) feeds), and see [docs/product/planning](docs/product/planning/) for what's next.

## Contributing

Run the full validation pipeline from the repository root:

```sh
make zedy
```

`make zedy` runs formatting, checks, linting, tests, and the build. Think “ready,” but with a Z.

- Read [AGENTS.md](AGENTS.md) before making changes. It holds the rules for humans and agents alike.
- See the [product overview](docs/product/overview/01.system/about.md) for what Yach is and the [architecture](docs/product/overview/01.system/architecture.md) for how it's built.
- See [PRODUCT.md](PRODUCT.md) for scope and [DESIGN.md](DESIGN.md) for the visual system.
- Let your agents test the desktop app with the [built-in QA skill](.agents/skills/qa-application/SKILL.md).
