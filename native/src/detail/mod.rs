//! The pull request detail screen and its parts.

mod actions;
pub mod ai_panels;
#[cfg(test)]
mod ai_tests;
pub mod assign;
pub mod composer;
pub mod conversation;
#[cfg(test)]
mod detail_tests;
pub mod diff_model;
pub mod diff_pane;
pub mod file_tree;
pub mod findings;
mod header;
mod layout;
pub mod pending_review;
pub mod presentation;
pub mod rail;
mod resume;
#[cfg(test)]
mod review_tests;
pub mod search;
pub mod stack;
pub mod threads;
pub mod view;
pub mod viewed;
mod walkthrough;

pub use view::PrDetail;

pub fn bind_keys(cx: &mut gpui::App) {
    diff_pane::bind_keys(cx);
    file_tree::bind_keys(cx);
    assign::bind_keys(cx);
    view::bind_keys(cx);
    threads::bind_keys(cx);
}
