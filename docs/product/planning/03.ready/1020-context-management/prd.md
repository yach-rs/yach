---
title: 1020 Context Management
description: Implement a mechanism where agents can see and use project docs via turbovault.
roadmap_row: aha
depends_on: []
type: guide
updated: 2026-11-20
references:
  - pkg/src/workshop/refined_context.rs
  - pkg/src/project/knowledge_summary.rs
  - pkg/src/ticket/project_body.rs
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
- **The bundle is not the todo list or the review record.** Todos and their DAG live on the Flows tab (1019). Execution reports, reviews, findings and check results are Yach's record of how the change was made and belong to the Review view (1022 Diff and Review views). A session folder holding all of these together does not make them one thing.
- **Each ticket has a context bundle (2026-11-20).** Its documents relate to the global and project vaults, and the bundle goes into the ticket's agents' context more forcibly than ordinary vault search.
- **The bundle has a schema,** like the todo schema (1019) but for documents and reports: which kinds of document a ticket's bundle holds, such as requirements, context and plan.
- **Documents only inform; they never gate (user, 2026-11-20).** No bundle document, missing slot or document content opens, holds or satisfies a gate, or advances work. Otherwise anyone could write "hello, it's good, open the gate" into a document.
- **Agents work in contents, not places.** An agent says what it is working on ("I'm working on X"), and later hands over a document by kind ("here's the requirements doc for Y"). Yach decides where it is filed; the agent never chooses a path.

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
- **Overview:** one card per section with a headline figure (documents, PRDs, tickets with bundles, gaps, inserted tokens, personal vault notes) and a way in.
- **Docs:** a three-pane browser.
  - Left: a **Project · Personal** switch, the navigation router as "Start here", and the tree by doc type (concepts, architecture, guides, standards, external).
  - Centre: the document read in place, with **Open in editor** and **Ask Sonya to update**.
  - Right: an inspector, **How agents use it**: whether the doc is inserted or pullable, how often agents pulled it and who, what it references, and whether its referenced code changed after it was last updated (linking to Gaps).
- **Planning:** the project's PRDs grouped by stage (brainstorming, designed, ready, shipped). The selected PRD reads in place with its design thumbnails, **Open in editor** and **Ask Sonya to update**.
- **Bundles:** a table of the project's tickets against the slots of the applied bundle schema. Each cell shows a version or "not yet", hovering shows who filed it, when, and its size, and the last column totals each ticket's tokens. **Edit in Workshop** sits beside the schema name, and bundles stay with each ticket, outside the durable docs.
- **Gaps:** three groups, each row with its evidence and **Ask Sonya to fix** / **Dismiss**, plus a dismissed count. Gaps are things to fix, never blockers.
  - Searches agents made that found nothing.
  - Docs whose referenced code changed after they were updated, with **View changes**.
  - Code no doc references.
- **Instructions:** the inserted rule files (`AGENTS.md` files, `DESIGN.md`, `PRODUCT.md`) as a tree with token sizes, and the selected file read in place. A **Preview for a folder** picker shows which files an agent working in that folder receives (the root rules plus the nearest folder's) and their total.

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

- **A section switch under the Workshop's room pills:** Overview · Sets · Schemas · Research · Docs · Gaps, with search across all vaults at its right end. The same pattern as the project Context tab.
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
- **The header** totals what every agent on the ticket is handed: "~31k tokens of <model>'s <window>", with a thin bar. Hovering it breaks the total down per document. The estimate depends on the model, so the header names it.
- **Opening a tile** replaces the wall with a reader, in place:
  - **← Bundle** returns to the wall.
  - Version tabs (v1 · v2), and **Compare** between versions.
  - A line showing who filed it, when, its token estimate, and where Yach filed it in the project vault.
  - A strip of the other slots, to jump between documents.
- **What the tab doesn't show:** todos (on Flows, 1019), reviews and execution reports (Review view, 1022), and pass/fail marks.

| Frame | File |
|---|---|
| Overview, and Plan opened | [1-ticket-context-bundle.png](designs/1-ticket-context-bundle.png) |

**In the ticket flyover** the wall becomes one column of compact slot rows (kind, version, who filed it, token estimate) under the same header and bar. One row expands in place to a short excerpt with **Read on the ticket page ›** and **Compare**; an empty slot stays a dashed row.

| Frame | File |
|---|---|
| Ticket flyover | [14-ticket-flyover-context.png](designs/14-ticket-flyover-context.png) |

The comps show illustrative data: the token figures, the model and the filing path `docs/tickets/<ticket>/` are examples, not decisions.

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

## Open

- Where Yach files a ticket's bundle documents. The user's repositories keep planning ephemeral (PRDs move on into session folders, and durable docs never link to ephemeral ones), so a bundle may belong with the ticket's session rather than in the durable `docs/` tree. The comp's `docs/tickets/` path is only an example.
- Whether the ticket shows the vault notes its agents pulled on request (drawn in the "pushed and pulled" option, which wasn't picked).
