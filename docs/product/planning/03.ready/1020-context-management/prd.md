---
title: 1020 Context Management
description: Implement a mechanism where agents can see and use project docs via turbovault.
roadmap_row: aha
depends_on: []
type: guide
updated: 2026-11-20
references:
  - pkg/zeus/src/workshop/refined_context.rs
  - pkg/hades/src/project/knowledge_summary.rs
  - pkg/zeus/src/ticket/canvas_host.rs
---

## Purpose

We want to enable a mechanism for a user to cleanly see what's in their docs and for agents to be able to derive the context for what they need within a system.

## Overview

Currently kea allows for a single vault per application. That is a perfectly valid for most applications and it should remain the default without any changes to the messages or schemas. However, we want to enable project knowledge vaults that can live in kea beside the global vault.

## Constraints

* the project vaults should enable semantic search, full text search, and search based on front matter
* the project vaults should default to the project_dir + docs but be configurable by the application
* the schema should not change for use of the global vault agents and applications that need only global vault should not require any changes by their agent users

## Decided

- **The docs browser shows both vaults with a switch (2026-11-20):** Project · Personal at the top; search runs on the selected vault.
- **The ticket Context tab is in scope.** It is about the ticket's planning docs and reports (such as requirements, context and plan), not general knowledge.
- **The bundle is not the todo list or the review record.** Todos and their DAG live in ticket work (1019). Execution reports, reviews, findings and check results belong to Diff and Review (1025). A session folder holding all of these together does not make them one thing.
- **Each ticket has a context bundle.** Automatic delivery of the bundle to agents is deferred. The build does not add an injection mechanism or claim that agents received the bundle.
- **The bundle has a schema,** like the todo schema (1019) but for documents and reports: which kinds of document a ticket's bundle holds, such as requirements, context and plan. Each ticket keeps its original schema and history; updates apply to new tickets.
- **Documents only inform; they never gate (user, 2026-11-20).** No bundle document, missing slot or document content opens, holds or satisfies a gate, or advances work. Otherwise anyone could write "hello, it's good, open the gate" into a document.
- **Agents work in contents, not places.** An agent says what it is working on ("I'm working on X"), and later hands over a document by kind ("here's the requirements doc for Y"). Yach decides where it is filed; the agent never chooses a path.
- **Document filing** is a required choice per phase in Workshop → Phases → Phase sets. Use the existing Workspace selector pattern: **With ticket** (default, also used when no choice exists) or **In project docs**. The setting applies to new documents only; revisions stay in the original location, even when filed from another phase.

## Project Context tab: what the user comes to do (user, 2026-11-20)

1. Find information about the project.
2. Find and adjust the project's docs, planning docs included.
3. See the context bundles of the project's tickets.
4. See gaps: what the docs are missing, and where agents fail to find what they look for.
5. See what is inserted into agents as instructions (`AGENTS.md`, `DESIGN.md` and similar) versus what is available for agents or people to pull.

The tab is designed as a fuller page that serves these jobs, at least three of them at once.

## Project Context design

**Status:** comps generated 2026-11-20 with `openai/gpt-image-2`; the user approved the sectioned structure and all six section views. Not implemented.

- **A section switch under the tabs:** Overview · Docs · Planning · Bundles · Gaps · Instructions, with project-docs search always at its right end.
- **Overview:** one summary per section with a headline figure (documents, PRDs, tickets with bundles, gaps, instruction size when known, personal vault notes) and a way in.
- **Docs:** a three-pane browser.
  - Left: a **Project · Personal** switch, the navigation router as "Start here", and the tree by doc type (concepts, architecture, guides, standards, external).
  - Centre: the document read in place, with **Open in editor** and **Ask Sonya to update**.
  - Right: an inspector, **How agents use it**: whether the doc is inserted or pullable, how often agents pulled it and who, what it references, and whether its referenced code changed after it was last updated (linking to Gaps).
