//! First-run sign-in, as `frontend/src/pages/OnboardingPage.tsx`.

use gpui::{Context, Entity, FontWeight, IntoElement, Window, div, prelude::*, px};

use crate::state::AppState;
use crate::theme::Palette;
use crate::views::token_form::TokenForm;
use crate::views::{TEXT_2XL, TEXT_SM, card};

pub struct OnboardingView {
    state: Entity<AppState>,
    form: Entity<TokenForm>,
}

impl OnboardingView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = cx.new(|cx| TokenForm::new(state.clone(), true, window, cx));
        Self { state, form }
    }

    pub fn form(&self) -> &Entity<TokenForm> {
        &self.form
    }
}

impl Render for OnboardingView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        // `if (isAuthenticated) return null`.
        if self.state.read(cx).viewer.is_some() {
            return div().into_any_element();
        }
        div()
            .debug_selector(|| "onboarding".into())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div().w_full().max_w(px(448.)).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_8()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .child(
                                    div()
                                        .text_size(px(TEXT_2XL))
                                        .font_weight(FontWeight::BOLD)
                                        .child("Welcome to Review Deck"),
                                )
                                .child(
                                    div()
                                        .mt_2()
                                        .text_size(px(TEXT_SM))
                                        .text_color(p.muted)
                                        .child("Connect your GitHub account to get started."),
                                ),
                        )
                        .child(card(p).p_4().child(self.form.clone())),
                ),
            )
            .into_any_element()
    }
}
