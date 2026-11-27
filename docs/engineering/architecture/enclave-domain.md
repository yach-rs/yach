---
title: Enclave Domain
description: Yach root custody, unlock mechanisms, certificate trust, and recovery boundaries.
type: architecture
updated: 2026-11-27
references:
  - Cargo.toml
  - pkg/hades/src/app.rs
  - pkg/hades/src/utils/credentials.rs
  - pkg/poseidon/src/desktop/application.rs
  - pkg/hades/src/enclave/domain.rs
  - pkg/hades/src/enclave/handle.rs
  - pkg/hades/src/enclave/messages.rs
  - pkg/hades/src/enclave/types.rs
  - pkg/hades/src/enclave/actor.rs
  - pkg/hades/src/enclave/keystore.rs
  - pkg/hades/src/enclave/cryptography.rs
  - pkg/hades/src/enclave/certificates.rs
  - pkg/hades/src/enclave/fido.rs
  - pkg/hades/src/enclave/mod.rs
  - pkg/poseidon/src/desktop/application.rs
  - pkg/hades/src/utils/pair.rs
  - pkg/poseidon/src/desktop/cli.rs
  - pkg/zeus/src/application/shell/passphrase_screen.rs
  - pkg/zeus/src/config/settings/identity.rs
  - pkg/hades/src/user/mod.rs
  - pkg/hades/src/user/queries/adoption_reset.sql
---

# Enclave Domain

Enclave is Yach's user-root custody domain. Its wrapping implementation is adapted from Sluice's enclave; custody is application-owned, not an Aves Auth root. Aves Auth authenticates bus operations, while Enclave holds the separate root used for certificates and local authority.

## Bus surface and state

A single actor serializes custody requests. Every request is `#[privileged]` and `#[serde(skip)]`, exposed to native callers through `EnclaveManagementService`. The service covers root load, read, creation, lock and unlock; mechanism management and rotation; machine certification, certificate import and reads; publishing credentials; and the machine-local Sonya public key. It signs machine certifications and nothing else. Successful custody changes publish a root-state broadcast. `ReadRootState` returns only public status and mechanism metadata, never a seed or credential secret.

| State | Meaning |
|---|---|
| `Rootless` | No root custody record exists. |
| `Plaintext` | The Ed25519 seed is in the OS keyring unwrapped and loaded in the actor; it cannot be locked. |
| `Locked` | A wrapped root exists, but its signing key is not held unlocked. |
| `Unlocked` | The actor holds the key for a wrapped root. |

Custody and certificate records use the OS keyring, not a database. The keyring service is `yach.enclave` plus a 16-character suffix derived from the canonical data root (`ProfileRoots::keyring_service_for`), so each profile's data root has its own custody. Adoption's native keyring (`AdoptionKeyring::native`) uses the same derivation. The FIDO2 relying-party ID stays `yach.enclave`. The same data-root isolation applies to other keyring namespaces: the Aves Auth namespace is `ProfileRoots::keyring_service_for(data_dir, "yach")` (`app.rs`), and messaging credentials use `yach.messaging.<16-hex>` derived from the canonical data root by `KeyringStore::new` in `utils/credentials.rs`, which `CredentialOwner` receives from `application.rs`. The messaging derivation uses its own helper, not `keyring_service_for`. Custody is not migrated from the unsuffixed service; existing installations are not migrated automatically. `LoadRoot` never mints: it reconciles recoverable transitions and loads a wrapped root locked. Only explicit creation mints a root. Missing entries are distinguished from keyring errors; mixed, missing, corrupt, mismatched, or unsupported records fail closed with typed errors rather than being treated as rootless. Persisted `WrappedUnlocked` is unsupported. `ReadRootState` also checks the durable record rather than trusting stale actor state.

## Mechanisms and recovery

Password and FIDO2 mechanisms independently wrap the same 32-byte root seed. Both use Argon2id with 19,456 KiB memory, two iterations and one lane, then ChaCha20-Poly1305 with a fresh 16-byte KDF salt and 12-byte nonce. A valid blob has exactly 48 ciphertext bytes, including the authentication tag. Version, parameters, ciphertext length and FIDO metadata are checked structurally before stored parameters reach the KDF. KDF work runs in `spawn_blocking`.