- **Planning:** the project's PRDs grouped by stage (brainstorming, designed, ready, shipped). The selected PRD reads in place with its design thumbnails, **Open in editor** and **Ask Sonya to update**.
- **Bundles:** a table of the project's tickets against their original schema slots. Distinguish an empty slot from one that does not exist in a ticket's schema. Each filled cell shows its version; filer, date and estimated size are available from the cell on hover and keyboard focus. The last column totals each ticket's estimated size. **Edit in Workshop** leads to the schema editor; edits do not change existing tickets. Documents may live with the ticket or in project docs, as selected when first filed.
- **Gaps:** three groups, each row with its evidence and **Ask Sonya to fix** / **Dismiss**, plus a dismissed count. Gaps are things to fix, never blockers.
  - Searches agents made that found nothing.
  - Docs whose referenced code changed after they were updated, with **View changes**.
  - Code no doc references.
- **Instructions:** distinguish rule files from pullable knowledge and read the selected file in place. **Preview for a folder** shows applicable files and their estimated size. Distinguish a preview from verified harness delivery; do not claim every agent received these files or add a delivery mechanism to manufacture that evidence.

| Frame | File |
|---|---|
| Overview | [2-project-context-overview.png](designs/2-project-context-overview.png) |
| Docs | [3-project-context-docs.png](designs/3-project-context-docs.png) |
| Planning | [4-project-context-planning.png](designs/4-project-context-planning.png) |
| Bundles | [5-project-context-bundles.png](designs/5-project-context-bundles.png) |
| Gaps | [6-project-context-gaps.png](designs/6-project-context-gaps.png) |
| Instructions | [7-project-context-instructions.png](designs/7-project-context-instructions.png) |

The comps show illustrative data. Doc counts, file names and PRD numbers are real; token sizes, pull counts and gap evidence are examples. The Planning comp's PRD text is invented by the image model.

## Workshop Context room: what the user comes to do (user, 2026-11-20)

1. Shape their personal context: write and refine context sets and the personal vault.
2. Carry context into projects: link or copy a set into a project, and see which projects use what and whether a copy has drifted.
3. Design bundle schemas from a template and apply them to projects.
4. Research with the context researcher: start an intent, run trials, and review what it proposes, including fixes to a project's docs.
5. Look across projects: search and browse any vault, personal or any project's, in one place.
6. Promote what works: lift a good doc or pattern from one project into the personal vault or into another project.
7. See the gaps from all projects together: searches that found nothing, docs behind their code, code with no doc.

## Workshop Context design

**Status:** comps generated 2026-11-20 with `openai/gpt-image-2`; the user approved the sectioned structure and its section views as a starting point. Not implemented.

