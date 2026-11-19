---
title: 1009 My profile
description: "Personal profile and My Day (designed): the Myself page with machines, keys, credentials and Bills, the Rotate my root key modal, the My Day overlay, and open questions."
roadmap_row: oh-yeah
depends_on: [1003, 1004, 1005, 1006]
type: guide
updated: 2026-11-12
references:
  - PRODUCT.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Designed, 2026-11-12. The Myself page, the Rotate my root key modal, All Bills and My Day have landed (designed, not built). "Show my personal chain" is prospective: it is not built until Yach has a simple chain viewer. Nothing here is implemented.

The user's own page. It holds the Bills they have collected (01, the three 02s, the Workshop's 03s, and 04 for helping someone of the next generation reach their OK), each shown with its scene and Sonya's caption, plus silhouettes of Bills still to earn. Bill numbers are fixed; scenes come from a pool chosen with entropy from the user's personal chain. Never "n of 13".

Related: 1003 Onboarding sequences (Bills and unlocks) · [archived orchestration draft](../../../zarchives/early-iterations/orchestration.md) (personal chain, ORCH-05c).

## Myself page

**Status:** Designed, not built (user, 2026-11-12). Comps, each with its prompt record beside it: `designs/myself-1-machine.png`, `designs/myself-3-machines.png`, `designs/myself-6-machines.png`. All three come from one image (the 1- and 6-machine comps are edits of the 3-machine one), so they share every detail but the machine count.

**How you get there:** Myself is the third choice in the top-centre workspace switcher (Machine · Agents · Myself, Cmd/Ctrl+1/2/3), plus an "Open my profile" command in the palette. The switcher is hidden at rest, as everywhere.

**Rules the comps encode**

- **Frame:** page title "Myself" top left, Commands ⌘K top right. No Sonya bar (user, 2026-11-12) and no top bar.
- **Who you are:** avatar letter, name, harness, and "Root key · <fingerprint>" in the code face. The root key carries no button.
- **A family tree of trust:** one line drops from the avatar to a rail that branches to every paired machine; each branch is labelled "certified" because the root key certifies the machine. The dashed "Pair another machine" sits on a dashed, unlabelled branch.
- **Machine count sets the layout:** one machine is centred in the window beside Pair another machine; three sit side by side; more wrap into rows of three, the rail running down the left edge so every row still hangs from the root. The page scrolls when the rows run past one screen.
- **Each machine** is a card (icon, name, one state line such as "this machine · unlocked here", "seen 2 h ago · locked", "idle · server, stays locked") with exactly two boxes under it:
  - **Keys:** one row per key, with columns Authority, Wrapping and a Rotate action on every row. Keys live on machines: the user's one root key appears once per wrapping on that machine (App password, YubiKey C Bio, …), so the same key can be two rows. Agent keys (Sonya, and any other agent such as the illustrative Release agent) read "certified by you" with Revoke. A padlock leads only the user's own rows: open where the key is unlocked, closed elsewhere. "+ Add key wrapping" appears only on the machine the user is on. Rotate on the user's own row changes only that wrapping; Rotate on an agent row rotates that agent's key.
  - **Credentials:** the machine's own tool logins (GitHub via gh, crates.io via cargo). Yach never holds them, only knows they exist there, so the box has no buttons and no tokens; an empty machine says "No credentials".
- **Bills take a small share:** only three of the most recent earned Bills, as small perforated stamps with the label inside each, plus "5 of 10 Bills · All Bills →". Never the whole collection, silhouettes or "n of 13".
- **Footer link:** "Rotate my root key" (the modal below). The comps also show "Show my personal chain →" beside it; that link is prospective and left out of the build until Yach has a simple chain viewer view in the UI (user, 2026-11-12).
- **Look:** Tokyo Night navy, quiet 1px rules, bordered groups, Lora / Nunito / Source Code Pro, no shadows or glow.

**Known imperfections**

- In the 3-machine comp the branches carry no "certified" label and the branch to Pair another machine is solid; the 1- and 6-machine comps show the intended form.
- The 6-machine comp runs taller than one screen, as intended for scrolling.
- Machine names, states, keys, credentials and fingerprints are illustrative, not data contracts.

## Rotate my root key

**Status:** Designed, not built (user, 2026-11-12). Comp: `designs/rotate-root-key.png`, with its prompt record beside it.

Rotating the root key is invasive, so it opens a modal that says what will happen before anything does. The steps follow the identity-rotation decisions in the 1005 Machine and 1006 Coordination session (2026-11-12).

