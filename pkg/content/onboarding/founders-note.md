---
title: Founders Note
description: Why I built Yach and what I'm trying to do with it.
type: guide
updated: 2026-12-07
---

What I've found over months of working nearly exclusively with a whole variety of coding is that they don't actually help me go faster. They help me push lots of code of course. But I don't personally find ralph loops or `/goal` helpful because so very often they end up building the wrong thing or the right thing (ish) but the wrong way. 

Yach is built to be nothing like those harnesses; to operate at a different level and with a different set of goals. Yach is a loop orchestrator built to help you build for those who craft code to help them build the right thing in the right way. Yach is built to give you more structure within and around your loops so as to get better results. 

As one example, controlling what builds an agent performs is super hard. Every model has it's own ticks and does weird things that you don't want around file redirects or non standard commands. Even when you waste time and resources around telling it how you want builds to run, it inevitably will follow those instructions for 2-3 runs and then do whatever it likes. 

I have a range of similar examples in my own coding; builds are but one easy to communicate example. Yach is build as a way to think of my own loops differently. Not because existing harnesses aren't doing their job -- they actually are doing their jobs -- but to operate differently. 

Yach sits "over" your primary harness as an orchestrator of what it does. At a basic level the system works as such: add a project, make a ticket, and a session will be opened for you. This is a "jus do it" sequence and it's always available. It will get you operating with your existing harness as you do today. 

Once you're connected you can start to add structure. Within tickets you can add phases and templates. These let you systematize how you work and improve it over time. You can set: where the phase works, how to handle attribution and merge back, tasks structures, review structures, builds, and other niceness. Together, Yach allows you set up a flow that runs fast but in a controlled manner. I've noticed in my own coding a huge decline in churn and tokens required to accomplish most tasks.

To continue my example above, once you've had your workshop agents add your builds (I just have them read my CI files and build in), then you can then disallow your agents from running make and pnpm commands and use the harness to require them to run builds via Yach. No more waiting for a spinner to finish without having any idea of the tests are actually stuck or just running long. No more weird files all over your /tmp and workspace. No more agents wasting tokens and turns trying to figure out what exactly to do.

One of the things that I've learned is that if we don't set our agents up for succes then it is much hard for them to give us success. Yach includes a bunch of features around this: workbooks let you wrap up a set of docs or file paradigms your agents can use, task lists and schemas optimize planning, and reviews let you structure exactly what you want reviewers looking at and feeding back into your loops. 

The final bit of Yach is that it uses pure p2p tech under the hood to formulate enclaves of personal trust so you can chat to your systems securely on mobile or move heavy build phases to a droplet without ever touching any server you don't touch. There's even a blockchain in your harness (but you won't know it based on performance). And it's there for a reason! 

Thanks again for trying Yach out; I hope it is helpful for you.
