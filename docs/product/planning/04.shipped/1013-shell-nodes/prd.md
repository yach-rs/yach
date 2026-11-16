---
title: 1013 Shell Nodes
description: Shell nodes are like scrip nodes but run on a user's machine rather than in the wasm sandbox.
roadmap_row: aha
depends_on: [1008]
type: guide
updated: 2026-11-14
references: []
---

**Owner:** Aves (flow domain).

## Purpose

Add a similar node type that can run in flows but instead of running in a wasm sandbox, it runs on the user's machine. The setup should be a set of shell commands that use the parent application's envirnoment (path and the like) and simply run in a simple rust based runner.
