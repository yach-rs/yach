---
title: Workshop Intents and Trials
description: Intent state machine, readiness, per-room trial modes, observation, and the acceptance predicate in the Workshop.
type: concept
updated: 2026-11-19
references:
  - pkg/src/workshop/intents.rs
  - pkg/src/workshop/types.rs
  - pkg/src/workshop/trials.rs
  - pkg/src/workshop/trials_terrain.rs
  - pkg/src/workshop/observer.rs
  - pkg/src/workshop/readiness.rs
  - pkg/src/workshop/forwarder.rs
---

# Workshop Intents and Trials

An **intent** is the user's objective for one room. A **trial** tests a candidate payload against a baseline. Accepted trial results become immutable revisions.

## Intent state machine

`valid_transition` in `intents.rs` is the whole table:

```text
evidence → readiness
readiness → readiness | trial
trial     → readiness | trial | rule
rule      → accepted
accepted  → won
```

Any other move returns `InvalidTransition`. A new intent starts at `evidence` with a non-blank objective; a blank objective is `InvalidInput`.

## Readiness

`checkWorkshopReadiness` produces a `ReadinessReport` with two lists:

- `satisfied`: `Definition`, `Schedule`, `PublicationSettings`, `Knowledge { id }`, `Machine`, `Baseline`.
- `missing`: the same prerequisites, each with an explicit fact such as `KnowledgeUnavailable` or `BaselineUnavailable`.

A missing input is reported as missing, never inferred as satisfied. The check advances the intent to `readiness` with the stored report.

## Trial modes per room

- **Stages and Tasks**: a flow trial. The trial flow is a copy of the candidate definition at revision 1 with `automatic_enabled = false`. Tasks never fire by cron; the simulated occurrences are computed with `croner` (`trials.rs`).
- **Publication**: a read-only replay of the candidate destination and settings. The replay is marked as intentionally not publishing.
- **Context**: a Corv custom leader and team built from the candidate skill, run as a Discuss session.
- **Terrain**: a delegated trial. The `DelegationManifest` purpose is `WorkshopTrial { trial_id }`, with no interactive launch, no context and no transfer grants. Its evidence is the terminal Flow status only; result packs and refs are not returned.

## Observed and projected

Each trial records `observed` (what the run produced) and `projected` (what the candidate would do in the target). A comparison is recorded separately as `ComparisonOutcome`: `Supports`, `DoesNotSupport` or `Inconclusive`. The observer writes terminal status from the Flow snapshot: `Succeeded`, `Failed` (also `Aborted`), otherwise `Inconclusive`.

## Acceptance

`trial_supports_acceptance` (`trials.rs`) is the predicate:

- status is `Succeeded`, and
- if a comparison was recorded it must be `Supports`; if none was recorded, the trial must have no baseline.

So a baseline trial with no recorded comparison cannot be accepted, and a trial with a baseline and a `DoesNotSupport` comparison cannot be accepted either.

Acceptance is a privileged human action (`AcceptWorkshopTrial`). It writes a new immutable revision in exactly one room; the trial id is recorded on that revision.

## Observation and recovery

- Terminal Flow notifications arrive on the Flow broadcast. A lagged receiver sends `Reconcile`, which re-reads active and terminal executions.
- Trial rows are written before any side effect, so a restart can resume from the recorded status.
- An ambiguous start is adopted only when a single execution matches; otherwise the trial is `Uncertain`.

## Related

- [Workshop domain](../architecture/workshop-domain.md)
- [Workshop room Bills](workshop-room-bills.md)
