---
title: Chat Voice Architecture
type: architecture
updated: 2026-12-20
references:
  - pkg/zeus/src/chat/composer/voice.rs
  - pkg/zeus/src/chat/voice_service.rs
  - pkg/poseidon/src/desktop/bridges/voice/
  - pkg/hermes/src/discuss/queue.rs
  - pkg/hermes/src/discuss/manager.rs
  - pkg/hermes/src/pipe/types.rs
  - pkg/uranus/src/chat_voice.rs
  - pkg/uranus/src/chat_voice_bind.rs
---

Chat voice lets users record audio messages or dictate text into the composer. Two modes: Direct (audio sent to agent) and Dictation (recognized text inserted into draft). Each mode has independent permissions, platform-specific capture backends, and a dedicated queue path that separates voice from text drafts.

## Hold and keyboard

Desktop and mobile both use press-and-hold: press starts recording or dictation, release finishes and sends (Direct) or inserts (Dictation). Desktop also binds the `VoiceRecord` command (`yach.chat.voice-record`) to a keyboard shortcut. A hold in `Requesting` state (permission prompt visible) cannot be finished by release; release during request cancels the hold.

The hold state machine is `Idle → Requesting → Recording → Finishing`. Each transition is gated by permission state (`Granted`, `Denied`, `Undetermined`), availability (mode must be offered for the current recipient), and readiness (composer must not be read-only, disconnected, or failed). A `Requesting` hold survives blur; a `Recording` or `Finishing` hold is discarded on blur to prevent stale submissions.

## Permission-only hold

Start is refused when permission is `Denied`. When `Undetermined`, the hold enters `Requesting` and awaits the platform's permission prompt. Only after the callback resolves to `Granted` does recording begin. There is no fallback from Direct to Dictation or vice versa; if the chosen mode's permission is denied or unavailable, the hold ends with an error label.

Platform permissions are independent:
- **Direct (capture)**: microphone permission.
- **Dictation**: OS dictation permission (Windows, macOS); no separate dictation permission on Linux (no native dictation backend).

Permissions are queried without requesting via `permission()`; requesting is async and reports the result with the originating `VoiceToken`.

## Direct vs insert, no fallback

**Direct mode** records audio, encodes it as WAV, and sends it through the voice queue path. The agent receives the audio; it is not transcribed or inserted into the draft.

**Dictation mode** records audio, the OS dictation service returns recognized text, and the text is inserted into the draft:
- **Desktop**: `input.replace(text, window, cx)` inserts at the caret position (or replaces the current selection). The draft is never appended to; it is edited in place.
- **Mobile (Uranus)**: recognized text is appended to the end of the draft via string concat (`[draft.as_str(), text.as_str()].concat()`).

There is no fallback between modes. If Direct is unavailable, the user must manually switch to Dictation (or vice versa) via the mode selector. A mode that is not offered for the current recipient (e.g., Direct not supported by the agent) cannot be started.

## Platform capture matrix

### Linux

- **Capture**: `cpal` (Cross-Platform Audio Library) captures from the default input device. The worker thread owns the stream; the UI thread sends commands (`Start`, `Finish`, `Cancel`) through a channel.
- **Dictation**: No native dictation backend. `VoiceServices.dictation` is `None`. Dictation mode is not offered.
- **Speech (TTS)**: `speech-dispatcher` client over the user's local Unix socket (`$XDG_RUNTIME_DIR/speech-dispatcher/speechd.sock`). Lazy connect: the socket is opened only when speech is first requested. Replies time out (2s default); playback times out (60s base + 1s per char). The connection is closed after each utterance; the next speak reconnects. Availability is `false` if the socket is missing, not owned by the user, or the worker exits.

### Windows

- **Capture**: `cpal` (same worker model as Linux).
- **Dictation**: `SpeechRecognition` (Windows.Media.SpeechRecognition). The dictation service counts recognized text; the bound callback receives the final result. Permission is queried via the system dialog.
- **Speech (TTS)**: `SpeechSynthesizer` (Windows.Media.SpeechSynthesis). Installed voices are queried at construction; if none are installed, the service is unavailable.

### macOS

- **Capture**: `cpal`. Requires `NSMicrophoneUsageDescription` in the app's `Info.plist`; if missing, capture is unavailable. Permission uses `AVCaptureDevice.authorizationStatusForMediaType` and `requestAccessForMediaType`.
- **Dictation**: `SFSpeechRecognizer` (Speech framework). Requires `NSSpeechRecognitionUsageDescription`; if missing, dictation is unavailable. Permission uses `SFSpeechRecognizer.authorizationStatus` and `requestAuthorization`.
- **Speech (TTS)**: `AVSpeechSynthesizer`. Requires installed voices; queries `AVSpeechSynthesisVoice.speechVoices` at construction.

