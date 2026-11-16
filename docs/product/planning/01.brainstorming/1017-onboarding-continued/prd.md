---
title: 1017 Onboarding continued
description: Brainstorming for the three onboarding pieces the first build left out — earned triggers for Bill 02r and Bill 02c, the place of Bills 03 and 04, and scheduled Sonya nudge cycles.
roadmap_row: aha
depends_on: [1003, 1004]
type: guide
updated: 2026-11-15
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/planning/index.md
  - docs/product/overview/03.stories/0000-onboarding/ok.md
  - docs/product/overview/03.stories/0000-onboarding/aha.md
  - docs/product/overview/03.stories/0000-onboarding/oh-yeah.md
  - docs/zarchives/early-iterations/orchestration.md
  - docs/engineering/architecture/project-tasks.md
  - docs/design/01.designing/brand/bill/bill-rebase.png
  - docs/design/01.designing/brand/bill/bill-localhost.png
  - pkg/content/agents/chief-of-staff.md
  - pkg/src/user/types.rs
  - pkg/src/user/actor.rs
  - pkg/src/project/sonya_session.rs
  - pkg/src/project/agent_project.rs
  - pkg/src/project/messages.rs
---

**Roadmap row:** Aha (scoped — the Aha row's two remaining Bills are still earned by a request instead of a result, and the nudge cycle that would ask for them is the missing scheduler). The Bill 03 and Bill 04 half of this scope belongs to 1010 Workshop in the Oh yeah row and is only pointed at here.

**Owner:** Yach. The platform side is the User domain (the bill list, the grant operation, the once-only celebration state) and the Project domain's task machinery for the nudge cycle, with the nudge shelf living in Sonya's own agent project; the interface side is Sonya's chat, the project page's River and Terrain tabs, and the celebration overlay. The schedule itself is Aves' existing cron trigger, not a new mechanism.

## Purpose

Yach opens progressively, and every step forward is a celebration the user wants to have with Sonya. Three pieces of that machinery are unfinished. Two of the Aha Bills — Bill 02r, which opens River, and Bill 02c, which opens Terrain — have no earned trigger: they are unlocked only when the user asks Sonya, and the restore action that would earn the first of them does not exist. The nudge tickets that would ask for these unlocks are standing shelf items, so nobody ever wakes up and nothing is ever asked. And the Bills past the Aha row — Bill 03 for a Workshop room, Bill 04 for helping someone of the next generation — have no place in the platform yet; that half belongs to 1010 Workshop, which already owns it.

This PRD names the two missing Aha triggers and the scheduled nudge cycle, and records where Bills 03 and 04 live, so the three deferred pieces are named in one place. It decides nothing: the choices that are not settled are carried as open questions below.

## Requirements

### The two missing earned triggers (Bill 02r, Bill 02c)

1. **Current fact: the platform can already record a Bill.** `BillNumber` holds `Bill01`, `Bill02s`, `Bill02r` and `Bill02c`, each mapping to one view; a grant records Sonya's reason, the time it was earned and whether the celebration was shown; any Bill but Bill 01 also opens Now ([`pkg/src/user/types.rs`](../../../../../pkg/src/user/types.rs); [`pkg/src/user/actor.rs`](../../../../../pkg/src/user/actor.rs)).
2. **Current fact: the two Bills are granted on request.** Sonya's own instructions say to grant Bill 02r for Recall and River, or Bill 02c for Connect and Terrain, "only when the user asks"; the two tickets that carry those skills sit on her shelf with nothing attached to them ([`pkg/content/agents/chief-of-staff.md`](../../../../../pkg/content/agents/chief-of-staff.md); [`pkg/src/project/sonya_session.rs`](../../../../../pkg/src/project/sonya_session.rs); 1003 Onboarding sequences, Unlocks 8).
3. **The two skills are named.** Recall is "go back to versions, what ran and the evidence" and opens River; Connect is "bring in a machine, a pusher or a person" and opens Terrain ([Aha stories](../../../overview/03.stories/0000-onboarding/aha.md), skills table; 1003 Onboarding sequences, Unlocks 6).
4. **A Bill is earned by a real result, not by asking.** Every moment ends in "What you won", and the Bill follows the result; the archived draft puts it the same way, with the unlock as a gate opening in Sonya's own ticket and her reason in that ticket's record ([how we plan](../../index.md), "How a moment is designed"; [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), ORCH-05b; 1004 Project system, Agent projects 1).
5. **Candidate requirement: Bill 02r is earned by the restore.** The Recall moment is that "a bad turn is undone by restoring the version that worked, in one click", and every steer is a version Yach keeps; the restore action is what the build did not make, so it is the natural trigger ([Aha stories](../../../overview/03.stories/0000-onboarding/aha.md), "Recover what worked"; 1003 Onboarding sequences, One thing safer; 1003 Onboarding sequences, Unlocks 6). What a restore restores, and what counts as having restored one, is open below.
6. **Candidate requirement: Bill 02c is earned by the connection.** The Connect stories end in a machine authorized, a pusher chosen or a person brought in; whichever of those the user actually did is the result that earns the Bill ([Aha stories](../../../overview/03.stories/0000-onboarding/aha.md), Connect stories; 1003 Onboarding sequences, Unlocks 6). Which of the three counts, and whether one is enough, is open below.
7. **The trigger is a result, not a question.** The user is never asked whether they want the Bill: the platform notices the result and the Bill follows with its celebration, the way Bill 01 follows the first approval ([OK story](../../../overview/03.stories/0000-onboarding/ok.md), "The path"; 1003 Onboarding sequences, First touch 7).
8. **Asking still works.** "Show me everything" always works, Sonya grants it on her judgment when the user asks, and the user can ask her to unlock any view; an earned trigger adds a second way in and never takes the request away ([OK story](../../../overview/03.stories/0000-onboarding/ok.md), "What comes after"; 1003 Onboarding sequences, Unlocks 2; [`pkg/content/agents/chief-of-staff.md`](../../../../../pkg/content/agents/chief-of-staff.md)).
9. **A grant names its reason, and the reason is kept.** The Bill carries Sonya's reason and when it was earned, and the reason lands in her ticket's record and in the project's history (1003 Onboarding sequences, Unlocks 5; 1004 Project system, Agent projects 1).
10. **The unlock opens exactly the view its Bill names** — River for Bill 02r, Terrain for Bill 02c — and the rest of the project is left as it was ([Aha stories](../../../overview/03.stories/0000-onboarding/aha.md), skills table; [`pkg/src/user/types.rs`](../../../../../pkg/src/user/types.rs)).
11. **The scene is fixed; only the art is chosen.** Bill 02r is "rebase" and Bill 02c is "localhost"; scenes come from a pool chosen with entropy from the user's personal chain, once that chain exists ([Aha stories](../../../overview/03.stories/0000-onboarding/aha.md), skills table; 1003 Onboarding sequences, Celebrations 3; 1006 Coordination Domain; [bill-rebase](../../../../design/01.designing/brand/bill/bill-rebase.png), [bill-localhost](../../../../design/01.designing/brand/bill/bill-localhost.png)).
12. **Current fact: not everything Connect could connect to exists yet.** Machine pairing and machine data come with 1005 Machine Domain, pushers and the Yach pusher with 1007 Publishing, and the project's Machines and Network sections say plainly that they come with machines; which result earns Bill 02c therefore depends on what those PRDs ship (1004 Project system, Flyover 3; 1005 Machine Domain; 1007 Publishing).

### Scheduled nudge cycles

13. **Current fact: the nudge shelf is standing items only.** Sonya's agent project holds five standalone tickets — Welcome, Shape, Connect, Recall and Turn Everything On — created at first touch; only Welcome starts, the others stay unstarted and ask whether the user wants the unlock ([`pkg/src/project/sonya_session.rs`](../../../../../pkg/src/project/sonya_session.rs); [`pkg/content/agents/chief-of-staff.md`](../../../../../pkg/content/agents/chief-of-staff.md); 1004 Project system, Agent projects 1).
14. **Current fact: nobody wakes up.** Sonya's instructions end with "Do not schedule automatic nudge cycles", and no ticket on the shelf carries a schedule; the 2026-11-11 onboarding build session listed scheduled nudge cycles as a non-goal, leaving the shelf standing ([`pkg/content/agents/chief-of-staff.md`](../../../../../pkg/content/agents/chief-of-staff.md); build session, 2026-11-11, requirements and plan; 1003 Onboarding sequences, Decided at implementation).
15. **The cycle is the missing half.** The archived draft describes nudges that "run on cycles: for example a daily wake-up task for the user's first five days that evaluates the landscape with decision nodes and leaves at most one nudge, in Now or elsewhere"; the same shape was decided at implementation of the first onboarding build ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), ORCH-05b; 1003 Onboarding sequences, Decided at implementation).
16. **The judgement is Sonya's until Decide lands.** Until 1008 Decide domain lands in the Oh yeah row, Sonya judges the landscape in her ordinary session; afterwards she evaluates it with decision nodes (1003 Onboarding sequences, Decided at implementation; 1008 Decide domain, requirement 7).
17. **At most one nudge, and a nudge asks.** The cycle leaves at most one nudge a day, and a nudge asks whether the user wants the unlock; it never grants one ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), ORCH-05b; 1003 Onboarding sequences, Decided at implementation; [`pkg/content/agents/chief-of-staff.md`](../../../../../pkg/content/agents/chief-of-staff.md)).
18. **The cycle never chains the shelf.** The nudge tickets stay separate and standalone, never chained, and Sonya does not route between them ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), ORCH-05b; [`pkg/content/agents/chief-of-staff.md`](../../../../../pkg/content/agents/chief-of-staff.md)).
19. **The cycle is a task, and a task has no retry.** A task is a project's scheduled upkeep: a schedule bound to one flow, never a gate, and each firing spawns a job that succeeds or fails ([DESIGN.md](../../../../../DESIGN.md), vocabulary, "Task"). Yach's tasks reuse Aves' existing cron machinery — no retry is added, and a firing is skipped while the flow is still running, both deliberately unchanged ([Project tasks](../../../../engineering/architecture/project-tasks.md)). The 1004 Project system wording still says "schedule plus retry"; the built decision and [DESIGN.md](../../../../../DESIGN.md) say otherwise, and this PRD follows them.
20. **The cycle runs on the shelf's own project.** Sonya's agent project is a project record like any other, rooted in Yach's own directories, and tasks attach to a project through the public `attachProjectTask` operation ([`pkg/src/project/agent_project.rs`](../../../../../pkg/src/project/agent_project.rs); [`pkg/src/project/messages.rs`](../../../../../pkg/src/project/messages.rs)). Whether the task attach path accepts an agent project was not established; an open question below.
21. **The nudge lands where the user will see it.** The archived draft puts the nudge "in Now or elsewhere", and Now is Sonya's report card on the project's health, which the user can also ask her for at any time ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), ORCH-05b; 1003 Onboarding sequences, Unlocks 7). Where exactly a nudge surfaces is open below.

