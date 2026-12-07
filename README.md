<p align="center">
  <img src="docs/design/03.shipped/brand/marks/yach_mark_dark.svg" alt="Yach" width="112">
</p>

<h1 align="center">Yach</h1>

<p align="center">
  <strong>The loop orchestrator for those who craft code.</strong>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#a-tour-of-yach">Tour</a> ·
  <a href="docs/product/overview/01.system/about.md">Product</a> ·
  <a href="#contributing">Contributing</a>
</p>

Yach helps those who craft code guide their team to build the right thing… correctly. It's a new class of tool. It's not a model, nor a harness, it's a **loop orchestrator**.

Keep the harness you already use: Claude Code, Codex, OpenCode, Goose, Pi. Yach runs the loop around it: what gets worked on, by which agent, in what order, and who signs off. You decide what gets built and how. Your agents do the rest. Keep as much control as you want or automate as much as you like. With key features that make your development workflow faster and… more fun.

![Yach's delivery dashboard](docs/design/03.shipped/product/2026-10-29-dashboard-fixed-values/main-refined.png)

## Highlights

- **Bring your existing system.** Yach finds the coding agents you already have installed and connects them for you.
- **Start small.** Just do it helps you get work done without getting in your way.
- **Unify your processes across tools.** Your skills, agents, commands and tools work the same whichever coding agent runs them.
- **Keep your machine.** Yach is privacy first, and only touches its own directories and the projects you hand it.

And [many more great features](#why-yach).

## The problem nobody talks about

You have three terminals open. In one, an agent is rewriting your auth middleware. In another, a different agent is adding tests for a feature you started yesterday. In the third, you just asked for a small refactor and you're already forgetting which branch it was on.

Sound familiar?

The models are incredible. The coding agents are incredible. But **you** are the one holding the whole operation together: remembering what's running where, pasting failures back into the right session, checking whether that "done" actually means *done*, and figuring out which of six half-finished branches has the code you want.

You didn't sign up to be a project manager for robots. You signed up to build cool shit.

That's the gap. Not the models. Not the agents. **The loop** — the thing that decides what happens next, who does it, and when it's good enough to ship.

## What is Yach?

Yach runs the loop.

You hand it a piece of work. It figures out the steps, spins up your coding agent in the right sessions, runs the builds, checks the results, and comes back to you when it needs a decision. Not before.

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

A **model** answers one question. 

A **harness** — the coding agent you chat with — turns one session into many questions, reading and editing your code as it goes. 

**Yach** turns one piece of work into as many sessions as it needs, and keeps every one of them pointed at the work.

## Why Yach?

**You describe it once. Yach runs it forever.** Tell an agent your coding standards on Monday. Tell it again on Tuesday. Watch it violate them on Wednesday. Sound familiar? Set up your process — the steps, the agents, the instructions, the checks — once. Every ticket follows it automatically. Your conventions aren't a prompt you keep re-typing. They're the system. And when you improve your process, every future ticket gets the improvement. You're not just saving time. You're building an asset. And unlike a prompt, an asset compounds.

**It handles complexity without losing control.** "Build me the auth system" is not a prompt. It's a recipe for a 3,000-line diff you'll be reviewing until midnight. Break it into ordered pieces instead. Run agents in parallel. Loop builds until they pass. Chain reviews and rework. All with your guardrails: custom checks, custom reports, sign-off points, quality gates. You get the speed of delegation without the 2am regret. The difference between Yach and a bigger prompt is that Yach knows when to stop, when to ask, and when to try again. That's not automation. That's judgment, codified.

**You stop being the glue.** Copy the error from terminal A. Paste it into terminal B. Wait. Copy the result back to terminal C. Check if the build passed. Tell the agent to do the next thing. Repeat until you question your life choices. Yach chains the steps, routes the failures, and only interrupts you when your judgment actually matters. You're a developer, not a message queue. Your job is to make decisions, not to be the transport layer between agents. Yach handles the plumbing. You handle the thinking.

**It keeps the receipts.** Every run is written to a tamper-proof, encrypted history on your own machines. Share a project's history with teammates when you want them in. Lose a laptop, rebuild from the ones you still have. This means you have a semantically searchable record to the question of our time: `why, in the name of all that is holy, did you build it like that?` Yach gives you super clear answers, from the ticket that created it you can load the detailed archive and see down to the turn exactly why the agent did that. Everything is tightly linked and easy for later in time agents or humans to figure out these questions rather than bundled into a git commit with 74 other unrelated changes. 

**Your agent doesn't grade its own homework.** "All tests pass!" — did you check? "It's done!" — done according to whom? Agents are optimistic. They'll tell you the build is green because they wrote a test that asserts `true`. Yach's checkpoints verify the work before it moves on: builds that actually ran, tests that actually passed, reviews that actually happened. You can trust the result because something other than the agent checked it. The agent proposes. The checkpoint disposes. It's not distrust. It's engineering.

## A tour of Yach

### Your first five minutes

You launch Yach. It notices the coding agents you already have installed and asks which one to use. You pick one.

Sonya, Yach's built-in assistant, opens a chat and asks where your project lives. You tell her the folder. Suddenly, your project is set up and your first ticket is created. You say hello. Your agent says hello back. You press **Approve**. The work is saved in your repository under its own name, and your working copy stays untouched.

That's the whole loop in miniature. Everything else is that loop, grown to fit the work.

### Projects: where work lives

A project is your repository and everything around it: its remote, where work ships and who may ship it. It holds the background knowledge every ticket draws on — your coding standards, your architecture decisions, your conventions.

Projects can also run **scheduled jobs**, like tidying the docs every night or refreshing dependencies every week. Each run works in its own copy of the project, exactly like a ticket step.

### Tickets: where work happens

A ticket is one piece of work, from "fix the login bug" to "migrate the whole auth system". It holds everything: the code changes, the agent sessions, the decisions, the results.

A ticket moves through **steps**. Each step does some work, then hits a checkpoint. You define the steps once, and every ticket can use them.

| Part | What it does |
|---|---|
| **The work** | A chat with your agent, an agent working on its own, a build, a test run. |
| **The checkpoint** | Decides whether the ticket moves on: when its reviewers vote yes, when you approve, or when you overrule it. |
| **Shipping** | An optional last step that sends approved work out as a pull request, a push or a release. Only this step holds your credentials. Your agents never do. |

The same pieces cover every shape of work:

- **Just do it.** One chat, one Approve. The smallest useful thing.
- **Build and watch.** A build that moves on by itself when the reviewers you configured vote yes.
- **Build and decide.** A build that waits for you.
- **Hand off more.** Planning, coding, review and decisions, chained wherever they help.

### Chat with your agents

Each conversation opens as a tab, so you can run several at once. Pin the ones you use most, switch with Ctrl+Tab, and close a tab without losing the conversation. Removing a conversation is a separate, confirmed step. See the [chat guide](docs/engineering/guides/chat-conversations.md).

### Set up your process once

Describe how you work once. Every ticket can run it after that.

1. **Name the steps** work moves through: plan, code, build, review and document; or design, code and review; or whatever fits you.
2. **List the work in each step.** Some is known up front, like "build, fix, repeat until green". Some is planned as the work runs, like breaking a feature into ordered pieces.
3. **Pick the agents**, one per step or one per piece of work. Use a built-in agent, tweak one, or write your own, each with its own instructions, choice of model and permissions.
4. **Write the instructions**: what to do, how to do it, and which skills to use. Yach shows what each agent already knows, so nothing is written twice.

Each step gets one session and one folder for its notes, plan, screenshots and build logs. That folder lives in Yach's own space, never in your project. See the [setup stories](docs/product/overview/03.stories/0001-setup/flows.md).

### The Workshop: your process gets better on its own

Your process isn't static. The Workshop is your personal lab for building and refining the skills, agents and steps your tickets run on. Everything you make there layers cleanly: your defaults follow you everywhere, a project can tweak them for its codebase, and a single ticket can narrow them further. The most specific level wins. See [skills and agents](docs/product/overview/03.stories/0001-setup/skills-and-agents.md).

The interesting part is the research agents. They read your finished tickets and come back with specific, evidence-backed suggestions:

- "Every build re-downloads the same dependencies. Add a cache mapping and each ticket saves four minutes."
- "You've never once accepted a finding from the review step on docs tickets. Drop it and stop paying for tokens you ignore."
- "This step fails on the first attempt and succeeds on retry, every time. Fix the setup instead of paying for the retry."
- "The planner writes the same three items on every ticket. Fold them into the template."
- "You're using your most expensive model to rename files. Route that step to a cheaper one."

Every suggestion links to the tickets it came from. You approve it, change it, or dismiss it. Nothing about your process changes without you.

### Screens shaped to your work

Project and ticket pages aren't one fixed dashboard. Agents lay them out from Yach's own building blocks, in your theme, to show what matters for your project. Every button on them runs a real Yach action, never code the agent made up.

### Every change, explained

Agents don't make one big mess of your repository. Each step works in its own isolated copy, and each piece of work lands as its own commit that says what was done and why. Your history reads like a story, not a landfill. And your own checkout stays exactly where you left it until you decide otherwise.

### Docs your agents can find

Your project already has the answers: the architecture notes, the decisions, the conventions. Yach indexes your docs so you and your agents can search them by meaning, catch docs that contradict each other, and serve them as a local site. Agents stop guessing because the answer was in a file they didn't read.

### Nothing finished is lost

Finished tickets get out of your way, but they're never gone. Every session, every decision, every turn is kept in full, ready to look back at or share with a teammate. Next month's you — or next month's agent — can find out exactly what happened without digging through chat scrollback.

## How Yach fits

| You already use | It's great at | Yach adds |
|---|---|---|
| A model | Answering one question well | Nothing. Keep it. |
| A coding agent | Turning one session into good work | A home for that work, and the loop across many sessions |
| An autonomous agent | Producing a lot of code | Checkpoints, so the code that lands is the code you meant |
| An editor or review tool | Reading and reviewing code | The story of how each change was made |
| CI | Checking what you pushed | Checks before you push, on your own machines |

## Goals

In order of importance, the most important first:

1. **Never wander your disk.** Yach, Sonya and every agent touch only Yach's own folders and the projects you hand over.
2. **Improve how you work, never replace it.** Bring what you already trust; Yach builds on it.
3. **More work moving, less babysitting.** You stay in charge without watching every session.
4. **Control without ceremony.** Steer whenever you want. Approve only where you choose to.
5. **Show the truth.** "Should work" and "checked and works" never look the same.
6. **Great on your own.** One person on one machine gets the full product.

## Status

Yach is alpha software, used every day to build itself. See [docs/product/planning](docs/product/planning/) for what's next.

## Install

Yach isn't released yet. Build it from source.

**Requirements:** Linux or macOS, [Rust](https://rustup.rs), and [direnv](https://direnv.net) to set up the build environment.

```sh
git clone <repository-url> yach
cd yach
direnv allow
make build_prod
```

Run it:

```sh
./target/release/yach
```

Find both settings and `yach.db` in `~/Library/Application Support/yach/` on macOS. Find settings in `<OS config dir>/yach/` on other desktop platforms. Use `--config` or `YACH_CONFIG=<dir>` to override only the settings location. To run a fully separate copy, choose both settings and data:

```sh
./target/release/yach --config <separate-config-directory> --data-dir <separate-data-directory>
```

On other desktop platforms, find durable data in `<OS data dir>/me.yach/`. To choose another data location, use `--data-dir`:

```sh
./target/release/yach --data-dir <separate-directory>
```

Find disposable cache in `<OS cache dir>/me.yach/`. A distinct `--data-dir` runs another instance with its own database, logs and job records; each data folder runs one Yach at a time, and a second launch on it activates or exits. Add `--log-file` to write daily-rotated logs to `<data dir>/logs/yach.log.<date>`. Project workspaces are not all under the data folder; their locations follow their own settings.

### Android package

The Android package is a local development APK. It is built by hand and is not part of `make zedy`.

**Requirements (Linux):** [Nix](https://nixos.org) with flakes enabled, [direnv](https://direnv.net), and [Make](https://www.gnu.org/software/make/). The build runs `direnv exec` on `pkg/poseidon/packaging/linux/`, so allow that folder's `.envrc` once:

```sh
direnv allow pkg/poseidon/packaging/linux
```

Build from the repository root:

```sh
make build_mobile_android
```

The APK is written to:

```
pkg/poseidon/packaging/linux/android/app/build/outputs/apk/debug/app-debug.apk
```

The build compiles an arm64-v8a release native library and packages it into a debug APK. It does not install the APK on a device or copy it anywhere else.

To install by hand, transfer the APK to the phone (Bluetooth file transfer is one option), open it on the phone, and allow installing from that source.

## Quick start

1. Install a supported coding agent, such as [OpenCode](https://opencode.ai), so you can run it from your terminal.
2. Launch Yach and pick your coding agent.
3. Tell Sonya where your project lives.
4. Open the **Just do it** ticket she made and say hello.
5. Press **Approve**, and find your work in your repository under `yach/`.

To add another coding agent later, open **Settings** (Cmd+, or the menu) → **Discuss** → **Add Provider**.

## Contributing

Run the full validation pipeline from the repository root:

```sh
make zedy  # fmt + check + lint + test + build
```

- Read [AGENTS.md](AGENTS.md) before making changes. It holds the rules for humans and agents alike.
- See the [product overview](docs/product/overview/01.system/about.md) for what Yach is and the [architecture](docs/product/overview/01.system/architecture.md) for how it's built.
- See [PRODUCT.md](PRODUCT.md) for scope and [DESIGN.md](DESIGN.md) for the visual system.
- Let your agents test the desktop app with the [built-in QA skill](.agents/skills/qa-application/SKILL.md).
