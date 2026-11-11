---
title: Code Quality Standards
description: Implementation and validation standards for typed boundaries, shared mechanisms, explicit failures, and verified runtime behavior in Yach.
type: standard
updated: 2026-10-30
references:
  - AGENTS.md
---

The [root rules](../../../AGENTS.md) and nearest package `AGENTS.md` own binding typing, visibility, dependency, SQL, and import conventions. Do not substitute Sluice's domain layout or frontend stack for Yach's design.

## Implementation

- Reuse existing mechanisms before adding abstractions. Reusable Aves changes belong in the sibling repository.
- Keep state and implementation details private. Expose the smallest useful typed contract.
- Preserve typed failures across boundaries; follow [Error Handling](error-handling.md).
- Keep Yach identity, configuration, and storage separate from sibling applications.
- Do not present failed initial loads as authoritative empty state. Surface the failure or fail construction according to the owner's explicit contract.
- Keep durable writes and related state consistent; do not report success before required persistence succeeds.
- Handle relevant loading, empty, disabled, and error states in user-facing features without assuming a frontend framework.

## Validation

- Inspect current diagnostics after edits; missing analysis coverage is not a clean result.
- Use targeted behavior tests when the workspace supports them; follow [Tests](tests.md).
- Verify runtime behavior when crossing a transport or application boundary.
- Do not prescribe unavailable scripts or claim checks passed without executing them.
