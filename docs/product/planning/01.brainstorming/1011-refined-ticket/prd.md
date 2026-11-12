---
title: 1011 Refined Ticket screens
description: Undesigned full-page Diff and Review lenses for inspecting a change and its execution record, with record scope still open.
roadmap_row: oh-yeah
depends_on: [1002]
type: guide
updated: 2026-11-12
references:
  - PRODUCT.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Not yet landed, 2026-11-06. Named so nothing is forgotten; no screens are designed. Nothing here is implemented.

The full screens behind each change's two lenses, opened from River (project and ticket), the project flyover's Changes and the ticket's flow details:

- **Diff view:** the change as Git sees it: commit, files, lines.
- **Review view:** Yach's record of how it was made: sessions, tool calls, checks and decisions, read from the ticket's record (one Parquet file plus decoding schema per job). It must render at all three display levels (full, raw, Git only; ORCH-10h).

The two lenses inspect the same change from different perspectives: what changed, and how that work happened.

Also deferred here from 1002 Ticket system: the **commit graph** and **diff** building blocks for the ticket's canvas, so agent-written tab scripts can draw River's graph and a commit's file diff (user, 2026-11-10).

Related: the ticket full pages and flyover in 1002 Ticket system · [archived orchestration draft](../../../zarchives/early-iterations/orchestration.md) (ORCH-10b, ORCH-10f, ORCH-10h).

## Open

- Whether the Review view is the view that shows the ticket's whole record, or River does.
- Reading a teammate's records across chains (ORCH-10f) from here.
