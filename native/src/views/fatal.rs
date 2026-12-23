//! Shown instead of the app when the core cannot start (for example, the database
//! cannot be opened or migrated).

use gpui::{Context, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px};

use crate::theme::{Palette, UI_FONT_FAMILY, UI_TEXT_SIZE};
use crate::views::TEXT_LG;

pub struct FatalError {
    message: SharedString,
}

impl FatalError {
    pub fn new(message: impl Into<SharedString>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl Render for FatalError {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap_3()
            .p_8()
            .bg(p.panel)
            .text_color(p.text)
            .font_family(UI_FONT_FAMILY)
            .text_size(px(UI_TEXT_SIZE))
            .child(
                div()
                    .text_size(px(TEXT_LG))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Review Deck could not start"),
            )
            .child(div().text_color(p.deleted).child(self.message.clone()))
            .child(
                div()
                    .text_color(p.muted)
                    .child("Quit with \u{2318}Q, fix the problem above and open the app again."),
            )
    }
}
