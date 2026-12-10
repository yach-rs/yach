---
title: Workspace Setup
description: Approved takeoff, background, and landing commands for agent workspaces.
type: concept
updated: 2026-12-10
references:
  - pkg/hades/src/project/workspace/setup.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/hades/src/project/workspace_ops.rs
  - pkg/hades/src/project/messages.rs
  - pkg/zeus/src/ticket/project_view.rs
  - pkg/zeus/src/ticket/workspace_setup.rs
  - pkg/hades/src/ticket/launch.rs
  - pkg/migrations/0095_workspace_setup.sql
  - ../aves/crates/aves/src/tasks/shell.rs
---

An execution workspace is checked out from a commit, so nothing gitignored reaches it. Workspace setup is how a project brings those things in — local config, symlinks, an allowed `.envrc` — by running commands in each new workspace.

## Files

Two files, both read from the project folder on disk when a phase launches, never from the commit:

- `.config/yach.toml` — the project's, usually committed.
- `.config/yach.local.toml` — the user's own, usually gitignored.

Each holds three optional string arrays and an optional `[commits]` table, and nothing else; unknown keys are an error:

```toml
takeoff = ["direnv allow", "ln -sf \"$YACH_PROJECT_PATH/.cargo/local.toml\" .cargo/local.toml"]
background = ["cargo fetch"]
landing = []

[commits]
sign = true
```

A missing file is an empty one.

## Landing commits

The landing commit on the phase branch carries the user's own Git identity (`user.name`, `user.email`, or the `GIT_AUTHOR_*`/`GIT_COMMITTER_*` overrides), never a Yach identity; landing fails when Git has none. `[commits] sign = true` signs it with the format, program and key Git itself would use (`gpg.format`, `gpg.program`/`gpg.ssh.program`/`gpg.x509.program`, `user.signingKey`). `sign` in the personal file wins over the project file. A failed signature fails the landing; nothing unsigned is written. The merge-back merge runs the user's own `git`, so `commit.gpgsign` governs it.

## Running

Commands run with `sh`, one at a time, project file first, in the workspace folder, through Aves' shell runner (`aves::tasks::run_shell`) with a 10-minute bound each. `YACH_PROJECT_PATH` and `YACH_WORKSPACE_PATH` are exported before every command.

- **Takeoff** runs once, in a fresh workspace, after the checkout and Git index and before the flow's first node. The first failure fails the takeoff, and so the phase. Takeoff is awaited on Flow's actor, so these commands should stay quick.
- **Background** runs after successful takeoff in the fresh workspace. Neither the phase nor landing waits for it. Use it for cache warming, not prerequisites. Unapproved commands are skipped; failures are logged and the remaining approved commands still run.
- **Landing** runs after the landing is captured and before the workspace is released, so it can never change what lands. Failures are logged and the landing continues. It does not run once the workspace is gone (a discard removes it).

Only executions with a project run setup; gate reviewers borrow an existing workspace and run none.

## Approval

Every command, from either file, needs the user's approval of its exact text, stored per project in `workspace_setup_approvals`. A changed command needs approval again. Unapproved takeoff or landing commands hold ticket launch and appear in **Approve setup**; unapproved background commands do not hold launch and can be approved separately in **Workspace setup**. User-workspace phases run no setup.

`listWorkspaceSetup` is a public read (not published to remote peers); `approveWorkspaceSetupCommand` is privileged, so only the user approves. The project's Manage tab opens a **Workspace setup** dialog listing each command with its file, hook and an Approve button.

## Related

- [Workspace lifecycle](../architecture/workspace-lifecycle.md)
- [Landing ceremony](../architecture/landing-ceremony.md)