### Android

- **Capture**: Native implementation in `packaging/linux/android/` (not in this repository; see Poseidon mobile rules). Uses the platform's audio recording API.
- **Dictation**: Embedded recognition service (platform-specific). The bound callback receives recognized text.
- **Speech (TTS)**: Native TTS service (platform-specific).

## Common capture: WAV, limits, no archive

Both desktop and mobile capture produce PCM audio at 16 kHz, mono, encoded as WAV. The capture is bounded:
- **Time limit**: 60 seconds.
- **Size limit**: 4 MiB of decoded audio (≈ 4 MiB of WAV data after encoding).

When a limit is hit, the recording is discarded and the hold enters `Idle` with a `VOICE_LIMIT_REACHED` error. The audio is never archived or persisted; it is live-only. The only durable mark is the `VoiceAttachment` in the queue, which carries the base64-encoded WAV and its MIME type (`audio/wav`).

## Corv worker launch identity and revision

Hermes's `DiscussBridge` owns the `PendingTurnQueue`, which holds voice entries separately from text drafts. Each voice entry is a `VoiceAttachment` with an optional `submission: Option<Uuid>` identity. The queue's `admit_submission` method ensures one submission is admitted once; duplicates (same UUID) are rejected.

Corv's `DiscussSessionId` identifies the session; the `connection_generation` (from `SessionSnapshot`) identifies the current worker launch. A voice submission is bound to a specific generation and host binding (see peer pipe below). If the generation changes (worker restarts), in-flight submissions are stale and must be discarded.

Hermes does not expose a "worker identity" separate from the generation; the generation is the revision marker. There is no explicit "seed" or "lag" field in the voice path; the generation bound ensures submissions are matched to the correct worker lifecycle.

## Typed AudioUnavailable

