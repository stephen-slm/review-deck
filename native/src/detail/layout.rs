//! The detail page's layout: the header, then the centre column's tabs (Walkthrough, Files,
//! Conversation, AI review), each filling the column, with the rail on the right.

use std::time::Duration;

use chrono::Utc;
use gpui::{
    AnyElement, ClickEvent, Context, Div, DragMoveEvent, Empty, FontWeight, SharedString, Window,
    div, prelude::*, px,
};
use gpui_component::{IconName, IconNamed};
use review_deck_core::github::models::PullRequest;
use review_deck_core::services::Core;
use review_deck_core::services::format::time_ago;

use super::header::{icon, kbd, user_avatar};
use super::view::{CentreTab, PrDetail};
use crate::assets::AppIcon;
use crate::theme::Palette;
use crate::ui::{badges, markdown};
use crate::views::{TEXT_SM, TEXT_XS, card};

/// The file tree's width range, as Peeker's files pane.
const TREE_MIN_WIDTH: f32 = 180.;
const TREE_MAX_WIDTH: f32 = 520.;
const TREE_WIDTH_KEY: &str = "detail_file_tree_width";

/// The width a drag on the file tree's edge saved, if any.
pub(super) fn saved_tree_width(core: &Core) -> Option<f32> {
    let value = core.settings().get_setting(TREE_WIDTH_KEY).ok().flatten()?;
    let width: f32 = value.parse().ok()?;
    width
        .is_finite()
        .then(|| width.clamp(TREE_MIN_WIDTH, TREE_MAX_WIDTH))
}

/// What the file tree's resize handle drags.
struct TreeEdgeDrag;

impl PrDetail {
    /// The dragged width, else the width that fits the file names, within Peeker's range.
    pub(super) fn tree_width(&self, window: &Window, cx: &Context<Self>) -> f32 {
        self.tree_width
            .unwrap_or_else(|| self.active_file_tree().read(cx).fit_width(window))
            .clamp(TREE_MIN_WIDTH, TREE_MAX_WIDTH)
    }

