---
title: 1030 ACP Proxy Layer
description: Put a Yach-owned ACP proxy between Corv and every provider to enforce permissions and normalise provider quirks
roadmap_row: aha
depends_on: []
updated: 2026-11-23
references: []
---

## Idea

* ACP proxy chains (unstable `proxy/initialize`, `proxy/successor`, Proxy Chains RFD): a conductor runs client → proxy → … → agent; each proxy sees every message both ways and can pass, change, answer or add messages. The final agent needs no proxy support
* The `agent-client-protocol` crate Corv already uses defines these types

## Driving needs

* **Permissions enforced at the protocol layer.** Today Corv materializes permission sets into each provider's own config, which breaks where a provider doesn't reapply them (Grok drops `_meta.rules` on load; OpenCode config is per process). A proxy checks every tool call and permission request against Yach's rules, the same way for every provider
* **One place to normalise provider quirks.** A proxy rewrites provider-specific messages (OpenCode `opencode/session/child_update`, Grok `x.ai/session_notification`, Claude/Codex tool-call fallbacks) into standard ACP (`subagent_update` etc.), so Corv only handles standard messages and the per-plugin capture code moves into one swappable layer

## Later, same mechanism

* Yach in front of agents the user drives from other tools (editors), so those sessions are visible and governed
* Context injection (ticket context bundle, PRD 1020) and Yach MCP tools without per-provider launch changes
* Full message recording for the Review view (PRD 1022)

## Open

* The spec is unstable
* Corv needs a conductor instead of connecting to providers directly