When the agent does not accept audio (the session's `direct_audio_available()` returns `false`), Hermes's `enqueue_voice` returns `VoiceAdmissionRefusal::Unavailable`. The bridge maps this to `corv::DiscussError::AudioUnavailable`, which Zeus surfaces as `VOICE_REFUSED_UNAVAILABLE` ("This agent doesn't accept voice messages.").

The refusal is typed, not string-matched. The queue's `is_audio_refusal` helper matches `BridgeError::Discuss(DiscussError::AudioUnavailable { .. })` and maps it to `VoiceFailure::Unsupported`.

## Dedicated solo queue, admission, no draft restore, no retry

Voice entries are enqueued via `enqueue_voice(attachment, submission)`, which creates a queue entry with `voice: Some(attachment)` and no text. The queue's `begin` method claims voice entries one at a time (not batched with text drafts). A claimed voice entry is dispatched alone; it does not merge with adjacent text drafts.

**No draft restore**: Voice entries are not persisted across restarts. The queue is in-memory; a restart clears it. Text drafts are restored via `resubmit`, but voice entries are not.

**No retry**: A failed voice submission (e.g., timeout, network error) is removed from the queue with a `VoiceOutcome::Failed` outcome. There is no automatic retry; the user must record again.

**Busy defer**: If the agent is busy (a prior turn is active), the voice submission is deferred. The queue's `defer_for_busy_turn` method releases the claim and waits; the next `begin` will retry the same voice entry. A `QueueOutcome::Deferred` is published, and the queue publishes a `QueueEvent::Finished` with that outcome.

**Per-record limit, not aggregate**: Each voice entry is limited individually (60s, 4 MiB). There is no aggregate limit across multiple voice entries in the queue.

## Peer pipe: separate Voice, proven host + generation bound

The peer pipe (mobile ↔ desktop) uses a separate `Call::Voice` variant, distinct from `Call::Enqueue`. The call carries:
- `session: DiscussSessionId`
- `attachment: VoiceAttachment`
- `submission: Option<Uuid>`

The call is bound to a specific `HostBinding` (host ID + generation). The mobile client's `request_bound` method enforces the bound; if the generation changes, the call is rejected with `CallError::StaleGeneration`.

**Metadata by submission UUID**: The submission UUID is used to correlate the voice call with its queue outcome. The queue's `admit_submission` method records the UUID; the pipe's `host_feeds` module publishes `QueueFinished` events with `voice_submission: Option<Uuid>`. The mobile client matches the UUID to determine if the submission was accepted, deferred, or failed.

**Early result buffering**: A `QueueFinished` event may arrive before the `Voiced` receipt (the call's reply). The mobile client buffers early results in `early_finished: HashMap<Uuid, QueueResult>` and correlates them when the receipt arrives. If the receipt never arrives (e.g., network loss), the buffered result is discarded.

**Omit default fields**: The pipe's `Call::Voice` variant omits default fields (e.g., `submission: None` is serialized as absent, not `null`). The `#[serde(default)]` attribute on the `submission` field allows old readers to parse new messages; however, when fields are populated, there is no claim of backward compatibility with readers that expect the old format.

## Prose-only explicit TTS

Speech playback (text-to-speech) is prose-only: it reads assistant text replies aloud. The user taps a "Read aloud" button on a specific turn; the turn's prose parts (text blocks, not tool calls or images) are extracted and spoken.

Mobile's `SpeechPlayback` tracks which row is currently speaking; tapping another row switches playback. The speech generation is a separate atomic counter (`speech_generation`); a change increments it, and in-flight speech checks the generation before starting. If the generation has changed, the speech is cancelled.

Desktop's `VoiceSpeech` trait is simpler: `speak(token, utterances, done)` and `stop()`. There is no row-level tracking; the UI controls which turn to speak.

## Known current behavior

### Mobile: Stop dropped on exit

When the mobile app exits (backgrounds or closes), the `Stop` command to the native speech service may be dropped. The native registration window (the time during which the speech service is active) may retain residual state. This is a known limitation; the mobile client increments `speech_generation` to invalidate in-flight speech, but the native service may not have received the stop.

### Pre-lag in-flight seed can lift unknown

A voice submission sent before a worker restart (generation change) may arrive at the new worker. The new worker's queue does not know about the submission; the `admit_submission` check fails, and the submission is treated as a duplicate. The mobile client receives a `VoiceRefused` receipt, but the audio was already sent. This is a known race; the user must record again.

### Failed seed waits for lifecycle

A voice submission that fails (e.g., network timeout) waits for the queue's lifecycle event (`QueueFinished` with `VoiceOutcome::Failed`). If the event is delayed (e.g., the worker is busy), the mobile client shows a pending state. There is no timeout on the mobile side; it waits for the host's event.

### Broad JSON redaction clears data on any type=audio

The transcript's redaction logic clears audio data when any `ContentBlock::Audio` is encountered, regardless of whether it is a voice message or a tool's audio output. This is a broad redaction; it does not distinguish between user-submitted voice and agent-generated audio.

## Dependencies

- **Corv**: `aves-corv = "=0.49.0"` (exact version, workspace dependency).
- **aves-utils**: `"=0.48.0"` (exact version, workspace dependency).
- **cpal**: Cross-platform audio capture (Linux, Windows, macOS).
- **Platform speech APIs**: Windows Media Speech, macOS AVFoundation/Speech, Linux speech-dispatcher, Android/iOS native services.

## Usage example

```rust
// Desktop: start a Direct voice hold
let services = VoiceServices::global(cx);
let permission = services.capture.as_ref().map(|c| c.permission());
let token = VoiceToken(1);
services.capture.as_ref().unwrap().start(token, on_limit);

// Finish and send
services.capture.as_ref().unwrap().finish(token, |token, outcome| {
    if let CaptureOutcome::Wav(bytes) = outcome {
        let attachment = VoiceAttachment {
            mime_type: "audio/wav".into(),
            data: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes),
        };
        bridge.enqueue_voice(session, Some(Uuid::new_v4()), attachment);
    }
});
```

```rust
// Mobile: press-and-hold
window.on_chat_voice_press(move || voice_press(&app));
window.on_chat_voice_release(move || voice_release(&app));

// Dictation appends to draft
DictationCompletion::Insert(text) => {
    let draft = app.get_chat_draft();
    app.set_chat_draft([draft.as_str(), text.as_str()].concat().into());
}
```

## Related

- [Chat conversations guide](../guides/chat-conversations.md)
- [Chat session lifecycle](chat-session-lifecycle.md)
- [Peer pipe](peer-pipe.md)
- [Chat UI owner rules](../../../pkg/zeus/src/chat/AGENTS.md)
- [Bridge rules](../../../pkg/poseidon/src/desktop/bridges/AGENTS.md)
- [Uranus mobile rules](../../../pkg/uranus/AGENTS.md)
