---
title: 1022 Sticky Notes
description: Add personal Markdown notes to the My Day flyover.
roadmap_row: aha
depends_on: []
updated: 2026-11-27
references: []
---

## Status

Implemented in source; not native-QA verified. Native GPUI behavior has not been live-checked. The user selected **4B · Folded stack** on the Impeccable board and approved landing it on 2026-11-27.

## Requirements

1. My Day has **Briefing** and **Sticky notes** tabs inside the existing left flyover. Notes are available even if Sonya has no briefing or the briefing cannot load. The reply composer stays on the Briefing tab. (Phase 1 requirements; approved comp.)
2. A note is one saved string. Show it as rendered Markdown and let the user add, edit, or delete individual notes. Saved changes survive reopening My Day and restarting Yach. No titles, categories, filing, or other user-facing fields. (Original PRD idea; Phase 1 requirements.)
3. Use normal public bus operations to list, add, update, and delete notes under existing bus authorization. Notes are machine-local and do not sync across machines. (Phase 1 requirements.)
4. Keep all notes in one full-width scrollable column, with fine rules between notes and **Add note** at the top. Short notes show in full. Long notes show a Markdown excerpt and a **Show more** action that expands the note in place, not in a reader or another overlay. The design accommodates a five-word note, an ordinary paragraph, or several paragraphs. (Approved comp and user steer.)

## Approved comp

[4B · Folded stack](designs/04b-folded-stack.jpg) shows the populated Sticky notes tab with a long note folded. It establishes the layout, reading order, and disclosure, not the literal sample copy or an exact excerpt cutoff. Use the shared tonal tab selection rather than the generated underline. Add, edit, delete, empty, and error states are not depicted; use existing native controls and inline feedback rather than treating omissions in the raster as behavior.

## Out of scope

Other surfaces, changes to the briefing or Sonya reply behavior, a separate note reader, and cross-machine sync.

## Decided at implementation

Storage and internal identifiers, the exact excerpt cutoff, and native control details not shown in the comp.
