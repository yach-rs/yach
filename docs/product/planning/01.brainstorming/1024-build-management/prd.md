---
title: 1024 Build Management
description: Implement a per project set of build instructions that run one or more shell nodes within a flow graph
roadmap_row: aha
depends_on: []
updated: 2026-11-20
references: []
---

## Idea

1. within chat rail you have a button that can "run the build" (or run a few different things)
2. workshop should set this up and manage it
3. we should try our best to import the user's github workflow files as a starting point for them to edit within the workshop
4. the "run the build(buildTypeN)" should be a command on the bus so that agents can run it -- but only if the user allows (agents are known to overuse such commands and slow everything down if the build isn't fast -- which rust will never be)
5. we should be able to integrate "run the build" into the workflows as well.
