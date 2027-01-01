//! The theme and the accent of the web interface every browser takes that has not chosen its own
//! (RD-1750-01).
//!
//! What a name looks like is the interface's (`web/src/themes.ts`, `web/src/assets/designs.json`);
//! the service keeps the choice, and writes it into the start page so that the sign-in page is
//! painted in it. Strings with a list rather than an enum, as the other display fields: a stored
//! document with a name this version does not know stays readable.

/// `system` is light or dark, as the browser's operating system says; so is the bare name of a
/// family that has both sides. The four that had one side at first keep it under their bare name,
/// and `-system` follows the operating system (RD-1760-03).
pub const INTERFACE_THEMES: &[&str] = &[
    "system",
    "light",
    "dark",
    "midnight",
    "midnight-light",
    "midnight-system",
    "oled",
    "oled-light",
    "oled-system",
    "sand",
    "sand-dark",
    "sand-system",
    "contrast",
    "contrast-light",
    "contrast-system",
    "solarized",
    "solarized-light",
    "solarized-dark",
    "nord",
    "nord-light",
    "nord-dark",
    "gruvbox",
    "gruvbox-light",
    "gruvbox-dark",
    "dracula",
    "dracula-light",
    "dracula-dark",
    "catppuccin",
    "catppuccin-light",
    "catppuccin-dark",
    "tokyo-night",
    "tokyo-night-light",
    "tokyo-night-dark",
    "everforest",
    "everforest-light",
    "everforest-dark",
    "rose-pine",
    "rose-pine-light",
    "rose-pine-dark",
    "kanagawa",
    "kanagawa-light",
    "kanagawa-dark",
    "ayu",
    "ayu-light",
    "ayu-dark",
    "slate",
    "slate-light",
    "slate-dark",
];

/// `design` is the accent the theme brings.
pub const INTERFACE_PALETTES: &[&str] = &[
    "design", "signal", "ocean", "violet", "forest", "rose", "amber",
];

pub(crate) fn default_interface_theme() -> String {
    INTERFACE_THEMES[0].to_owned()
}

pub(crate) fn default_interface_palette() -> String {
    INTERFACE_PALETTES[0].to_owned()
}
