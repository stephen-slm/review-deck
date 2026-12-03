//! Page chrome shared by the PR list screens: title, Refresh button, "Updated" label,
//! error banner and the signed-out message.

use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui::{Context, Div, Entity, FontWeight, SharedString, Stateful, div, prelude::*, px};
use gpui_component::{Icon, IconNamed};
use review_deck_core::services::format::time_ago;

use crate::activity::ActivityIndicator;
use crate::assets::AppIcon;
use crate::theme::Palette;
use crate::views::{TEXT_2XL, TEXT_SM, TEXT_XS};

/// `LastRefreshed`: "Updated 5m ago", nothing before the first fetch.
pub fn last_refreshed(at: Option<DateTime<Utc>>, p: Palette) -> Option<Div> {
    at.map(|at| {
        div()
            .debug_selector(|| "last-refreshed".into())
            .text_size(px(TEXT_XS))
            .text_color(p.muted)
            .child(format!("Updated {}", time_ago(at, Utc::now())))
    })
}

/// The page Refresh button; `activity` replaces its icon while loading.
pub fn refresh_button(
    loading: bool,
    activity: &Entity<ActivityIndicator>,
    p: Palette,
) -> Stateful<Div> {
    let icon = Icon::default()
        .path(AppIcon::RefreshCw.path())
        .size(px(14.));
    div()
        .id("refresh")
        .debug_selector(|| "refresh".into())
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .px_3()
        .py(px(6.))
        .text_size(px(TEXT_SM))
        .text_color(p.muted)
        .map(|el| {
            if loading {
                el.opacity(0.5)
            } else {
                el.cursor_pointer()
                    .hover(move |s| s.bg(p.raised).text_color(p.text))
            }
        })
        .child(if loading {
            activity.clone().into_any_element()
        } else {
            icon.into_any_element()
        })
        .child("Refresh")
}

/// The page title and description (`h2` plus muted `p`).
pub fn page_title(title: &'static str, description: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .child(
            div()
                .text_size(px(TEXT_2XL))
                .font_weight(FontWeight::BOLD)
                .child(title),
        )
        .child(
            div()
                .mt_1()
                .text_size(px(TEXT_SM))
                .text_color(p.muted)
                .child(description.into()),
        )
}

/// The store error banner (`error && ...`).
pub fn error_banner(message: &str, p: Palette) -> Div {
    crate::views::error_banner(message.to_string(), TEXT_SM, p)
}

/// Ticks every 30 seconds so "Updated Xm ago" stays current, as `LastRefreshed` did.
pub fn tick_every_30s<T: 'static>(cx: &mut Context<T>) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_secs(30))
                .await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                return;
            }
        }
    })
    .detach();
}

/// Shown when a signed-out user reaches a list screen.
pub fn signed_out(message: &'static str, p: Palette) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(
                    Icon::default()
                        .path(AppIcon::CircleAlert.path())
                        .size(px(40.))
                        .text_color(p.muted),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(p.muted)
                        .child(message),
                ),
        )
}
