//! Shared allowance semantics. Charts and chat tooltips require complete windows;
//! allocation responses deliberately retain partially measured windows as well.

use chrono::{DateTime, FixedOffset};
use corv::{DiscussAllowanceProjection, DiscussAllowanceWindow, DiscussAllowanceWindows};

/// Resolve the user's display allowance, not credential identity or agent authorization.
/// Direct harnesses own their quota even when they offer another vendor's models.
fn session_provider<'a>(
    entries: &'a [DiscussAllowanceProjection],
    harness: &'a str,
    model: Option<&'a str>,
) -> Option<&'a str> {
    if !matches!(harness, "opencode" | "goose")
        && entries
            .iter()
            .any(|entry| entry.display_provider == harness)
    {
        return Some(harness);
    }
    let (provider, _) = model?.split_once(['/', ':'])?;
    let provider = match provider {
        "claude-agent" => "claude",
        "google-ai-plan" => "google",
        "" => return None,
        other => other,
    };
    if let Some(entry) = entries.iter().find(|entry| entry.provider == provider) {
        return Some(&entry.display_provider);
    }
    let mut matches = entries
        .iter()
        .filter(|entry| entry.api_provider.as_deref() == Some(provider));
    let first = matches.next()?.display_provider.as_str();
    matches
        .all(|entry| entry.display_provider == first)
        .then_some(first)
}

fn applies_to_model(provider: &str, model: Option<&str>, key: WindowKey<'_>) -> bool {
    let WindowKey::ExtraId(id) = key else { return true };
    let model = model
        .unwrap_or_default()
        .rsplit(['/', ':'])
        .next()
        .unwrap_or_default();
    match provider {
        "antigravity" if id.starts_with("gemini-") => model.starts_with("gemini"),
        "antigravity" if id.starts_with("3p-") => model.starts_with("claude") || model.starts_with("gpt"),
        "claude" if id.eq_ignore_ascii_case("fable") => model.contains("fable"),
        _ => true,
    }
}

/// Only show fresh, unambiguous single-account readings for the selected model.
pub fn session_windows<'a>(
    entries: &'a [DiscussAllowanceProjection],
    harness: &str,
    model: Option<&str>,
    now_ms: i64,
) -> Vec<RenderableWindow<'a>> {
    let Some(provider) = session_provider(entries, harness, model) else {
        return Vec::new();
    };
    let mut latest: Option<(i64, &DiscussAllowanceProjection)> = None;
    for entry in entries {
        if entry.display_provider != provider || unavailable(entry) {
            continue;
        }
        let Some(at) = entry
            .fetched_at
            .as_deref()
            .and_then(parse_time)
            .map(|at| at.timestamp_millis())
        else {
            continue;
        };
        if now_ms.saturating_sub(at) > 86_400_000 {
            continue;
        }
        if let Some((previous, current)) = latest {
            if current.account != entry.account {
                return Vec::new();
            }
            if previous >= at {
                continue;
            }
        }
        latest = Some((at, entry));
    }
    let Some((_, entry)) = latest else { return Vec::new() };
    let mut windows = renderable_windows(entry, now_ms);
    windows.retain(|window| applies_to_model(&entry.provider, model, window.entry.key));
    windows
}

/// Stable identity for matching a window across observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKey<'a> {
    Primary,
    Secondary,
    Tertiary,
    ExtraId(&'a str),
    ExtraTitle(&'a str),
    ExtraUnknown,
}

/// Position in the provider's window listing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowSlot {
    Primary,
    Secondary,
    Tertiary,
    Extra,
}

/// A window and its provider-supplied identity.
#[derive(Clone, Copy)]
pub struct WindowEntry<'a> {
    pub key: WindowKey<'a>,
    pub slot: WindowSlot,
    pub kind: Option<&'a str>,
    pub title: Option<&'a str>,
    pub window: &'a DiscussAllowanceWindow,
}

impl WindowEntry<'_> {
    /// A non-localized name suitable for machine responses.
    pub fn machine_name(&self) -> String {
        self.title
            .or(self.kind)
            .unwrap_or(match self.slot {
                WindowSlot::Primary => "primary",
                WindowSlot::Secondary => "secondary",
                WindowSlot::Tertiary => "tertiary",
                WindowSlot::Extra => "extra",
            })
            .to_owned()
    }
}

