---
title: Publishing Setup
description: End-to-end path from an Enclave-held HTTPS credential to a published ref through a ticket's final publication entry.
type: guide
updated: 2026-11-17
references:
  - pkg/hades/src/publishing/messages.rs
  - pkg/hades/src/publishing/profiles.rs
  - pkg/hades/src/publishing/providers.rs
  - pkg/hades/src/publishing/providers/git_https.rs
  - pkg/hades/src/publishing/providers/yach_share.rs
  - pkg/hades/src/publishing/operations.rs
  - pkg/zeus/src/config/settings/accounts/publishing.rs
  - pkg/hades/src/labels/publishing.rs
  - pkg/hades/src/ticket/messages.rs
  - pkg/hades/src/ticket/actor.rs
  - pkg/hades/src/ticket/types.rs
  - pkg/hades/src/gate/policy.rs
  - pkg/hades/src/project/actor.rs
  - pkg/content/agents/chief-of-staff.md
  - docs/engineering/architecture/publishing-domain.md
---

# Publishing Setup

Publishing pushes what already exists. A pusher never commits, never snapshots and never moves workspace work: it publishes refs that are already in the project's bound repository, from the ticket's final publication entry, after the previous stage has settled.

Six steps: credential → grant → profile → node configuration → publication entry → run and read receipts.

## 1. Add an HTTPS credential

Settings → Accounts → Publishing credentials → **Add credential**.

| Field | Value |
|---|---|
| Name | Any label, e.g. `GitHub work` |
| HTTPS origin | `scheme://host[:port]` of the Git host, e.g. `https://github.com` |
| Username | The account name the remote expects |
| Token | The access token (masked input) |

The root must be **Unlocked** to change credentials. A change attempted while the root is not Unlocked is refused with a custody hint — locked, rootless, plaintext, or a pending root change — and the controls stay disabled until the custody state is fixed and the form is retried. Secrets entered here go straight into the Enclave keyring; they never enter chat, bus metadata, flow definitions, logs or outcomes.

## 2. Grant the credential to projects

Under the credential, **Add a project** → **Grant**. Grants are many-to-many in both directions: one credential may serve many projects, one project may use many credentials. Grants are user-only authority — Settings makes them, agents cannot. A deleted credential leaves a visible missing reference rather than a second identity.

## 3. Create a profile

Profiles are shared, named configurations. Agents create them with the `yach publishing` tools:

```json
// createProfile
{ "name": "GitHub main", "provider": "GitHttpsPush",
  "settings": { "url": "https://github.com/acme/app.git",
                "refs": [{ "source": "refs/heads/main", "target": "refs/heads/main" }],
                "credential_id": "<credential id>" } }
```

`YachShare` takes `{}`. `listProviders` returns each provider's own JSON schema; an invalid value is refused with *Publishing settings are invalid*. Then assign the profile to the projects that may use it:

```json
// setProfileProjects
{ "profile_id": "<profile id>", "project_ids": ["<project id>"] }
```

## 4. Materialize the node configuration

```json
// materialize
{ "profile_id": "<profile id>", "project_id": "<project id>" }
```

Returns `{ "node_kind": "GitHttpsPush", "node_configuration": { … } }`. A profile that is not assigned to the project fails with *Publishing profile is not assigned to the project*. Materialization is a setup step: the runtime never resolves profile ids, so later profile edits do not change a pinned flow.

## 5. Compose the flow and pin the publication entry

Put the materialized node (kind plus configuration) into an ordinary Flow graph with any other nodes, then pin that flow as the ticket's **final** entry:

```json
// setUpcomingStages
{ "ticket_id": "<ticket id>", "from_stage": 1,
  "entries": [ { "stage": { "stage": { "child": { "referenced": { "flow_id": "<stage flow id>" } },
                              "gate": "userOpen", "permissionSetIds": [] } } },
              { "publication": { "child": { "referenced": { "flow_id": "<publish flow id>" } } } } ] }
```

The stage's `gate` is a policy selection (`GatePolicySelection`): `"userOpen"` opens only when the user opens the gate, and `{"quorum": {"policyId": "<policy id>"}}` opens when that policy's reviewers vote yes after the work finished. A gate never opens because the flow succeeded.

