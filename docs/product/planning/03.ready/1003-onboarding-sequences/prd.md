---
title: 1003 Onboarding sequences
description: Designed first-touch and progressive-unlock behavior, from provider setup and Sonya's chat to Bills and once-only welcome moments.
roadmap_row: ok
depends_on: [1002]
type: guide
updated: 2026-11-10
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/overview/03.stories/0000-onboarding/ok.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Designed 2026-11-05/06; product and design are happy with it, engineering hasn't signed off. Not implemented. The storyboards are durable and live with the stories: [OK](../../../overview/03.stories/0000-onboarding/ok.md), [Aha paths](../../../overview/03.stories/0000-onboarding/aha.md) and [Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md).

**Roadmap row:** OK (full build: first touch is the 5-minute story, and the unlock machinery has to exist for the first unlock, the disabled tabs and Bill 01; Bills 02, 03 and 04 run through the same machinery later).

**Owner:** Yach: `config_ui/` for provider setup, `chat_ui/` for Sonya's chat, `application_ui/` for the shell, first-touch surfaces, unlocks and celebrations.

## Purpose

First touch is a provider, then Sonya. After a new user connects a provider, the only thing on screen is a chat with Sonya in the project's **Manage** view, the app's friendly, safe space. The user tells her which directory to open; she orients, prepares a **Just do it** ticket, and runs it through one **Approve**.

From there Yach opens progressively, and every step forward is a small celebration the user wants to have with Sonya. This PRD builds first touch and the surprise-and-delight mechanics once: unlock state, views that stay visible but disabled, the once-only full-window Bill moments, "turn everything on", and the hand-off of collected Bills to My profile.

## Requirements

### First touch

1. **Provider setup is the only first screen:** no other surface is reachable until one provider is connected (PRODUCT.md "First touch is a provider, then Sonya"; [OK story](../../../overview/03.stories/0000-onboarding/ok.md)).
2. **Sonya's chat is the Manage view and the app's safe space:** a real chat over Corv Discuss contracts only ([chat](../../04.shipped/2026-10-29-dashboard-fixed-values/chat/prd.md); [DESIGN.md](../../../../../DESIGN.md) "Manage: Sonya's chat as first touch").
3. **Never invade the user's disk:** Sonya asks for a directory; she never discovers or scans for repositories (PRODUCT.md opening principle).
4. **She orients and sets up the first win:** she opens the directory with the user's provider, leaves uncommitted work alone, and makes it a Yach project with one **Just do it** ticket, the minimum ticket of one flow with one interactive session, then one gate (1002 Ticket system).
5. **Hello world from Yach or the familiar harness,** through **Continue in ▾** (1001 Application readiness).
6. **Approve is the user's override on the gate:** one easy button in Yach; no special approval mechanism beyond the override. In OK it is stored in Yach's database without a signature; signing arrives with 1006 Machine ([ORCH-05](../../../zarchives/early-iterations/orchestration.md); 1002 Ticket system, Gate domain).
7. **Just after the first Approve, the app grows around her:** Flows enables with a new-dot and she explains why, then Bill 01 (below).
8. **Onboarding writes the user's canvas defaults.** Ticket tabs are canvases drawn by agent-written Rhai scripts, and Yach ships no default layouts. Onboarding writes the user's global default scripts, and may write a project's own scripts that override them, through 1002 Ticket system's script-upload message. Until it does, each tab shows a plain "no layout yet" line (1002 Ticket system, Interface (canvas); user, 2026-11-10).

### Unlocks

1. **Locked views stay visible but disabled, never hidden,** with a small lock; "Show me everything" always works ([OK story](../../../overview/03.stories/0000-onboarding/ok.md)).
2. **"Turn everything on" via Sonya** is always available; the user can ask her to unlock any view ([ORCH-05b](../../../zarchives/early-iterations/orchestration.md)).
3. **Sonya decides when the user is ready;** her onboarding behaviour tree is compiled into her and the user never sees it. The platform only tracks what is unlocked ([ORCH-05b](../../../zarchives/early-iterations/orchestration.md)).
4. **Bill 01 unlocks Flows** after the first Approve; Manage is always on ([OK story](../../../overview/03.stories/0000-onboarding/ok.md)).
5. **After OK, Sonya picks the journey most likely to help this user** and records why in the project's history (River). Personas guide the team; they are never a label shown to or fixed on the user, and the same user can take another journey later.
6. **Aha: three skills asked of Sonya,** each with one Bill and one project view: Shape → Bill 02s (rubber duck) → Context; Connect → Bill 02c (localhost) → Terrain; Recall → Bill 02r (rebase) → River ([Aha stories](../../../overview/03.stories/0000-onboarding/aha.md)).
7. **The first skill a user earns also turns on Now,** drawn as part of that Bill 02's celebration ("Now turning on"). Now is Sonya's report card on the project's health; the user can also ask her for it at any time.
8. **The other two skills are unlocked later through Sonya,** each with its own Bill 02 and view; with all three 02 Bills the whole project screen is open and the Workshop appears.
9. **Oh yeah: the Workshop appears with every room visible but locked** (Stages · Tasks · Publication · Context · Terrain). Researchers are always reachable: Sonya routes the user to one from any Sonya box, and the floor can call any of them, even while its room is locked. Working with a room's researcher ends on **What you won** and earns that room's **Bill 03**, which unlocks the room; the other rooms stay disabled (1008 Workshop).
10. **Holding any Bill 03 opens Bill 04:** Sonya drafts an invitation to someone of the next generation; it is earned when they reach their own OK.

