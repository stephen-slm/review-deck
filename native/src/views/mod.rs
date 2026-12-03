//! Screens backed by the core: onboarding, the PR lists, settings and the debug panel.

pub mod chrome;
pub mod debug_panel;
pub mod fatal;
pub mod flagged;
pub mod my_prs;
pub mod onboarding;
pub mod reviews;
#[cfg(test)]
mod screen_tests;
pub mod settings;
pub mod shortcuts;
pub mod table;
#[cfg(test)]
mod table_tests;
pub mod token_form;
#[cfg(test)]
mod tracking_tests;

use gpui::{Div, FontWeight, Hsla, SharedString, div, prelude::*, px};
use gpui_component::Icon;

use crate::theme::{CODE_FONT_FAMILY, Palette};

/// Tailwind's `text-xs`, `text-sm`, `text-lg` and `text-2xl` on the 13px native scale.
pub const TEXT_XS: f32 = 12.;
pub const TEXT_SM: f32 = 13.;
pub const TEXT_LG: f32 = 16.;
pub const TEXT_2XL: f32 = 22.;

/// The web app's `bg-card` on the native palette.
pub fn card_bg(p: Palette) -> Hsla {
    p.raised.opacity(0.35)
}

/// `rounded-lg border border-border bg-card p-3`.
pub fn card(p: Palette) -> Div {
    div()
        .rounded_lg()
        .border_1()
        .border_color(p.border)
        .bg(card_bg(p))
        .p_3()
}

/// A settings section heading: a muted 20px icon and a large title.
pub fn section_header(icon: impl Into<Icon>, title: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(icon.into().size(px(18.)).text_color(p.muted))
        .child(
            div()
                .text_size(px(TEXT_LG))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
}

/// Muted help text.
pub fn help(text: impl Into<SharedString>, size: f32, p: Palette) -> Div {
    div()
        .text_size(px(size))
        .text_color(p.muted)
        .child(text.into())
}

/// An inline `code` chip.
pub fn code(text: impl Into<SharedString>, size: f32, p: Palette) -> Div {
    div()
        .rounded_sm()
        .bg(p.raised)
        .px(px(4.))
        .py(px(1.))
        .font_family(CODE_FONT_FAMILY)
        .text_size(px(size))
        .child(text.into())
}

/// A row title and its description, the left side of most settings rows.
pub fn row_label(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    p: Palette,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::MEDIUM)
                .child(title.into()),
        )
        .child(
            div()
                .mt(px(2.))
                .text_size(px(TEXT_XS))
                .text_color(p.muted)
                .child(description.into()),
        )
}

/// The destructive banner under the token form.
pub fn error_banner(message: impl Into<SharedString>, size: f32, p: Palette) -> Div {
    div()
        .debug_selector(|| "auth-error".into())
        .flex()
        .items_center()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(p.deleted.opacity(0.5))
        .bg(p.deleted.opacity(0.1))
        .px_3()
        .py_2()
        .text_size(px(size))
        .text_color(p.deleted)
        .child(
            Icon::new(gpui_component::IconName::CircleX)
                .size(px(size + 2.))
                .flex_shrink_0(),
        )
        .child(div().flex_1().min_w_0().child(message.into()))
}

/// The leading integer of `text`, as JavaScript's `parseInt(text, 10)`.
pub fn parse_int(text: &str) -> Option<i64> {
    let text = text.trim_start();
    let (sign, digits) = match text.as_bytes().first() {
        Some(b'-') => (-1, &text[1..]),
        Some(b'+') => (1, &text[1..]),
        _ => (1, text),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse::<i64>().ok().map(|n| sign * n)
}

#[cfg(test)]
mod tests {
    use super::parse_int;

    #[test]
    fn parse_int_reads_leading_digits_like_javascript() {
        assert_eq!(parse_int("25"), Some(25));
        assert_eq!(parse_int(" 12px"), Some(12));
        assert_eq!(parse_int("-3"), Some(-3));
        assert_eq!(parse_int("4.9"), Some(4));
        assert_eq!(parse_int(""), None);
        assert_eq!(parse_int("abc"), None);
        assert_eq!(parse_int("-"), None);
    }
}