- **Where it opens:** a quiet "Rotate my root key" link in the profile's footer. The root key itself carries no button. (The comp shows it beside the prospective "Show my personal chain →".)
- **Not the same as Rotate on a key row:** on the user's own key rows, Rotate changes only that wrapping on that machine (for example re-sealing its App password). Agent key rows rotate the agent's key.
- **Only on an unlocked machine:** the modal states that rotation runs only where the user's key is unlocked, and makes the new root key on that machine.
- **The steps, in order, as a plain numbered list:**
  1. Make a new root key on this machine.
  2. Record the rotation, signed by the old key, on the personal chain and on each project chain.
  3. Re-seal this machine's key wrappings.
  4. Re-issue the certificates for the user's other machines and for every agent key.
  5. Re-wrap the user's encrypted records for the new key.
  6. The other machines pick up the new key over the paired connection the next time each is online and unlocked.
- **Restart:** a quiet note says Yach restarts when the rotation is done and nothing changes until the user confirms.
- **Actions:** outlined Cancel and filled "Rotate root key". No checkboxes, warning colours or extra confirmation steps.
- **Look:** a floating dialog (#24283b surface, 1px #414868 border, 4px corners, no shadow) over the profile, dimmed by a flat navy scrim with no blur.

Known imperfections in the comp: the dialog sits slightly left of centre, and the scrim could be darker. The page behind it is an earlier layout candidate, not the agreed profile.

## All Bills

**Status:** Designed, not built (user, 2026-11-12). Comp: `designs/all-bills.png`, with its prompt record beside it.

**Rules the comp encodes**

- **Where it opens:** "All Bills →" on the Myself page opens a full-height flyover flush with the right edge, about two fifths of the window, over the dimmed page. Header: "All Bills", the count ("5 of 10") and a close ✕.
- **The selected Bill leads:** at the top, the Bill as a large perforated stamp with its scene, beside Sonya's caption in her voice, her S avatar and the date it was earned. Opening the flyover selects the most recently earned Bill.
- **The album below:** the whole set as small perforated stamps in the fixed order, one row per rung (01; 02s, 02r, 02c; the five 03s; 04). Earned stamps show their scene and earned date; unearned ones are dashed empty stamp outlines holding only their number, never a made-up name or scene. The selected stamp has a quiet blue outline; choosing another stamp shows it at the top.
- Labels are numbers only, never "n of 13".

**Known imperfections:** the page behind the flyover is an invented profile (tabs, a photo avatar, illustrative machine names), not the agreed Myself page, and the scrim is light. Only the flyover is the design.

## Open

- **Prospective: "Show my personal chain →".** It waits for a simple chain viewer view in the UI; until that exists, the link is removed from the designs to be built. Design what it opens when the viewer is planned.
- Which three Bills show when fewer than three are earned, and the page before any Bill is earned.

## My Day

**Status:** Designed, not built (user, 2026-11-12). Comp: `designs/my-day.png`, with its prompt record beside it.

An app-level summary over everything, curated by Sonya: what is waiting on you, what moved and what she handled. Dated, quiet and dismissible rather than a permanent page; modelled on Hiru's My Day overlay. Sits above projects, beside the dashboard; not a project view.

**Rules the comp encodes**

- **An overlay from the left edge:** it slides in when the pointer reaches the middle of the left edge, or toggles with Cmd/Ctrl+J, and covers the page without resizing it; the page behind is dimmed by a flat scrim. It is never the page Yach opens on.
- **Header:** "My Day", the date, a quiet ⌘J hint and a close ✕.
- **It is the opening of the user's Yach session with Sonya:** her dated message (S avatar, "Sonya", time) is the first turn, in the shipped chat style with no bubble.
- **Her message, always in this order:** a greeting; "Waiting on you" as ruled rows, each with its action on the right (Approve filled blue, Look into it outlined and quieter); "What moved across all projects" as short items with project names in the code face; "What I handled" in Sonya's first person.
- **Sonya's bar sits flush with the bottom of the overlay:** "Reply to Sonya…" with a send arrow and a small caption "Your Yach session with Sonya". Replying continues that session.
- **No note of the day:** Yach has no per-day user note (user, 2026-11-12). The overlay holds Sonya's message and her bar, nothing else to type into.

**Known imperfections:** the projects and items are illustrative; Look into it and Approve sit at slightly different widths.

Related: [archived orchestration draft](../../../zarchives/early-iterations/orchestration.md) (Design concepts to develop).

### Open

- How My Day relates to each project's Now view.
- What My Day shows before Sonya has written the day's message, and on a day with nothing waiting.
