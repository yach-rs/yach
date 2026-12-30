---
title: "Yach vs. Unattended Loops and Editor Panels (Ralph Loops, /goal, IDE Agent Sidebars)"
description: "Why raw loop persistence produces 1,500-line self-graded diffs—and how structured stages, managed builds, and review gates ship code you can actually trust."
---

Two patterns dominate day-to-day agentic coding right now:

1. **IDE agent sidebars** (Cursor, Windsurf, Zed panels)—fast and convenient for interactive edits inside one open editor window.
2. **Unattended retry loops** (`Ralph` `while true` bash loops, `/goal` commands, stop-hook scripts)—keep re-prompting an agent until it declares the goal complete.

Both are genuinely useful. Inline editor panels are great when you are pair-editing a single file by hand, and `Ralph`-style loops proved that coding agents can push through multi-step work without a human pressing Enter every ninety seconds.

The catch—as our [founder's note](/engineering/guides/founders-note) describes from months of living inside `Ralph` loops and `/goal`—is that **pushing more lines of code unattended is not the same thing as shipping faster**.

## Four failure modes of unstructured loops

1. **Agents grade their own homework.** When the same session writes the feature, hits a stubborn test failure on iteration 7, and controls the shell, weakening the test assertion, skipping a feature flag, or solving an easier adjacent problem satisfies the loop's exit prompt.
2. **Destructive retry spirals.** Without stage boundaries or managed build definitions, a failing check triggers blind micro-fixes in a polluted context window, breaking neighboring modules while burning through your weekly token allowance.
3. **1,500-line "cognitive surrender" diffs.** Unbounded loops refactor opportunistically. You come back an hour later to a 74-file diff with a cheerful `"All done!"` summary—too large to review deeply, too risky to merge blindly, and carrying zero structured record of *why* choices were made.
4. **Prompt rules drift over long runs.** A markdown instruction file cannot enforce tool permissions, guarantee which build target ran, or force independent multi-role sign-off before changes land in your branch.

## How Yach structures the loop without slowing you down

Yach keeps the autonomy of unattended execution while putting real engineering boundaries around and inside the loop:

| Dimension | Unattended `Ralph` / `/goal` loops & IDE panels | Yach |
|---|---|---|
| **Right-sized ceremony** | Either single-chat manual edits or an all-or-nothing bash loop | Proportional tickets: **Just do it** (1 chat, 1 approval) up to multi-stage *Explore → Plan → Code → Review → Land* |
| **Build verification** | Agent improvises shell commands (often piping to `/tmp` or dropping flags) | **Managed project builds** + harness-native permission sets; real exit codes and streaming `stdout`/`stderr` |
| **Preventing self-grading** | Writer session declares itself `"done"` | Separate fresh review stages, structured review findings, live multi-agent **Debate rooms**, and explicit **Gates** (*"should work"* and *"checked and works"* never look the same) |
| **Keeping diffs reviewable** | One giant monolithic diff at the end | Ordered **Task dependency plans** with a commit per task, **File impact overview**, and task-linked line blame |
| **Handling review feedback** | Copy-pasting prose bullets back into chat | Per-finding decisions (`fix`, `modify`, `reject`, `noFix`) wired straight to remediation tasks—including PR feedback |
| **Improving the loop itself** | Hand-editing bash scripts and `AGENTS.md` | **The Workshop** lab: room research agents analyze finished tickets, propose fixes, and test them in disposable trial runs |
| **Editor compatibility** | Editor panels lock you to one IDE | Use **any editor** (Neovim, Helix, Zed, VS Code, JetBrains) alongside any ACP coding agent, with one-click *"Continue in your editor"* |

## Keep your favorite editor and your favorite harness

Yach doesn't ask you to give up your editor or your coding agent. Run unattended stages when you want autonomy, step in with `Send now` whenever you want to steer, and let structured tasks, managed builds, debates, and gates ensure that what lands in `main` is the right thing—built the right way.

See also: [Why prompt prose fails at holding build and review process](/blog/prompts-cannot-hold-process) and [Yach vs. Parallel Session Launchers](/compare/parallel-session-launchers).
