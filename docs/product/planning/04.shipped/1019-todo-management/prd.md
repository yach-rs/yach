---
title: 1019 Todo Management
description: Implement todo domain that planning sessions and review sessions can leverage. Integrate with UI and MCP tooling
roadmap_row: aha
depends_on: []
type: guide
updated: 2026-11-20
references:
  - DESIGN.md
  - pkg/src/chat/composer.rs
  - pkg/src/ticket/strip.rs
---

## Purpose

Agents need to track todos. This often needs to happen independently of the flow that is established. But often has some relationship to the flow. 

We should implement a todo domain that is very flexible in terms of the schema of individual todos. It should allow attachment of todos to tickets and to flows within a ticket and to nodes within a flow within a ticket. 

The schema for a user's todo should be set at the project level. Within that project we should enforce the schema at the todo level with clear guidance on schema violations back in the bus response. However the schema itself should be very flexible. To establish the building blocks for the schema (which should be editable in the workshop) see what I use in my .tmp/sessions dir in the tasks.

## Decided

- **Todos communicate; they never gate (user, 2026-11-20).** A todo list is how agents and people tell each other what is planned, under way and done. No todo, todo status or schema result ever blocks a flow, opens or holds a gate, or holds back landing or publication. Schema validation only shapes what a todo write may contain and returns guidance to the writer.
- **Vocabulary (2026-11-19):** the interface calls these **Todos**. "Todo" replaces "Item" in [DESIGN.md](../../../../../DESIGN.md)'s vocabulary; "Task" stays reserved for a project's scheduled upkeep.
- **One source of todos:** harness todo lists (today shown only in the composer's **Todos** chip, fed by Corv's `TodoSnapshot`) are copied into the domain, and every surface shows domain todos.
- **Files affected comes from the schema (user, 2026-11-20):** it is a file-list field the user adds to their todo schema, not a built-in todo field. The comps assume the user has added it.
- **A project uses one todo schema at a time.** Schemas are built in the user's Workshop and applied to projects from there.

## Chat design

**Status:** comps generated 2026-11-19 with `openai/gpt-image-2`; the user picked option 9 of three rounds. Not implemented.

- **The ticket's stage strip sits at the top of the chat,** under the header, as on the ticket page (`pkg/src/ticket/strip.rs`).
- **The todo bar hangs directly under the strip,** as its second line, with a short connector to the current stage ("You are here"). It shows the todos of that stage and of the ticket.
- **Closed:** one line with a step mark per todo (green check for done, cyan for in progress, hollow for not started), **Now: <in-progress todo>**, "N of M done" and **Show all ▾**.
- **Open:** **Show all** expands the bar in place into the full list and pushes the transcript down. Each todo shows its status, title, and a muted line for its acceptance criteria or what it depends on, and is labelled by what it attaches to (node, flow or ticket). **Hide ▴** collapses it back to one line.
- **Replaces the composer chip:** the composer's Todos chip goes away; the bar is the chat's only todo view.

| Frame | File |
|---|---|
| Closed | [1-chat-todos-closed.png](../../../../design/03.shipped/product/2026-11-23-stage-todos/1-chat-todos-closed.png) |
| Open | [2-chat-todos-open.png](../../../../design/03.shipped/product/2026-11-23-stage-todos/2-chat-todos-open.png) |

The comps show illustrative data. Their gate pills are drawn slightly differently from the real strip, and the open comp omits the tool row.

## Schema building blocks

Taken from the user's session task files (`task.json`, `subtask_*.json`). The Workshop assembles a project's todo schema from these:

- **Identity and order:** id, order number (`seq`), title
- **State:** status, started and finished times, completion summary
- **Structure:** depends on, can run in parallel
- **Who:** suggested agent
- **Inputs:** context files, reference files
- **Done means:** acceptance criteria, deliverables
- **Group level:** objective, exit criteria, counts

## Workshop schema design

**Status:** comp generated 2026-11-20 with `openai/gpt-image-2`; the user picked option 4 after two rounds. Not implemented.

- **A Todos room in the Workshop,** the eighth tab after Team. A **Schemas** column on the left lists your schemas, with **+ New schema** at the top.
- **Creating a schema:** you give it a name, then **Start from** Blank or a template (Session subtask, from your planning sessions; Review finding). The template's fields fill in.
- **Fields:** every building block is a row with an on/off switch, its field name, a block-type picker and a **Required** checkbox. Fields that are off stay listed and dimmed.
- **Applying to projects:** an **Apply to projects** column lists each project with its current schema ("currently none", "currently Review finding") and a checkbox. **Create and apply** saves the schema and applies it to the checked projects. Editing an existing schema uses the same page.

| Frame | File |
|---|---|
| New schema from a template, applied to projects | [3-workshop-new-schema.png](../../../../design/03.shipped/product/2026-11-23-stage-todos/3-workshop-new-schema.png) |

The comp shows illustrative data.

**Todos that don't match a newly applied schema** keep running and can be completed as they are. On the graph the todo carries a muted "doesn't match <schema>" note (no colour, no lock), the graph header counts them, and the details panel lists what's missing in a quiet box with **Ask the writer to fill these in** and the reminder that todos only communicate.

| Frame | File |
|---|---|
| A todo that doesn't match the applied schema | [6-todo-schema-mismatch.png](../../../../design/03.shipped/product/2026-11-23-stage-todos/6-todo-schema-mismatch.png) |

## Ticket canvas design

**Status:** comp generated 2026-11-20 with `openai/gpt-image-2`; the user picked the dependency graph and asked for files affected. Not implemented.

- **A todo block for the ticket's Rhai canvas,** shown below the stage strip in the canvas body. It is a Yach building block that canvas scripts place; the frame and strip are unchanged.
- **The dependency graph:** todos are nodes laid out left to right, and a thin edge joins each todo to the todos it depends on. Todos that can run in parallel stack in the same column. Todos with no dependencies sit apart under **no dependencies**.
- **Each node** shows a status mark (green check for done, cyan for in progress, hollow circle for not started), its title, what it's attached to (when it isn't the current stage), and a muted summary of the files it affects.
- **Selecting a node** opens a details panel on the right: status, what it's attached to, suggested agent, acceptance criteria, and **Files affected**, with each file's path and whether the todo edits or reads it.
- **No blocked, locked or gating states;** todos only communicate.

| Frame | File |
|---|---|
| Dependency graph with files affected | [4-ticket-todo-graph.png](../../../../design/03.shipped/product/1019-todo-management/4-ticket-todo-graph.png) |

**In the ticket flyover** the graph turns top to bottom to fit the width: parallel todos sit side by side, nodes show only their status, title and file count, and the selected todo's details follow below the graph with **Open on the ticket page ›**.

| Frame | File |
|---|---|
| Ticket flyover | [5-flyover-todo-graph.png](../../../../design/03.shipped/product/1019-todo-management/5-flyover-todo-graph.png) |

The comps show illustrative data. The schema-mismatch comp's status-bar legend has no dot for Upcoming.

## Visual design needed

| Surface | Need |
|---|---|
| Workshop: creating todo schemas and applying them to projects | Designed: Todos room (see *Workshop schema design*) |
| Ticket full page: todos on the ticket, a flow or a node | Designed: dependency-graph canvas block (see *Ticket canvas design*) |
| Ticket flyover | Designed: top-to-bottom graph (see *Ticket canvas design*) |
| Chat todos | Designed: bar under the stage strip (see *Chat design*) |
| Schema-violation guidance and MCP tooling | None: bus responses and generated tools |

## Open
