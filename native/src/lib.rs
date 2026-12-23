//! Review Deck's native GPUI interface.

#![deny(clippy::disallowed_methods)]

pub mod activity;
pub mod ai_reviews;
pub mod app;
pub mod assets;
pub mod debug_log;
pub mod detail;
pub mod file_icons;
pub mod image_client;
pub mod notify;
pub mod palette;
pub mod preferences;
pub mod prs;
pub mod route;
pub mod runtime;
pub mod state;
pub mod syntax;
pub mod theme;
pub mod ui;
pub mod views;

use gpui::App;

/// GPUI Component, bundled fonts and key bindings; shared by `main` and UI tests.
pub fn initialize_ui(cx: &mut App) {
    gpui_component::init(cx);
    assets::register_fonts(cx);
    app::bind_keys(cx);
    views::settings::bind_keys(cx);
    views::debug_panel::bind_keys(cx);
    views::shortcuts::bind_keys(cx);
    palette::bind_keys(cx);
    views::table::bind_keys(cx);
    views::my_prs::bind_keys(cx);
    detail::bind_keys(cx);
}
