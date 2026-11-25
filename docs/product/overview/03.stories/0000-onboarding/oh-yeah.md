---
title: "0000 Onboarding: 03 - Oh my ..."
description: Proposed one-hour journeys with Workshop researchers for reusable context, checks, publication, upkeep, and work across machines.
---

**This is how I'll work now.** One hour is the product goal, not a measured result. Each story earns a **Bill 03** by working with a Workshop researcher and opens that room. Helping someone of the next generation reach their own OK earns **Bill 04**.

## Lower agent spend

**As a** conversational builder, **I want** my agents to already know how this repo works, **so that** I stop repeating the same steers and spend less on every ticket.

**Persona:** [conversational builder](../../02.personas/conversational-builder.md). **Room:** Context, with the context researcher. **Bill:** 03 for Context, then Bill 04.

{{< gallery(src="03.oh-yeah/conversational-builder-context.png", width=1585, height=992, title="Storyboard: the conversational builder in the Context room") >}}

### The story

1. **The Workshop appears** once all three 02 Bills are earned, every room visible but locked.
2. **Sonya routes them** to the context researcher. She has seen what they keep saying across tickets: repeated steers and Quick steer messages, the same agent mistakes corrected again.
3. **Readiness:** where the entry belongs, the user's personal context set (follows them everywhere) or the project's established context (true of this repo). The researcher proposes which; it can be warm-marked for takeoff.
4. **Trial:** replay the opening of a past ticket with and without the entry. Did the agent avoid the mistake or need fewer steers?
5. **Rule (in Context):** one plain entry, such as "use `cargo nextest`; never edit generated files".
6. **Accept:** personal entries land in the user's Work; project entries are proposed into the project's Context, since that context belongs to the project.
7. **What you won:** *lower agent spend.* Steers per ticket drop from 3 to 0.
8. **Bill 03 and the Context room opens.** "Preview what an agent sees" shows the entry; the repeated steer stops appearing.
9. **Bill 04 opens:** Sonya drafts an invitation for someone of the next generation.

### The hour, as a journey

- **Make the idea tangible.** A small, visible change: a working page, a behavior in a local app, a bug fix. The original intent and current direction stay reachable as the conversation grows.
- **Turn a request into a small plan, only if useful.** The agent suggests next steps; they edit, reorder, discard or ignore them. No formal phase or review workflow is demanded.
- **Try it, then ask for a check.** They run the result the project's usual way and add a familiar test or build when they want reassurance. A green build is never translated into "the idea is finished".
- **Bring someone into the creative loop.** They share a result with a trusted colleague, often a bigger fix. Through the Yach pusher the colleague gets read rights to the ticket's record and loads it from its Parquet files and decoding schemas, even though none of it ran on their machine. Feedback returns to the ticket; the colleague never runs anything on the builder's machines or opens their gates, and isn't automatically a mandatory reviewer.
- **Keep the parts they like.** The agent explains the change plainly; an approval only if they want a pause. The impact on their workspace is clear, with no destructive surprises.

**The moment that earns tomorrow:** they can point at something they made, see a collaborator's feedback in context, and explain the next step in their own words. They still feel like the person making the thing, not an operator configuring an agent factory.

### Product obligations

- Introduce structure when it helps; never require behavior-tree vocabulary. The interface speaks of flows and gates.
- Keep conversation, intent, changes and checks connected, without presenting a fabricated summary as fact.
- Make the next safe action clear: continue, inspect, correct a failure, or approve when a gate actually exists.
- Use the person's harness and project workflow where supported; never promise automatic setup or instant previews.
- Keep things exploratory without silently publishing or overwriting work; sharing is explained in terms of people and actions, including when shared work or a collaborator is unavailable.

### What we need to learn

- Do they notice when a short list of items becomes useful, or does it interrupt the loop?
- Can they tell "the agent says done", "a build passed" and "I like the result" apart?
- Is it obvious how to change direction without losing the original request?
- What reassurance helps them accept a change without reviewing details they can't yet interpret?

### Next generation

Sonya decides who, if anyone, to suggest, and writes the invitation herself. For mocks: the trusted colleague who loads the ticket's record to go through a bigger fix.

## Lower CI costs

**As a** maintainer, **I want** a check stage that mirrors how this repo already builds, **so that** failing changes are caught before they reach paid CI.

**Persona:** [maintainer](../../02.personas/maintainer.md). **Room:** Stages, with the stage researcher. **Bill:** 03 for Stages, then Bill 04.

