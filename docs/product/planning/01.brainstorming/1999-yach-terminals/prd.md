---
title: 1999 Yach-Controlled Agent Terminals
description: Run agent shell commands in terminals Yach owns, through ACP's client terminal capability
roadmap_row: aha
depends_on: []
updated: 2026-11-23
references: []
---

## Idea

* Today agents run shell commands in their own processes; Yach only sees the tool call
* ACP defines a client terminal capability (`terminal/create`, `terminal/output`, `terminal/wait_for_exit`, `terminal/kill`, `terminal/release`), available in the `agent-client-protocol` crate Corv already uses
* If Corv declares it, agent commands would run in terminals Yach owns: shown live in the Terminal workspace, killable by the user
* Later: ACP agent skills (unstable `unstable_agent_skills`) — agents advertise their own skills; surface them beside the ones Corv installs
