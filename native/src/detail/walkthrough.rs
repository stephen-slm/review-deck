//! The collapsible walkthrough at the top of the centre column. Its Overview (`1`) holds what
//! the Description tab held, CodeRabbit-style: the AI summary (TL;DR), the title and
//! description generation panels, the AI review's walkthrough (summary, findings by
//! severity and the cohort table, or a legacy markdown review), the PR description and the
//! reviews. Its AI view (`6`) holds the AI Review and Code Tour tabs' panels.

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, SharedString, Window, div, prelude::*, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, IconNamed};
use review_deck_core::ai::StructuredReview;
use review_deck_core::github::models::PullRequest;

use super::ai_panels::{AiKind, WalkthroughView, ai_button, failure_box, meta_row, purple};
use super::header::icon;
use super::view::{PrDetail, Section};
use crate::assets::AppIcon;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::ui::markdown;
use crate::views::{TEXT_SM, TEXT_XS};

impl PrDetail {
    pub(super) fn render_walkthrough(
        &self,
        pr: &PullRequest,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let view = self.ai.view;
        // The generate buttons sit on their own row above the tab's content and wrap, so
        // they never cover it however narrow the column.
        let toolbar = self.render_ai_toolbar(p, cx).map(|toolbar| {
            div()
                .flex_shrink_0()
                .flex()
                .justify_end()
                .px_4()
                .pt_2()
                .child(toolbar)
        });
        let mut section = div()
            .debug_selector(|| "detail-walkthrough".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .pt_1()
            .children(toolbar);
        let scroll = div()
            .id("walkthrough-body")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.walkthrough_scroll)
            .pt_2()
            .pb_3()
            .flex()
            .flex_col()
            .gap_3();
        section = match view {
            WalkthroughView::Overview => section.child(
                scroll
                    .px_4()
                    .children(self.render_summary_panel(p, cx))
                    .children(self.render_title_panel(p, cx))
                    .children(self.render_description_panel(p, window, cx))
                    .children(self.render_review_digest(p, window, cx))
                    .when(self.shows_pr_body(), |el| {
                        el.child(self.render_description(pr, p, window, cx))
                    })
                    .children(self.render_reviews(p, window, cx)),
            ),
            WalkthroughView::Ai => {
                // The separator lives inside the review row so that row indices stay
                // `1 + tour_rows_before_steps() + step` (see `tour_step_row`).
                let rows = std::iter::once(
                    div()
                        .debug_selector(|| "ai-review-panel".into())
                        .pb_2()
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .child(self.render_review_panel(p, window, cx))
                        .into_any_element(),
                )
                .chain(self.render_tour_rows(p, window, cx));
                section.child(
                    div()
                        .debug_selector(|| "walkthrough-ai".into())
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .gap_3()
                        .px_4()
                        .children(self.render_tour_sidebar(p, cx).map(|sidebar| {
                            div()
                                .id("tour-sidebar-scroll")
                                .w(px(230.))
                                .flex_shrink_0()
                                .overflow_y_scroll()
                                .pb_3()
                                .child(sidebar)
                        }))
                        .child(scroll.children(rows)),
                )
            }
        };
        section
    }

    /// The PR body shows unless a generated description replaces it (in progress, failed or
    /// previewed), as the Description tab did.
    fn shows_pr_body(&self) -> bool {
        let d = &self.ai.description;
        d.result.is_none() && !d.running && d.error.is_none()
    }

