// 256-colour table ported from gpui-rio 0.1.0 (`src/options.rs`), Apache-2.0,
// https://github.com/cachix/agentaps; modified for Yach.

#[expect(
    clippy::disallowed_types,
    reason = "The theme owner converts Kit semantic colors at the terminal color boundary"
)]
use gpui::Hsla;
use gpui::{App, Font, font, rgb};
use gpui_kit::component::ActiveTheme as _;
use rio_vt::config::colors::ColorRgb;

use super::fonts::available_families;

/// Resolves a saved override only if GPUI can see the family.
pub(crate) fn terminal_font_override(family: Option<&str>, cx: &App) -> Option<String> {
    let family = family?;
    available_families(cx)
        .into_iter()
        .find(|name| name == family)
}

/// Creates the font for terminal cell measurement and shaping.
pub(crate) fn terminal_font(style: &TerminalStyle, family: Option<&str>) -> Font {
    font(family.unwrap_or(&style.font_family).to_owned())
}

/// The live Kit appearance values used by the terminal.
#[derive(Clone, PartialEq)]
pub(crate) struct TerminalStyle {
    pub(crate) background: ColorRgb,
    pub(crate) foreground: ColorRgb,
    pub(crate) ansi: [ColorRgb; 16],
    pub(crate) font_family: String,
    pub(crate) font_size: f32,
}

impl TerminalStyle {
    /// Resolves an ANSI, indexed, or named terminal color.
    pub(crate) fn color(&self, index: usize) -> ColorRgb {
        match index {
            0..=15 => self.ansi[index],
            16..=231 => {
                let n = index - 16;
                let channel = |value: usize| if value == 0 { 0 } else { (55 + value * 40) as u8 };
                ColorRgb {
                    r: channel(n / 36),
                    g: channel(n / 6 % 6),
                    b: channel(n % 6),
                }
            }
            232..=255 => {
                let value = (8 + (index - 232) * 10) as u8;
                ColorRgb {
                    r: value,
                    g: value,
                    b: value,
                }
            }
            257 => self.background,
            259..=266 => self.ansi[index - 259] * 0.66,
            268 => self.foreground * 0.66,
            _ => self.foreground,
        }
    }
}

/// Reads current Kit colors and monospace typography on every call.
pub(crate) fn terminal_style(cx: &App) -> TerminalStyle {
    let theme = cx.theme();
    let background = color_rgb(theme.background, theme.background);
    let foreground = color_rgb(theme.foreground, theme.background);
    let ansi = [
        theme.muted,
        theme.red,
        theme.green,
        theme.yellow,
        theme.blue,
        theme.magenta,
        theme.cyan,
        theme.foreground,
        theme.muted_foreground,
        theme.red_light,
        theme.green_light,
        theme.yellow_light,
        theme.blue_light,
        theme.magenta_light,
        theme.cyan_light,
        theme.foreground,
    ]
    .map(|color| color_rgb(color, theme.background));

    TerminalStyle {
        background,
        foreground,
        ansi,
        font_family: theme.mono_font_family.to_string(),
        font_size: f32::from(theme.mono_font_size),
    }
}

#[expect(
    clippy::disallowed_types,
    reason = "The theme owner converts semantic Kit color roles into opaque terminal RGB"
)]
fn color_rgb(color: Hsla, background: Hsla) -> ColorRgb {
    let rgba = color.to_rgb();
    let rgba = background.to_rgb().blend(rgba);
    let channel = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
    ColorRgb {
        r: channel(rgba.r),
        g: channel(rgba.g),
        b: channel(rgba.b),
    }
}

/// Converts an opaque terminal RGB color to GPUI's paint color.
#[expect(
    clippy::disallowed_methods,
    reason = "The theme owner translates terminal RGB into a GPUI paint color"
)]
#[expect(
    clippy::disallowed_types,
    reason = "The theme owner is the approved boundary for GPUI raw color types"
)]
pub(crate) fn terminal_paint(color: ColorRgb) -> Hsla {
    rgb((u32::from(color.r) << 16) | (u32::from(color.g) << 8) | u32::from(color.b)).into()
}
