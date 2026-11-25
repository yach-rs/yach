---
title: "0001 Setup: 01 - Flows"
description: How a person sets up a flow once, by defining its stages, tasks, agents and instructions, and what each flow gets when it runs.
weight: 70
---

**Build your process once.** A flow setup captures how this person likes work done, so every ticket can run it without being set up again. Direction, not shipped.

## The path

1. **Define the stages.** Name the steps work moves through, each a flow and its gate. For example intake, plan, code, build, review, document; or design, plan, code, review; or whatever fits.
2. **Define the tasks.** Tasks are fixed or dynamic.
   - **Fixed** tasks are known up front: build-and-fix loops, a planning routine, an intake checklist.
   - **Dynamic** tasks are generated as the work runs, such as a dependency graph of implementation tasks.
   - Some sit in between, like a review whose shape is fixed but whose findings are not.
3. **Define the agents.** One per stage, or one per task. Pick an existing agent, specialize one, or draft one from scratch. Each agent gets:
   - its instructions;
   - its model routing;
   - its permissions.
4. **Define the instructions.** For each agent: what is to be done, how to do it, and which skills to use. The setup shows what the agent already has, so nothing is written twice.

**Moment:** "I described how I work once, and now every ticket runs that way."

## What each flow gets

- **One fixed session directory.** It holds the flow's context, requirements, plan, items, sample screenshots (design or QA) and build logs. It lives in Yach's own directories, never in the user's project.
- **One session.** Each flow runs as a single session, so its history stays in one place.

## What must hold

- Setup is optional. Just do it needs none of it, and structure grows with the work.
- Lexomis is one example of a setup, never a requirement.
- Agents and instructions are the user's; Yach's built-ins are defaults to pick from, not policy.
