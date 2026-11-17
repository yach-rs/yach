---
title: 1016 Harness configuration
description: Permission and launch configuration for harnesses other than OpenCode — the per-session setup ACP has no standard for, so a Yach session in another harness can hold only the privileges Yach grants.
roadmap_row: aha
depends_on: []
type: guide
updated: 2026-11-16
references:
  - docs/product/planning/04.shipped/1001-application-readiness/prd.md
  - docs/product/planning/04.shipped/1002-ticket-system/prd.md
  - docs/product/planning/04.shipped/1004-project-system/prd.md
  - docs/zarchives/early-iterations/orchestration.md
  - pkg/src/project/sonya_session.rs
  - pkg/src/project/workspace/caches.rs
  - docs/engineering/standards/security.md
  - PRODUCT.md
  - ../aves/crates/corv/src/discuss/plugins/antigravity/mod.rs
  - ../aves/crates/corv/src/discuss/plugins/claude/mod.rs
  - ../aves/crates/corv/src/discuss/plugins/codex/mod.rs
  - ../aves/crates/corv/src/discuss/plugins/grok/mod.rs
  - ../aves/crates/corv/src/discuss/plugins/opencode/mod.rs
  - ../aves/crates/corv/src/discuss/plugins/opencode/permissions.rs
---

**Roadmap row:** Aha (scoped — the Aha stories promise that a privilege people over-grant their harness becomes a pusher or a Yach capability, and that promise only holds for the harness the person actually uses. 1004 Project system made session tooling and permission buckets harness-neutral and translated them for OpenCode; the same translation for the other harnesses is what remains). This PRD carries no screen of its own: it is the mechanism behind another harness's Aha moment, and it also takes over the harness-configuration questions 1004 Project system left behind — how configuration is materialized, how buckets map onto each harness's native permission model, and how MCP servers and plugins are scoped per session.

**Owner:** Yach for the application policy — the permission sets, their assignments, and what a flow grants (the Ticket and Project domains). Corv for the harness translation — the plugin that turns a typed launch configuration into one harness's own model. Aves for the flow and session contract the launch serves. No new bus domain is proposed; the harness plugins live in the sibling Aves repository.

## Purpose

Corv already speaks ACP to every harness, so Yach can start a session in Codex or Claude Code as easily as in OpenCode. What the 1003 and 1004 build made for OpenCode only is the part ACP has no standard for: how Yach's permission sets become that harness's own permission settings, and how a typed launch configuration reaches the harness as an isolated process — which is also what a Team materialized at a session's own root depends on.

Those were built for OpenCode and deliberately deferred for everything else, so a Yach session in another harness today runs with the user's own harness configuration — no Yach permission set and no per-session tooling. Sonya's Team does run there, but from Corv's own folder and without her permission sets. A person who brings Codex or Claude Code therefore gets a Yach session that cannot hold back the privileges Yach exists to take away, and the Aha promise that "your harness no longer needs…" does not hold for them.

This PRD names those gaps per harness and what has to be true for a harness to close them.

## Requirements

### Permission sets in each harness's language

1. **Claude, Codex, Grok and Antigravity each translate Yach's permission sets into their own permission settings.** A set is defined once and stays harness-neutral — read, write and execute, each allow, ask or deny — and its translation belongs to that harness's plugin. OpenCode's translation is the precedent ([`permissions.rs`](../../../../../../aves/crates/corv/src/discuss/plugins/opencode/permissions.rs); [`plugins/claude/mod.rs`](../../../../../../aves/crates/corv/src/discuss/plugins/claude/mod.rs); [`plugins/codex/mod.rs`](../../../../../../aves/crates/corv/src/discuss/plugins/codex/mod.rs); [`plugins/grok/mod.rs`](../../../../../../aves/crates/corv/src/discuss/plugins/grok/mod.rs); [`plugins/antigravity/mod.rs`](../../../../../../aves/crates/corv/src/discuss/plugins/antigravity/mod.rs); 1004 Project system, "Session tooling and permissions").
2. **Each translation is deny-by-default and fails closed,** as OpenCode's does: it intersects the supplied sources, denies every omitted operation, and treats "no source at all" as an unresolved policy rather than an open one.
3. **A harness never receives an empty or untranslated policy that would read as "allowed".**

### A configured launch for each harness

4. **Each of those harnesses gets a configured launch:** a private harness process for one session, carrying that session's settings only. OpenCode's configured launch is the precedent ([`plugins/opencode/mod.rs`](../../../../../../aves/crates/corv/src/discuss/plugins/opencode/mod.rs)).
5. **Every configured launch has a per-session configuration directory, never writes the user's own harness configuration, and coexists with repository- or user-owned harness files already in the working directory** (1004 Project system, "Decided at implementation"; [ORCH-04](../../../../zarchives/early-iterations/orchestration.md)).
6. **The session's MCP servers and plugin references go into the same launch.** Duplicate names, conflicting existing entries and a conflicting inline security policy are typed failures, never merged silently.
7. **A Team runs from the session's own root on every harness.** Sonya in a project and a Team stage start in their own folder with their permission sets and tooling, instead of falling back to Corv's folder without them ([`pkg/src/project/sonya_session.rs`](../../../../../pkg/src/project/sonya_session.rs)). For Sonya in a project, that root is the project directory the user handed to Yach, and writing her Team's agent and skill files there is intended: a directory the user explicitly gave Yach is within the "Never invade the user's disk" boundary, not a violation of it ([PRODUCT.md](../../../../../PRODUCT.md)). A Team stage's root is its checked-out execution root.

### Symlink-safe Team file writes

8. **Every Team write stays inside the root it was given** — the handed-over project directory or the execution root, never anywhere else. A checked-out execution root can hold symlinks the user committed; a write that would follow a symlink, at any path component or on the final file, is refused and the write fails closed ([PRODUCT.md](../../../../../PRODUCT.md), "Never invade the user's disk"; [security standard](../../../../engineering/standards/security.md)).
9. **One confined write helper serves every harness plugin,** for both agents and skills, so no plugin keeps its own unconfined write. Yach's cache copy already uses confined handles that refuse replacement symlinks and is the pattern ([`pkg/src/project/workspace/caches.rs`](../../../../../pkg/src/project/workspace/caches.rs)).
10. **A refused write is a visible failure, not a silent skip.** The takeoff fails with an error naming the offending path, and no half-written Team is left behind.
11. **A regression plants a committed symlink pointing outside the workspace** and asserts the write is refused rather than followed.
## Out of scope

- **The permission-set model itself:** the bucket set, who defines it (platform defaults, Workshop, project), and how a session shows which buckets it holds: 1010 Workshop and 1012 Refined Workshop ([ORCH-10d](../../../../zarchives/early-iterations/orchestration.md)).
- **How the Workshop materializes a selection into a working directory**, and how it coexists with repo- or user-owned harness files there: 1010 Workshop.
- **Runtime permission requests and elicitation** — mapping a provider's ask to the right responder while two surfaces share one session: 1999 Zed ACP integration.
- **Session continuity into the harness app, and Continue in ▾:** 1001 Application readiness and 1002 Ticket system.
- **Corv's provider discovery, connection strategies and session lifecycle:** the Aves and Corv domains.
- **A harness's own sandbox, its provider accounts and its model access:** the harness's boundary, represented honestly ([ORCH-06](../../../../zarchives/early-iterations/orchestration.md)).