{{< gallery(src="03.oh-yeah/maintainer-stages.png", width=1585, height=992, title="Storyboard: the maintainer in the Stages room") >}}

### The story

1. **The Workshop appears** once all three 02 Bills are earned, every room visible but locked.
2. **Sonya routes them** to the stage researcher. She reads the repo's own build definitions, only the orientation files the project declares (such as `.github/workflows/*`, `Makefile`, `package.json` scripts, the root `Cargo.toml`) and only inside the project directory.
3. **Proposal:** a stage mirroring what CI and the local commands already do, for example `check`: fmt → clippy → test, taken from the CI workflow and `make zedy`, with its steps, actors and permission buckets filled in.
4. **Trial:** replay it against finished tickets and compare with what CI reported for the same commits.
5. **Rule (in Stages):** the check stage runs before anything is pushed; its gate opens on the votes of the reviewers configured for it, not on the pass alone, and on failure the stage waits.
6. **Accept:** the stage goes into the user's Work; tickets and tasks can then place it.
7. **What you won:** *lower CI bill.* Failing PRs reaching paid CI drop from 31 a month to 0.
8. **Bill 03 and the Stages room opens.**
9. **Bill 04 opens:** Sonya drafts an invitation for someone of the next generation.

### The hour, as a journey

- **Bring the actual commands.** They add the check they normally run, a focused test or lint, and inspect the directory, environment and command before allowing it. The project's tooling stays authoritative; Yach never silently narrows a requested full check.
- **Watch a real run.** The current step, the outcome and its evidence. A failure leads to its diagnostics and back to the work; a pass says what passed, not that the code is universally correct.
- **Use the machine that fits.** They choose an authorized machine for a check and watch it from the current one. If it's unavailable, the effect and next action are clear; local work stays useful.
- **Add a decision, or deliberately don't.** Build → review → approve for one change; build → show result for routine checks. An approval waits for its declared opener; a result never manufactures a gate.
- **Save the useful shape.** Reuse the composition on another ticket after inspecting which settings, commands, machine and permissions apply. Reuse never silently expands permissions or becomes a team-wide rule.

**The moment that earns tomorrow:** they open Yach and see which work is progressing, what failed, and whether anything actually needs their decision. Their familiar build stays familiar.

### Product obligations

- Distinguish active execution, dependency or capacity waits, failure and a real approval request.
- Keep command, environment, output and check scope inspectable, with a path from summary to evidence.
- Respect local isolation and credentials; a working directory is not a sandbox.
- Allow local use without mandatory peer connectivity, publication or a methodology; show machine access and availability in ordinary terms.
- Reuse Tyto's Slack and Telegram approval where it fits, without claiming a native Yach approval surface exists.

### What we need to learn

- Which command do they trust enough to bring over first?
- Is the summary enough to decide whether to open the full output?
- When is a pause worth adding, and when does it only slow work down?
- What must be visible before they reuse a ticket's stages on another ticket?

### Next generation

Sonya decides who, if anyone, to suggest, and writes the invitation herself. For mocks: a downstream user checks a release's signed record (built on build-box, approved once).

## Merge without babysitting

**As an** open-source contributor, **I want** a shepherd that carries my pull request through upstream review using a pusher I control, **so that** it gets merged without me babysitting it, and upstream never needs Yach.

**Persona:** [open-source contributor](../../02.personas/open-source-contributor.md). **Room:** Publication, with the publication researcher. **Bill:** 03 for Publication, then Bill 04.

{{< gallery(src="03.oh-yeah/open-source-contributor-publication.png", width=1585, height=992, title="Storyboard: the open-source contributor in the Publication room") >}}

### The story

1. **The Workshop appears** once all three 02 Bills are earned, every room visible but locked.
2. **Sonya routes them** to the publication researcher, having seen PRs bounce through review round-trips.
3. **Readiness:** a GitHub pusher holds the credential; agents never do. The researcher reads past records and forge history read-only and never holds a pusher itself.
4. **Trial:** replay past publications under the proposed shepherding and show where round-trips would have been avoided.
5. **Rule (in Publication):** after publish opens the PR, an interactive shepherd session works review feedback through pusher-backed tools until it lands.
6. **Accept:** it lands in the user's Work.
7. **What you won:** *merged without babysitting.* Review round-trips drop from 5 to 1.
8. **Bill 03 and the Publication room opens.**
9. **Bill 04 opens:** Sonya drafts an invitation for someone of the next generation.

