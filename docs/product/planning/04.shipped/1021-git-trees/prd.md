---
title: 1021 Git Trees
description: Revisit our git tree integration
roadmap_row: aha
depends_on: []
type: guide
updated: 2026-11-19
references: []
---

## Purpose

Many agentic tools assume that the linkage between directories is git worktrees. This affects a range of things, including how harnesses report, how memory and LSP caching works, etc. Becuase we use jj for the "main precise visibility" we haven't yet implemented git trees. But the result is that flow based session directories won't get access to memories, LSP optimizatitons, and harness categorization properly. 

As part of this work, I also want to bottom out that Just Do It sessions and the Sonya session for thte project should run in the project's "working directory" (not the session dir, the primary dir the user sees and works against) as the cwd for the session. Right now I'm not sure that's what happens.
