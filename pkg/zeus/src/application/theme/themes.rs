//! Ordered, registered theme identities used by the Appearance selector.

use gpui::App;
use gpui_kit::component::{Theme, ThemeRegistry};

use crate::labels::settings as labels;

const THEME_SET: &str = include_str!("../../../../content/themes/themes.json");

pub(crate) const CATALOG: [ThemeChoice; 10] = [
    ThemeChoice {
        id: "kit_dark",
        label: labels::THEME_KIT_DARK,
        registry_name: "Default Dark",
        is_dark: true,
    },
    ThemeChoice {
        id: "kit_light",
        label: labels::THEME_KIT_LIGHT,
        registry_name: "Default Light",
        is_dark: false,
    },
    ThemeChoice {
        id: "tokyo_night",
        label: labels::THEME_TOKYO_NIGHT,
        registry_name: "Tokyo Night",
        is_dark: true,
    },
    ThemeChoice {
        id: "catppuccin_mocha",
        label: labels::THEME_CATPPUCCIN_MOCHA,
        registry_name: "Catppuccin Mocha",
        is_dark: true,
    },
    ThemeChoice {
        id: "nord",
        label: labels::THEME_NORD,
        registry_name: "Nord",
        is_dark: true,
    },
    ThemeChoice {
        id: "dracula",
        label: labels::THEME_DRACULA,
        registry_name: "Dracula",
        is_dark: true,
    },
    ThemeChoice {
        id: "gruvbox_dark",
        label: labels::THEME_GRUVBOX_DARK,
        registry_name: "Gruvbox Dark",
        is_dark: true,
    },
    ThemeChoice {
        id: "one_dark",
        label: labels::THEME_ONE_DARK,
        registry_name: "One Dark",
        is_dark: true,
    },
    ThemeChoice {
        id: "github_light",
        label: labels::THEME_GITHUB_LIGHT,
        registry_name: "GitHub Light",
        is_dark: false,
    },
    ThemeChoice {
        id: "solarized_light",
        label: labels::THEME_SOLARIZED_LIGHT,
        registry_name: "Solarized Light",
        is_dark: false,
    },
];

/// A stable catalog entry mapped to an installed Kit theme configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ThemeChoice {
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    pub(crate) registry_name: &'static str,
    pub(crate) is_dark: bool,
}

pub(super) fn register(cx: &mut App) {
    if let Err(error) = ThemeRegistry::global_mut(cx).load_themes_from_str(THEME_SET) {
        tracing::error!("Failed to register the bundled theme catalog: {error}");
    }
}

/// Returns the catalog identity currently applied to Kit, if it is Yach-managed.
pub(crate) fn active_choice(cx: &App) -> Option<&'static ThemeChoice> {
    let active_name = Theme::global(cx).theme_name();
    CATALOG
        .iter()
        .find(|choice| active_name.as_ref() == choice.registry_name)
}

/// Finds a catalog choice by its stable, non-translated identity.
pub(crate) fn choice(id: &str) -> Option<&'static ThemeChoice> {
    CATALOG.iter().find(|choice| choice.id == id)
}

/// Applies a registered catalog theme through Kit's synchronized appearance path.
#[expect(
    clippy::disallowed_methods,
    reason = "The appearance owner applies Kit themes through its synchronized updater"
)]
pub(crate) fn apply(cx: &mut App, id: &str) -> bool {
    let Some(choice) = choice(id) else {
        return false;
    };

    let Some(config) = ThemeRegistry::global(cx)
        .themes()
        .values()
        .find(|theme| theme.name.as_ref() == choice.registry_name)
        .cloned()
    else {
        tracing::error!("Theme identity is missing from Kit's registry: {}", choice.id);
        return false;
    };

    if config.mode.is_dark() != choice.is_dark {
        tracing::error!("Theme mode does not match its catalog identity: {}", choice.id);
        return false;
    }

    let current = Theme::global(cx);
    if current.is_dark() == choice.is_dark && current.theme_name().as_ref() == choice.registry_name {
        return true;
    }
    let interface_family = current.font_family.clone();

    Theme::update(cx, |theme| {
        theme.apply_config(&config);
        theme.font_family = interface_family;
    });
    true
}