### The hour, as a journey

- **Bring the upstream rules into focus.** The ticket and agent point at the contributing guide, local agent instructions and the issue; the selected sources are visible. Where guidance conflicts or is missing, the maintainer's wishes are never invented.
- **Narrow the work before making it bigger.** The agent proposes a small approach or items; the contributor decides what belongs. Unfamiliar areas can be inspected without loading the project's whole history.
- **Work and verify in the project's way.** A workspace that respects their setup; the project's own commands; the diff and the checks that actually ran. A check that was skipped or too costly shows as a limitation, never a pass.
- **Collaborate on the selected work.** Another contributor gets the issue, changes and evidence for feedback, nothing unrelated; without one, they continue locally.
- **Prepare a normal upstream handoff.** They review the patch or PR description against the issue and instructions, exclude private agent context and credentials, and submit through the project's path.

**The moment that earns tomorrow:** they can explain the intent, show the diff, say which checks ran and submit normally. When review comes back later, the ticket helps them recover the context and respond.

### Product obligations

- Respect upstream's rules, access boundaries and Git workflow; maintainers never need to install Yach.
- Show which guidance and commands were actually used, including missing or stale context.
- Protect uncommitted and untracked work when loading or switching work state.
- The contributor controls what is published; a generated explanation is not an authorization to push.
- Local experimentation needs no blockchain, peer coordination, package publication or methodology; shared material and a collaborator's authority are clear, respecting permissions and licensing.

### What we need to learn

- Do they trust the agent's reading of the project's rules, and can they correct it?
- Can they prepare a conventional contribution without exporting private context?
- Does the ticket make the return trip after upstream feedback easier?
- What breaks when upstream uses a different harness, VCS workflow or verification setup?

### Next generation

Sonya decides who, if anyone, to suggest, and writes the invitation herself. For mocks: the upstream maintainer gets a PR that already passes their checks, with its record readable without installing anything; Yach is only an invitation.

## Keep docs current

**As a** developer on a small team, **I want** an upkeep task that owns our docs and reconciles what tickets propose, **so that** the docs stay current without anyone being assigned to them.

**Persona:** [small team](../../02.personas/small-team.md). **Room:** Tasks, with the task researcher. **Bill:** 03 for Tasks, then Bill 04.

{{< gallery(src="03.oh-yeah/small-team-tasks.png", width=1586, height=992, title="Storyboard: the small team in the Routines room") >}}

### The story

1. **The Workshop appears** once all three 02 Bills are earned, every room visible but locked.
2. **Sonya routes them** to the task researcher, having seen docs drift: review comments pointing out stale pages.
3. **Readiness:** the user is a codeowner of `docs/` in GitHub CODEOWNERS, and one of their machines can run the task.
4. **Trial:** the researcher runs the task against past ticket proposals and shows what it would have reconciled.
5. **Rule (in Tasks):** an `organize-docs` task, one flow on a timer and never a gate, owns `docs/`. Tickets propose changes there; the task is the single writer that reconciles them. Where its output can go depends on the capabilities on its flow, such as a pusher.
6. **Accept:** the task is built in the Workshop and adopted by the project.
7. **What you won:** *docs stay current, with nobody assigned.* Drift comments drop from 9 to 0.
8. **Bill 03 and the Routines room opens.**
9. **Bill 04 opens:** Sonya drafts an invitation for someone of the next generation.

### The hour, as a journey

- **Pick one genuine handoff.** A real ticket with its existing acceptance notes or checklist, linked back to the team's source, plus one project check and the review that actually matters.
- **Make review actionable.** The reviewer gets the request, the relevant changes and what verification did or didn't run. One review or several independent ones; a human can vet them, and a delegated opener only when intentionally authorized.
- **Give people the access their work requires.** Who may inspect, contribute or decide on this work, visible and revisable. A review invitation never grants permission to publish or reach unrelated work.
- **Return feedback to the work.** A finding goes back to the ticket; after a correction the checks and review can run again. A finding is distinguished from a verified fix, and who raised and disposed of it is kept.
- **Keep adoption local and reversible.** A teammate who doesn't use Yach still gets a conventional diff and summary through the team's channels. No shared infrastructure, identity scheme or team-wide change is needed to try it.

**The moment that earns tomorrow:** the teammate can answer "What were we trying to do, what changed, what ran, and what do you need from me?", and the original developer follows review and correction without collecting status reports.

### Product obligations

