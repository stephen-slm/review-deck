//! My PRs (`frontend/src/pages/MyPRsPage.tsx`): Open and Recently Merged tabs over the
//! viewer's PRs in every repo, grouped by repo. `1`/`2` switch tabs; the choice is stored
//! in `my_prs_active_tab` (which the poller reads), though the page opens on Open as the
//! web page did.

use gpui::{
    App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, KeyBinding,
    Subscription, Window, actions, div, prelude::*, px,
};

use crate::activity::ActivityIndicator;
use crate::prs::ListKey;
use crate::state::AppState;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::views::TEXT_SM;
use crate::views::chrome;
use crate::views::table::{PrTable, TableSource};

const KEY_CONTEXT: &str = "MyPrsPage";

actions!(my_prs, [OpenTab, MergedTab]);

pub fn bind_keys(cx: &mut App) {
    let context = Some("MyPrsPage && !Input");
    cx.bind_keys([
        KeyBinding::new("1", OpenTab, context),
        KeyBinding::new("2", MergedTab, context),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MyPrsTab {
    Open,
    Merged,
}

impl MyPrsTab {
    fn setting(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
        }
    }

    fn source(self) -> TableSource {
        match self {
            Self::Open => TableSource::MyOpen,
            Self::Merged => TableSource::MyMerged,
        }
    }

    fn key(self) -> ListKey {
        match self {
            Self::Open => ListKey::MyPrs,
            Self::Merged => ListKey::MyRecentMerged,
        }
    }
}

pub struct MyPrsView {
    state: Entity<AppState>,
    tab: MyPrsTab,
    table: Entity<PrTable>,
    activity: Entity<ActivityIndicator>,
    _subscriptions: Vec<Subscription>,
}

impl MyPrsView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tab = MyPrsTab::Open;
        state.update(cx, |state, cx| {
            state.load_list_settings(cx);
            state.fetch_list_if_stale(tab.key(), cx);
        });
        let table = cx.new(|cx| PrTable::new(state.clone(), tab.source(), window, cx));
        chrome::tick_every_30s(cx);
        let mut view = Self {
            activity: cx.new(|_| ActivityIndicator::new()),
            _subscriptions: vec![cx.observe(&state, |this: &mut Self, _, cx| {
                this.sync_activity(cx);
                cx.notify();
            })],
            state,
            tab,
            table,
        };
        view.sync_activity(cx);
        view
    }

    fn sync_activity(&mut self, cx: &mut Context<Self>) {
        let loading = self.state.read(cx).prs.list(self.tab.key()).loading;
        let color = Palette::current(cx).muted;
        self.activity
            .update(cx, |activity, cx| activity.set_active(loading, color, cx));
    }

    pub fn tab(&self) -> MyPrsTab {
        self.tab
    }

    pub fn table(&self) -> &Entity<PrTable> {
        &self.table
    }

    /// Switch tabs: a fresh table (as the web page remounted `PRTable`), the choice stored.
    pub fn set_tab(&mut self, tab: MyPrsTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(core) = self.state.read(cx).core.clone() {
            let _ = core.settings().set_my_prs_active_tab(tab.setting());
        }
        if tab == self.tab {
            return;
        }
        self.tab = tab;
        let state = self.state.clone();
        self.table = cx.new(|cx| PrTable::new(state, tab.source(), window, cx));
        self.table.read(cx).focus_handle(cx).focus(window);
        self.state
            .update(cx, |state, cx| state.fetch_list_if_stale(tab.key(), cx));
        self.sync_activity(cx);
        cx.notify();
    }

    fn render_tab(
        &self,
        tab: MyPrsTab,
        label: &'static str,
        shortcut: &'static str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.tab == tab;
        let total = self.state.read(cx).prs.list(tab.key()).page.total_count;
        div()
            .id(shortcut)
            .debug_selector(move || format!("tab-{}", tab.setting()))
            .relative()
            .flex()
            .items_center()
            .px_3()
            .py_2()
            .text_size(px(TEXT_SM))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .map(|el| {
                if active {
                    el.text_color(p.text)
                } else {
                    el.text_color(p.muted).hover(move |s| s.text_color(p.text))
                }
            })
            .on_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| this.set_tab(tab, window, cx)),
            )
            .child(label)
            .when(total > 0, |el| {
                el.child(
                    div()
                        .ml(px(6.))
                        .rounded_full()
                        .bg(p.raised)
                        .px(px(6.))
                        .py(px(2.))
                        .text_size(px(12.))
                        .child(total.to_string()),
                )
            })
            .child(
                div()
                    .ml_1()
                    .rounded_sm()
                    .bg(p.raised)
                    .px_1()
                    .py(px(2.))
                    .font_family(CODE_FONT_FAMILY)
                    .text_size(px(10.))
                    .text_color(p.muted.opacity(0.6))
                    .child(shortcut),
            )
            .when(active, |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(2.))
                        .bg(p.text),
                )
            })
    }
}

impl Focusable for MyPrsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.read(cx).focus_handle(cx)
    }
}

impl Render for MyPrsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let state = self.state.read(cx);
        if state.core.is_some() && state.viewer.is_none() {
            return div().size_full().child(chrome::signed_out(
                "Connect your GitHub account in Settings to see your pull requests.",
                p,
            ));
        }
        let list = state.prs.list(self.tab.key());
        let loading = list.loading;
        let last_fetched = list.last_fetched;
        let error = state.prs.error.clone();
        div()
            .debug_selector(|| "my-prs".into())
            .key_context(KEY_CONTEXT)
            .on_action(
                cx.listener(|this, _: &OpenTab, window, cx| {
                    this.set_tab(MyPrsTab::Open, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &MergedTab, window, cx| {
                this.set_tab(MyPrsTab::Merged, window, cx)
            }))
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(chrome::page_title(
                        "My Pull Requests",
                        "Pull requests you have authored across all repositories.",
                        p,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .children(chrome::last_refreshed(last_fetched, p))
                            .child(chrome::refresh_button(loading, &self.activity, p).on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if !loading {
                                        this.table.update(cx, |table, cx| table.refresh(cx));
                                    }
                                }),
                            )),
                    ),
            )
            .when_some(error, |el, error| el.child(chrome::error_banner(&error, p)))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .border_b_1()
                    .border_color(p.border)
                    .child(self.render_tab(MyPrsTab::Open, "Open", "1", p, cx))
                    .child(self.render_tab(MyPrsTab::Merged, "Recently Merged", "2", p, cx)),
            )
            .child(self.table.clone())
    }
}
