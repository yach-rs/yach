# Bridges — Desktop Notifications and Voice

- This bridge owns desktop notifications and voice services, not Discuss delivery. The GPUI-free Discuss bridge lives in `pkg/hermes/src/discuss/`.
- **Notifications**: route Flow, Ticket and Gate broadcasts and Discuss requests through the user's settings and the notification catalog. Do not invent email/RSS events or log notification contents.
- **Voice** (`voice/`): owns platform-specific audio capture, dictation, and speech synthesis. `voice/mod.rs` constructs `VoiceServices` with platform backends (cpal capture, macOS/Windows dictation, speech-dispatcher/AVSpeech/SpeechSynthesizer TTS). `voice/capture.rs` owns the cpal worker thread and WAV encoding. Keep notification and voice receivers alive through backend shutdown; stop owned tasks afterward. Native work uses the existing Tokio runtime.
- Preserve typed local failures and the common `YachError` boundary. Tests must not invoke real notifications, providers, keyrings, or user data.
- Each crate owns its text catalog; notification routes live in `pkg/zeus/src/notification_catalog.rs` and their text in Zeus labels.

Follow [root rules](../../../../../AGENTS.md) and [test standards](../../../../../docs/engineering/standards/tests.md).
