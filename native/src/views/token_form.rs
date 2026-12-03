//! The personal access token form shared by onboarding and settings.

use gpui::{
    ClickEvent, Context, Entity, FontWeight, IntoElement, Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, IconNamed};

use crate::activity::ActivityIndicator;
use crate::assets::AppIcon;
use crate::state::AppState;
use crate::theme::{ActiveTheme, Palette};
use crate::views::{TEXT_SM, TEXT_XS, code, error_banner};

pub const TOKEN_URL: &str =
    "https://github.com/settings/tokens/new?scopes=repo,read:org,read:user&description=Review+Deck";
pub const TOKEN_PLACEHOLDER: &str = "ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";

pub struct TokenForm {
    state: Entity<AppState>,
    input: Entity<InputState>,
    indicator: Entity<ActivityIndicator>,
    /// Onboarding uses the smaller `text-xs` sizes; settings `text-sm`.
    compact: bool,
    _subscriptions: Vec<Subscription>,
}

impl TokenForm {
    pub fn new(
        state: Entity<AppState>,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(TOKEN_PLACEHOLDER)
        });
        let indicator = cx.new(|_| ActivityIndicator::new());
        let subscriptions = vec![
            cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.observe_in(&state, window, |this, state, window, cx| {
                // `setToken("")` after a successful login.
                if state.read(cx).viewer.is_some() && !this.input.read(cx).value().is_empty() {
                    this.input
                        .update(cx, |input, cx| input.set_value("", window, cx));
                }
                this.sync_indicator(cx);
                cx.notify();
            }),
            // The spinner is drawn in the button's text colour, which follows the theme.
            cx.observe_global::<ActiveTheme>(|this, cx| this.sync_indicator(cx)),
        ];
        let form = Self {
            state,
            input,
            indicator,
            compact,
            _subscriptions: subscriptions,
        };
        form.sync_indicator(cx);
        form
    }

    fn sync_indicator(&self, cx: &mut Context<Self>) {
        let pending = self.state.read(cx).login_pending;
        let color = Palette::current(cx).background;
        self.indicator
            .update(cx, |indicator, cx| indicator.set_active(pending, color, cx));
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// `handleLogin`: ignored while the token is blank or a login is in flight.
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        let token = self.input.read(cx).value().trim().to_string();
        if token.is_empty() || self.state.read(cx).login_pending {
            return;
        }
        self.state.update(cx, |state, cx| state.login(token, cx));
    }
}

impl Render for TokenForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let state = self.state.read(cx);
        let pending = state.login_pending;
        let error = state.auth_error.clone();
        let blank = self.input.read(cx).value().trim().is_empty();
        let disabled = pending || blank;
        let (text, code_size) = if self.compact {
            (TEXT_XS, 10.)
        } else {
            (TEXT_SM, TEXT_XS)
        };

        let connect = div()
            .id("token-connect")
            .debug_selector(|| "token-connect".into())
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .rounded_md()
            .bg(p.accent)
            .text_color(p.background)
            .px_4()
            .py_2()
            .text_size(px(TEXT_SM))
            .font_weight(FontWeight::MEDIUM)
            .map(|el| {
                if disabled {
                    el.opacity(0.5)
                } else {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(p.accent.blend(p.text.opacity(0.12))))
                }
            })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.submit(cx)))
            .map(|el| {
                if pending {
                    el.child(self.indicator.clone())
                } else {
                    el.child(Icon::default().path(AppIcon::KeyRound.path()).size(px(15.)))
                }
            })
            .child("Connect");

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .text_size(px(text))
                    .text_color(p.muted)
                    .child("Enter a GitHub Personal Access Token with")
                    .child(code("repo", code_size, p).ml_1())
                    .child(",")
                    .child(code("read:org", code_size, p).ml_1())
                    .child(", and")
                    .child(code("read:user", code_size, p).ml_1())
                    .child(div().ml_1().child("scopes.")),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .debug_selector(|| "token-input".into())
                            .child(Input::new(&self.input).disabled(pending)),
                    )
                    .child(connect),
            )
            .children(error.map(|message| error_banner(message, text, p)))
            .child(
                div().flex().child(
                    div()
                        .id("token-link")
                        .text_size(px(text))
                        .text_color(p.muted)
                        .underline()
                        .cursor_pointer()
                        .hover(move |s| s.text_color(p.text))
                        .on_click(|_, _, cx| cx.open_url(TOKEN_URL))
                        .child("Generate a new token on GitHub"),
                ),
            )
    }
}
