//! Flagged (`frontend/src/pages/FlaggedPRsPage.tsx`): the loaded review lists filtered to
//! PRs matching the global flag rules, on one page with a Reason column. Like the web page
//! it fetches nothing itself and has no refresh.

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, IntoElement, Subscription, Window, div,
    prelude::*, px, rgb,
};
use gpui_component::{Icon, IconName};
use review_deck_core::services::flags::enabled_rule_count;

use crate::state::AppState;
use crate::theme::Palette;
use crate::ui::badges;
use crate::views::TEXT_SM;
use crate::views::chrome;
use crate::views::table::{PrTable, TableSource};

pub struct FlaggedView {
    state: Entity<AppState>,
    table: Entity<PrTable>,
    _subscriptions: Vec<Subscription>,
}

impl FlaggedView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        state.update(cx, |state, cx| state.load_list_settings(cx));
        let table = cx.new(|cx| PrTable::new(state.clone(), TableSource::Flagged, window, cx));
        Self {
            _subscriptions: vec![cx.observe(&state, |_, _, cx| cx.notify())],
            state,
            table,
        }
    }

    pub fn table(&self) -> &Entity<PrTable> {
        &self.table
    }
}

impl Focusable for FlaggedView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.read(cx).focus_handle(cx)
    }
}

impl Render for FlaggedView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let state = self.state.read(cx);
        if state.core.is_some() && state.viewer.is_none() {
            return div().size_full().child(chrome::signed_out(
                "Connect your GitHub account in Settings first.",
                p,
            ));
        }
        let rules = enabled_rule_count(&state.prs.settings.flag_rules);
        let dark = badges::is_dark(cx);
        let amber = rgb(0xf59e0b);
        div()
            .debug_selector(|| "flagged".into())
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(chrome::page_title(
                "Flagged PRs",
                format!(
                    "Pull requests matching your flag rules ({rules} active rule{}).",
                    if rules == 1 { "" } else { "s" }
                ),
                p,
            ))
            .when(rules == 0, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_md()
                        .border_1()
                        .border_color(gpui::Hsla::from(amber).opacity(0.5))
                        .bg(gpui::Hsla::from(amber).opacity(0.1))
                        .px_3()
                        .py_2()
                        .text_size(px(TEXT_SM))
                        .text_color(rgb(if dark { 0xfcd34d } else { 0xb45309 }))
                        .child(Icon::new(IconName::TriangleAlert).size(px(16.)).flex_shrink_0())
                        .child("No flag rules are enabled. Add rules in Settings to start flagging PRs."),
                )
            })
            .child(self.table.clone())
    }
}
