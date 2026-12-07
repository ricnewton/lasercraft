//! The GUI's colours: one palette of design tokens with a light and a dark
//! variant. Every view reads `palette()`; Studio picks the variant at the
//! start of each frame from the Appearance preference and the window. Layer and
//! operation colours, job previews and illustrations keep their own colours.
use gpui_kit::gpui;
use lasercraft::app_preferences::Appearance;
use std::cell::Cell;

/// Colours as `0xRRGGBB`, for `rgb(..)` and `icon(..)`.
#[derive(Debug, PartialEq, Eq)]
pub struct Palette {
    /// Window background, side bars and quiet fills.
    pub window: u32,
    /// Cards, dialogs, menus and fields.
    pub panel: u32,
    /// Buttons, hovers and rulers: a step up from the panel.
    pub raised: u32,
    /// Switch tracks, sliders and disabled buttons.
    pub track: u32,
    pub border: u32,
    /// Separators and the faint borders inside a panel.
    pub divider: u32,
    pub border_strong: u32,
    pub text: u32,
    pub text_muted: u32,
    /// Disabled text and placeholder icons.
    pub text_faint: u32,
    /// The dark main action buttons (white text on top).
    pub primary: u32,
    pub primary_hover: u32,
    pub accent: u32,
    pub accent_text: u32,
    /// Selected rows and chosen options.
    pub accent_soft: u32,
    pub accent_border: u32,
    pub text_selection: u32,
    /// Text and icons on accent, primary, success and danger fills.
    pub on_accent: u32,
    pub danger: u32,
    pub danger_soft: u32,
    pub danger_border: u32,
    pub success: u32,
    pub success_text: u32,
    pub success_soft: u32,
    pub success_border: u32,
    pub warning: u32,
    pub warning_text: u32,
    pub warning_soft: u32,
    pub warning_border: u32,
    /// The machine bed on the canvas, its outline and the 5 mm grid.
    pub bed: u32,
    pub bed_border: u32,
    pub grid: u32,
    pub grid_major: u32,
}

pub static LIGHT: Palette = Palette {
    window: 0xf3f4f8,
    panel: 0xffffff,
    raised: 0xf0f1f3,
    track: 0xd6d9df,
    border: 0xd4d8df,
    divider: 0xe1e4e9,
    border_strong: 0xa9b0b8,
    text: 0x111827,
    text_muted: 0x717b8b,
    text_faint: 0xb6b8c0,
    primary: 0x0b0e13,
    primary_hover: 0x262a30,
    accent: 0x2f91ff,
    accent_text: 0x245288,
    accent_soft: 0xe8f1fc,
    accent_border: 0xbcd3f5,
    text_selection: 0xb8d8ff,
    on_accent: 0xffffff,
    danger: 0xb42318,
    danger_soft: 0xfdecea,
    danger_border: 0xf0b4aa,
    success: 0x00c767,
    success_text: 0x00745a,
    success_soft: 0xe7fff1,
    success_border: 0xa7e3c2,
    warning: 0xe8590c,
    warning_text: 0x7a5200,
    warning_soft: 0xfff4ec,
    warning_border: 0xf2cf86,
    bed: 0xffffff,
    bed_border: 0xcbd0d6,
    grid: 0xf0f1f2,
    grid_major: 0xd1d4d9,
};

pub static DARK: Palette = Palette {
    window: 0x15181d,
    panel: 0x1e2228,
    raised: 0x2a2f37,
    track: 0x454c57,
    border: 0x3a414c,
    divider: 0x2c323a,
    border_strong: 0x5f6876,
    text: 0xe3e6eb,
    text_muted: 0x9aa3b0,
    text_faint: 0x646d7a,
    primary: 0x2563eb,
    primary_hover: 0x1d4ed8,
    accent: 0x4da3ff,
    accent_text: 0x8cc4ff,
    accent_soft: 0x1d3552,
    accent_border: 0x2f5a8c,
    text_selection: 0x2b5288,
    on_accent: 0xffffff,
    danger: 0xff7b72,
    danger_soft: 0x3a1f1f,
    danger_border: 0x7a3530,
    success: 0x22b866,
    success_text: 0x4fd48a,
    success_soft: 0x15302a,
    success_border: 0x2d6b4c,
    warning: 0xff9a4a,
    warning_text: 0xf2c46b,
    warning_soft: 0x3a2d16,
    warning_border: 0x7a5a20,
    // Dimmed paper rather than dark: layer colours (black included) stay readable.
    bed: 0xd5d9de,
    bed_border: 0x5f6876,
    grid: 0xc8cdd3,
    grid_major: 0xaab1ba,
};

thread_local! {
    static DARK_MODE: Cell<bool> = const { Cell::new(false) };
}

/// The palette for the frame being drawn.
pub fn palette() -> &'static Palette {
    if DARK_MODE.with(Cell::get) {
        &DARK
    } else {
        &LIGHT
    }
}

/// Whether `choice` draws dark in a window whose system appearance is `system`.
pub fn is_dark(choice: Appearance, system: gpui::WindowAppearance) -> bool {
    match choice {
        Appearance::Light => false,
        Appearance::Dark => true,
        Appearance::System => matches!(
            system,
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ),
    }
}

/// Switches the palette, and the base theme that text fields read, to light or
/// dark. Returns whether anything changed.
pub fn apply(dark: bool, cx: &mut gpui::App) -> bool {
    let changed = DARK_MODE.with(|mode| mode.replace(dark)) != dark;
    let theme = gpui_kit::base::Theme::global_mut(cx);
    let p = palette();
    let base = if dark {
        gpui_kit::base::ColorTokens::dark()
    } else {
        gpui_kit::base::ColorTokens::light()
    };
    let colors = gpui_kit::base::ColorTokens {
        background: gpui::rgb(p.window).into(),
        foreground: gpui::rgb(p.text).into(),
        surface: gpui::rgb(p.panel).into(),
        surface_foreground: gpui::rgb(p.text).into(),
        muted_foreground: gpui::rgb(p.text_muted).into(),
        accent: gpui::rgb(p.accent).into(),
        border: gpui::rgb(p.border).into(),
        ..base
    };
    if theme.tokens.colors != colors {
        theme.tokens.colors = colors;
        theme.appearance = if dark {
            gpui_kit::base::ThemeAppearance::Dark
        } else {
            gpui_kit::base::ThemeAppearance::Light
        };
    }
    changed
}

/// The Settings menu entry, also shown when the choice is saved.
pub fn label(choice: Appearance) -> &'static str {
    match choice {
        Appearance::System => "Appearance: follow system",
        Appearance::Light => "Appearance: light",
        Appearance::Dark => "Appearance: dark",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::WindowAppearance::{Dark, Light, VibrantDark};

    #[test]
    fn follow_system_uses_the_window_and_a_choice_overrides_it() {
        assert!(!is_dark(Appearance::System, Light));
        assert!(is_dark(Appearance::System, Dark));
        assert!(is_dark(Appearance::System, VibrantDark));
        assert!(!is_dark(Appearance::Light, Dark));
        assert!(is_dark(Appearance::Dark, Light));
    }
}
