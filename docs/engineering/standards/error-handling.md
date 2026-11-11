---
title: Error Handling Standards
description: Preserve typed failures through YachError, retain error sources, use existing conversions, and expose safe details at presentation boundaries.
type: standard
updated: 2026-10-30
references:
  - AGENTS.md
---

The application facade retains typed failures in `YachError`. Native UI calls use the in-process bus, not a frontend RPC envelope.

- Use `thiserror` for application errors. Model routine failures with dedicated typed variants, not string matching or catch-all `Other(String)` values.
- Do not use `Result<T, String>` in runtime/domain code. Human-readable messages come from typed errors' `Display` implementations.
- Prefer `?` through typed `From` conversions. Reserve `map_err` for genuinely local context a reusable conversion cannot carry.
- Preserve error sources until presentation or transport boundaries. Do not flatten typed failures into formatted strings merely to pass them between layers.
- Use existing typed Aves errors for reusable infrastructure failures. Consult current dependency contracts rather than copying Poseidon adapters.
- Define root/transport projections at Yach's own boundary. Do not establish `PoseidonError`, trading-domain identities, or Sluice compatibility requirements as Yach contracts.
- Once public error identities exist, treat them as stable contracts. Expose safe details only; keep secrets and internal diagnostics out of wire payloads and logs.
- Surface failed loads as failures, not successful empty results.

See [Security](security.md) for secrets and untrusted input.
