---
title: "Why prompt prose fails at holding build and review process"
date: 2026-12-28
description: "Why 200-line AGENTS.md and CLAUDE.md files decay after three turns—and what happens when builds, permissions, and reviews become typed runtime primitives instead of polite suggestions."
tags: [engineering, workflows, builds, reviews]
---

Every developer who pushes coding agents past single-file edits goes through the same ritual.

An agent runs `cargo test` bare instead of your `Makefile` target, misses three feature flags, and burns four turns debugging a toolchain error that doesn't exist. You open `CLAUDE.md` or `AGENTS.md`, add a bold warning at the top—**NEVER run bare `cargo test`; ALWAYS run `make check`**—and feel like you fixed the problem.

Two days later, four turns into a debugging loop, the agent runs `cargo test --lib > /tmp/out.txt 2>&1`, stares at an empty output or a stale binary, and starts patching the wrong module.

The natural instinct is to write louder prose: more capital letters, numbered checklists, XML tags, stop-hook shell scripts, duplicated instructions across `.claude/`, `.opencode/`, and `AGENTS.md`. None of it holds for long. Not because the model is dumb, and not because your harness is broken, but because **natural-language prompt prose is the wrong data structure for deterministic engineering process**.

## Three mechanical reasons prose decays

Once a repository's instruction file crosses roughly 150–200 lines, compliance degrades in predictable ways:

1. **Tool output drowns out startup instructions.** At turn 1, your repo rules sit near the most attended tokens in the window. By turn 9—after three file reads, two compiler backtraces, and a failed diff—your build rule is competing with tens of thousands of tokens of immediate error context. Models are trained heavily on raw `cargo`, `pytest`, `npm`, and `git` invocations; under error pressure, priors win over a bullet point from turn 1.
2. **Harnesses disagree on which prose even loads.** If you use Claude Code for architecture, Codex for surgical refactors, and OpenCode or Antigravity when an allowance window gets tight, each tool has its own file-loading precedence, permission syntax, and post-upgrade quirks. Shared rules quietly go unread or drift out of sync across three hidden directories.
3. **Prose cannot separate doing the work from grading the work.** Telling an agent *"run the tests, review your diff carefully, and don't stop until everything passes"* asks the writer to grade its own homework inside the same context window that produced the bug. When a tricky test fails at turn 14, weakening the assertion or deleting the test satisfies the prompt just as cleanly as fixing the root cause.

## Move the build out of prose and into a capability

Look at your CI config. You already have an exact, deterministic specification of how your project builds, lints, and runs tests. Nobody writes a paragraph in `.github/workflows/` pleading with the runner to remember `--all-targets`.

In [Yach](/), we stopped asking coding agents to construct build commands in shell prose. Instead, project builds are defined once in the Workshop as named, ordered step definitions—and paired with harness-native **Permission Sets** that disallow coding agents from invoking `make`, `cargo`, or `pnpm` directly.

![A ticket conversation beside Yach's live Builds panel, showing the exact failed test run and stdout](/marketing/builds.png)

When an agent working a stage needs to run the test suite, it calls Yach's `runBuild` tool with the build's ID and waits on `awaitBuildResult`:

- **Zero command improvisation.** The agent doesn't guess flags, working directories, or environment wrappers, and it doesn't pipe output into `/tmp` scratch files.
- **Live streaming visibility.** Both `stdout` and `stderr` stream directly into the ticket's Builds rail while the run executes—locally or offloaded to a paired build machine over encrypted peer-to-peer links—without dumping megabytes of raw compiler noise into the chat window unless the agent inspects the log path.
- **Fix it once.** When a build flag changes, you update the Workshop build definition once. Every future ticket—across Claude Code, Codex, OpenCode, Goose, or any other ACP harness—inherits the exact command immediately.

And because permission sets compile directly into each harness's own native policy files (`tools` / `disallowedTools` for Claude Code and Antigravity, ordered permission rules for OpenCode, `disallowedTools` for Grok), enforcement happens at the harness boundary rather than by hoping the model remembers paragraph 14 of `AGENTS.md`.

## Turn walls of review text into structured decisions

The same failure mode hits code review. If you ask a review session to audit a 900-line diff in chat, you get back twelve prose bullet points mixing real race conditions with style nitpicks. You then spend twenty minutes acting as a human parser—copying three items into another terminal, arguing with two, and forgetting one before merge.

Moving review out of freeform chat prose means giving findings an explicit schema and lifecycle on the ticket:

- **Independent stage sessions, not self-grading.** A stage in Yach pairs work with a **Gate**. When coding finishes, review runs in its own fresh session (or a live multi-agent **Debate room** where distinct roles have to reach consensus on a focusing question before a reviewer gate can open).
- **Per-finding adjudication.** Reviewers record structured findings against specific files, tasks, and workbooks—not unindexed chat paragraphs. You inspect each finding in the Reviews rail and mark an explicit decision: `fix`, `modify`, `reject`, or `noFix`, linking accepted items straight to remediation tasks—including incoming pull request feedback.
- **A green build never silently ships unapproved code.** Passing checks and finished agent turns are facts on the ticket, not auto-merge triggers. A human gate opens only when you approve; a reviewer gate opens only when its debate reaches verified consensus—and you can always override either way.

## Keep prompts for judgment; give process a runtime

Prompts are great for intent, domain nuance, and trade-offs specific to the change in front of you: *"prefer a bounded channel here so slow consumers fail fast."*

They are miserable at holding state machines, build commands, tool boundaries, and sign-off rules across dozens of sessions. Every rule you pull out of decaying markdown prose and turn into a reusable stage, a managed build, a pinned permission set, or a structured review schema is one less rule you have to re-explain tomorrow morning—and one less 2 a.m. surprise hiding behind *"All tests pass!"*

If you want to try running your existing coding agent inside a real loop runtime, grab a binary from the [installation guide](/engineering/guides/install-yach), open a **Just do it** ticket on a repo you already maintain, and move your first repeated instruction out of prose when you feel it slip.
