---
roadmap_row: null
description: Move Yach's ABCI application out of Aves and complete the application boundary.
title: 1056 Extract Coordination App
depends_on: []
references: []
---
## To be done

* Move the current Yach-specific ABCI application and its transactions, state and queries out of Aves and into Yach. Yach supplies the app at boot.
* Keep the neutral application interface in Aves, alongside consensus, peer transport and durable replay. Aves must not contain Yach's or Sluice's business rules.
* Remove Aves' built-in default and require every consumer to supply an application at boot.
* Preserve Yach's existing coordination behavior and records. Verify existing Yach chains can reopen and replay through the relocated app.

## Context

Sluice PRD 1014 introduces the application-factory seam and a Sluice-owned ABCI application while retaining the existing Yach-specific app in Aves as the default. This PRD completes the split after that work.
