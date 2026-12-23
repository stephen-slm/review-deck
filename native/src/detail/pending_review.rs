//! The pending review: staged comments (`draftReviewStore`), the bar above the diff that
//! submits them (`PendingReviewBar.tsx`), and the drafts shown inline at their lines.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, SharedString, WeakEntity, Window, div,
    prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::{IconName, IconNamed};
use review_deck_core::github::DraftThread;

use super::composer::{draft_thread, location};
use super::diff_model::Side;
use super::diff_pane::BlockAnchor;
use super::header::{action_contents, icon};
use super::threads::{box_button, chip};
use super::view::PrDetail;
use crate::assets::AppIcon;
use crate::prs::{outcome_unknown, unconfirmed_message};
use crate::theme::Palette;
use crate::views::{TEXT_SM, TEXT_XS};

/// A staged review comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftComment {
    pub id: u64,
    pub path: String,
    pub side: Side,
    pub start_line: u32,
    /// The last line of the range, where the comment shows.
    pub line: u32,
    pub body: String,
}

impl DraftComment {
    pub fn anchor(&self) -> BlockAnchor {
        BlockAnchor::Line {
            path: self.path.clone(),
            side: self.side,
            line: self.line,
        }
    }

    pub fn thread(&self) -> DraftThread {
        draft_thread(
            &self.path,
            self.side,
            self.start_line,
            self.line,
            &self.body,
        )
    }

    pub fn location(&self) -> String {
        location(&self.path, self.side, self.start_line, self.line)
    }
}

/// Drafts per PR node ID, for the session.
#[derive(Clone, Debug, Default)]
pub struct DraftReviews {
    drafts: HashMap<String, Vec<DraftComment>>,
    next_id: u64,
}

impl DraftReviews {
    pub fn get(&self, node_id: &str) -> &[DraftComment] {
        self.drafts.get(node_id).map_or(&[], Vec::as_slice)
    }

    pub fn add(
        &mut self,
        node_id: &str,
        path: String,
        side: Side,
        start_line: u32,
        line: u32,
        body: String,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.drafts
            .entry(node_id.to_owned())
            .or_default()
            .push(DraftComment {
                id,
                path,
                side,
                start_line,
                line,
                body,
            });
        id
    }

    pub fn remove(&mut self, node_id: &str, id: u64) {
        if let Some(drafts) = self.drafts.get_mut(node_id) {
            drafts.retain(|d| d.id != id);
        }
    }

    pub fn clear(&mut self, node_id: &str) {
        self.drafts.remove(node_id);
    }
}

/// The review events the bar submits.
pub const EVENTS: [&str; 3] = ["COMMENT", "APPROVE", "REQUEST_CHANGES"];

impl PrDetail {
    pub fn drafts(&self, cx: &App) -> Vec<DraftComment> {
        self.state.read(cx).drafts.get(&self.node_id).to_vec()
    }

    pub fn pending_expanded(&self) -> bool {
        self.review.pending_expanded
    }

    pub fn toggle_pending_review(&mut self, cx: &mut Context<Self>) {
        self.review.pending_expanded = !self.review.pending_expanded;
        cx.notify();
    }

    pub fn remove_draft(&mut self, id: u64, cx: &mut Context<Self>) {
        let node = self.node_id.clone();
        self.state
            .update(cx, |state, _| state.drafts.remove(&node, id));
        self.sync_blocks(cx);
        cx.notify();
    }

    /// "Discard all".
    pub fn discard_drafts(&mut self, cx: &mut Context<Self>) {
        let node = self.node_id.clone();
        self.state.update(cx, |state, _| state.drafts.clear(&node));
        self.review.pending_expanded = false;
        self.sync_blocks(cx);
        cx.notify();
    }

