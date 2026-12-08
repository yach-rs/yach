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

Yach helps those who craft code guide their team to build the right thing… the right way. It's a new class of tool. It's not a model, nor a harness, it's a **loop orchestrator**.

Keep the harness you already use: Claude Code, Codex, OpenCode, Goose, Pi, or any other harness that supports ACP.

Yach runs it's loops: what gets worked on, by which agent, in what order, and who signs off. You decide what gets built and how. Your agents do the rest. 

Keep as much control as you want or automate as much as you like. With key features that make your development workflow faster and… more fun.

## Highlights

- **Bring your existing system.** Yach finds the coding agents you already have installed and connects them for you.
- **Keep your machine.** Yach is privacy first, and only touches its own directories and the projects you hand it.
- **Unify your processes across tools.** Your skills, agents, commands and tools work the same whichever coding agent runs them.
- **Improve your vibes.** Add structure around your coding flows to help your agents build the right things in the right way.

And [many more great features](#why-yach).

## The problem nobody talks about

You have four terminals open across tmux. In one, you are telling an agent your coding standards on for the 200th time and watching them violate them in real time. In another, you asked the harness to "build me the auth system" and are now looking at a 430,000-line diff you'll be reviewing for four weeks. In another your asking why the agent stopped for some unknown reason after going down an investigation rabbit hole around the vagaries of solar flares instead of building the page you requested in the style you ordered. In the fourth you are asking the great question of the early agentic age: `why!?!?` usually with explitives and potentially insults unless you're scared Anthropic will ban you.

Sound familiar?

The models are incredible. The harness are feats of engineering. But **you** are the one holding the whole operation together: remembering what's running where, pasting failures back into the right session, checking whether that "done" actually means *done*, and figuring out which of six half-finished branches has the code you want. You didn't sign up to be a project manager for robots. You signed up to build cool shit.

That's the gap. Not the models. Not the agents. **The loop** — the thing that decides what happens next, who does it, and when it's good enough to ship.

## What is Yach?

Yach is not a coding harness. It's a loop orchestrator optimized to help you efficiently and effectively build cool shit. It works _with_ your models and harnesses, not separately from them.

A **model** answers one question. 

A **harness** turns one session into many questions, reading and editing your code as it goes. 

**Yach** turns one ticket into as many sessions as it needs, and keeps every one of them pointed at the work. You let it know how you want to work; either via chatting with inbuilt agents or importing your current system. Yach and it's agents figure out the steps, spins up your coding agent in the right sessions, runs the builds, checks the results, and comes back to you when it needs a decision. 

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

## Quick start

1. Launch Yach and pick your existing primary coding harness.
2. Tell Sonya where your project lives.
3. Open the **Just do it** ticket she made and say hello.
4. Press **Approve**, and find your work in your repository.

To add another coding harness later, open **Workshop** → **App** → **Providers** to add as many as you like.

## Why Yach?

**Describe it once. Yach runs it forever.** Your agents have too much entropy to be good at process; so stop asking them to follow process. The orchestrator can do it much better than any agent. Set up your process — the phases, the agents, the instructions, the checks — once. Every ticket follows it automatically. Your conventions aren't a prompt you should keep re-typing. They're the process you want to manage. When you improve your process, every future ticket gets the improvement. Your process is an asset; not a prompt. And unlike a prompt, an asset compounds.

**Handles complexity without losing control.** Yach's tasks and workbook systems allow you to break complex sessions into ordered pieces. Loop builds until they pass. Chain reviews and rework. All with your guardrails: custom checks, custom reports, sign-off points, and quality gates. These Yach features give you the speed of delegation without the 2am regret looking at the diff. You can power big jobs while letting the orchestrator manage the process so your supervisors and coders don't go off piste. That's judgment, codified.

**You stop being the glue.** Copy the error from terminal A. Paste it into terminal B. Wait. Copy the result back to terminal C. Check if the build passed. Tell the agent to do the next thing. Repeat until you question your life choices. Yach chains these steps, structures the outputs and routes the failures for you. All without interrupting your flow. You're a developer, not a message queue. Your job is to make decisions, not to be the transport layer between agents. Yach handles the plumbing. You handle the thinking.

**It keeps the receipts.** The question of the agentic age is certainly `why, in the name of all that is holy, did you build it like that?` Yach gives you super clear answers, from the ticket that created it you can load the detailed archive and see down to the turn exactly why the agent did what they did. Was it bad planning? Did you actually approve it? Was there some small thing buried in a nonsensical word salad from a model that's not as smart as it thinks it is? Everything in Yach is tightly linked and easy to understand rather than bundled into a commit with 74 unrelated changes. 

## A tour of Yach

### Your first five minutes

You launch Yach. It notices the coding agents you already have installed and asks which one to use. You pick one.

Sonya, Yach's built-in Chief of Staff, opens a chat and asks where your project lives. You tell her the folder. Suddenly, your project is set up and your first ticket is created. You say hello. Your agent says hello back. You press **Approve**. The work is saved in your repository, and you are off to the races.

That's the whole loop in miniature. Everything else is that loop, grown to fit how you like to work.

### Projects: where work lives

A project is your repository and everything around it: its remote, where work ships and who may ship it. It holds the background knowledge every ticket draws on — your coding standards, your architecture decisions, your conventions.

Projects can also run **scheduled jobs**, like tidying the docs every night or refreshing dependencies every week. Each run works in its own copy of the project, exactly like a ticket step.

### Tickets: where work happens

A ticket is one piece of work, from "fix the login bug" to "migrate the whole auth system". It holds everything: the code changes, the agent sessions, the decisions, the results.

A ticket moves through **phases**. Each phase does some bit of the work then hits a gate. You define the phases once as a template and then any new ticket can use them.  

| Part | What it does |
|---|---|
| **The work** | A chat with your agent, an agent working on its own, a build, a test run. |
| **The gate** | Decides whether the ticket moves on: when its reviewers vote yes, when you approve, or when you overrule it. |
| **Publishing** | An optional last step that sends approved work out as a pull request, a push or a release. |

The same pieces cover every shape of work. However you currently work, or however you wish you could work with your coding harness, is mostly likely possible for Sonya to set up for you.

- **Just do it.** One chat, one Approve. The smallest useful thing.
- **Build and watch.** A build that moves on by itself when the reviewers you configured vote yes.
- **Build and decide.** A build that waits for you.
- **Hand off more.** Planning, coding, review and decisions, chained wherever they help.

### Set up your process once

Describe how you work once. Every ticket can run it after that.

1. **Name the steps** work moves through: plan, code, build, review and document; or design, code and review; or whatever fits you.
2. **List the work in each step.** Some is known up front, like "build, fix, repeat until green". Some is planned as the work runs, like breaking a feature into ordered pieces.
3. **Pick the agents**, one per step or one per piece of work. Use a built-in agent, tweak one, or write your own, each with its own instructions, choice of model and permissions.
4. **Write the instructions**: what to do, how to do it, and which skills to use. Yach shows what each agent already knows, so nothing is written twice.

Each step gets one session and one folder for its notes, plan, screenshots and build logs. That folder lives in Yach's own space, never in your project. See the [setup stories](docs/product/overview/03.stories/0001-setup/flows.md).

### Chat with your agents

Each conversation opens as a tab, so you can run several at once. Switch with Ctrl+Tab and close a tab without losing the conversation. Removing a conversation is a separate, confirmed step. See the [chat guide](docs/engineering/guides/chat-conversations.md).

### The Workshop: your process gets better on its own

Your process isn't static. The Workshop is your personal lab for building and refining the skills, agents and phases your tickets run on. 

Everything you make there layers cleanly: your defaults follow you everywhere, a project can tweak them for its codebase, and a single ticket can narrow them further. The most specific level wins. See [skills and agents](docs/product/overview/03.stories/0001-setup/skills-and-agents.md).

The interesting part is the research agents. They read your finished tickets and come back with specific, evidence-backed suggestions:

- "Every build re-downloads the same dependencies. Add a cache mapping and each ticket saves four minutes."
- "You've never once accepted a finding from the review step on docs tickets. Drop it and stop paying for tokens you ignore."
- "This step fails on the first attempt and succeeds on retry, every time. Fix the setup instead of paying for the retry."
- "The planner writes the same three items on every ticket. Fold them into the template."
- "You're using your most expensive model to rename files. Route that step to a cheaper one."

Every suggestion links to the tickets it came from. You approve it, change it, or dismiss it. Nothing about your process changes without you.

### Docs your agents can find

Your project already has the answers: the architecture notes, the decisions, the conventions. Yach indexes your docs so you and your agents can search them by meaning, catch docs that contradict each other, and serve them as a local site. Agents stop guessing because the answer was in a file they didn't read.

### Nothing finished is lost

Finished tickets get out of your way, but they're never gone. Every session, every decision, every turn is kept in full, ready to look back at or share with a teammate. Next month's you — or next month's agent — can find out exactly what happened without digging through chat scrollback.

## Goals

In order of importance, the most important first:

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

## Install

### From Source

Build it from source.

**Requirements:** [Rust](https://rustup.rs) to set up the build environment.

**Recommendation**: [Nix](https://nixos.org) with flakes enabled, [direnv](https://direnv.net), and [Make](https://www.gnu.org/software/make/)

```sh
cd yach
direnv allow
make build_desktop
```

Run it:

```sh
./target/release/yach --help
```

Project workspaces are not all under the data folder; their locations follow their own settings.

### Android package

The Android package is a local development APK.

**Requirements (Linux):** [Nix](https://nixos.org) with flakes enabled, [direnv](https://direnv.net), and [Make](https://www.gnu.org/software/make/). 

The build runs `direnv exec` on `pkg/poseidon/packaging/linux/`, so allow that folder's `.envrc` once:

```sh
direnv allow pkg/poseidon/packaging/linux/android
```

Build from the repository root:

```sh
make build_mobile_android
```

The build compiles an arm64-v8a release native library and packages it into a debug APK. It does not install the APK on a device or copy it anywhere else. The APK is written to `pkg/poseidon/packaging/linux/android/app/build/outputs/apk/debug/app-debug.apk`. To install by hand, transfer the APK to the phone (adb or however you like), open it on the phone, and allow installing from that source. As one example:

```sh
direnv exec pkg/poseidon/packaging/linux adb connect <phoneIP>:<phonePORT>
direnv exec pkg/poseidon/packaging/linux adb install -r pkg/poseidon/packaging/linux/android/app/build/outputs/apk/debug/app-debug.apk
```

## Status

Yach is early-stage software, used every day to build itself. See [docs/product/planning](docs/product/planning/) for what's next.

## Contributing

Run the full validation pipeline from the repository root:

```sh
make zedy
```

- Zedy is like Ready, but… at the end; it run fmt + check + lint + test + build. Once you've run `zedy` you have everything `ready`.
- Read [AGENTS.md](AGENTS.md) before making changes. It holds the rules for humans and agents alike.
- See the [product overview](docs/product/overview/01.system/about.md) for what Yach is and the [architecture](docs/product/overview/01.system/architecture.md) for how it's built.
- See [PRODUCT.md](PRODUCT.md) for scope and [DESIGN.md](DESIGN.md) for the visual system.
- Let your agents test the desktop app with the [built-in QA skill](.agents/skills/qa-application/SKILL.md).