`createTicket` accepts the same `entries` shape. The publication entry has no gate, must be last, and at most one per ticket. Launch it with `launchCurrentStage`; creating a ticket does not start it. The publication flow runs only after the previous stage's gate opens; a stage whose gate never opens publishes nothing. A `no` vote does not close the ticket — it withdraws that reviewer's possible approval, and only a policy that can no longer be satisfied holds the stage for the chief of staff to reconcile — but nothing publishes while that gate stays closed.

## 6. What happens at run time

Flow runs the publication flow, which runs the pusher node. Publishing records the operation, then verifies with Ticket that this is the ticket's final publication entry and the previous stage is settled, verifies with Project that the execution owns the project and its bound repository, persists the project/ticket association, checks the grant, checks the credential still exists, and only then resolves the secret through the Enclave and pushes. A succeeded operation binds `operation_id` and `status` as the node's outputs.

## Reading receipts and readiness facts

- `listOutcomes { "ticket_id": … }` returns every operation of the ticket: provider, destination, status and per-item results.
- The ticket detail projects the same outcomes per stage as `receipts` (`available` / `unavailable`); the canvas stage builtin exposes `receipts` too.
- `listProfiles { "project_id": … }` returns configuration facts per profile: `not_required`, `missing`, or `present` with `granted` and `origin_matches`, plus `unavailable` for a provider that cannot run. These are configuration facts, not proof that a push will authenticate.
- The project canvas surfaces the same facts under readiness and actors.

## Troubleshooting

| Message | Cause | Fix |
|---|---|---|
| Publishing credential grant is missing | The credential is not granted to this project | Settings → Accounts → Grant |
| Publishing credential is missing | The grant exists but the credential was deleted | Re-create it and update the profile's `credential_id` |
| Credential origin does not match the destination | The credential's origin differs from the push URL's scheme, host or port | Use a credential created for that origin, or correct the profile URL |
| Credential custody is unavailable | The root is locked, rootless, plaintext, or a root change is pending | Unlock the root, create one, add a wrapping, or wait |
| Publishing provenance was denied | The ticket or project refused the publication context | Check that the publication entry is the ticket's last entry, the previous stage is settled, and the project is bound to a local repository |
| Source ref is missing or invalid | The source ref does not exist in the bound repository | Create or push that ref in the project repository first |
| Ref update was rejected | Non-fast-forward, already exists, needs force, or the remote refused | Bring the branch up to date; Publishing never forces or deletes refs |
| Git HTTPS authentication was denied | The remote refused the username and token | Replace the credential's secret |
| Git HTTPS push failed | Transport error | Check network access to the host and retry |
| The publishing outcome is uncertain | The outcome could not be confirmed | Inspect the remote by hand; Publishing does not replay on its own |
| Publishing was cancelled; remote changes may have occurred | The node was cancelled after the push started | Check the remote; a cancelled push may still have landed |
| project chain unavailable | `YachShare` was used | Not fixable yet: sharing refuses until project-chain membership exists |

## Adding a provider

1. Add `pkg/hades/src/publishing/providers/<name>.rs` implementing `PublishingProvider` (identity, display name, JSON schema, validate, materialize, facts, registration) and `ConfiguredPusher` (provider, destination, credential, push).
2. Register it: `#[distributed_slice(PUBLISHING_PROVIDERS)] static <NAME>: &dyn PublishingProvider = &<Name>Provider;`, and add `mod <name>;` to `providers.rs`.
3. Register its node kind through `flow_nodes::registration::<Config>("<NodeKind>", validate, build, handle)`.

No core behaviour changes and no schema change: a profile stores the provider's own settings JSON, and the provider supplies its own schema. Do not add a provider switch to the core, and never put provider or lifecycle types on the bus.

## Related

- [Publishing domain](../architecture/publishing-domain.md) — the domain's rules, outcomes and known limits.
- [Gate quorum policies](gate-quorum-policies.md) — the stage's gate selection, its reviewer roles and the votes that open it.
