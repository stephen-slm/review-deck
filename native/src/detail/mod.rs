//! The pull request detail screen and its parts.

mod actions;
pub mod assign;
#[cfg(test)]
mod detail_tests;
pub mod diff_model;
pub mod diff_pane;
pub mod file_tree;
mod header;
mod layout;
pub mod presentation;
pub mod rail;
pub mod search;
pub mod view;
pub mod viewed;

pub use view::PrDetail;

pub fn bind_keys(cx: &mut gpui::App) {
    diff_pane::bind_keys(cx);
    file_tree::bind_keys(cx);
    assign::bind_keys(cx);
    view::bind_keys(cx);
}
