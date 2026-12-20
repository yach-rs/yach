//! Device-local playback state for one conversation.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::{SpeechEnd, VoiceToken};

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpeechFailure {
    Refused,
    Failed,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SpeechAction {
    Speak { token: VoiceToken, row: String },
    Stop,
    Switch { token: VoiceToken, row: String },
    Unavailable,
}

#[derive(Default)]
pub(crate) struct SpeechPlayback {
    playing: Option<(VoiceToken, String)>,
}

impl SpeechPlayback {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn speaking_row(&self) -> &str {
        self.playing.as_ref().map_or("", |(_, row)| row.as_str())
    }

    pub(crate) fn toggle(&mut self, row: &str, speech_available: bool) -> SpeechAction {
        if !speech_available {
            return SpeechAction::Unavailable;
        }
        if self
            .playing
            .as_ref()
            .is_some_and(|(_, current)| current == row)
        {
            self.playing = None;
            return SpeechAction::Stop;
        }
        let token = VoiceToken(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed));
        let row = row.to_owned();
        let switching = self.playing.replace((token, row.clone())).is_some();
        if switching {
            SpeechAction::Switch { token, row }
        } else {
            SpeechAction::Speak { token, row }
        }
    }

    pub(crate) fn finished(&mut self, token: VoiceToken, end: SpeechEnd) -> Option<(String, SpeechFailure)> {
        if !self
            .playing
            .as_ref()
            .is_some_and(|(current, _)| *current == token)
        {
            return None;
        }
        let (_, row) = self.playing.take()?;
        match end {
            SpeechEnd::Finished | SpeechEnd::Cancelled => None,
            SpeechEnd::Refused => Some((row, SpeechFailure::Refused)),
            SpeechEnd::Failed => Some((row, SpeechFailure::Failed)),
        }
    }

    pub(crate) fn stop_all(&mut self) -> bool {
        self.playing.take().is_some()
    }
}

/// Extracts utterances from a row's prose Text parts only.
pub(crate) fn utterances_for_row(prose_parts: &[&str]) -> Vec<String> {
    hermes::utterances(prose_parts)
}

#[cfg(test)]
mod tests {
    use super::{SpeechAction, SpeechFailure, SpeechPlayback, utterances_for_row};
    use crate::chat_transcript::Part;
    use crate::{SpeechEnd, VoiceToken};

    fn start(playback: &mut SpeechPlayback, row: &str) -> VoiceToken {
        let SpeechAction::Speak { token, row: started } = playback.toggle(row, true) else {
            panic!("expected playback to start")
        };
        assert_eq!(started, row);
        token
    }

    #[test]
    fn playback_requires_an_available_toggle_and_stops_on_same_row() {
        let mut playback = SpeechPlayback::new();
        assert_eq!(playback.speaking_row(), "");
        assert_eq!(playback.toggle("first", false), SpeechAction::Unavailable);
        assert_eq!(playback.speaking_row(), "");
        start(&mut playback, "first");
        assert_eq!(playback.toggle("other", false), SpeechAction::Unavailable);
        assert_eq!(playback.speaking_row(), "first");
        assert_eq!(playback.toggle("first", true), SpeechAction::Stop);
        assert_eq!(playback.speaking_row(), "");
    }

    #[test]
    fn switching_ignores_stale_completion_and_leaving_stops() {
        let mut playback = SpeechPlayback::new();
        let first = start(&mut playback, "first");
        let SpeechAction::Switch { token: second, row } = playback.toggle("second", true) else {
            panic!("expected switch")
        };
        assert_eq!(row, "second");
        assert_ne!(first, second);
        assert_eq!(playback.finished(first, SpeechEnd::Failed), None);
        assert_eq!(playback.speaking_row(), "second");
        assert!(playback.stop_all());
        assert!(!playback.stop_all());
        assert_eq!(playback.finished(second, SpeechEnd::Finished), None);
        assert_eq!(playback.speaking_row(), "");
    }

    #[test]
    fn completion_clears_state_and_reports_failures() {
        for (end, expected) in [
            (SpeechEnd::Finished, None),
            (SpeechEnd::Cancelled, None),
            (SpeechEnd::Refused, Some(SpeechFailure::Refused)),
            (SpeechEnd::Failed, Some(SpeechFailure::Failed)),
        ] {
            let mut playback = SpeechPlayback::new();
            let token = start(&mut playback, "reply");
            assert_eq!(
                playback.finished(token, end),
                expected.map(|failure| ("reply".into(), failure))
            );
            assert_eq!(playback.speaking_row(), "");
        }
    }

    #[test]
    fn mixed_row_speaks_only_prose() {
        let parts = [
            Part::Text("Hello `inline code` world.".into()),
            Part::Code("code".into()),
            Part::Thought("thought".into()),
            Part::Tool {
                id: "tool".into(),
                title: "tool output".into(),
                location: None,
                detail: Some("output".into()),
                status: None,
                delegation: false,
            },
            Part::Resource("resource".into()),
            Part::Text("Final words.".into()),
        ];
        let prose: Vec<_> = parts
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(utterances_for_row(&prose), ["Hello world.", "Final words."]);
        assert!(utterances_for_row(&["`inline`", "```\ncode\n``` "]).is_empty());
        assert!(utterances_for_row(&[]).is_empty());
    }
}
