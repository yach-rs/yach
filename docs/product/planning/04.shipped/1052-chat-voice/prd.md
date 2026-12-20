---
title: 1052 Chat Voice
description: Voice input and readback for chats.
depends_on: []
roadmap_row: null
references: []
---

## To be done

* Add voice input to chats using OS-level dictation.
* Read chat responses aloud using OS-level text-to-speech.
* Where a harness supports audio input, optionally send audio directly to the model.

## Research

[T3 Code](https://github.com/pingdotgg/t3code/blob/main/docs/user/voice-input.md) supports dictation and raw audio input; its [read-aloud implementation](https://github.com/pingdotgg/t3code/blob/main/apps/web/src/speech/readAloud.ts) supports system voices.

The [Codex ACP adapter 2.16.1](https://github.com/agentclientprotocol/codex-acp/blob/v2.16.1/src/CodexEventHandler.ts#L825-L850) discards realtime output-audio events. Antigravity ACP audio output remains unverified.
