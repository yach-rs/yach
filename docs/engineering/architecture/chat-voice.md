---
title: Chat Voice Architecture
type: architecture
updated: 2026-12-20
references:
  - pkg/zeus/src/chat/composer/voice.rs
  - pkg/zeus/src/chat/voice_service.rs
  - pkg/zeus/src/chat/commands.rs
  - pkg/poseidon/src/desktop/bridges/voice/
  - pkg/poseidon/src/mobile/voice/
  - pkg/hermes/src/discuss/queue.rs
  - pkg/hermes/src/discuss/manager.rs
  - pkg/hermes/src/pipe/types.rs
  - pkg/uranus/src/chat_voice.rs
  - pkg/uranus/src/chat_voice_bind.rs
---

Chat voice lets users record audio messages (Direct) or dictate text (Dictation) into the composer. Each mode has independent permissions, platform-specific capture, and a dedicated queue path. Voice is separate from text drafts; there is no fallback between modes.

## Hold and permission

Desktop and mobile use press-and-hold: press starts, release finishes and sends (Direct) or inserts (Dictation). The `VoiceRecord` command (`yach.chat.voice-record`) is Chat-scoped with no default shortcut; users bind it manually.

The hold state is `Idle → Requesting → Recording → Finishing`. When permission is `Denied`, the hold ends immediately without entering `Recording`. When `Undetermined`, the hold enters `Requesting` and awaits the permission prompt; only after it resolves to `Granted` does recording begin. A `Requesting` hold survives blur; `Recording` and `Finishing` holds are discarded on blur.

Direct is offered by default when both modes are available. The mode selector switches between offered modes only when idle; there is no mid-hold fallback. Each mode's availability is checked independently: Direct requires the agent to accept audio (`direct_audio_available()`), Dictation requires the platform's dictation service.

## Dictation insertion

Desktop dictation inserts recognized text into the draft via `input.replace(text, window, cx)`. The exact insertion point depends on the input component's current selection or caret; the implementation is in the Kit input component, not the voice code.

Mobile dictation appends recognized text to the end of the draft via string concatenation.

## Platform capture

### Desktop

**Capture** (Direct mode):
- Linux/macOS/Windows: `cpal` captures from the default input device. The worker thread owns the stream; the UI sends commands through a channel. Audio is encoded as PCM WAV at 16 kHz mono, bounded to 60 seconds or 4 MiB.

**Dictation**:
- Linux: No native dictation backend. Dictation mode is not offered.
- macOS: `SFSpeechRecognizer`. Requires both `NSMicrophoneUsageDescription` and `NSSpeechRecognitionUsageDescription` in `Info.plist`; both authorizations (microphone + speech) must be granted.
- Windows: `SpeechRecognition` (Windows.Media). Permission is queried via the system dialog. Recognized text is bounded to 4 MiB.

**Speech (TTS)**:
- Linux: `speech-dispatcher` client over the user's local Unix socket (`$XDG_RUNTIME_DIR/speech-dispatcher/speechd.sock`). Lazy connect: the socket is opened when speech is first requested. Replies and playback have finite deadlines; the connection is closed after each utterance. Availability is `false` if the socket is missing, not owned by the user, or the worker exits.
- macOS: `AVSpeechSynthesizer`. Requires installed voices; queries `AVSpeechSynthesisVoice.speechVoices` at construction.
- Windows: `SpeechSynthesizer` (Windows.Media.SpeechSynthesis). Installed voices are queried at construction; if none are installed, the service is unavailable.

### Mobile

**iOS** (`pkg/poseidon/src/mobile/voice/ios.rs`): Calls Swift framework (`YachBridge`) via FFI. Platform main-thread work is posted and never waited on; permission requests, capture finalization, and speech wait only on their calling worker.

**Android** (`pkg/poseidon/src/mobile/voice/android.rs`): JNI calls to `YachActivity` methods. The recognizer is OS/vendor-provided; Yach does not guarantee an embedded engine. Android's SPEECH service selects non-network voices when available (implementation in the Android Java/Kotlin layer, not in this Rust code).

Both platforms enforce 60 seconds and 4 MiB for capture and dictation, returning `Limit` and emitting `LimitReached` on a bound. Speech is device-local only.

