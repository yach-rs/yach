# Publishing — Publication Pushers and Outcomes

Owns the Publishing bus domain: the YachShare pusher node kind that shares work with teammates' machines, and the durable operation outcomes. A ticket's publication is an ordinary gateless flow; it may use YachShare, shell nodes or any other node kind. Ticket owns the publication entry, and Flow owns graph execution, ordering and retry.

## Bus identity

- `PublishingDomain` targets `"publishing"`; requests are `PublishingRequestPayload` → `PublishingResponse`, errors `PublishingError`, broadcast `PublishingBroadcast`.
- The public operation reaching agents as `yach publishing` is outcome listing. Shared-envelope reads are privileged, for Project only.

## Binding rules

- **No provider switch.** Providers register through the `linkme` registry and each owns its typed node registration. The core iterates the registry and never matches a provider name to choose behaviour; there is no provider enum and no transport selector.
- **Lifecycle never on the bus.** Flow node start, tick and cancel travel over the private owner-state channel to the actor. Lifecycle types and configured pusher jobs are not bus DTOs and never enter generated serde messages.
- **No credentials in Yach.** Publication flows that push to external destinations use ordinary flow nodes (for example ShellNode), whose commands authenticate through the operating system. Publishing holds no credential store, grants or profiles.
- **Association before network.** The worker persists the operation's project/ticket association before any provider call, after Ticket's and Project's publication-context reads. A refused context is provenance denied, not a transport failure.
- **Context reads never call Publishing.** Ticket's and Project's publication-context reads answer from their own records; Publishing calls them, and neither calls Publishing while serving a publication-context read.
- **Provider-neutral core.** Provider configuration, validation and transport belong to the provider implementation; the core depends on traits only.
- **Owner-local SQL.** Production queries live in `queries/*.sql` and are bound to module-level constants with `include_str!`; migration DDL lives in `pkg/migrations/`.

## Gotchas

- **Lazy sweep.** The first operation marks leftover `running` rows `uncertain` before admitting new work. The sweep runs once per actor and never replays an interrupted push.
- **Cancellation is not rollback.** A cancelled push whose refs were already applied is `uncertain`, never `cancelled`.
- **A failed outcome write ends the node uncertain.** Nothing is broadcast, the push is not repeated, and success is never reported unpersisted.

## YachShare provider contracts

- Durable intent state goes through `IntentStore`. A provider never writes intent rows directly, and the generic worker never branches on a provider name.
- Recovery uses the provider's `reconcile` and `reconcile_coverage` hooks. The defaults are `Uncertain` and `Complete`; only a provider with a real status source overrides them.
- Signed bytes are persisted before submission. A retry resubmits stored bytes and never re-signs.
- Success is reported only after the chain reports `Committed`.

## Tests

Test path: `publishing::actor::tests`, run through the [root](../../../../AGENTS.md) Makefile gate. The domain's actor tests live in `actor/tests.rs`; provider and operations unit tests live with their own modules. Use trait mocks, never concrete provider fixtures.

## Adjudicated gaps

Adjudicated **NO FIX** on 2026-11-14; do not re-raise them as findings: F4 (the sweep and the association-before-push ordering have no test), F6 (the Project and Ticket actor files exceed the production size cap — those domains own it), F10 (free helpers in the operations module), F11 (an inline `uuid::Error` path in an error variant).

## Related

- [Publishing domain](../../../../docs/engineering/architecture/publishing-domain.md)

## Engineering context lookup

For cross-cutting repository knowledge, see `docs/engineering/`. This AGENTS.md file remains the authority for local rules in this scope; the engineering docs are supporting context and must not override it.
