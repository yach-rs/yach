---
title: Dashboard data provenance
description: Where the delivery dashboard's tickets, projects, tasks and progress come from, and what it does not claim about them.
type: concept
updated: 2026-11-17
references:
  - pkg/zeus/src/dashboard/dashboard.rs
  - pkg/zeus/src/dashboard/navigator.rs
  - pkg/hades/src/ticket/read_model.rs
  - pkg/hades/src/ticket/record_levels.rs
  - pkg/hades/src/project/messages.rs
---

The dashboard shows live domain state. This page records where that state comes from, so a reader does not mistake a rendered row for a stored inventory.

## There is no fixture inventory

The dashboard used to render a code-defined list of illustrative tickets. That inventory no longer exists: there is no fixtures module, no fixed ticket list, and no phase catalogue behind the rows. Every ticket on screen came from the Ticket domain in this run.

## The four sources

| Shown | Source |
|---|---|
| Ticket list and rows | `ListTicketViews` — one read view per ticket |
| Row detail and work location | `GetTicketDetail` per ticket |
| Projects and their tasks | `ListProjects`, then `ListProjectTasks` per project |
| Stage strip and current fact | The ticket read view's own stages, gate state, and landing state |

The dashboard holds no independent copy of ticket state. It re-reads on every domain-generation change and re-reads the ticket list whenever the project list changes.

## What a row asserts, and what it does not

A row asserts what the Ticket read view currently reports: the ticket's title, its project, its stage strip, and its current fact. It does not assert that the work is complete, that a gate was approved, or that a session exists. Those are separate facts in the read model, and the dashboard shows the current fact rather than a derived verdict.

A ticket whose detail cannot be read is shown with an explicit "location unavailable" marker when its stage claims a session. The dashboard does not substitute a guessed location, and it does not present a failed read as an empty ticket.

## Progress is derived, not stored

The header's orbit counts completed stages against total stages across the tickets of the shown projects, using the stages of tickets that are active or cancelling. The count is recomputed from the read views on every render; there is no persisted progress value and no weighting algorithm behind it.

## Project filter

Rows are shown only for projects that are in the loaded project set and match the dashboard's current machine kind. A project list that failed to load is an error state with an explicit message — not an empty project list, and not a reason to show every ticket.

## Not empirically verified

The dashboard's reads are source-verified and unit-tested. No live native QA run has exercised this surface end to end, so nothing here claims observed runtime behaviour beyond what the code states.

## Related

- [Delivery dashboard architecture](../architecture/delivery-dashboard.md)
- [Ticket domain](../architecture/ticket-domain.md)
- [Project domain](../architecture/project-domain.md)
- [Dashboard UI local rules](../../../pkg/zeus/src/dashboard/AGENTS.md)