FIDO2 uses `ctap-hid-fido2` 3.6.1 and the `hmac-secret` extension; HID sessions run in `spawn_blocking`. The keyring retains the credential ID, RP ID, 32-byte HMAC salt and credential public key, not the PIN or HMAC output. Yach explicitly invokes the SDK assertion verifier and checks credential identity, presence, verification and extension flags; assertion retrieval alone is not verification. It rejects absent output and an exact salt echo, which alone does not prove authenticity. Enrollment also checks and verifies attestation. Hardware validation remains unverified.

The versioned mechanism index has `Stable`, `Migrating`, `Removing`, `Rotating` and `Retiring` phases. Pending transitions are not readable as stable root state:

- Password creation records `Migrating` **before** writing its wrapped blob, then writes wrapped metadata and publishes the stable index. Plaintext creation writes seed before metadata. Creation first installs the public certificate anchor; compensation handles failed writes where possible.
- For plaintext-to-password migration, the actor records `Migrating`, writes the blob, writes wrapped metadata, deletes the plaintext seed, then publishes the stable index. FIDO enrollment writes the blob before recording `Migrating`, ensuring credential metadata is available for resumption. A pending migration needs the corresponding mechanism operation and secret to resume; `LoadRoot` does not silently finish it.
- An added mechanism on an already wrapped root writes its blob before appending the stable index. Removal records `Removing` before deletion. Removing the last mechanism requires an unlocked root and a successful check that no remote machine is admitted; an unavailable peer status refuses the operation. It writes the plaintext seed before retiring the last wrap.
- `LoadRoot` reconciles removal and rotation: a last removal without a plaintext seed rolls back; with one it finishes. Other removal recovery validates surviving wraps before deletion. Invalid or unresolved transitions remain errors.

## Certificates and rotation

The public `Anchor` contains a root public key and `DomainId`, independently of local root custody, so a paired machine can verify certificates without possessing the root. Imports verify the expected user, signer and signature against the anchor before appending the batch. Certified-machine reads exclude any binding with an unbinding for the same `(user, machine_id)`, including later bindings; direct binding lookup can still return historical bindings.

`SignMachineBinding` and `SignMachineUnbinding` produce Aves `SignedBody` records over `purpose || DomainId || serde_json(body)`. They require an `Unlocked` key that matches both the durable wrapped root and the installed anchor. `ReadSonyaPublicKey` is separate and narrower: it returns the public half of the machine-local Sonya key, creating that key once if it is absent, and it signs nothing. Enclave holds no gate or review authority — a gate decision names who acted and carries no signature.

Rotation requires an explicit decision for every existing mechanism and retains at least one. The actor captures the validated old signing key before committing `Rotating`, prepares replacement wraps, stages a re-signed certificate history and old-root-signed rotation link, then commits new root metadata and promotes the public records. Pending certificate records remain available during promotion and until retirement cleanup. On `LoadRoot`, old metadata causes rollback of staged replacements; new metadata drives promotion and retirement. Rotation acceptance on another machine verifies the signed link and successor history.

## Adoption and entry points

After pairing confirmation, adoption stages a verified public bundle and a durable marker. Before backend construction, recovery resumes `Staged → ResetDone → Imported → UserWritten`: it clears prior root custody and certificate history, resets ticket, stage todo, gate, landing, job and delegation history (including ticket-scope Sonya associations and reconciliation briefs, per `adoption_reset.sql`), imports the new anchor and certificates, and writes the adopted user profile. Settings, provider configuration, projects and the machine transport key are retained. Marker and bundle are removed after completion.

First-touch and launch screens use authoritative state and fail closed on read failure; identity settings manage mechanisms through the privileged service. `daemon --unlock` is an explicit local-terminal password prompt: it tries password mechanisms, not FIDO, and refuses when none is available.

## Related

- [Security standards](../standards/security.md) — credential and input boundaries.
- [User domain](user-domain.md) — local identity and profile ownership.
