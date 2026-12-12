---
title: Reports
type: concept
updated: 2026-12-11
references:
  - pkg/zeus/src/reports/mod.rs
  - pkg/zeus/src/reports/page.rs
  - pkg/zeus/src/reports/queries.rs
  - pkg/zeus/src/reports/allowance.rs
  - pkg/zeus/src/reports/usage_model.rs
  - pkg/zeus/src/reports/usage_work.rs
  - pkg/zeus/src/reports/usage_provider.rs
  - pkg/zeus/src/reports/usage_trend.rs
  - pkg/zeus/src/reports/velocity.rs
  - pkg/zeus/src/reports/velocity_model.rs
  - pkg/zeus/src/labels/reports.rs
  - pkg/zeus/src/dashboard/page.rs
  - pkg/zeus/src/chat/indicator.rs
  - pkg/zeus/src/chat/page_allowance.rs
  - pkg/hermes/src/poll.rs
  - pkg/hades/src/ticket/my_allocation.rs
  - pkg/hades/src/utils/allowance.rs
---

# Reports

Reports is a read-only view in the Machine dashboard. It owns no backend domain or storage. Values come through Hermes polling of Corv Discuss operations and of Ticket and Aves execution read models.

## Use it

1. Open the Reports menu from the dashboard. Up, Down, Enter and Escape move and choose (`dashboard/page.rs`).
2. Pick one of five reports, in order: Usage by Work, Usage by Provider, Allowance Burn, Allowance Pace, Velocity (`Report::ALL`, `page.rs`). Selecting a project returns to project work.
3. Change the period on the section heading row: Usage 7d, 30d, 90d or Custom; Velocity 7d, 4w, 90d or Custom. Presets re-resolve against today's UTC date on each fetch.
4. In Usage, open the name heading's menu to filter by Project, Provider or Model. Filters are per tab.
5. Expand a Usage row with its chevron. Session breakdowns load only for expanded provider and model rows that match the filters, or while a Project filter is active.
6. In Velocity, hover or focus a bar to see its ticket card: each phase and gate wait with its duration.

There is no Refresh control on any report. A tab fetches on first activation and when its period or filter changes. After that, data updates by polling (below).

## Usage

- **Figures:** tokens, turns, cached read, and tokens/sec. Tokens/sec is Σ output tokens × 1000 ÷ Σ end-to-end ms. No cost figure is shown.
- **Work attribution** (`usage_model.rs::attribute_sessions`): a session belongs to a ticket through its entries and merge-back sessions, named by phase; to a project's Outside tickets through a Sonya project scope; or to neither.
- **Work stacks** place each session on its last-interaction UTC day. Sessions with no last-interaction time stay out of the stacks. Dated sessions with no attribution form one Unattributed stack and get no tree row. Attributed rows with no in-range close day stay in the tree and figures, not the chart.
- **Provider stacks** use measured UTC turn-day buckets; a Project filter lights one neutral total per day, not an estimated per-provider split.
- **Demand-driven reads** (`usage_provider.rs::sync_reads`): model breakdowns load for every provider. Session breakdowns load only for expanded provider and model rows that match the filters, or while a Project filter is active. Per-day session reads load only when a Project filter is active.
- **Day keys** cap at the latest 90, ending at the range end (`MAX_DAY_KEYS`, `usage_provider.rs::days`).

## Allowance

- Burn and Pace share one fetch state: the current snapshot (`discuss.getCurrentAllowance`) plus 30 days of history. Switching between them does not re-read.
- **Account rule in Reports:** the freshest usable observation per (provider, account) within 24 hours. One provider can show several accounts.
- With no snapshot the view shows "No allowance observations recorded."
- **Saved reset:** offered only when the current observation reports one. `confirm_reset` (`allowance.rs`) asks first; its text comes from `labels::confirm_saved_reset`.

## Human and model boundaries

Two consumers read allowance data under different rules.

- **Human display.** Reports uses the account rule above. The Chat indicator (`chat/page_allowance.rs`) is stricter: it renders only when usable observations from the last 24 hours name exactly one account. Without one usable account the ring stays context-only; without context usage there is no ring. The ring shows at most the two shortest renderable windows; hover or focus shows every renderable window using the shared Zeus allowance bar. Hades owns pace math; visuals need usable use, duration and reset together, whereas the model response can retain partial measurements.
- **Model-facing `myAllocation`** (`hades/src/ticket/my_allocation.rs`) is a read-only Ticket query for the calling session. It takes no input and is not a Reports surface. It returns `Available` only with trusted credential-scope evidence. `production_evidence` always returns `Unavailable`, because the pinned graph has no trusted scope source. Production responses are therefore `NoObservation` (no usable observation in 24 hours) or `ScopeNotVerified`. Caller and read errors are separate failures. `NoApplicableWindow` is reachable only through the bound-scope seam. `Available` can carry window reset timestamps, but no account and no way to redeem a reset.
- Hades (`myAllocation`) and Hermes (poll reads) each dispatch `discuss.getCurrentAllowance` separately.

## Polling (Hermes, `hermes/src/poll.rs`)

- `register` shares one entry per (type, operation, discriminator). A joining lease requests a read only when none is in flight.
- While a lease is held, its entry reads every 60 seconds (`POLL_INTERVAL`). Reads use existing operations. No quota is fetched.
- At most 8 reads run at once across all entries (`MAX_CONCURRENT_READS`).
- `refresh` coalesces: during a read it sets a dirty flag, and one trailing read follows. Otherwise it starts a read now. Velocity also refreshes when the project store changes; Usage refreshes when its filter changes.
- A failed read keeps the last good value and records the error.
- Dropping the last lease aborts the task and removes the entry.
- Hiding Reports drops every lease. Each of the four state owners (Allowance, Usage by Work, Usage by Provider, Velocity) keeps its last good value for the same selection. Showing the same selection again displays that value while the new lease reads.

## Velocity

- Velocity timing rules: the filter date is the last child flow's actual `completed_at`, never `flow_completions.completed_at` (receipt time).
- Origin is the first entry's start. A missing first start yields no origin rather than a later one.
- Completed tickets end at the later of the final flow finish and the final real gate opening. Published tickets end at the publication finish.
- Gate evidence is used only on an exact `execution_id` match.
- `OpeningBasis::Historical` and `opened_at == 0` (migration 0067 sentinel) are not timing evidence.
- `opened_at` is Unix seconds. `FlowTimestamp` converts through its serde string into RFC 3339.
- Overlapping intervals make that category's total `None`. Intervals are not merged.
- Remote timing is not available, and the page says so.
- Source has the heading controls, the per-phase hue mapping (`phase_index`), gate-wait segment drawing (`segment_shape`) and the hover card. This concept does not assess visual match.

## Known pitfalls and open limits

- Velocity rows with no finish are excluded and counted, not estimated.
- A Chat allowance lease can exist without a context observation. The indicator then renders nothing, although polling continues. Open.
- Untested: Chat selection, `myAllocation` recency, and Provider key derivation. The Hades and Hermes dispatches of `getCurrentAllowance` are separate. No fix planned.
- Native QA was not observed. An attempt under the normal root returned AlreadyRunning and was deferred. Charts and velocity rows have not been checked on screen with real data.

## Related

- [Root agent index](../../../AGENTS.md): peer feature UI modules.
- [Shared UI rules](../../../pkg/zeus/src/application/AGENTS.md)
- [Flow completion evidence](flow-completion-evidence.md)
- [Job records](job-records.md)
