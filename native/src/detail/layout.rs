//! The detail page's layout: header and walkthrough over the files and diff (or the
//! conversation), with the rail on the right.

use chrono::Utc;
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, SharedString, Window, div, prelude::*, px,
    relative,
};
use gpui_component::{IconName, IconNamed};
use review_deck_core::github::models::PullRequest;
use review_deck_core::services::format::time_ago;

use super::header::{icon, kbd, user_avatar};
use super::view::{CentreTab, PrDetail, Section};
use crate::assets::AppIcon;
use crate::theme::Palette;
use crate::ui::{badges, markdown};
use crate::views::{TEXT_SM, TEXT_XS, card};

const TREE_WIDTH: f32 = 280.;

impl PrDetail {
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
        let centre = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.render_header(&pr, cx))
            .child(self.render_walkthrough(&pr, p, window, cx))
            .child(self.render_centre_tabs(p, cx))
            .child(match self.centre {
                CentreTab::Files => div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .w(px(TREE_WIDTH))
                            .h_full()
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(p.border_subtle)
                            .child(self.tree.clone()),
                    )
                    .child(div().flex_1().min_w_0().h_full().child(self.pane.clone()))
                    .into_any_element(),
                CentreTab::Conversation => self.render_conversation(p, cx),
            });
        root.child(centre)
            .child(self.render_rail(&pr, cx))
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

    /// The collapsible walkthrough: today the PR description and the reviews, as the
    /// Description tab showed them. Task 15 adds the AI summary and cohorts above them.
    fn render_walkthrough(
        &self,
        pr: &PullRequest,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.walkthrough_open;
        let focused = matches!(self.section, Section::Description | Section::Ai);
        let toggle = div()
            .id("walkthrough-toggle")
            .debug_selector(|| "walkthrough-toggle".into())
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(p.raised.opacity(0.5)))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_walkthrough(cx)))
            .child(
                icon(
                    if open {
                        IconName::ChevronDown.path()
                    } else {
                        IconName::ChevronRight.path()
                    },
                    14.,
                )
                .text_color(p.muted),
            )
            .child(icon(AppIcon::FileText.path(), 14.).text_color(p.muted))
            .child(
                div()
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if focused { p.text } else { p.muted })
                    .child("Walkthrough"),
            )
            .child(kbd("1", p.muted, p));
        let mut section = div()
            .debug_selector(|| "detail-walkthrough".into())
            .flex_shrink_0()
            .max_h(relative(0.38))
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(p.border_subtle)
            .child(toggle);
        if open {
            section = section.child(
                div()
                    .id("walkthrough-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.walkthrough_scroll)
                    .px_4()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.render_description(pr, p, window, cx))
                    .children(self.render_reviews(p, window, cx)),
            );
        }
        section
    }

    fn render_description(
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
    fn render_reviews(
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

    fn render_centre_tabs(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let files = self.files.value.as_ref().map(Vec::len);
        let comments = self
            .comments
            .value
            .as_ref()
            .map(|c| c.issue_comments.len() + c.review_threads.len());
        let tab = |id: &'static str,
                   glyph: SharedString,
                   label: &'static str,
                   count: Option<usize>,
                   key: &'static str,
                   target: CentreTab| {
            let active = self.centre == target;
            div()
                .id(id)
                .debug_selector(move || id.to_string())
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
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active { p.text } else { p.muted })
                .cursor_pointer()
                .hover(move |s| s.text_color(p.text))
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.set_centre(target, cx)),
                )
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
            .flex_shrink_0()
            .flex()
            .items_center()
            .px_2()
            .border_b_1()
            .border_color(p.border_subtle)
            .child(tab(
                "centre-files",
                AppIcon::FileText.path(),
                "Files",
                files,
                "4",
                CentreTab::Files,
            ))
            .child(tab(
                "centre-conversation",
                AppIcon::MessageSquare.path(),
                "Conversation",
                comments,
                "3",
                CentreTab::Conversation,
            ))
    }

    /// General comments, oldest first. Task 14b replaces this with the full conversation:
    /// the activity timeline, review threads, replies and the comment composer.
    fn render_conversation(&self, p: Palette, _: &mut Context<Self>) -> AnyElement {
        let body =
            match (&self.comments.value, &self.comments.error) {
                (None, Some(error)) => div()
                    .text_size(px(TEXT_SM))
                    .text_color(p.deleted)
                    .child(error.clone()),
                (None, None) => crate::ui::loading_rows(4, p.raised),
                (Some(comments), _) => {
                    let now = Utc::now();
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .when(comments.issue_comments.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .text_color(p.muted)
                                    .child("No comments yet."),
                            )
                        })
                        .children(comments.issue_comments.iter().map(|comment| {
                            card(p)
                                .py_2()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(user_avatar(
                                            &comment.author_avatar,
                                            &comment.author,
                                            20.,
                                            p,
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(TEXT_SM))
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(comment.author.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(TEXT_XS))
                                                .text_color(p.muted)
                                                .child(time_ago(*comment.created_at, now)),
                                        ),
                                )
                                .child(div().text_size(px(TEXT_SM)).child(comment.body.clone()))
                        }))
                        .when(!comments.review_threads.is_empty(), |el| {
                            el.child(div().text_size(px(TEXT_XS)).text_color(p.muted).child(
                                format!(
                                    "{} review threads on the files",
                                    comments.review_threads.len()
                                ),
                            ))
                        })
                }
            };
        div()
            .id("detail-conversation")
            .debug_selector(|| "detail-conversation".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.conversation_scroll)
            .p_4()
            .child(body)
            .into_any_element()
    }
}
