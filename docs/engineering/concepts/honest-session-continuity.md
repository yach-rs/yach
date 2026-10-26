---
title: Honest Session Continuity
type: concept
updated: 2026-11-10
references:
  - pkg/src/readiness/join_results.rs
  - pkg/src/readiness/queries/session_join_outcome_record.sql
  - pkg/src/readiness/queries/session_join_outcome_query.sql
---

# Honest Session Continuity

Cached, observed join outcomes. The service records what actually happened when Yach tried to rejoin a session, and it refuses to guess when no observation exists.

## The no-answer rule

`join_outcome(session_id)` returns `Result<Option<JoinOutcome>, ReadinessError>`. Three states:

- `Some(outcome)` with `outcome.joined == true` — a same-session join was observed and succeeded. The session is continuable.
- `Some(outcome)` with `outcome.joined == false` — a same-session join was attempted and failed. The session is not continuable from this anchor.
- `None` — no join has been recorded. Yach has no answer. This is not a negative; it means the question has not been asked yet.

Callers must not interpret `None` as "cannot join." The absence of evidence is not evidence of absence.

## What is recorded

A `JoinOutcome` captures the exact anchor used for the join:

```rust
pub(crate) struct SessionJoinAnchor {
    session_id: SluiceSessionId,
    acp_session_id: String,
    session_directory: PathBuf,
}
```

The outcome records whether the join succeeded (`joined: bool`), when it was observed (`outcome_recorded_at: i64`), and the target (`JoinTarget::Harness` — the only current variant). The session directory must be UTF-8 representable; non-UTF-8 paths surface as `ReadinessError::SessionDirectoryEncoding`.

The `session_join_outcomes` table is keyed by `session_id` with `ON CONFLICT DO UPDATE`, so a later observation replaces an earlier one for the same session.

## No probe subsystem

There is no code that probes whether a session can be joined. Outcomes are recorded only after an actual join attempt. A live OpenCode same-session join has not yet been demonstrated, so in practice all sessions currently return `None`.

## Related

- [Readiness service](../architecture/readiness-service.md)
- [Flow completion evidence](flow-completion-evidence.md)
- [Session driver tracking](session-driver-tracking.md)