- Preserve the team's ticketing, review and verification practices where integration allows; never claim automatic synchronization.
- Make the intended recipient and the evidence for a decision visible; never imply an approval that didn't happen.
- Leave what to review and when to human discretion; no universal multi-review pipeline.
- Surface conflicting changes, unavailable evidence and failed checks without silently merging or accepting them.
- Treat shared work, agent context and credentials as access-controlled; collaboration is not proof of safe sharing. An individual's Work never becomes team policy by itself.

### What we need to learn

- What does the reviewer need before they trust the handoff?
- Which context should travel as a link, a summary or an artifact?
- Can one person use Yach while a teammate stays in existing review tools?
- Which parts of the flow does the team want reusable, and who can change them?

### Next generation

Sonya decides who, if anyone, to suggest, and writes the invitation herself. For mocks: the reviewing teammate gets the ticket's story through the Yach pusher and wants the same for their own changes.

## Free your laptop

**As a** solo builder, **I want** my heavy builds and test suites to run on my build box without me moving them, **so that** my laptop stays fast for the work I'm actually doing.

**Persona:** [solo builder](../../02.personas/solo-builder.md). **Room:** Terrain, with the terrain researcher. **Bill:** 03 for Terrain, then Bill 04.

{{< gallery(src="03.oh-yeah/solo-builder-terrain.png", width=1584, height=993, title="Storyboard: your laptop is yours again") >}}

### The story

1. **The Workshop appears** once all three 02 Bills are earned, every room visible but locked.
2. **Sonya routes them** to the terrain researcher: she already knows which stages are heavy from finished tickets and past task jobs; the user never marks anything by hand. Heaviness is judged per stage, since a stage always runs whole on one machine.
3. **Readiness:** the researcher checks the build box: paired, toolchain present, caches warm, free capacity. A setup job fixes gaps.
4. **Trial:** a job replays recent heavy work on the build box and compares time and results before anything changes.
5. **Rule (in Terrain), one sentence:** heavy stages run on build-box; if it's offline, wait, run here, or ask. Flows never carry the rule, so changing machines needs no per-flow edits.
6. **Accept:** it lands in the user's Work; linked projects follow, templated ones are offered.
7. **What you won:** *your laptop is yours again.* Heavy runs on it drop from 11 to 0 this week; faster builds and idle compute put to use are a bonus.
8. **Bill 03 and the Terrain room opens.** Terrain shows work going to the build box; River records where each stage ran.
9. **Bill 04 opens:** Sonya drafts an invitation for someone of the next generation.

### The hour, as a journey

- **Bring the project's voice.** They choose the instructions their agent already follows: repository guidance, a design note, a preferred way to run checks. Yach shows what was selected and where it came from; nothing is silently copied or claimed to import losslessly.
- **Give the current ticket a shape.** They turn the original request into a few items, written by them or proposed by the agent, or keep the ticket conversational if that serves it better.
- **Let one thing run while they work on another.** A familiar check on the first ticket, a second ticket in the same harness. Running, failed and needs-a-decision are never presented as the same thing.
- **Put each piece of work where it fits.** Interactive work stays on the current machine; a check or another piece of work runs on an authorized machine. The ticket shows where each is running; nothing silently overwrites local changes, and an unavailable machine shows what hasn't arrived.
- **Decide what deserves a decision.** An approval where they want to inspect; none where they just want the outcome. Watching is not approving.

**The moment that earns tomorrow:** they return from editing and can answer, without asking an agent for a recap, "What changed, what ran, where is it, and what needs me?"

### Product obligations

- Keep the existing editor and workspace useful; warn before any operation that could affect local changes.
- Show the exact command, instructions and authority given to a flow, and let the developer revise them.
- A passing build is not a complete review, and a waiting agent is not automatically waiting on the user.
- Steering a specific session never becomes a new conversation or a broadcast.
- Local value never needs peer machines, a registry, a blockchain or a methodology; machine authorization, availability and recovery are clear without infrastructure tasks.

### What we need to learn

- Can they identify which instructions and command they trust without a migration project?
- Does the second ticket reduce attention switching, or add another surface to supervise?
- Can they recover from a failed check and tell whether their workspace was changed?
- Which parts of the setup are worth reusing, and which stay ticket-specific?

### Next generation

Sonya decides who, if anyone, to suggest, and writes the invitation herself. For mocks: a friend asks how they ship so cleanly, opens a shared ticket record and sees approve → publish working.
