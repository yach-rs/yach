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
  <a href="#what-is-yach">Product</a> ·
  <a href="#contributing">Contributing</a>
</p>

---

Build the right thing, the right way. Yach runs the loop around your coding agents. You decide who does what, in what order, and who signs off.

Keep your harness. Yach works with **any harness that speaks the Agent Client Protocol (ACP)**, including Claude Code, Codex, OpenCode, Goose, and Pi.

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

**Describe it once.** Save your agents, instructions, checks, and sign-off points as a reusable template. Improve the template instead of rewriting the same prompt on every ticket.

**Keep the diff reviewable.** Break a big change into ordered tasks, each with its own commit. Review the plan before coding starts, or the changes before they ship.

**Stop being the glue.** Yach runs your builds, routes failures back to the right agent, and lets agents message each other directly—even across completely different harnesses. See which tickets need you, and keep ticket state across compaction and harness switches without scratch-file handoffs. You're an engineer, not a message queue.

**Keep the receipts.** “Why did we build it like that?” Open the ticket. Read the original plan, inspect the review findings, and follow the conversation back to the decision.

## A tour of Yach

### Projects: where work lives

A project connects your repository to its remote, publishing destinations, and authorized publishers. Keep your coding standards, architecture decisions, and conventions here for every ticket to use.

Schedule **routines** to tidy the docs nightly or refresh dependencies weekly. Each run gets its own copy of the project.

### Tickets: where work happens

A ticket tracks one piece of work, from a login fix to an authentication overhaul. It brings the code changes, agent sessions, decisions, and results together.

Each **stage** pairs a flow with a gate. After the last gate, you can publish the approved work.

| Part | What it does |
|---|---|
| **Flow** | Runs the work: a chat, an unattended agent session, a build, or a test run. |
| **Gate** | Opens on your approval or when enough assigned reviewers vote yes. You can override it. |
| **Publication** | Optionally opens a pull request, pushes changes, or cuts a release. |

Ask Sonya to set up the loop you want:

- **Just do it.** One chat, one approval.
- **Build and watch.** Let your reviewers decide when to move on.
- **Build and decide.** Inspect the result and decide for yourself.
- **Hand off more.** Chain planning, coding, review, and rework.

### Set up your process once

1. **Name the stages.** Start with plan, code, and review, or use your own sequence.
2. **Define the work.** Specify recurring steps like “build, fix, repeat until green.” Let the planner break each new feature into tasks.
3. **Pick the agents.** Use a built-in agent, adapt one, or write your own. Choose its model, skills, and permissions.
4. **Set the gates.** Decide where you want the final say and where reviewers can approve.

Use the ticket workbook to pass plans, instructions, and decisions between sessions. See [how to set up flows](docs/product/overview/03.stories/0001-setup/flows.md).

### Chat with your agents

Switch conversations with `Ctrl+Tab`, or `@`-mention another ticket session so agents coordinate directly—even across different harnesses. Close a tab without losing the conversation. Removing a conversation requires separate confirmation. See the [chat guide](docs/engineering/guides/chat-conversations.md).

### The Workshop: a lab for how you work

Use the Workshop to refine the skills, agents, builds, and stages your tickets use.

Start with personal defaults, adapt them for a project, then narrow them for a ticket. See [skills and agents](docs/product/overview/03.stories/0001-setup/skills-and-agents.md).

Work with the Workshop's room researchers to draft phase sets, tune review or task schemas, refine project context, and test changes in disposable trial runs before applying them to live projects. Every revision is versioned—you approve, change, or dismiss it. Nothing about your process changes without you.

### Docs your agents can find

Yach indexes your project docs so you and your agents can search them. Find related decisions, spot conflicting guidance, and serve the docs as a local site.

### Revisit finished work

Open an archived ticket to retrace a change or share its history with a teammate. Next month's you will appreciate the paper trail.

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

1. Memory - this is a harness's job
2. Context - another harness job
3. Access and Permissions - another harness job
4. Build a cloud company - been there; done that
5. See your data - don't care; we have too much of our own data

## Status

Yach is early-stage software, used every day to build itself. See [docs/product/planning](docs/product/planning/) for what's next.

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
