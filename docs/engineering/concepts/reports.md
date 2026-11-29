---
title: Reports
type: concept
updated: 2026-11-28
references:
  - pkg/zeus/src/reports/mod.rs
  - pkg/zeus/src/reports/page.rs
  - pkg/zeus/src/reports/queries.rs
  - pkg/zeus/src/reports/allowance.rs
  - pkg/zeus/src/reports/usage.rs
  - pkg/zeus/src/reports/velocity.rs
  - pkg/zeus/src/reports/velocity_model.rs
  - pkg/zeus/src/dashboard/page.rs
  - pkg/zeus/src/labels/reports.rs
---

# Reports

Reports is a read-only view inside the Machine dashboard. It has no backend domain or storage of its own: every number is read from Corv's published Discuss operations or from Ticket, Gate and Aves execution read models.

## Key points

- The **Reports** action at the right of the project tab bar opens **Usage**, **Allowance Burn**, **Allowance Pace**, or **Velocity**. Selecting a project returns to project work.
- The dashboard retains the report entity after first use. Report selection is not persisted across restarts.
- Burn and Pace show the same allowance observations in different charts and share their fetch state. **Refresh** is in the upper right for every report. Both allowance views offer **Use saved reset** when the current account observation reports an available credit, with confirmation before spending it.

## How it works

Completion flow: each async read ends in `ReportsPage::complete(ReportsCompletion)`, which dispatches to one tab's `apply`. Each tab records a generation and, for Usage and Velocity, a filter key; a completion whose generation or key no longer matches is discarded.

Fetch rules:

- The first activation of a tab fetches lazily. **Refresh** re-fetches the selected tab only.
- Presets (7/30/90 days, 4 weeks) are re-resolved against today's UTC date on every fetch.
- The stamp advances only when every source of the tab succeeded.
- There is no invalidation subscription; a tab is stale until the user refreshes it or re-selects a preset.

Corv reads: `queries.rs` looks up `discuss.getTokenUsageReport`, `discuss.getAllowanceReport` and `discuss.getCurrentAllowance` by `qualified_operation` in `corv::discuss_operation_descriptors_with_root_error::<YachError>()`, because typed dispatchers are not re-exported. Request and reply structs are camelCase JSON mirrors holding only the fields Reports consumes. Token-usage and allowance-history row types are local camelCase JSON mirrors holding only the fields Reports consumes; the current-allowance and history-sample replies reuse Corv's exported `DiscussAllowanceProjection` directly, and the operation dispatch itself is not compile-time linked to Corv's typed inputs/outputs.

## Reports

- **Allowance Burn** and **Allowance Pace**: the current in-memory snapshot plus 30 days of history. No snapshot yields `AccountingUnavailable`, shown as "no observations". Provider branding comes from Hermes's models.dev catalog using the observation's `apiProvider`. Refresh never forces a quota fetch.
- **Usage**: a Kit `LineChart` of total tokens per `utc_day`, provider composition bars, and a summary column. The summary rate is Σ`throughput_output_tokens` × 1000 ÷ Σ`throughput_end_to_end_ms`. Cost is a display estimate shown with "N/M turns priced".
- **Velocity**: one row per closed ticket (population: `Closed{Completed|Published}`), with a segment bar of flows and gate waits on a shared axis. The pure model lives in `velocity_model.rs`, with its unit tests in the same file.

## Velocity rules

- Filter date is the last child flow's actual `completed_at`, never `flow_completions.completed_at` (receipt time).
- Origin is the first entry's start; a missing first start yields no origin rather than a later one.
- Completed tickets end at the later of the final flow finish and the final real gate opening; published tickets end at the publication finish.
- Gate evidence is used only on an exact `execution_id` match.
- `OpeningBasis::Historical` and `opened_at == 0` (migration 0067 sentinel) are not timing evidence.
- `opened_at` is Unix seconds; `FlowTimestamp` is converted through its serde string into RFC 3339.
- Overlapping intervals make that category's total `None`; intervals are not merged.
- Remote timing is not available and the page says so.

## Known pitfalls

- Usage trend drops days whose `totalTokens` is absent (`usage.rs`, the `filter_map` on the trend rows). Known gap A1; no fix is planned.
- Velocity rows with no finish are excluded and counted, not estimated.
- The QA profile has no usage records and no completed tickets, so the chart and velocity rows were not observed with real data.

## Related

- [Root agent index](../../../AGENTS.md) — peer feature UI modules.
- [Shared UI rules](../../../pkg/zeus/src/application/AGENTS.md)
- [Flow completion evidence](flow-completion-evidence.md)
- [Job records](job-records.md)
