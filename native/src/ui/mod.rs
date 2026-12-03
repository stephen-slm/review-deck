//! Shared UI pieces, adapted from Peeker's `ui.rs`.

pub mod badges;
pub mod markdown;
pub mod pr_size;
pub mod toast;

use gpui::{Div, FontWeight, Hsla, SharedString, div, prelude::*, px, relative};

pub const ROW_HEIGHT: f32 = 28.;
pub const PANEL_INSET: f32 = 12.;
pub const PANE_HEADER_HEIGHT: f32 = 44.;

pub fn empty_state(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    muted: Hsla,
) -> Div {
    div()
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .text_size(px(12.))
        .child(div().font_weight(FontWeight::MEDIUM).child(title.into()))
        .child(div().text_color(muted).child(detail.into()))
}

pub fn skeleton_bar(width: f32, height: f32, color: Hsla) -> Div {
    div()
        .w(relative(width))
        .h(px(height))
        .flex_shrink_0()
        .rounded_sm()
        .bg(color)
}

/// Placeholder rows while a list loads.
pub fn loading_rows(count: usize, color: Hsla) -> Div {
    div()
        .flex()
        .flex_col()
        .px_3()
        .mt(px(PANEL_INSET))
        .overflow_hidden()
        .children((0..count).map(|index| {
            div()
                .h(px(ROW_HEIGHT))
                .flex_shrink_0()
                .flex()
                .items_center()
                .child(skeleton_bar([0.72, 0.54, 0.83, 0.63][index % 4], 9., color))
        }))
}