    /// `SubmitBatchReview(pr, body, event, drafts)`; on success the drafts and summary clear
    /// and the page refreshes, as the review changed its state.
    pub fn submit_pending_review(
        &mut self,
        event: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drafts = self.drafts(cx);
        if drafts.is_empty() || self.review.pending_submitting.is_some() {
            return;
        }
        let body = self.review.review_body_input.read(cx).value().to_string();
        let threads: Vec<DraftThread> = drafts.iter().map(DraftComment::thread).collect();
        let submitted: Vec<u64> = drafts.iter().map(|d| d.id).collect();
        let node = self.node_id.clone();
        self.review.pending_submitting = Some(event);
        self.review.pending_error = None;
        self.spawn_action_in(
            move |core| {
                core.pull_requests()
                    .submit_batch_review(&node, &body, event, &threads)
            },
            move |this, result, window, cx| {
                match result {
                    Ok(()) => {
                        this.review.pending_submitting = None;
                        let node = this.node_id.clone();
                        this.state.update(cx, |state, _| {
                            for id in submitted {
                                state.drafts.remove(&node, id);
                            }
                        });
                        this.review
                            .review_body_input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        this.review.pending_expanded = false;
                        this.sync_blocks(cx);
                        this.refresh(cx);
                    }
                    Err(error) if outcome_unknown(&error) => {
                        this.reconcile_after_refresh(
                            move |this, refreshed, _| {
                                this.review.pending_submitting = None;
                                this.review.pending_error = Some(unconfirmed_message(
                                    "the review submission",
                                    &error,
                                    refreshed,
                                    "Check that the review and its comments are not already on GitHub before submitting again.",
                                ));
                            },
                            cx,
                        );
                    }
                    Err(error) => {
                        this.review.pending_submitting = None;
                        this.review.pending_error = Some(error.to_string());
                    }
                }
            },
            window,
            cx,
        );
        cx.notify();
    }