    /// The AI review in the overview: its progress or error, the structured walkthrough or
    /// legacy markdown, or "Generate walkthrough".
    fn render_review_digest(
        &self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let review = &self.ai.review;
        let purple = purple();
        if review.running {
            return Some(
                div()
                    .debug_selector(|| "walkthrough-review-progress".into())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(purple.opacity(0.3))
                    .bg(purple.opacity(0.05))
                    .px_4()
                    .py(px(10.))
                    .text_size(px(TEXT_SM))
                    .text_color(purple)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(self.ai.spinners.get(&AiKind::Review).cloned())
                            .child("Generating walkthrough... This may take a few minutes."),
                    )
                    .child(
                        ai_button(
                            "walkthrough-review-cancel",
                            IconName::CircleX.path(),
                            "Cancel",
                            p,
                        )
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| this.cancel_ai(AiKind::Review, cx),
                        )),
                    )
                    .into_any_element(),
            );
        }
        if let Some(error) = &review.error {
            return Some(
                div()
                    .debug_selector(|| "walkthrough-review-error".into())
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(failure_box(format!("Review failed: {error}"), p)),
                    )
                    .child(
                        ai_button(
                            "walkthrough-review-retry",
                            AppIcon::RefreshCw.path(),
                            "Retry",
                            p,
                        )
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.generate_review(cx)),
                        ),
                    )
                    .into_any_element(),
            );
        }
        let Some(data) = review.result.clone() else {
            if !self.ai_tools_ready() {
                return None;
            }
            return Some(
                div()
                    .debug_selector(|| "walkthrough-review-cta".into())
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .rounded_lg()
                    .border_1()
                    .border_dashed()
                    .border_color(p.border)
                    .px_4()
                    .py(px(10.))
                    .child(icon(AppIcon::Sparkles.path(), 16.).text_color(purple.opacity(0.7)))
                    .child(
                        // Below its width the button wraps under the text.
                        div()
                            .flex_1()
                            .min_w(px(180.))
                            .text_size(px(TEXT_SM))
                            .text_color(p.muted)
                            .child("No AI walkthrough yet: a summary, file cohorts and inline findings."),
                    )
                    .child(
                        super::ai_panels::purple_button(
                            "walkthrough-generate",
                            "Generate walkthrough",
                            Some("E"),
                            p,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.generate_review(cx))),
                    )
                    .into_any_element(),
            );
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(AppIcon::Sparkles.path(), 12.).text_color(purple))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(purple)
                            .child("AI WALKTHROUGH"),
                    ),
            )
            .child(meta_row(
                data.cost,
                data.duration,
                Some(&data.created_at),
                p,
            ));
        let mut panel = div()
            .debug_selector(|| "walkthrough-review".into())
            .flex()
            .flex_col()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(purple.opacity(0.3))
            .bg(purple.opacity(0.04))
            .px_4()
            .py(px(10.))
            .child(header);
        match data.structured() {
            Some(structured) => {
                panel = panel
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .child(markdown::render_markdown(
                                &data.summary,
                                "walkthrough-summary",
                                window,
                                cx,
                            )),
                    )
                    .children(self.render_findings_summary(p, cx))
                    .children(self.render_cohorts(structured, p, cx));
            }
            None => {
                panel = panel.child(
                    div()
                        .debug_selector(|| "walkthrough-markdown".into())
                        .child(markdown::render_markdown(
                            &data.summary,
                            "walkthrough-markdown",
                            window,
                            cx,
                        )),
                );
            }
        }
        Some(panel.into_any_element())
    }

    /// The cohort table: name, files (each opens in the diff), summary.
    fn render_cohorts(
        &self,
        review: &StructuredReview,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if review.cohorts.is_empty() {
            return None;
        }
        let cell = |w: Option<f32>| {
            let el = div().px_2().py(px(6.)).text_size(px(TEXT_XS));
            match w {
                Some(w) => el.w(px(w)).flex_shrink_0(),
                None => el.flex_1().min_w_0(),
            }
        };
        let mut table = div()
            .debug_selector(|| "walkthrough-cohorts".into())
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .bg(p.raised.opacity(0.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(cell(Some(150.)).child("Cohort"))
                    .child(cell(None).child("Files"))
                    .child(cell(None).child("Summary")),
            );
        for (row, cohort) in review.cohorts.iter().enumerate() {
            let files = cohort.files.iter().enumerate().map(|(i, path)| {
                // The file name stays readable when the column truncates: the directory is
                // dimmed and shrinks first, and the tooltip carries the full path.
                let (dir, name) = split_path(path);
                let (dir, name) = (dir.to_string(), name.to_string());
                let (path, tip) = (path.clone(), SharedString::from(path.clone()));
                let id = format!("cohort-file-{row}-{i}");
                let selector = id.clone();
                div()
                    .id(SharedString::from(id))
                    .debug_selector(move || selector.clone())
                    .flex()
                    .min_w_0()
                    .font_family(CODE_FONT_FAMILY)
                    .text_size(px(11.))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.open_cohort_file(&path, window, cx)
                    }))
                    .when(!dir.is_empty(), |el| {
                        el.child(div().min_w_0().truncate().text_color(p.muted).child(dir))
                    })
                    .child(div().flex_shrink_0().text_color(p.accent).child(name))
            });
            table = table.child(
                div()
                    .flex()
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .child(
                        cell(Some(150.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(cohort.name.clone()),
                    )
                    .child(cell(None).flex().flex_col().gap(px(2.)).children(files))
                    .child(cell(None).text_color(p.muted).child(cohort.summary.clone())),
            );
        }
        Some(table)
    }

    /// A cohort's file: the Files section, scrolled to it.
    pub fn open_cohort_file(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_section(Section::Files, window, cx);
        self.pane
            .update(cx, |pane, cx| pane.scroll_to_file(path, cx));
        self.tree.update(cx, |tree, cx| tree.reveal(path, cx));
    }
}

/// Splits `a/b/c.rs` into `("a/b/", "c.rs")`; a bare name has an empty directory.
fn split_path(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => path.split_at(i + 1),
        None => ("", path),
    }
}

#[cfg(test)]
mod tests {
    use super::split_path;

    #[test]
    fn split_path_keeps_the_slash_with_the_directory() {
        assert_eq!(split_path("native/src/app.rs"), ("native/src/", "app.rs"));
        assert_eq!(split_path("README.md"), ("", "README.md"));
    }
}
