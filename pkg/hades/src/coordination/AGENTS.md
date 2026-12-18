# Coordination Application — Local Rules

Yach's typed business application for Aves Coordination. Aves owns chain hosting, height, commits, durable recovery, submission status, and the machine signing key. This folder supplies the application that Aves calls, plus the typed bus operations on the internal `yach_coordination` domain. Consumer view and protocol contract: [coordination chains](../../../../docs/engineering/architecture/coordination-chains.md).

## Boot and ownership

- `pkg/hades/src/app.rs` must supply both the application factory (`CoordinationAppInput`) and the `CoordinationRegistry`. The domain panics without the registry. Do not add a default factory, a fallback application, or a second runtime.
- The domain stays internal. Do not add it to `agent_publications()` or any MCP or remote surface. Its signing operation is privileged and not serialized.
- Do not implement neutral mechanics here (hosting, height, confirmation, roster arithmetic, signing). Those belong to Aves. Add only policy and typed rules.

## Signing

- Yach never holds a machine key and must not gain a generic signing operation. `SignMachineRecord` stays `#[privileged]` and `#[serde(skip)]`.
- Only `SignableMachineRecord` variants can be signed. Adding a record type means adding it to the closed enum and to every match in `machine_policy.rs` (`authorize`, `assemble`, `ensure_no_conflict`, `ensure_machine_identity`).
- Authorization checks committed state plus the admitted pending payloads. Return `SignatureInvalid` for a conflict or wrong identity; return `ChainNotHosted` for an unhosted chain that is not `Acceptance`.
- `MemberMachineSelfRegistration` has no transaction variant. Its event ID is SHA-256 over the signed body bytes in `assemble`. Do not copy this exception to any other record.

## Payload bytes are durable

- Pending rows store `event_json` and `body_json`, and restore rederives event IDs from them. Committed bookkeeping retains the IDs. The signature preimage (purpose, domain, body JSON) is derived and verified on each use; it is never persisted as a value. Changing a serde shape on a transaction, record, or `SignedBody` changes event IDs and breaks existing signatures. Treat such changes as a migration, not a refactor.
- Event ID = SHA-256 over the serde JSON of the typed `CoordinationTransaction`. Do not hash a `serde_json::Value` after re-serialization.

## Candidate and live state

- `begin_commit` works on a clone. Only `confirm_commit` installs a candidate, and only through the live projection lock. `discard_commit` must leave live state unchanged.
- `restore_recovery` returns an isolated candidate. Do not install it outside `confirm_commit`.
- Reads go through `CoordinationRegistry::with_projection`. Do not hold a projection lock across an await or a commit.

## Recovery document compatibility

- `CommittedRecovery` (`projection.rs`) is persisted. A new field needs `#[serde(default)]` so older documents still load. Fields without a default must stay present.
- `from_json` rejects duplicate keys and applied-and-rejected overlaps, checks that schema strings parse as JSON, and checks the regenesis roster. It does not validate schema semantics or the full roster history. Do not assume it does.

## Rejections

- Generic payloads are rejected with `InvalidPayload` (`abci.rs`). Do not start accepting them.
- `Regenesis` is never applied by the ordinary path. It goes through `authorize_successor` and `successor_candidate`.
- `RejectionReason` values are the public submission contract (`UnauthorizedSigner`, `InvalidPayload`, `ConflictingAction`, `StaleRevision`). Map new cases to an existing reason unless the Aves contract changes.

## Tests

- Coordination tests live in `actor/tests.rs`, mounted from `actor.rs`. Build the application directly with `yach_coordination_factory` and a temporary directory. Do not boot the bus or a runtime.
- Test-only items stay at `pub(super)` or narrower.
- Tests here are not evidence of replay or of compatibility with existing chains. Record those limits in the architecture doc, not in this file.

## Validation

Use Makefile targets from the repository root only (see the [root rules](../../../../AGENTS.md)). Do not run bare `cargo` commands.
