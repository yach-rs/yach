---
title: Chat Voice Architecture
type: architecture
updated: 2026-12-20
references:
  - pkg/zeus/src/chat/composer/voice.rs
  - pkg/zeus/src/chat/voice_service.rs
  - pkg/zeus/src/chat/commands.rs
  - pkg/zeus/src/chat/view_model.rs
  - pkg/poseidon/src/desktop/bridges/voice/
  - pkg/poseidon/src/mobile/voice/
  - pkg/hermes/src/discuss/queue.rs
  - pkg/hermes/src/discuss/manager.rs
  - pkg/hermes/src/discuss/speech_text.rs
  - pkg/hermes/src/discuss/state.rs
  - pkg/hermes/src/pipe/client_calls.rs
  - pkg/hermes/src/pipe/types.rs
  - pkg/uranus/src/chat_voice.rs
  - pkg/uranus/src/chat_voice_bind.rs
---

Chat voice offers two independent modes: **Direct** (audio capture) and **Dictation** (speech-to-text). There is no fallback between modes; each mode's availability is checked independently against the current recipient.

## Hold and permission

Desktop and mobile use press-and-hold. A hold on a `Granted` permission records immediately. A hold that enters `Requesting` (undetermined permission) awaits the prompt; even if the user grants it, that hold does not start recording — the user holds again. Permission is checked for the selected mode.

## Dictation

Recognized text preserves the existing draft and attachments. Desktop dictation inserts into the draft via the Kit input component; mobile appends to the end. Dictation never auto-sends. Linux offers no native dictation backend.

## Desktop commands

The Chat palette exposes **Record voice message** (`yach.chat.voice-record`) and **Read last reply aloud** (`yach.chat.read-aloud`), both Chat-scoped with no default shortcut.

## Capture format and limits

Direct release queues one `audio/wav` attachment: 16 kHz mono PCM16 WAV, bounded to 60 seconds or 4 MiB — exceeding either discards the capture. Recognized text is bounded to 4 MiB on Android and Windows.

## Platform capture and speech

**Desktop** (`pkg/poseidon/src/desktop/bridges/voice/`): `cpal` captures from the default input device; macOS uses `SFSpeechRecognizer` (both microphone and speech authorizations required); Windows uses `SpeechRecognition`. Speech (TTS): Linux uses `speech-dispatcher` over the user-owned Unix socket with finite deadlines and lazy connect; macOS uses `AVSpeechSynthesizer`; Windows uses `SpeechSynthesizer`.

**Mobile**: iOS calls the Swift `YachBridge` framework via FFI; main-thread work is posted, never waited on. Android uses JNI to `YachActivity`; the OS/vendor recognizer is used, and Android's speech service selects non-network voices when available. Both enforce the same 60s/4 MiB limits.

## Captured audio: live-only

Captured audio is in-memory during capture, queue and dispatch. The accepted audio mark carries the MIME type but no payload; reloading an audio-only turn is empty. There is no durable `VoiceAttachment` in session history.

## Admission and generation

Hermes `enqueue_voice` validates MIME (`audio/wav`), non-empty base64, and decoded size ≤ 4 MiB, then checks ready + admitted + current `direct_audio_available` capability; refusal is a typed `VoiceAdmissionRefusal`. Corv dispatch can fail separately with `DiscussError::AudioUnavailable`.

Corv records ready and audio capability in its current worker launch identity and publishes a revision on change. Hermes orders incoming facts by that revision, reserves its own per-session `connection_generation` on reconnect, and rejects stale seed answers; direct audio is marked unknown until a guarded seed confirms it at the current generation.

## Queue

Voice entries are solo in the ordinary queue — dispatched alone, not batched with text. A busy agent defers the entry; a failure drops it without retry or draft restore. There is no aggregate audio budget across entries.

## Pipe binding and omit-default fields

Mobile `Call::Voice` travels through the existing authenticated pipe. The captured conversation instance and session plus the proven host and pipe generation bind release; a stale binding does not send. Three wire fields omit their default value on the wire: `SignalSnapshot.connection` and `SignalUpdate::QueueFinished.voice_submission` omit when `None` (`#[serde(default, skip_serializing_if = "Option::is_none")]`); `QueueEntry.voice` is a `bool` omitted when `false` (`skip_serializing_if = "std::ops::Not::not"`). A `QueueFinished` may arrive before the `Voiced` receipt; the mobile client correlates both via the submission UUID, including when the terminal result precedes the receipt.

## Speech text

Read aloud extracts completed assistant prose only (Markdown parts from complete turns), passed through the shared `hermes::utterances` extractor.

## Known limits

- **Same-generation pre-lag seed**: an earlier in-flight capability seed for the same generation can clear the unknown marker after lag before a new seed arrives. If the seed fails and the marker stays set, only a future successful seed lifts it.
- **Recursive redactor**: clears audio data on any JSON object tagged `type=audio`, regardless of origin.
- **Mobile Stop lost on exit**: tapping Stop and immediately leaving the conversation can lose the Stop. Separately, a native registration gap after the generation check can let stale speech start.

## Usage

1. Open a chat whose recipient supports audio capture or dictation.
2. Press and hold the microphone button to record a Direct message, or switch to Dictation to dictate text. If permission is undetermined, the hold waits for the prompt; grant it, then hold again to record.
3. Release to finish. Direct queues one `audio/wav` attachment; Dictation inserts recognized text into the draft.
4. Open the Chat palette and run **Read last reply aloud** to hear the last assistant reply.
5. If the submission fails, the audio is discarded; record again.

## Related

- [Chat conversations guide](../guides/chat-conversations.md)
- [Chat session lifecycle](chat-session-lifecycle.md)
- [Peer pipe](peer-pipe.md)
- [Chat UI owner rules](../../../pkg/zeus/src/chat/AGENTS.md)
- [Bridge rules](../../../pkg/poseidon/src/desktop/bridges/AGENTS.md)
- [Uranus mobile rules](../../../pkg/uranus/AGENTS.md)