    /// Sets (or with `None` clears) the dragged width, saved once the drag settles.
    pub(super) fn set_tree_width(&mut self, width: Option<f32>, cx: &mut Context<Self>) {
        let width = width.map(|w| w.clamp(TREE_MIN_WIDTH, TREE_MAX_WIDTH));
        if self.tree_width == width {
            return;
        }
        self.tree_width = width;
        cx.notify();
        let Some(core) = self.core.clone() else {
            return;
        };
        self.tree_width_save = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let value = width.map(|w| w.round().to_string()).unwrap_or_default();
            cx.background_spawn(async move {
                let _ = core.settings().set_setting(TREE_WIDTH_KEY, &value);
            })
            .await;
        }));
    }

    pub(super) fn render_body(
        &self,
        root: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = Palette::current(cx);
        let Some(pr) = self.pr.clone() else {
            return root.child(self.render_missing(p, cx));
        };
        let pane = self.active_diff_pane();
        let focused = self.centre == CentreTab::Files && pane.read(cx).focus_mode();
        let centre = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.render_header(&pr, cx))
            .child(self.render_centre_tabs(p, cx))
            .child(match self.centre {
                CentreTab::Walkthrough | CentreTab::Ai => self
                    .render_walkthrough(&pr, p, window, cx)
                    .into_any_element(),
                CentreTab::Files => div()
                    .id("files-split")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .on_drag_move(cx.listener(
                        |this, event: &DragMoveEvent<TreeEdgeDrag>, _, cx| {
                            let width = f32::from(event.event.position.x - event.bounds.left());
                            this.set_tree_width(Some(width), cx);
                        },
                    ))
                    .when(!focused, |el| {
                        el.child(
                            div()
                                .debug_selector(|| "files-tree-pane".into())
                                .relative()
                                .w(px(self.tree_width(window, cx)))
                                .h_full()
                                .flex_shrink_0()
                                .border_r_1()
                                .border_color(p.border_subtle)
                                .child(self.active_file_tree().clone())
                                .child(
                                    div()
                                        .id("files-tree-resize")
                                        .debug_selector(|| "files-tree-resize".into())
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .right(px(-3.))
                                        .w(px(6.))
                                        .cursor_col_resize()
                                        .hover(move |s| s.bg(p.accent.opacity(0.35)))
                                        .on_drag(TreeEdgeDrag, |_, _, _, cx| cx.new(|_| Empty))
                                        .on_click(cx.listener(
                                            |this, event: &ClickEvent, _, cx| {
                                                // A double-click goes back to fitting the names.
                                                if event.click_count() == 2 {
                                                    this.set_tree_width(None, cx);
                                                }
                                            },
                                        )),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .children(self.render_resume_diff_bar(p, cx))
                            .when(self.resume_diff_pane().is_none(), |diff| {
                                diff.children(self.render_pending_review_bar(p, cx))
                            })
                            .child(div().flex_1().min_h_0().child(pane.clone())),
                    )
                    .into_any_element(),
                CentreTab::Conversation => self.render_conversation(p, window, cx),
            });
        root.child(centre)
            .when(!focused, |el| el.child(self.render_rail(&pr, cx)))
            .children(self.render_overlay(window, cx))
    }

    /// Before the PR is known: loading, or `Pull request not found` once the fetch failed.
    fn render_missing(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if self.not_found.is_none() {
            return div()
                .debug_selector(|| "detail-loading".into())
                .size_full()
                .child(crate::ui::loading_rows(8, p.raised))
                .into_any_element();
        }
        div()
            .debug_selector(|| "detail-not-found".into())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .child(icon(IconName::TriangleAlert.path(), 40.).text_color(p.muted))
            .child(
                div()
                    .text_size(px(TEXT_SM))
                    .text_color(p.muted)
                    .child("Pull request not found. It may have been cleared from the cache."),
            )
            .when_some(self.not_found.clone(), |el, error| {
                el.child(
                    div()
                        .text_size(px(TEXT_XS))
                        .text_color(p.deleted)
                        .child(error),
                )
            })
            .child(
                div()
                    .id("detail-go-back")
                    .debug_selector(|| "detail-go-back".into())
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded_md()
                    .bg(p.raised)
                    .px_3()
                    .py(px(6.))
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.selected))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.state.update(cx, |state, cx| state.go_back(cx));
                    }))
                    .child(icon(AppIcon::ChevronsLeft.path(), 16.))
                    .child("Go back"),
            )
            .into_any_element()
    }

    pub(super) fn render_description(
        &self,
        pr: &PullRequest,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &self.description {
            Some((_, parsed)) if !pr.body.trim().is_empty() => card(p)
                .debug_selector(|| "detail-description".into())
                .child(markdown::render_markdown(
                    parsed,
                    "pr-description",
                    window,
                    cx,
                ))
                .into_any_element(),
            _ => div()
                .debug_selector(|| "detail-description".into())
                .rounded_lg()
                .border_1()
                .border_dashed()
                .border_color(p.border)
                .px_4()
                .py_6()
                .flex()
                .justify_center()
                .text_size(px(TEXT_SM))
                .italic()
                .text_color(p.muted)
                .child("No description provided.")
                .into_any_element(),
        }
    }

    /// The Description tab's "Reviews" list.
    pub(super) fn render_reviews(
        &self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let reviews = self.reviews();
        if reviews.is_empty() {
            return None;
        }
        let now = Utc::now();
        let mut rows = Vec::new();
        for (index, review) in reviews.iter().enumerate() {
            let mut row = card(p).py_2().child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(user_avatar(&review.author_avatar, &review.author, 20., p))
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .child(review.author.clone()),
                    )
                    .child(badges::review_state_badge(&review.state, cx))
                    .when(
                        !review_deck_core::time::is_go_zero(&review.submitted_at),
                        |el| {
                            el.child(
                                div()
                                    .text_size(px(TEXT_XS))
                                    .text_color(p.muted)
                                    .child(time_ago(*review.submitted_at, now)),
                            )
                        },
                    ),
            );
            if let Some(body) = self.review_bodies.get(&review.id) {
                let id = SharedString::from(format!("review-body-{index}"));
                row = row.child(
                    div()
                        .mt(px(6.))
                        .child(markdown::render_markdown(body, id, window, cx)),
                );
            }
            rows.push(row);
        }
        Some(
            div()
                .debug_selector(|| "detail-reviews".into())
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Reviews"),
                )
                .children(rows),
        )
    }

    /// The centre tabs, each keeping its width: in a narrow column the strip scrolls
    /// sideways instead of letting labels overlap.
    fn render_centre_tabs(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.files.value.as_deref().map(Vec::len);
        let comments = self.conversation_count();
        let tab = |target: CentreTab| {
            let (id, glyph, label, count, key): (&'static str, SharedString, _, _, _) = match target
            {
                CentreTab::Walkthrough => (
                    "centre-walkthrough",
                    AppIcon::FileText.path(),
                    "Walkthrough",
                    None,
                    "1",
                ),
                CentreTab::Ai => (
                    "centre-ai",
                    AppIcon::Sparkles.path(),
                    "AI review",
                    None,
                    "4",
                ),
                CentreTab::Files => (
                    "centre-files",
                    AppIcon::FileCode.path(),
                    "Files",
                    files,
                    "2",
                ),
                CentreTab::Conversation => (
                    "centre-conversation",
                    AppIcon::MessageSquare.path(),
                    "Conversation",
                    comments,
                    "3",
                ),
            };
            let active = self.centre == target;
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .px_3()
                .py(px(6.))
                .border_b_2()
                .border_color(if active {
                    p.accent
                } else {
                    gpui::transparent_black()
                })
                .whitespace_nowrap()
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active { p.text } else { p.muted })
                .cursor_pointer()
                .hover(move |s| s.text_color(p.text))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.select_tab(target, window, cx)
                }))
                .child(icon(glyph, 14.))
                .child(label)
                .when_some(count, |el, count| {
                    el.child(
                        div()
                            .rounded_full()
                            .bg(p.raised)
                            .px(px(6.))
                            .text_size(px(10.))
                            .child(count.to_string()),
                    )
                })
                .child(kbd(key, p.muted, p))
        };
        div()
            .id("centre-tabs")
            .debug_selector(|| "centre-tabs".into())
            .flex_shrink_0()
            .flex()
            .items_center()
            .px_2()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(p.border_subtle)
            .children(CentreTab::ALL.map(tab))
    }
}
