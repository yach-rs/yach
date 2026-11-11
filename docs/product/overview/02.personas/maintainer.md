---
title: Maintainer
description: A maintainer's goals for familiar checks, trustworthy releases, remote builds, and clear decisions without losing execution evidence.
weight: 16
---

## Who they are

They already know how to build the project. They run familiar builds and checks and keep an eye on releases. Their problem is the accumulation of routine work: checking a change, inspecting a failure, and making sure the result didn't disappear into another terminal. They don't necessarily want an agent making decisions on their behalf.

## What Yach gives them

| They've given Yach | Stage | What they get |
|---|---|---|
| 5 minutes | OK | [Set up and answering](../03.stories/0000-onboarding/ok.md): Sonya opens their repo, hello world, Approve, Bill 01. |
| 15 minutes | Aha | [Connect: release from my own machine, verifiably](../03.stories/0000-onboarding/aha.md#release-from-your-machine). The registry token never enters the session. |
| 15 minutes | Aha | [Connect: the build ran there, the decision is mine](../03.stories/0000-onboarding/aha.md#remote-build-local-decision). Their build box does the work; they see whether it needs them. |
| 15 minutes | Aha | [Shape: show me what happened and let me decide](../03.stories/0000-onboarding/aha.md#inspect-and-decide). Their familiar check as a flow, watched or approved. |
| 1 hour | Oh yeah | [Stages: lower CI bill](../03.stories/0000-onboarding/oh-yeah.md#lower-ci-costs). A check stage built from CI catches failures before push. |
