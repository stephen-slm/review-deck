//! Pull request detail screen parts. The `PrDetail` entity composing them comes later.

pub mod demo;
pub mod diff_model;
pub mod diff_pane;
pub mod file_tree;
pub mod presentation;
pub mod search;
pub mod viewed;

pub fn bind_keys(cx: &mut gpui::App) {
    diff_pane::bind_keys(cx);
    file_tree::bind_keys(cx);
}