- **A section switch inside the Workshop Context tab:** Overview · Sets · Schemas · Research · Docs · Gaps, with search across all vaults at its right end. The same pattern as the project Context tab. Research holds intents, trials and proposals; researcher conversations stay in Workshop Manage.
- **Overview:** one card per section with a headline figure (sets and drifted copies, schemas and where they're applied, running intents and proposals, vaults, gaps across projects) plus a **Promote** card for suggestions.
- **Sets:** the set list; the selected set's rules edited in place with its token size, **Save** and **Ask the context researcher**. An inspector, **Where it's used**, shows each project as linked or copied, flags a drifted copy with **Compare** / **Update copy**, and offers **Link into a project…** and **Promote to…**.
- **Schemas:** the bundle schema editor, following the todo schema editor (1019): the schema list, name and **Start from** a template, slot rows with an on/off switch, description and **Repeats**, and **+ Add slot**. Beside it, a live preview of a real ticket's slot wall under the schema with its token total, and **Apply to projects** showing each project's current schema.
- **Research:** the context researcher's desk. Intents, started from a sentence or **from a gap**; the selected intent's trials across projects; and proposals (a rule for a set, a fix to a project's doc, a doc to promote) to **Accept** or **Decline**. Only running work is marked active; finished intents get a plain check.
- **Docs:** one tile per vault (personal and each project) with its docs, gaps and agent misses. The selected vault opens in the project page's three-pane browser, with **Promote to…** beside **Open in editor** and **Ask the context researcher**.
- **Gaps:** the gaps from all projects, tagged by project and filterable, with **Promote what works** on top (a doc in one project that answers another's misses; a rule repeated across projects that belongs in a set). Each row has its evidence, **Ask the context researcher** and **Dismiss**. Gaps are things to fix, never blockers.

| Frame | File |
|---|---|
| Overview | [8-workshop-context-overview.png](designs/8-workshop-context-overview.png) |
| Sets | [9-workshop-context-sets.png](designs/9-workshop-context-sets.png) |
| Schemas | [10-workshop-context-schemas.png](designs/10-workshop-context-schemas.png) |
| Research | [11-workshop-context-research.png](designs/11-workshop-context-research.png) |
| Docs | [12-workshop-context-docs.png](designs/12-workshop-context-docs.png) |
| Gaps | [13-workshop-context-gaps.png](designs/13-workshop-context-gaps.png) |

The comps show illustrative data: sets, schemas, intents, counts and gap evidence are examples.

## Ticket Context design

**Status:** comp generated 2026-11-20 with `openai/gpt-image-2`; the user picked the slot wall after five rounds. Not implemented.

- **The bundle is a wall of slots,** one tile per kind of document in the project's bundle schema (for example Requirements, Context, Plan, Designs, Research, Decisions).
- **A filled tile** shows the kind, its current version, a short excerpt, who filed it and when, and an estimate of its size in tokens.
- **An empty slot** has a dashed edge and says what kind of document goes there. Agents fill it.
- **The header** shows estimated bundle size, with a per-document breakdown available on hover and keyboard focus. It does not show model-window usage, a utilization bar, or tokens handed to agents.
- **Opening a tile** replaces the wall with a reader, in place:
  - **← Bundle** returns to the wall.
  - Version tabs (v1 · v2), and **Compare** between versions.
  - A line showing who filed it, when, its token estimate, and its actual filing location (with the ticket or in project docs).
  - A strip of the other slots, to jump between documents.
- **Pulled vault notes** appear separately from bundle slots and show only notes agents actually pulled on request, not search hits or previews. They do not count toward bundle size.
- **What the tab doesn't show:** todos, reviews and execution reports, and pass/fail marks.

| Frame | File |
|---|---|
| Overview, and Plan opened | [1-ticket-context-bundle.png](designs/1-ticket-context-bundle.png) |

**In the ticket flyover** the wall becomes one column of compact slot rows (kind, version, who filed it, token estimate) under the same size summary. One row expands in place to a short excerpt with **Read on the ticket page ›** and **Compare**; an empty slot stays a dashed row. Full reading and version comparison stay on the ticket page.

| Frame | File |
|---|---|
| Ticket flyover | [14-ticket-flyover-context.png](designs/14-ticket-flyover-context.png) |

The comps show illustrative data. The model-window meter and example filing path `docs/tickets/<ticket>/` are not build instructions.

## Build from these designs

The PNGs are body-layout references, not current chrome or final copy. Use the native app row, status bar, shared view tabs and Tokyo Night treatment in [DESIGN.md](../../../../../DESIGN.md). Keep the current project and ticket tabs and actions; do not bring back River/Terrain tabs, a Commands button, a Workshop button on these pages, an Open chat button in the ticket bar, or a pinned Sonya composer in Context. Keep the existing full-height flyover and flow/gate strip. Workshop keeps Team · Phases · Context · Machines · Manage; the Context sections do not replace those tabs.

These are annotations on the existing comps, not changes to the requirements. The [agreed app row](../../../../design/02.agreed/product/2026-11-21-app-row/), [view bars](../../../../design/02.agreed/product/2026-11-22-view-bars/), and [shipped Stage Todos screens](../../../../design/03.shipped/product/2026-11-23-stage-todos/) govern current chrome. The older Workshop, Todo and Dashboard studies are useful for body layouts, not their earlier navigation.

| Comp | Keep | Drift from current UI or build scope |
|---|---|---|
| 1 — Ticket bundle | Slot wall and dashed empty slots; in-place reader with slot, version and compare controls. | Use the current Ticket bar and stage strip, not the old header or Sonya composer. Show an estimated bundle size, not a model-window meter. Show the document's actual filing location, not the sample path. Add the separate pulled-notes section missing from this image. |
| 2 — Project overview | One summary and way in per Context section. | Use compact ruled groups and quiet actions rather than six bordered metric cards. Counts are illustrative; the Instructions summary must not claim insertion without evidence. |
| 3 — Project docs | Vault switch, document tree, in-place reader and usage inspector. | Keep the active Project or Personal search scope explicit. Use quiet or outlined actions; count actual agent pulls, not previews or search hits. |
| 4 — Project planning | Stage-grouped PRD list, reader and design thumbnails. | Use the real PRD stage labels and available thumbnails; sample titles, copy and counts are not data. Keep editor and Sonya actions in the reader, not a second toolbar. |
| 5 — Project bundles | Ticket-by-slot matrix, version cells and schema-editor link. | The image shows one schema applied to every ticket. Existing tickets keep their original schemas: distinguish an absent slot from an empty one. Filing is not always outside project docs; size is estimated, not delivered. |
| 6 — Project gaps | Separate ruled groups for missed searches, stale references and code without docs. | Use actual evidence and quiet row actions. A gap is information, not a gate or a blocking warning. |
| 7 — Project instructions | Rule-file tree, in-place reader and folder preview. | Replace “Inserted into every agent” with a preview label. Keep rule files distinct from vault search and don't show estimated size as proof of delivery. |
| 8 — Workshop overview | One summary and way in per section. | Use the current Workshop tabs and compact ruled groups, not the old room strip, top-level Sonya/researcher buttons or six metric cards. |
| 9 — Workshop sets | Set picker, rule rows, and linked/copied/drifted states. | Match the shipped Workshop list/detail and action styling. Keep researcher entry in Manage; don't copy the filled researcher button shown here. |
| 10 — Workshop schemas | Template start, enabled/repeatable slots, preview and project attachment. | Follow the shipped Todos schema editor's compact form. Show estimated preview size, not “tokens handed to every agent.” Schema edits apply to new tickets only. The per-phase filing choice is not shown here; use the Workspace selector in Phases → Phase sets. |
| 11 — Workshop research | Intent list, trials and actionable proposals. | Research holds the work and proposals; the researcher conversation lives in Manage. Use the same outlined/quiet action hierarchy as other Workshop rooms. |
| 12 — Workshop docs | Cross-vault browsing, three search modes, reader, usage and promotion. | Keep scope and search mode explicit; style vault choices as compact selectors, not oversized metric cards. “Pulled” means actual agent use. |
| 13 — Workshop gaps | Cross-project filter, promotion suggestions, evidence and dismissal. | Keep filters and actions compact. Use real observations and preserve the distinction between a suggestion and a request for a decision. |
| 14 — Ticket flyover | Full-height flyover, compact slot rows, one excerpt open at a time. | Use current Work · Context · Manage and the shared flow/gate strip. Remove the footer composer and injection meter. Read and compare on the full ticket page. |

Use compact Kit controls, tonal selection and fine ruled groups instead of copying filled buttons and boxed panels throughout. Keep selected vault and search scope explicit. At narrow native window widths, protect the reader and let supporting tree/inspector content yield rather than clipping; preserve visible focus and a non-hover path to metadata. Show empty, loading, unavailable and failed-save states separately. The required per-phase filing field is not drawn in the PNGs; the shipped phase editor's Workspace selector is its visual reference.

## Visual design needed

| Surface | Need |
|---|---|
| Workshop Context room, including the docs browser and the bundle schema editor | Designed: sections (see *Workshop Context design*) |
| Ticket Context tab: the ticket's context bundle | Designed: slot wall (see *Ticket Context design*) |
| Vault location (default `<project>/docs`) and index status | None: existing settings |
| Project Context tab | Designed: sections (see *Project Context design*) |
| Agents finding context | None: generated Kea MCP tools |

## Grounding

- Refined Context today shows the single global vault, read through `project/knowledge_summary.rs`, which lists every document in the vault, returns at most 100 and flags when the list was cut short.
- The project Context tab only links through ("Open Refined Context view →").
