# Bridges — Desktop Notifications

- This bridge owns desktop notifications, not Discuss delivery. The GPUI-free Discuss bridge lives in `pkg/hermes/src/discuss/`.
- Keep notification receivers alive through backend shutdown; stop owned tasks afterward. Native work uses the existing Tokio runtime.
- Notifications route Flow, Ticket and Gate broadcasts and Discuss requests through the user's settings and the notification catalog. Do not invent email/RSS events or log notification contents.
- Preserve typed local failures and the common `YachError` boundary. Tests must not invoke real notifications, providers, keyrings, or user data.
- Each crate owns its text catalog; notification routes live in `pkg/zeus/src/notification_catalog.rs` and their text in Zeus labels.
- **Voice assembly** (`voice/`): constructs `VoiceServices` with platform backends — `voice/mod.rs` dispatches per-target, `voice/capture.rs` owns the cpal worker and WAV encoding, `voice/macos.rs` owns `MacDictation`/`MacSpeech`, `voice/windows.rs` owns `WindowsDictation`/`WindowsSpeech`, `voice/speech_linux.rs` owns `SpeechDispatcher`. Desktop voice ownership is in [chat voice architecture](../../../../../docs/engineering/architecture/chat-voice.md).

Follow [root rules](../../../../../AGENTS.md) and [test standards](../../../../../docs/engineering/standards/tests.md).
