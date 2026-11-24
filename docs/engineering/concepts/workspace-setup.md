---
title: Workspace Setup
description: Project and personal setup files whose approved takeoff and landing commands run in every execution workspace.
type: concept
updated: 2026-11-23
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

Each holds two optional string arrays and nothing else; unknown keys are an error:

```toml
takeoff = ["direnv allow", "ln -sf \"$YACH_PROJECT_PATH/.cargo/local.toml\" .cargo/local.toml"]
landing = []
```

A missing file is an empty one.

## Running

Commands run with `sh`, one at a time, project file first, in the workspace folder, through Aves' shell runner (`aves::tasks::run_shell`) with a 10-minute bound each. `YACH_PROJECT_PATH` and `YACH_WORKSPACE_PATH` are exported before every command.

- **Takeoff** runs once, in a fresh workspace, after the checkout and Git index and before the flow's first node. The first failure fails the takeoff, and so the phase. Takeoff is awaited on Flow's actor, so these commands should stay quick.
- **Landing** runs after the landing is captured and before the workspace is released, so it can never change what lands. Failures are logged and the landing continues. It does not run once the workspace is gone (a discard removes it).

Only executions with a project run setup; gate reviewers borrow an existing workspace and run none.

## Approval

Every command, from either file, needs the user's approval of its exact text, stored per project in `workspace_setup_approvals`. A changed command needs approval again. Ticket launch checks first: with any command unapproved, an agent-workspace phase is not claimed or started, the launch returns `TicketError::SetupNotApproved`, and the phase records `LaunchFailure::SetupNotApproved`. The ticket then reads as needing you ("waiting for you to approve its workspace setup") rather than failed, and its row, flyover and page offer **Approve setup**, which opens the approval dialog (`ticket/workspace_setup.rs`) listing the pending commands; **Approve and launch** approves them and launches the phase again. Starting a phase from a dashboard row opens that dialog directly. User-workspace phases run no setup and are never held. The hook keeps its own refusal (`WorkspaceError::SetupNotApproved`) as a backstop.

`listWorkspaceSetup` is a public read (not published to remote peers); `approveWorkspaceSetupCommand` is privileged, so only the user approves. The project's Manage tab opens a **Workspace setup** dialog listing each command with its file, hook and an Approve button.

## Related

- [Workspace lifecycle](../architecture/workspace-lifecycle.md)
- [Landing ceremony](../architecture/landing-ceremony.md)
