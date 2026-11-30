---
title: 1032 Flow Responses and Templating
description: Start flows with an optional response and support templates in responses.
updated: 2026-11-28
---

## Status

Ready; details remain open for planning.

## Scope

- Allow a flow to be initiated with an optional response. When a phase is an interactive session, this can provide its initial prompt.
- Add templating to responses. Examples include `{{ ticket.id }}` for the ticket ID and `{{ ticket.name }}` for its name; the available values and template behavior remain open.
