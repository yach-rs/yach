---
title: 1043 Improve Reports
description: The current reports need work, optimizations, and harmonization
roadmap_row: aha
depends_on: []
updated: 2026-12-11
references: []
---

Status: partly delivered in source on branch `feat/imprv-reports` (commits 97398f0, 5b152ff). Several design items are not matched or not yet checked. Visual QA is deferred. Engineering behaviour is in the [Reports concept](../../../../engineering/concepts/reports.md); this PRD does not restate it.

## Delivered in source

- Five-report menu: Usage by Work, Usage by Provider, Allowance Burn, Allowance Pace, Velocity (`pkg/zeus/src/reports/page.rs`, `labels/reports.rs`).
- Usage split into Work and Provider reports, with four figures and no cost figure.
- Allowance Burn and Pace share one fetch state. Their chart helpers (dashed and dotted projection lines) are in `allowance.rs`. Visual fidelity is not checked.
- No Refresh control on any report. Reads update by polling every 60 seconds.
- A saved reset can be used from the allowance views, behind a confirmation.
- Velocity has heading controls, a per-phase hue mapping, gate-wait segment drawing and a hover card (`velocity.rs`). Gate waits use muted vertical striping (`velocity.rs::segment_shape` lines 756–767). Visual fidelity is not checked.
- The Chat indicator draws concentric bands and a 4px inward arc (`chat/indicator.rs`). The ring shows the shortest two renderable windows; the hover and focus detail lists every renderable window.

## Not matched or open

- **Chat indicator without context.** The lease is tied to the shown occurrence and a resolved provider, not to context presence. A lease with no context observation renders no indicator. The design expects the polling to follow the visible indicator. Open.
- **`myAllocation`.** The model-facing query ships and is read-only. Production never returns `Available`, because no trusted credential-scope source exists. Activating one is a sibling-repository contract decision. Production returns `NoObservation` or `ScopeNotVerified` for successful reads. `NoApplicableWindow` is seam-only.
- **Visual match** of Burn, Pace, Usage, Velocity and Chat against the v7 comps has not been checked.

## Requirement mapping

- "build myAllocation": the Ticket query exists. It is for a model, not Reports, and cannot return `Available` in production.
- "context graph shows allowance relative to pace inside the donut": the Chat indicator draws the bands and arc. The no-context case is open.
- "clean up the graphs": chart changes are in source. Fidelity is not checked.
- "don't require refreshing": delivered by polling. There is no manual Refresh control; visible reads refresh automatically.

## Intended comps

Design source: Yach workbook design v7 (`2433a8c5-5c59-49d0-88d7-4ce0116508d1`). Six comps are final:

- comp-chat-indicator-polished
- comp-allowance-pace-polished
- comp-allowance-burn-polished
- comp-usage-by-work
- comp-usage-by-provider
- comp-velocity-phase-colours

Three superseded comps are history only and are not approved: comp-chat-context-allowance-pace, comp-chat-context-allowance-pace-67, comp-allowance-pace-open-sections.

The comp images are not yet exported, so this PRD links none.

## Deferred visual QA

Native QA is deferred. An attempt under the normal root returned AlreadyRunning, and the user asked for it after Land. Nothing here is evidence of on-screen behaviour. Source validation run a7d7b010 passed as Builder evidence and was not rerun.
