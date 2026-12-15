pub mod audio;
// Item 22's browser-title parser is standalone by design until collector
// wiring lands (see DECISIONS.md), so nothing in the crate calls it yet.
#[allow(dead_code)]
pub mod browser;
pub mod categorize;
pub mod collector;
pub mod export;
pub mod fullscreen;
pub mod icons;
pub mod pause;
pub mod tray_text;