## Captured audio: live-only

Captured audio is in-memory during capture, queue, and dispatch. It is never archived or persisted. The queue holds a `VoiceAttachment` with base64-encoded WAV and MIME type (`audio/wav`) only for the duration of dispatch. A failed or timed-out dispatch discards the audio. Reloading a turn yields an empty transcript; there is no durable `VoiceAttachment` in the session history.

## Corv and Hermes: launch identity vs connection generation

**Corv** (the Discuss bus) owns the worker launch identity and revision. A worker's generation identifies its lifecycle; a change means the worker restarted.

**Hermes** (the desktop/mobile bridge) tracks a local `connection_generation` per session, which may differ from Corv's generation. Hermes resyncs when its generation diverges from Corv's. Voice submissions are bound to Hermes's generation; if it changes, in-flight submissions are stale.

**Admission refusal**: Hermes's `enqueue_voice` returns `VoiceAdmissionRefusal` (e.g., `Unavailable`, `NotReady`, `NotAdmitted`) before the submission reaches Corv. Corv's dispatch can fail with `DiscussError::AudioUnavailable` if the agent does not accept audio. These are separate failure points: Hermes refuses at admission, Corv refuses at dispatch.

## Solo queue, no retry, no restore

Voice entries are enqueued via `enqueue_voice(attachment, submission)`, which creates a queue entry with `voice: Some(attachment)` and no text. The queue's `begin` method claims voice entries one at a time; a claimed voice is dispatched alone, not batched with text drafts.

**Busy defer**: If the agent is busy, `defer_for_busy_turn` releases the claim; the next `begin` retries the same voice entry. A `QueueOutcome::Deferred` is published.

**No retry**: A failed voice submission is removed from the queue with `VoiceOutcome::Failed`. The user must record again.

**No draft restore**: Voice entries are not persisted across restarts. The queue is in-memory; a restart clears it.

**No aggregate budget**: Each voice entry is limited individually (60s, 4 MiB). There is no aggregate limit across multiple entries.

## Peer pipe: omit-default fields

The pipe's `Call::Voice` variant omits default fields (e.g., `submission: None` is absent, not `null`). The `#[serde(default)]` attribute on wire types allows parsing when fields are absent. Snapshot connections, row voice metadata, and `QueueFinished.voice_submission` use this pattern; there is no claim of backward compatibility with readers that expect the old format when fields are populated.

A `QueueFinished` event may arrive before the `Voiced` receipt. The mobile client correlates them via the submission UUID. If the receipt never arrives, the buffered result is discarded.

## Known limits

**Same-generation pre-lag seed**: A voice submission sent before a worker restart may arrive at the new worker. The new worker's queue does not know about the submission; `admit_submission` fails, and the submission is treated as a duplicate. Corv may still refuse the dispatch if the agent does not support audio, even if the capability was advertised earlier.

**Failed reseed**: A failed seed can keep the resync flag set until a later successful seed completes.

**Recursive redactor**: The transcript's redaction logic clears audio data when any JSON object tagged `type=audio` is encountered, regardless of whether it is a voice message or a tool's audio output.

**Mobile Stop lost on navigation**: When the user taps Stop and immediately navigates away, the Stop command may be lost. Separately, a native registration gap can allow an older reply to start playback despite a Stop or switch command. The desktop UI tracks the speaking turn and token separately from the native service to mitigate this.

## Usage

1. Open a chat with an agent that accepts audio (the voice button appears in the composer).
2. Press and hold the microphone button to start recording. If permission is undetermined, the hold waits for the permission prompt.
3. Release to finish. Direct mode sends the audio; Dictation mode inserts recognized text into the draft.
4. If the agent is busy, the submission is deferred and retried when the agent is free.
5. If the submission fails, the audio is discarded; record again to retry.

## Related

- [Chat conversations guide](../guides/chat-conversations.md)
- [Chat session lifecycle](chat-session-lifecycle.md)
- [Peer pipe](peer-pipe.md)
- [Chat UI owner rules](../../../pkg/zeus/src/chat/AGENTS.md)
- [Bridge rules](../../../pkg/poseidon/src/desktop/bridges/AGENTS.md)
- [Uranus mobile rules](../../../pkg/uranus/AGENTS.md)