### Celebrations

1. **Every unlock is a full-window celebration, shown once,** with a numbered Bill ("Bill 01", "Bill 02s"…, never "n of 13") and a note in Sonya's voice naming what unlocked and why it matters; a primary button goes there and a quieter one returns to her chat. Calm, never confetti ([Bill, in design](../../../../design/01.designing/brand/bill/)).
2. **Bill 01 is the welcome:** Bill beside Sonya's signed letter, "Unlocked: Flows" and **Let's build something real**.
3. **Bill numbers are fixed; scenes come from a pool** chosen with entropy from the user's personal chain (1007 Coordination; see open questions for before it lands).
4. **Collected Bills live on My profile;** the hand-off surface is 1012 My profile (brainstorming).

### One thing safer in each Aha

People over-grant their harness because their tools give them no other way. Each Aha also removes one such privilege: it becomes a pusher (the credential moves out of the session) or a Yach capability (the reason for the permission goes away). Permissions belong to flows, not agents ([ORCH-10c](../../../zarchives/early-iterations/orchestration.md)). Copy says "your harness no longer needs …", never "can't".

| Persona | The habit today | The safer move | What they gain |
|---|---|---|---|
| Solo builder | Harness gets push rights and a GitHub token, or runs with prompts skipped | A publication node; the GitHub pusher pushes and opens the PR after Approve | No GitHub write access in the harness; nothing leaves until they approve |
| Conversational builder | Harness may run destructive git (`reset --hard`, force-push, `rm`) because undoing a bad steer is painful | Every steer is a version Yach restores | No destructive git or delete permissions |
| Maintainer | Registry token in the shell environment or CI secrets the harness can read | A crates.io pusher on build-box holds the token; release runs only after approval | The registry token is never in the harness's environment |
| Small team | Broad repo or org access, or pasted context, to get a review | A Yach pusher shares the ticket's story, encrypted for the teammate's approved machines | Intent, change and evidence without workspace, machine or wider repo access |
| Open-source contributor | Fighting a stranger's setup, then giving the harness a GitHub token up front | Takeoff builds from upstream's own instructions with no GitHub access; a later shepherding pass gets pusher-backed tools | It builds first time; GitHub access only for the stretch that needs it |

Mechanism: when Yach starts a session it decides per flow whether its MCP servers include the relevant Yach tools; Yach does not manage the session's environment or forge credentials. That lever is built by 1001 Application readiness, external-destination pushers by 1005 Publishing, and encrypted sharing through the Yach pusher by 1007 Coordination.

## Out of scope

- Provider setup's own screens: a prerequisite surface owned by `config_ui/`.
- The Manage tab beyond first touch, and editing project values there: 1004 Project system.
- The Workshop rooms and their researchers: 1008 Workshop.
- The My profile screen: 1012 My profile (brainstorming).
- The sharing interface behind the small team's Aha (a first design only; sharing is tabled).

## Decided at implementation

- Which of the three first-chat layouts in the OK story is the default.
- Where unlock state and Bill history are stored (proposed default: unlocks belong to the user across projects).
- Nudge cycles (for example a daily wake-up for the first five days, at most one nudge per day, [ORCH-05b](../../../zarchives/early-iterations/orchestration.md)). Until 1009 Decide domain lands in the Oh yeah row, Sonya judges them in her ordinary session; afterwards she evaluates them with decision nodes.
- How "turn everything on" resolves per-view dependencies.

## Open questions

- Bill 03 scenes per room (the storyboards draw examples).
- Which playful choices draw on chain entropy beyond the Bill scene.
- Where Bill scene entropy comes from before the personal chain exists (it arrives with Coordination in the Aha row), so Bill 01 doesn't wait on it.
- Which CI and provenance claims the Ahas may make: skipping or reducing remote CI is a proof point, not a promise.
