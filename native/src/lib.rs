//! Review Deck's native GPUI interface.

#![deny(clippy::disallowed_methods)]

pub mod activity;
pub mod app;
pub mod assets;
pub mod file_icons;
pub mod preferences;
pub mod route;
pub mod state;
pub mod syntax;
pub mod theme;
pub mod ui;

use gpui::App;

/// GPUI Component, bundled fonts and key bindings; shared by `main` and UI tests.
pub fn initialize_ui(cx: &mut App) {
    gpui_component::init(cx);
    assets::register_fonts(cx);
    app::bind_keys(cx);
}
