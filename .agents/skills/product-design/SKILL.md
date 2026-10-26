---
name: product-design
description: Use when designing, refining, landing or harmonizing Yach's product — stories, value or delivery sequences, comps, PRDs, the roadmap or the architecture map — together with the user.
---

# Product design

How a product-design session on Yach runs. This skill is the working loop only. The rules it relies on live elsewhere and evolve on their own; read them, don't restate them:

| For | Read |
|---|---|
| What Yach is, who it's for, principles, concepts, roadmap, build order, architecture | `docs/product/overview/` |
| Current capabilities and design-tooling context | `PRODUCT.md` |
| Visual law, vocabulary, approved surfaces | `DESIGN.md` |
| How we plan: stages, method, PRD writing, copy rules | `docs/product/planning/planning.md` |
| Overview rules and status | `docs/product/AGENTS.md` |
| Design phases, anchors and comp generation | `docs/design/AGENTS.md` |
| Everything, browsable, with status | `docs/product/index.html` (the product overview) |

## Before you start

1. Load `superpowers`, `file-toolkit` (use AFT tools for all file work) and `impeccable`; reload them when a long session drifts.
2. Read the files above that the task touches, and search memory and session history for what was already settled. Never re-derive or re-litigate a settled decision.
3. Name the level of the ask: a product concept, a round-level steer, a comp fix, or a structural move. The level decides where the outcome is written (see `planning.md`).

## The loop

1. **Ground.** Check the real source — repo layout, Aves/Corv code, external docs — before stating how something works. Use a scout for external research, but synthesize the design yourself.
2. **Settle in chat.** Propose briefly, ask at most a couple of calm questions, and let the user correct the model. Short answers by default; tables over essays. Treat every correction as authoritative and carry it forward.
3. **Draw.** One decision board per question, comps generated in parallel. Pass anchors from `docs/design/03.shipped/product/` as image references for every product comp (the dashboard and chat first, then the closest surface), never an edited, in-design or agreed comp: chained edits drift. Bill is the one exception: new Bill scenes take his newest approved design in `01.designing/` as their character reference. The Engineer and Verify stage flyovers are look references only; their wording predates flows, gates and stages. Add or replace an anchor only when the user approves it. State `DESIGN.md`'s visual system in every prompt (Tokyo Night navy, never black; no glow, gold or yellow outlines, or shadows; its three fonts). Use the image model the user approved; if the tool reports a fallback model, stop and say so. Work you need to share before it has a PRD goes in `docs/design/01.designing/`; landed comps go in their PRD folder.
4. **Check every comp before the user sees it, then report once,** as `planning.md` requires.
5. **Land on the user's word only.** "Land" is not permission to skip a review the user wanted; if unsure, ask once. Landing a set means:
   - its PRD moves to `02.designed/`, with its comps in the PRD folder beside a README spec (status, rules the comps encode, frames, known imperfections, open questions);
   - it's added as a sequence, with its status, to the presentation;
   - its status says who is happy with it, never "locked" or "agreed".

   Only the user moves a PRD to `03.ready/`. Anything named but not designed yet gets its own PRD folder in `01.brainstorming/` with a short placeholder PRD (status "Not yet landed", what is settled so far, related links, open questions), a `.gitkeep` and a box in the presentation's "Not yet landed" list. When a later decision makes a designed comp stale, back it up and fix it in place, or note it in the set's README until redrawn; delete superseded comps, since the decision that replaced them is the record. A design leaves its PRD only when it ships, as `docs/design/AGENTS.md` describes; then capture the real screens with the `qa-application` skill and offer them as its `03.shipped` comps.
6. **Harmonize.** A decision is done when every place that states it agrees: root docs, PRDs, agreed comps, the presentation, memory. Sweep with search, fix stale wording and comps, then close the boards you opened.

## Impeccable

All visual and interface design work runs through the `impeccable` skill; it owns its commands and references, and the root `AGENTS.md` (native frontend) owns the decision-flow and browser rules. What this session learned on top:

- **Route every design ask through Impeccable** (shape, critique, polish, audit and so on) and load the references it asks for. `PRODUCT.md` and `DESIGN.md` are its context files; keep `PRODUCT.md`'s schema sections even though product identity lives in the roadmap.
- **One decision board per open question.** Start it once, keep the address and key the serve command prints, and refresh it in place with `--update` after every comp change. Read those from the command's own output; never probe ports, processes or state files to find a board.
- **Picks may come through chat.** If the board's listener times out, don't keep restarting it; take the user's pick or steer from the conversation.
- **Board payloads and drafts stay in Impeccable's working folder,** outside `docs/product/`, until a set lands. Close each board once its set is landed or superseded, and keep the number of live boards small.

## Recording

- Durable facts go to project memory as they settle; follow-ups you intend to return to go in session notes. Update or retire stale memories in the same pass.
- Write by reference: link to the one place a rule or decision lives instead of copying it.
- Mark proposals, candidates and open questions honestly; never present a design as implemented.

## Structural changes

- Back up `docs/product/` before moving folders, rewrite links with a script, then fix the rest by hand.
- Finish with a link check across all docs, a syntax check of the presentation's scripts and a render of every architecture slide. Report what failed, not just what passed.
- Delegate large writing jobs to a Writer in the background with a precise brief, then review its output against what was agreed and send corrections until it is right.