    /// The bar above the diff; nothing without drafts.
    pub(super) fn render_pending_review_bar(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let drafts = self.drafts(cx);
        if drafts.is_empty() {
            return None;
        }
        let expanded = self.review.pending_expanded;
        let count = drafts.len();
        let summary = div()
            .id("pending-review-toggle")
            .debug_selector(|| "pending-review-toggle".into())
            .flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .text_size(px(TEXT_SM))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .hover(move |s| s.bg(p.accent.opacity(0.1)))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_pending_review(cx)))
            .child(icon(
                if expanded {
                    IconName::ChevronDown.path()
                } else {
                    IconName::ChevronRight.path()
                },
                16.,
            ))
            .child(icon(AppIcon::MessageSquare.path(), 16.).text_color(p.accent))
            .child(
                div()
                    .debug_selector(|| "pending-review-count".into())
                    .child(format!(
                        "{count} pending comment{}",
                        if count == 1 { "" } else { "s" }
                    )),
            )
            .child(
                div()
                    .ml_auto()
                    .text_size(px(TEXT_XS))
                    .text_color(p.muted)
                    .child("Click to review & submit"),
            );
        let mut bar = div()
            .debug_selector(|| "pending-review-bar".into())
            .flex_shrink_0()
            .mx_3()
            .mt_2()
            .rounded_md()
            .border_1()
            .border_color(p.accent.opacity(0.3))
            .bg(p.accent.opacity(0.05))
            .child(summary);
        if !expanded {
            return Some(bar.into_any_element());
        }
        let submitting = self.review.pending_submitting;
        let list = div()
            .id("pending-review-drafts")
            .max_h(px(240.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .children(drafts.iter().map(|draft| {
                let id = draft.id;
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.panel)
                    .px_2()
                    .py(px(6.))
                    .text_size(px(TEXT_XS))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_family(crate::theme::CODE_FONT_FAMILY)
                                    .text_color(p.muted)
                                    .truncate()
                                    .child(draft.location()),
                            )
                            .child(div().mt(px(2.)).child(draft.body.clone())),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("pending-remove-{id}")))
                            .debug_selector(move || format!("pending-remove-{id}"))
                            .flex_shrink_0()
                            .rounded_sm()
                            .p(px(2.))
                            .text_color(p.muted)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(p.deleted))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.remove_draft(id, cx)
                            }))
                            .child(icon(AppIcon::Trash2.path(), 12.)),
                    )
            }));
        let event_button = |event: &'static str, label: &'static str, cx: &mut Context<Self>| {
            let (glyph, bg, fg): (SharedString, Option<gpui::Hsla>, gpui::Hsla) = match event {
                "APPROVE" => (
                    AppIcon::CircleCheck.path(),
                    Some(gpui::rgb(0x16a34a).into()),
                    gpui::white(),
                ),
                "REQUEST_CHANGES" => (
                    IconName::CircleX.path(),
                    Some(gpui::rgb(0xdc2626).into()),
                    gpui::white(),
                ),
                _ => (AppIcon::Send.path(), None, p.text),
            };
            let busy = submitting == Some(event);
            let selector = format!("pending-submit-{event}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .rounded_md()
                .px_3()
                .py(px(6.))
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .map(|el| match bg {
                    Some(bg) => el.bg(bg),
                    None => el.border_1().border_color(p.border).bg(p.panel),
                })
                .when(submitting.is_some() && !busy, |el| el.opacity(0.5))
                .when(submitting.is_none(), |el| {
                    el.cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.submit_pending_review(event, window, cx)
                        }))
                })
                .child(action_contents(glyph, 12., label, None, fg, p, busy))
        };
        let buttons = div()
            .flex()
            .items_center()
            .gap_2()
            .child(event_button("COMMENT", "Comment", cx))
            .child(event_button("APPROVE", "Approve", cx))
            .child(event_button("REQUEST_CHANGES", "Request Changes", cx))
            .child(
                div()
                    .id("pending-discard")
                    .debug_selector(|| "pending-discard".into())
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(6.))
                    .text_size(px(TEXT_XS))
                    .text_color(p.muted)
                    .map(|el| {
                        if submitting.is_some() {
                            el.opacity(0.5)
                        } else {
                            el.cursor_pointer()
                                .hover(move |s| s.text_color(p.deleted))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.discard_drafts(cx)
                                }))
                        }
                    })
                    .child(icon(AppIcon::Trash2.path(), 12.))
                    .child("Discard all"),
            );
        bar = bar.child(
            div()
                .border_t_1()
                .border_color(p.border)
                .px_3()
                .py_3()
                .flex()
                .flex_col()
                .gap_3()
                .child(list)
                .child(Input::new(&self.review.review_body_input))
                .when_some(self.review.pending_error.clone(), |el, error| {
                    el.child(
                        div()
                            .debug_selector(|| "pending-review-error".into())
                            .text_size(px(TEXT_XS))
                            .text_color(p.deleted)
                            .child(error),
                    )
                })
                .child(buttons),
        );
        Some(bar.into_any_element())
    }
}

/// A staged comment shown at its line.
pub(super) fn render_inline_draft(
    weak: &WeakEntity<PrDetail>,
    id: u64,
    cx: &mut App,
) -> AnyElement {
    let Some(this) = weak.upgrade() else {
        return div().into_any_element();
    };
    let Some(draft) = this.read(cx).drafts(cx).into_iter().find(|d| d.id == id) else {
        return div().into_any_element();
    };
    let p = Palette::current(cx);
    let weak = weak.clone();
    div()
        .debug_selector(move || format!("inline-draft-{id}"))
        .mx_2()
        .my_1()
        .rounded_md()
        .border_1()
        .border_dashed()
        .border_color(p.accent.opacity(0.6))
        .bg(p.accent.opacity(0.05))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(6.))
                .text_size(px(TEXT_XS))
                .child(chip("Pending", p.accent.opacity(0.2), p.accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(crate::theme::CODE_FONT_FAMILY)
                        .text_color(p.muted)
                        .child(draft.location()),
                )
                .child(
                    box_button(
                        format!("inline-draft-remove-{id}"),
                        AppIcon::Trash2.path(),
                        None,
                        false,
                        false,
                        p,
                    )
                    .on_click(move |_: &ClickEvent, _, cx| {
                        weak.update(cx, |this, cx| this.remove_draft(id, cx)).ok();
                    }),
                ),
        )
        .child(div().px_3().pb_2().text_size(px(TEXT_XS)).child(draft.body))
        .into_any_element()
}