/// List observed windows in provider order.
pub fn window_list(windows: &DiscussAllowanceWindows) -> Vec<WindowEntry<'_>> {
    let mut result = Vec::new();
    for (key, slot, window) in [
        (WindowKey::Primary, WindowSlot::Primary, &windows.primary),
        (WindowKey::Secondary, WindowSlot::Secondary, &windows.secondary),
        (WindowKey::Tertiary, WindowSlot::Tertiary, &windows.tertiary),
    ] {
        if let Some(window) = window {
            result.push(WindowEntry {
                key,
                slot,
                kind: window.window_kind.as_deref(),
                title: None,
                window,
            });
        }
    }
    for extra in windows.extra_rate_windows.iter().flatten() {
        if let Some(window) = &extra.window {
            let key = match (extra.id.as_deref(), extra.title.as_deref()) {
                (Some(id), _) => WindowKey::ExtraId(id),
                (None, Some(title)) => WindowKey::ExtraTitle(title),
                (None, None) => WindowKey::ExtraUnknown,
            };
            result.push(WindowEntry {
                key,
                slot: WindowSlot::Extra,
                kind: window.window_kind.as_deref(),
                title: extra.title.as_deref(),
                window,
            });
        }
    }
    result
}

/// Find the matching window in another observation.
pub fn find_window<'a>(windows: &'a DiscussAllowanceWindows, key: WindowKey<'_>) -> Option<&'a DiscussAllowanceWindow> {
    match key {
        WindowKey::Primary => windows.primary.as_ref(),
        WindowKey::Secondary => windows.secondary.as_ref(),
        WindowKey::Tertiary => windows.tertiary.as_ref(),
        WindowKey::ExtraId(id) => windows
            .extra_rate_windows
            .as_ref()?
            .iter()
            .find(|extra| extra.id.as_deref() == Some(id))?
            .window
            .as_ref(),
        WindowKey::ExtraTitle(title) => windows
            .extra_rate_windows
            .as_ref()?
            .iter()
            .find(|extra| extra.title.as_deref() == Some(title))?
            .window
            .as_ref(),
        WindowKey::ExtraUnknown => None,
    }
}

/// Whether the provider reported an error for this observation.
pub fn unavailable(entry: &DiscussAllowanceProjection) -> bool {
    entry.error.is_some() || entry.error_class.is_some()
}

/// Parse the provider's RFC 3339 timestamp.
pub fn parse_time(value: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(value).ok()
}

/// Measured and projected use over a window.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    pub start_ms: i64,
    pub reset_ms: i64,
    pub elapsed: f64,
    pub used: f64,
    pub projected: f64,
}

/// Semantic pace classification independent of presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaceTone {
    Success,
    Warning,
    Cold,
}

impl Pace {
    /// Calculate pace only for a complete, usable measurement.
    pub fn new(window: &DiscussAllowanceWindow, now_ms: i64) -> Option<Self> {
        if !window.used_percent.is_finite() {
            return None;
        }
        let reset_ms = parse_time(window.resets_at.as_deref()?)?.timestamp_millis();
        let duration = window
            .window_minutes?
            .checked_mul(60_000)
            .filter(|value| *value > 0)?;
        let start_ms = reset_ms.checked_sub(duration)?;
        let now = now_ms.clamp(start_ms, reset_ms);
        let elapsed = (now - start_ms) as f64 / duration as f64;
        let used = window.used_percent.clamp(0.0, 100.0);
        let projected = if elapsed > 0.0 { used / elapsed } else { 0.0 };
        Some(Self {
            start_ms,
            reset_ms,
            elapsed,
            used,
            projected,
        })
    }

    /// Percentage used at an even pace.
    pub fn even_pace_percent(&self) -> f64 {
        self.elapsed * 100.0
    }

    /// Clamped position within the window.
    pub fn x(&self, at_ms: i64) -> f32 {
        ((at_ms as f64 - self.start_ms as f64) / (self.reset_ms as f64 - self.start_ms as f64)).clamp(0.0, 1.0) as f32
    }

    /// Classify projections after the first tenth of the window.
    pub fn tone(&self) -> PaceTone {
        if self.elapsed < 0.1 {
            PaceTone::Success
        } else if self.projected > 100.0 {
            PaceTone::Warning
        } else if self.projected < 50.0 {
            PaceTone::Cold
        } else {
            PaceTone::Success
        }
    }
}

/// A complete window ready for charting.
pub struct RenderableWindow<'a> {
    pub entry: WindowEntry<'a>,
    pub minutes: i64,
    pub pace: Pace,
}

/// Complete windows ordered by duration, preserving ties in provider order.
pub fn renderable_windows(entry: &DiscussAllowanceProjection, now_ms: i64) -> Vec<RenderableWindow<'_>> {
    let mut result: Vec<_> = entry
        .windows
        .iter()
        .flat_map(window_list)
        .filter_map(|entry| {
            Some(RenderableWindow {
                minutes: entry.window.window_minutes?,
                pace: Pace::new(entry.window, now_ms)?,
                entry,
            })
        })
        .collect();
    result.sort_by_key(|window| window.minutes);
    result
}

