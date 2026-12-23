//! Reviews (`frontend/src/pages/ReviewRequestsPage.tsx`): review requests plus PRs the
//! viewer reviewed, in one table. "Just me" (`reviews_just_me`) narrows it to requests
//! addressed to the viewer directly, each mode keeping its own list and pages.

use chrono::{DateTime, Utc};
use gpui::{
    App, ClickEvent, Context, Entity, FocusHandle, Focusable, IntoElement, Subscription, Window,
    div, prelude::*, px,
};

use crate::activity::ActivityIndicator;
use crate::prs::ListKey;
use crate::state::AppState;
use crate::theme::Palette;
use crate::views::TEXT_SM;
use crate::views::chrome;
use crate::views::table::{PrTable, TableSource};

pub struct ReviewsView {
    state: Entity<AppState>,
    table: Entity<PrTable>,
    activity: Entity<ActivityIndicator>,
    _subscriptions: Vec<Subscription>,
}

impl ReviewsView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        state.update(cx, |state, cx| {
            state.load_list_settings(cx);
            Self::fetch_if_stale(state, cx);
        });
        let table = cx.new(|cx| PrTable::new(state.clone(), TableSource::Reviews, window, cx));
        chrome::tick_every_30s(cx);
        let mut view = Self {
            activity: cx.new(|_| ActivityIndicator::new()),
            _subscriptions: vec![cx.observe(&state, |this: &mut Self, _, cx| {
                this.sync_activity(cx);
                cx.notify();
            })],
            state,
            table,
        };
        view.sync_activity(cx);
        view
    }

    fn sync_activity(&mut self, cx: &mut Context<Self>) {
        let loading = TableSource::Reviews.is_loading(&self.state.read(cx).prs);
        let color = Palette::current(cx).muted;
        self.activity
            .update(cx, |activity, cx| activity.set_active(loading, color, cx));
    }

    pub fn table(&self) -> &Entity<PrTable> {
        &self.table
    }

    /// The page's mount effect: the current mode's requests, and reviewed-by-me unless
    /// "Just me" is on.
    fn fetch_if_stale(state: &mut AppState, cx: &mut Context<AppState>) {
        let just_me = state.prs.settings.reviews_just_me;
        state.fetch_list_if_stale(ListKey::reviews(just_me), cx);
        if !just_me {
            state.fetch_list_if_stale(ListKey::ReviewedByMe, cx);
        }
    }

    pub fn toggle_just_me(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let enabled = !state.prs.settings.reviews_just_me;
            state.set_reviews_just_me(enabled, cx);
            Self::fetch_if_stale(state, cx);
        });
    }

    /// The older of the two lists' fetch times, or the requests' alone (`olderTimestamp`).
    fn last_fetched(state: &AppState) -> Option<DateTime<Utc>> {
        let just_me = state.prs.settings.reviews_just_me;
        let requests = state.prs.list(ListKey::reviews(just_me)).last_fetched;
        if just_me {
            return requests;
        }
        match (requests, state.prs.list(ListKey::ReviewedByMe).last_fetched) {
            (Some(a), Some(b)) => Some(a.min(b)),
            _ => requests,
        }
    }
}

impl Focusable for ReviewsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.read(cx).focus_handle(cx)
    }
}

impl Render for ReviewsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let state = self.state.read(cx);
        if state.core.is_some() && state.viewer.is_none() {
            return div().size_full().child(chrome::signed_out(
                "Connect your GitHub account in Settings first.",
                p,
            ));
        }
        let just_me = state.prs.settings.reviews_just_me;
        let loading = TableSource::Reviews.is_loading(&state.prs);
        let last_fetched = Self::last_fetched(state);
        let error = state.prs.error.clone();
        div()
            .debug_selector(|| "reviews".into())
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
                        "Reviews",
                        if just_me {
                            "Pull requests explicitly requesting your review across all repositories."
                        } else {
                            "Pull requests requesting or with your review across all repositories."
                        },
                        p,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .id("just-me")
                                    .debug_selector(|| "just-me".into())
                                    .tooltip(|window, cx| {
                                        gpui_component::tooltip::Tooltip::new(
                                            "Show only review requests addressed directly to you, \
                                             excluding team-only requests and past reviews.",
                                        )
                                        .build(window, cx)
                                    })
                                    .rounded_md()
                                    .border_1()
                                    .px_3()
                                    .py(px(6.))
                                    .text_size(px(TEXT_SM))
                                    .cursor_pointer()
                                    .map(|el| {
                                        if just_me {
                                            el.border_color(p.accent).bg(p.accent).text_color(p.panel)
                                        } else {
                                            el.border_color(p.border)
                                                .text_color(p.muted)
                                                .hover(move |s| s.bg(p.raised).text_color(p.text))
                                        }
                                    })
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.toggle_just_me(cx)
                                    }))
                                    .child("Just me"),
                            )
                            .children(chrome::last_refreshed(last_fetched, p))
                            .child(chrome::refresh_button(loading, &self.activity, p).on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    if !loading {
                                        this.table.update(cx, |table, cx| table.refresh(cx));
                                    }
                                },
                            ))),
                    ),
            )
            .when_some(error, |el, error| el.child(chrome::error_banner(&error, p)))
            .child(self.table.clone())
    }
}
