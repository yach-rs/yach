use gpui::{App, Global};
use gpui_kit::component::{Theme, ThemeMode};
use tokio::sync::watch;

use crate::application_runtime::{AppearanceSettings, WorkspaceSwitcherStyle};

struct SwitcherStyle(WorkspaceSwitcherStyle);

impl Global for SwitcherStyle {}

/// The saved workspace switcher style, Comfortable until appearance loads.
pub(crate) fn workspace_switcher_style(cx: &App) -> WorkspaceSwitcherStyle {
    cx.try_global::<SwitcherStyle>()
        .map(|style| style.0)
        .unwrap_or_default()
}

use super::fonts::{PAIRINGS, TypographyPairing};

/// Initializes Kit and restores persisted appearance before any window is shown.
#[expect(
    clippy::disallowed_methods,
    reason = "Only the theme owner may change Kit's global appearance"
)]
pub(crate) fn init(cx: &mut App, mut appearance: watch::Receiver<AppearanceSettings>) {
    super::fonts::register(cx);
    gpui_kit::init(cx);

    super::themes::register(cx);
    Theme::change(ThemeMode::Dark, None, cx);

    let default_typography = AppearanceSettings::default().selected_typography;
    if let Err(error) = super::fonts::apply(cx, &default_typography) {
        tracing::warn!(?error, "The default typography pairing is unavailable");
    }

    let initial = appearance.borrow_and_update().clone();
    apply_theme_and_typography(cx, &initial);

    cx.spawn(async move |cx| {
        while appearance.changed().await.is_ok() {
            let settings = appearance.borrow_and_update().clone();
            cx.update(|cx| apply_theme_and_typography(cx, &settings));
        }
    })
    .detach();
}

fn apply_theme_and_typography(cx: &mut App, settings: &AppearanceSettings) {
    cx.set_global(SwitcherStyle(settings.workspace_switcher));
    if !super::themes::apply(cx, &settings.selected_theme) {
        tracing::warn!(theme_id = %settings.selected_theme, "Saved appearance theme could not be applied");
    }

    let typography_id = pairing_for(settings)
        .map(|pairing| pairing.id)
        .unwrap_or(&settings.selected_typography);
    if let Err(error) = super::fonts::apply(cx, typography_id) {
        tracing::warn!(typography_id = %settings.selected_typography, ?error, "Saved typography pairing could not be applied");
    }
}

fn pairing_for(settings: &AppearanceSettings) -> Option<&'static TypographyPairing> {
    PAIRINGS
        .iter()
        .find(|pairing| pairing.id == settings.selected_typography)
}

#[cfg(test)]
mod tests {
    use crate::application_runtime::AppearanceSettings;

    use super::pairing_for;

    #[test]
    fn configured_typography_choices_resolve_to_their_existing_families() {
        let fresh = AppearanceSettings::default();
        let saved_default = AppearanceSettings {
            selected_typography: "default".to_owned(),
            ..fresh.clone()
        };
        let saved_readable = AppearanceSettings {
            selected_typography: "readable".to_owned(),
            ..fresh.clone()
        };

        for (settings, expected_id, heading, interface, code) in [
            (&fresh, "readable", "Lora", "Nunito", "Source Code Pro"),
            (&saved_default, "default", "Literata", "Geist", "Geist Mono"),
            (&saved_readable, "readable", "Lora", "Nunito", "Source Code Pro"),
        ] {
            let pairing = pairing_for(settings).expect("configuration pairing id exists in the typography catalog");
            assert_eq!(pairing.id, expected_id);
            assert_eq!(pairing.heading_family, heading);
            assert_eq!(pairing.interface_family, interface);
            assert_eq!(pairing.reading_family, interface);
            assert_eq!(pairing.code_family, code);
        }
    }
}

/// Why a requested typography pairing could not become the active appearance.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TypographyApplyError {
    /// The stable pairing ID is not in Yach's approved catalog.
    UnknownPairing,
    /// At least one family required by the pairing is unavailable to GPUI.
    UnavailableFamilies(Vec<&'static str>),
}