### Where Bills 03 and 04 live

22. **Current fact: the platform's bill list stops at the Aha row.** `BillNumber` holds no Bill 03 and no Bill 04, so a Workshop room's unlock and the next-generation invitation have nothing to record yet ([`pkg/src/user/types.rs`](../../../../../pkg/src/user/types.rs)).
23. **1010 Workshop owns them.** 1010 Workshop already states that each Bill 03 is earned by a tangible result, that a room's interface unlocks only with its Bill 03, and that holding any Bill 03 opens Bill 04; 1012 Refined Workshop holds the screen designs for those moments. This PRD does not restate them: the bill list grows where the Bill 03 unlock is built, and only the Aha-side triggers and the nudge cycle are new here (1010 Workshop, Requirements 6–7 and "Reaching researchers and unlocking rooms"; 1012 Refined Workshop, Workshop floor).
24. **The numbering continues.** Bill numbers are fixed and never read as "n of 13"; Bill 03 and Bill 04 continue the same sequence and collect on My profile (1003 Onboarding sequences, Celebrations 3; 1009 My profile).

## Out of scope

- **Bills 03 and 04:** the earned result, the room unlocks and the celebration moments — 1010 Workshop and 1012 Refined Workshop.
- The Workshop rooms, their researchers and the researcher agent projects — 1010 Workshop.
- The decision nodes the cycle will eventually use — 1008 Decide domain.
- Machine pairing and machine data, pushers and encrypted sharing — 1005 Machine Domain and 1007 Publishing.
- The Diff and Review lenses — 1014 Diff and Review views.
- The My profile screen and the hand-off of collected Bills — 1009 My profile.
- The personal chain and the entropy it carries for Bill scenes — 1006 Coordination Domain.
- The celebration overlay and the unlock machinery itself — 1003 Onboarding sequences.

## Decided at implementation

- How the platform observes each result, and whether the grant is made by the platform or by Sonya when she sees it.
- Which record the restore action reads and writes, and where the version history it restores from lives.
- Which project carries the nudge cycle, and how its schedule and results are stored.
- How a nudge is presented, how it expires, and how it hands the user to Sonya's chat.
- The wording of the note each trigger writes, and the scene art each celebration uses.

## Open questions

- What exactly earns Bill 02r: the restore itself, or a restored version that then lands.
- What exactly earns Bill 02c — a machine, a pusher, a person — and whether one is enough or the Bill waits for more.
- What happens when the user asks for a Bill they have not earned, now that a trigger exists, and how that differs from asking for everything.
- Whether the nudge cycle counts the day the user first touched, what happens after the fifth day, and whether it runs when the app is closed.
- Whether the task attach path accepts an agent project, and whether a nudge cycle may live in the user's own project instead.
- Whether a nudge may grant a Bill or may only ask, and where the "at most one a day" rule is enforced.
