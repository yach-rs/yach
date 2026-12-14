---
title: Founder's Note
description: Why I built Yach and what I'm trying to do with it.
type: guide
updated: 2026-12-14
---

Coding agents help me push lots of code. They don't help me go faster, because so often they build the wrong thing, or the right thing the wrong way. Yach operates at a different level: more structure within and around your loops, for better results.

I spent months working almost exclusively with coding agents. Ralph loops and `/goal` didn't solve my particular problem. The harnesses were doing their jobs. I was still spending too much time getting agents to follow my process.

Take builds. I'd tell an agent exactly how to run one. It would follow my instructions two or three times, then improvise a command or redirect the output somewhere in `/tmp`. I'd be staring at a spinner, wondering whether the tests were stuck or just slow.

I already had a perfectly good description of how to build the project. It was in my CI files.

Now I ask my Workshop agents to read those files and define the builds in Yach. I use my harness's permissions to stop coding agents from running `make` and `pnpm` directly. They request a build through Yach instead. I can see the output as it comes in, and the agent doesn't have to figure out the command every time.

You don't need to set all that up to get started. Bring any harness that speaks ACP, add a project, and open a **Just do it** ticket. You'll be chatting with your agent the way you do today.

When you find yourself repeating instructions, that's a good time to add structure. Put the docs and examples your agents need in a workbook. Break a plan into tasks. Tell reviewers what to look for and how to report it. Save those choices in a template, along with where each stage runs and how changes merge back.

In my own work, I've seen much less churn and spent fewer tokens on most tasks. The biggest relief is that when I fix how a build runs, I don't have to explain the fix again tomorrow.

I also wanted to step away from my desk without losing touch with the work. Yach uses encrypted peer-to-peer connections so you can chat from your phone or send a heavy build to a droplet you control. Your work doesn't pass through a Yach server.

Thanks for trying Yach. I hope it helps you, too.
