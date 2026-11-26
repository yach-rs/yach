---
title: 1029 Canvas Diagrams
description: Enable agent-composed canvases to present connected diagrams and relate project work to architecture
roadmap_row: oh-yeah
depends_on: []
updated: 2026-11-24
references: []
---

## Status

Not landed.

## Idea

Let an agent compose a proper architecture diagram in a project canvas: components connected by their relationships, with active work shown on the relevant components. Selecting a component could show its linked tickets and todo progress.

Today canvases can arrange themed blocks, but do not offer a general-purpose connected architecture diagram. The existing commit graph is specific to Git history. Ticket data has also encountered canvas object-size limits; work-linked diagrams must handle the available data without silently omitting work.

## Direction

- Provide reusable, themed diagram capabilities for connected components and relationships, available to canvas authors rather than hard-coding an architecture view.
- Keep the architecture and its work associations project-owned. Projects and their agents choose whether to use a diagram and how to arrange their canvas.
- Support connecting components to tickets and todos, with an interaction for inspecting related work. Todos inform; they never control gates or delivery.
- Preserve the canvas boundary: appearance belongs to Yach's theme, and interactions invoke registered commands rather than arbitrary script code.

## Open

- How are architecture components, relationships and links to work represented and maintained?
- What diagram interactions and layouts best serve the user?
- How should canvas data limits be handled for projects with substantial ticket and todo data?