/// Observed windows with at least one measured field, including partial ones.
pub fn response_windows(entry: &DiscussAllowanceProjection) -> Vec<WindowEntry<'_>> {
    entry
        .windows
        .iter()
        .flat_map(window_list)
        .filter(|entry| {
            let window = entry.window;
            window.used_percent.is_finite()
                || window.window_minutes.is_some()
                || window.resets_at.as_deref().and_then(parse_time).is_some()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        Pace, PaceTone, WindowKey, applies_to_model, renderable_windows, response_windows, session_provider,
        session_windows,
    };
    use corv::{
        DiscussAllowanceExtraWindow, DiscussAllowanceProjection, DiscussAllowanceWindow, DiscussAllowanceWindows,
    };

    fn window(used: f64, minutes: Option<i64>, reset: Option<&str>) -> DiscussAllowanceWindow {
        DiscussAllowanceWindow {
            used_percent: used,
            raw_used_percent: None,
            resets_at: reset.map(str::to_owned),
            window_minutes: minutes,
            window_kind: None,
            used_count: None,
            total_count: None,
        }
    }

    fn projection(windows: DiscussAllowanceWindows) -> DiscussAllowanceProjection {
        DiscussAllowanceProjection {
            provider: "test".into(),
            display_provider: "test".into(),
            api_provider: None,
            account: None,
            account_info: None,
            fetched_at: None,
            stale: None,
            error: None,
            error_class: None,
            windows: Some(windows),
            pools: None,
            saved_resets: None,
        }
    }

    #[test]
    fn antigravity_only_shows_the_selected_model_pool() {
        let gemini = WindowKey::ExtraId("gemini-5h");
        let third_party = WindowKey::ExtraId("3p-weekly");
        assert!(applies_to_model("antigravity", Some("gemini-4-neon"), gemini));
        assert!(!applies_to_model("antigravity", Some("gemini-4-neon"), third_party));
        assert!(applies_to_model("antigravity", Some("claude-opus"), third_party));
        assert!(!applies_to_model("antigravity", Some("claude-opus"), gemini));
    }

    fn weekly_reading(source: &str, display: &str, api: &str) -> DiscussAllowanceProjection {
        let mut entry = projection(DiscussAllowanceWindows {
            primary: Some(window(1.0, Some(10080), Some("2026-12-21T22:30:57Z"))),
            secondary: None,
            tertiary: None,
            extra_rate_windows: None,
        });
        entry.provider = source.into();
        entry.display_provider = display.into();
        entry.api_provider = Some(api.into());
        entry.fetched_at = Some("2026-12-15T11:11:02Z".into());
        entry
    }

    #[test]
    fn grok_uses_the_shared_fallback_when_its_direct_read_fails() {
        let mut grok = weekly_reading("grok", "grok-build", "xai");
        grok.error_class = Some("credential_unusable".into());
        grok.windows = None;
        let entries = [grok, weekly_reading("cursor", "grok-build", "xai")];
        let now = super::parse_time("2026-12-15T11:12:00Z")
            .unwrap()
            .timestamp_millis();
        assert_eq!(session_windows(&entries, "grok-build", Some("grok-4.7"), now).len(), 1);
        assert_eq!(
            session_windows(&entries, "opencode", Some("xai/grok-4.7"), now).len(),
            1
        );
    }

    #[test]
    fn direct_harness_takes_precedence_over_model_vendor() {
        let entries = [
            weekly_reading("antigravity", "antigravity-acp", "google"),
            weekly_reading("codex", "codex-acp", "openai"),
        ];
        assert_eq!(
            session_provider(&entries, "antigravity-acp", Some("openai/gpt-5")),
            Some("antigravity-acp")
        );
    }

    #[test]
    fn routed_sessions_follow_model_changes_without_guessing_accounts() {
        let entry = weekly_reading("codex", "codex-acp", "openai");
        let now = super::parse_time("2026-12-15T11:12:00Z")
            .unwrap()
            .timestamp_millis();
        let mut entries = vec![entry];
        let model = Some("openai/gpt-6.3-astra");
        assert_eq!(session_windows(&entries, "opencode", model, now).len(), 1);
        assert_eq!(session_windows(&entries, "goose", model, now).len(), 1);
        assert!(session_windows(&entries, "opencode", Some("claude-agent/opus"), now).is_empty());
        assert!(session_windows(&entries, "opencode", model, now + 86_400_000).is_empty());
        let mut other = entries[0].clone();
        other.account = Some("other".into());
        entries.push(other);
        assert!(session_windows(&entries, "opencode", model, now).is_empty());
    }

    #[test]
    fn google_ai_plan_resolves_to_gemini_allowance_windows() {
        let reset = Some("2026-12-26T16:31:31Z");
        let mut antigravity = projection(DiscussAllowanceWindows {
            primary: None,
            secondary: None,
            tertiary: None,
            extra_rate_windows: Some(vec![
                DiscussAllowanceExtraWindow {
                    title: Some("Gemini Models weekly".into()),
                    id: Some("gemini-weekly".into()),
                    window: Some(window(10.0, Some(10080), reset)),
                },
                DiscussAllowanceExtraWindow {
                    title: Some("Gemini Models 5h".into()),
                    id: Some("gemini-5h".into()),
                    window: Some(window(5.0, Some(300), Some("2026-12-19T21:31:31Z"))),
                },
                DiscussAllowanceExtraWindow {
                    title: Some("Claude and GPT models weekly".into()),
                    id: Some("3p-weekly".into()),
                    window: Some(window(20.0, Some(10080), reset)),
                },
            ]),
        });
        antigravity.provider = "antigravity".into();
        antigravity.display_provider = "antigravity-acp".into();
        antigravity.api_provider = Some("google".into());
        antigravity.fetched_at = Some("2026-12-19T16:31:31Z".into());
        let mut codex = weekly_reading("codex", "codex-acp", "openai");
        codex.fetched_at = antigravity.fetched_at.clone();
        let entries = [antigravity, codex];
        let now = super::parse_time("2026-12-19T16:32:00Z")
            .unwrap()
            .timestamp_millis();

        let resolved = session_windows(&entries, "opencode", Some("google-ai-plan/gemini-4-carbon"), now);
        assert_eq!(
            resolved.iter().map(|w| w.entry.key).collect::<Vec<_>>(),
            [WindowKey::ExtraId("gemini-5h"), WindowKey::ExtraId("gemini-weekly")]
        );
        assert_eq!(
            session_windows(&entries, "opencode", Some("openai/gpt-6.2-sol"), now).len(),
            1
        );
    }

    #[test]
    fn pace_clamps_and_projects() {
        let window = window(75.0, Some(60), Some("1970-01-01T01:00:00Z"));
        let pace = Pace::new(&window, 1_800_000).unwrap();
        assert_eq!((pace.start_ms, pace.reset_ms), (0, 3_600_000));
        assert_eq!((pace.elapsed, pace.used, pace.projected), (0.5, 75.0, 150.0));
        assert_eq!(pace.even_pace_percent(), 50.0);
        assert_eq!((pace.x(-1), pace.x(7_200_000)), (0.0, 1.0));
        assert_eq!(Pace::new(&window, -1).unwrap().projected, 0.0);
        assert_eq!(Pace::new(&window, 7_200_000).unwrap().elapsed, 1.0);
    }

    #[test]
    fn tone_thresholds_are_strict_after_floor() {
        let mut pace = Pace {
            start_ms: 0,
            reset_ms: 1,
            elapsed: 0.09,
            used: 0.0,
            projected: 101.0,
        };
        assert_eq!(pace.tone(), PaceTone::Success);
        pace.elapsed = 0.1;
        assert_eq!(pace.tone(), PaceTone::Warning);
        pace.projected = 100.0;
        assert_eq!(pace.tone(), PaceTone::Success);
        pace.projected = 50.0;
        assert_eq!(pace.tone(), PaceTone::Success);
        pace.projected = 49.9;
        assert_eq!(pace.tone(), PaceTone::Cold);
    }

    #[test]
    fn complete_windows_sort_and_partial_windows_remain_in_response() {
        let reset = Some("1970-01-01T01:00:00Z");
        let entry = projection(DiscussAllowanceWindows {
            primary: Some(window(25.0, Some(60), reset)),
            secondary: Some(window(30.0, Some(5), reset)),
            tertiary: Some(window(40.0, None, None)),
            extra_rate_windows: None,
        });
        let rendered = renderable_windows(&entry, 0);
        assert_eq!(rendered.iter().map(|w| w.minutes).collect::<Vec<_>>(), [5, 60]);
        let response = response_windows(&entry);
        assert_eq!(response.len(), 3);
        assert_eq!(response[2].key, WindowKey::Tertiary);
        assert!(response[2].window.window_minutes.is_none());
        assert!(response[2].window.resets_at.is_none());

        let empty = projection(DiscussAllowanceWindows {
            primary: Some(window(f64::NAN, None, Some("invalid"))),
            secondary: Some(window(f64::NAN, Some(5), None)),
            tertiary: None,
            extra_rate_windows: None,
        });
        assert!(renderable_windows(&empty, 0).is_empty());
        assert_eq!(response_windows(&empty).len(), 1);
    }
}
