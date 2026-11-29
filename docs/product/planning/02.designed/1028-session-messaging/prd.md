---
updated: 2026-11-28
title: 1028 Send a Message to Other Sessions
description: Allow an agent in Yach to send a message to another session under conditions to be determined in planning.
---
## Status

Designed; conditions and behavior remain to be worked through in planning.

## Purpose

Allow an agent in Yach to send a message to another session.

## Native bus session operations

PRD 1028 owns these host-side message changes, also consumed by [PRD 1034 Mobile](../../01.brainstorming/1034-mobile/prd.md). Use the existing authenticated Aves remote bus and Corv handlers. No transport or admission changes.

| Operation | Contract |
| --- | --- |
| `listSessions` and `loadSession` | Reuse the existing remote Corv reads, including saved history paging. No new messages for these. |
| Read pending requests | A bounded request/reply read for current questions and permission prompts, with session and request IDs and available choices. Exact handler contract remains open. |
| Send a turn | Forward to Corv's existing `SendUserTurn`. Acceptance is not the agent's reply. Direct send does not join the host Hermes queue and may return busy. |
| Answer a question | Forward to Corv's existing `AnswerElicitation` against the exact pending session and request. |
| Answer a tool permission | Forward to Corv's existing `AnswerPermission` against the exact pending session and request. Gate approval is separate. |

Register the new peer-facing entries in Hades' native remote-operation catalog only, not its agent MCP catalog. Keep the underlying Corv writes privileged. This does not grant agents the ability to send as the user or answer on the user's behalf through MCP; PRD 1028's agent-to-session authorization and delivery behavior remain separate planning decisions.

## Open for planning

- Under what conditions may an agent message another session?
- What should happen when a message is sent and received?
