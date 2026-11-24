# Publishing — Publication Pushers and Outcomes

Owns the Publishing bus domain: the pusher node kinds a ticket's final publication entry runs, the shared publishing profiles and their project assignments, credential grants, and the durable operation outcomes. Enclave owns credential custody, Ticket owns the publication entry, and Flow owns graph execution, ordering and retry.

## Bus identity

- `PublishingDomain` targets `"publishing"`; requests are `PublishingRequestPayload` → `PublishingResponse`, errors `PublishingError`, broadcast `PublishingBroadcast`.
- Public operations reach agents as `yach publishing`: provider listing, profile CRUD, profile/project assignment, `materialize`, credential metadata listing and outcome listing.
- `PublishingSudoService` is native-only user authority: credential grants are set, removed and listed there and nowhere else. Credential CRUD belongs to Enclave's `EnclaveCredentialService`; the Settings Accounts area owns the forms.

## Binding rules

- **No provider switch.** Providers register through the `linkme` registry and each owns its typed node registration. The core iterates the registry and never matches a provider name to choose behaviour; there is no provider enum and no transport selector.
- **Lifecycle never on the bus.** Flow node start, tick and cancel travel over the private owner-state channel to the actor. Lifecycle types and configured pusher jobs are not bus DTOs and never enter generated serde messages.
- **Secrets only through the Enclave publishing service.** A pusher resolves its secret through `EnclavePublishingCredentialsService`, which checks the credential's origin binding. Publishing never stores, logs or returns secret material, and a resolved credential is used only for the configured destination.
- **Association before network.** The worker persists the operation's project/ticket association before any provider call, after Ticket's and Project's publication-context reads. A refused context is provenance denied, not a transport failure.
- **Context reads never call Publishing.** Ticket's and Project's publication-context reads answer from their own records; Publishing calls them, and neither calls Publishing while serving a publication-context read.
- **Provider-neutral core.** Provider configuration, validation and transport belong to the provider implementation; the core depends on traits only.
- **Owner-local SQL.** Production queries live in `queries/*.sql` and are bound to module-level constants with `include_str!`; migration DDL lives in `pkg/migrations/`.

## Gotchas

- **Lazy sweep.** The first operation marks leftover `running` rows `uncertain` before admitting new work. The sweep runs once per actor and never replays an interrupted push.
- **Cancellation is not rollback.** A cancelled push whose refs were already applied is `uncertain`, never `cancelled`.
- **A failed outcome write ends the node uncertain.** Nothing is broadcast, the push is not repeated, and success is never reported unpersisted.
- **Grants are checked at operation start**, independently of profile selection. A deleted credential leaves a missing reference, never a fallback identity.
- **Configured is not authenticated.** Provider facts describe configuration only; they never prove that a push will authenticate.

## YachShare provider contracts

- Durable intent state goes through `IntentStore`. A provider never writes intent rows directly, and the generic worker never branches on a provider name.
- Recovery uses the provider's `reconcile` and `reconcile_coverage` hooks. The defaults are `Uncertain` and `Complete`; only a provider with a real status source overrides them.
- Signed bytes are persisted before submission. A retry resubmits stored bytes and never re-signs.
- Success is reported only after the chain reports `Committed`.

## Tests

Test path: `publishing::actor::tests`, run through the [root](../../../../AGENTS.md) Makefile gate. The domain's actor tests live in `actor/tests.rs`; provider and operations unit tests live with their own modules. Use trait mocks, never concrete provider fixtures.

## Adjudicated gaps

Adjudicated **NO FIX** on 2026-11-14; do not re-raise them as findings: F1 (an unreadable credential payload can strand root rotation — Enclave's), F4 (the sweep and the association-before-push ordering have no test), F5 (the Git push execution and result aggregation have no test), F6 (the Project and Ticket actor files exceed the production size cap — those domains own it), F10 (free helpers in the operations module), F11 (an inline `uuid::Error` path in an error variant). Two product findings stay open and are recorded in the architecture doc: A1 (a failure after the pack was sent is recorded `failed`, not `uncertain`) and A2 (Readiness and Actors Choose have no route into Manage).

## Related

- [Publishing domain](../../../../docs/engineering/architecture/publishing-domain.md)
- [Publishing setup](../../../../docs/engineering/guides/publishing-setup.md)

## Engineering context lookup

For cross-cutting repository knowledge, see `docs/engineering/`. This AGENTS.md file remains the authority for local rules in this scope; the engineering docs are supporting context and must not override it.
