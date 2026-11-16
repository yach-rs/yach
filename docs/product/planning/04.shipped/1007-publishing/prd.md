---
title: 1007 Publishing
description: Provider-neutral publication nodes for Git HTTPS push and chain-authorized Yach sharing, with Enclave-held credentials.
roadmap_row: aha
depends_on: [1001, 1002, 1004, 1005, 1006]
type: guide
updated: 2026-11-15
references:
  - PRODUCT.md
  - DESIGN.md
---

**Roadmap row:** Aha. This build delivers Git HTTPS push, not GitHub-specific pull requests or registry releases. Yach sharing explicitly refuses until project-chain membership is available.

**Owner:** Yach. The backend is the **Publishing domain**, a domain of its own as gates are.

## Purpose

Publishing supplies specialized pusher nodes to ordinary Aves flow graphs. Flow executes the graph and controls ordering, failure and retry; Publishing is not another workflow runner. A ticket's optional final publication flow follows its last opened gate and has no gate afterward. Agents never receive pusher credentials.

Publishing is a Yach bus domain with narrow sudo access to Yach Enclave, which owns stored credentials. Shell and agent nodes use their normal environment; Publishing does no credential handling for them. Bespoke pusher nodes use explicit Enclave credentials, never the user's installed Git, credential helpers or environment fallback. Git HTTPS publishing works on a single machine without pairing or a chain.

## Requirements

1. **Reuse Ticket's final publication entry.** It dispatches a regular Aves flow, last only, at most once in the sequence, with no following gate. No wrapper node or second orchestrator is introduced.
2. **Only pusher nodes need publication authority.** They run after the preceding gate opens; decline publishes nothing. Existing agent nodes and shell nodes being built elsewhere remain general-purpose and are not implemented here.
3. **Register distinct Yach-sharing and Git-HTTPS-push node kinds.** Do not create a generic Git graph node with a transport selector. Each node targets one configured destination; the graph composes multiple destinations.
4. **Keep the primary domain provider-neutral.** Follow Corv/Tyto's trait-and-implementation approach with extremely simple methods. Concrete implementations own provider behavior and typed configuration; no central switches enumerate every provider.
5. **Git push just pushes.** Use grit to push existing configured source refs from the landed project repository to configured branch/tag refs. No snapshots, staging repositories, copies, commit creation, checkpointing, landing changes or custom Git machinery. No force updates or ref deletions. The preceding gate authorizes the graph, not only a frozen prior commit.
6. **Separate execution configuration from user experience.** Backend nodes receive concrete destination/ref configuration and credential IDs. Users work with named reusable pusher profiles, shared across projects through explicit assignments. Profile selection materializes node configuration; profile edits do not rewrite pinned or running flows.
7. **Credentials are reusable, explicitly assigned and Enclave-owned.** Credentials and projects have a many-to-many relationship, independent of profile assignments. Secrets require an unlocked root. Missing authorization, missing credentials or locked custody fails explicitly; no fallback to the user's environment.
8. **Extend Settings Accounts for credentials.** Users enter and manage secrets there, not in chat. Sonya and public tools see safe names/IDs only. Root rotation preserves credential access; adoption clears old-identity secrets. Keep signing keys separate from destination credentials.
9. **Setup starts at Readiness or Actors (Choose), through Sonya in Manage.** The conversation selects reusable profiles and configures publication graphs; secret entry stays in Settings Accounts. Workshop tuning screens are not required.
10. **Record attributable outcomes and support safe retry.** Retain destination/ref and returned object identities with execution/node-attempt association; report partial or uncertain results honestly. Use existing library push/status behavior without a separate recovery engine. Flow owns retry policy.
11. **Publication still has normal takeoff, completion and landing.** Its result belongs in the ticket's record. Landing may capture results but never invokes a pusher; pusher execution never invokes landing.
12. **Yach recipients come only from the project's chain.** Until that membership source is available, the node returns an explicit unavailable result. Do not invent manual recipients, user discovery, membership, or a replacement chain. Actual cross-user sharing and its encryption integration are deferred with that prerequisite; no recipient secrets reach agents.
13. **Shepherding is graph composition.** Existing agents, shell nodes and pusher nodes express it. No dedicated review-monitoring service or GitHub-specific automation is built.
14. **Use grit for HTTPS push.** Explicit credentials, verified TLS and no local Git/SSH subprocess. System OpenSSL is permitted; other additional installed system libraries are not. Bundled ring/AWS-LC crypto and their static builds are acceptable; a fully static application is not required.

## Design detail

- Shared profiles and credentials are separate concerns: assigning a profile does not silently grant its credential to a project.
- Publishing's backend nodes are concretely configured, even when their user-facing source is a reusable profile.
- The existing Parquet-record publication helpers encrypt job records; they are not the external Publishing domain or a trigger to push.

## Out of scope

- The dedicated sharing interface remains tabled. This build supplies the Yach node and explicit unavailable behavior, not working cross-user sharing without project-chain membership.
- The Publication room's screens: 1010 Workshop and 1012 Refined Workshop.
- Git SSH push is deferred: Gunnar's AGPL licence is unacceptable. Do not add Gunnar, an SSH placeholder node, or an alternative SSH implementation in this build.
- GitHub-specific PR/review/merge APIs, crates.io and other registry uploads, binary-cache pushers and OAuth setup.
- New shell/agent node implementations, code-landing changes, project-chain infrastructure, automatic credential discovery and environment fallback.

## Engineering boundary

Planning must settle the narrow Enclave credential service, provider registration, publication authorization, profile materialization and durable outcome capture against current source. This PRD states approved behavior, not claims that those mechanisms already exist. Publication ordering belongs to the configured Flow graph; unavailable project-chain membership remains an explicit Yach-sharing limitation.
