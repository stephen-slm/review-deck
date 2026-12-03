//! The new-comment form under selected diff lines (`CommentForm` in `InlineComment.tsx`) and
//! the template menu every comment box shares (`TemplateDropdown.tsx`).
//!
//! As the web form: Cmd+Enter posts the comment at once as a one-comment review
//! (`SubmitBatchReview(pr, "", "COMMENT", [thread])`), Shift+Enter stages it in the pending
//! review, Escape closes the form. Unlike the web form, which commented on one head-side
//! line, the selection may be a range on either side.

use gpui::{
    AnyElement, App, ClickEvent, Context, Corner, Focusable, FontWeight, SharedString, WeakEntity,
    Window, anchored, deferred, div, prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, IconNamed};
use review_deck_core::github::DraftThread;

use super::diff_model::Side;
use super::header::icon;
use super::threads::{COMPOSER_CONTEXT, ComposerTarget, TemplateTarget, box_button};
use super::view::PrDetail;
use crate::assets::AppIcon;
use crate::theme::Palette;
use crate::ui::toast::ToastKind;
use crate::views::TEXT_XS;

/// GitHub's side names.
pub fn side_name(side: Side) -> &'static str {
    match side {
        Side::Old => "LEFT",
        Side::New => "RIGHT",
    }
}

/// The review thread input for `body` on `start..=end` of `path`.
pub fn draft_thread(path: &str, side: Side, start: u32, end: u32, body: &str) -> DraftThread {
    DraftThread {
        path: path.to_owned(),
        line: end as i64,
        body: body.to_owned(),
        side: side_name(side).to_owned(),
        start_line: if start < end { start as i64 } else { 0 },
    }
}

/// `path:12`, `path:10-12`, with the base side marked.
pub fn location(path: &str, side: Side, start: u32, end: u32) -> String {
    let lines = if start < end {
        format!("{start}-{end}")
    } else {
        end.to_string()
    };
    match side {
        Side::New => format!("{path}:{lines}"),
        Side::Old => format!("{path}:{lines} (base)"),
    }
}

/// Appends a template to a box's text on a new line (`prev ? prev + "\n" + body : body`).
pub fn append_template(previous: &str, template: &str) -> String {
    if previous.is_empty() {
        template.to_owned()
    } else {
        format!("{previous}\n{template}")
    }
}

impl ComposerTarget {
    pub fn draft_thread(&self, body: &str) -> DraftThread {
        draft_thread(&self.path, self.side, self.start_line, self.end_line, body)
    }
}

impl PrDetail {
    pub fn composer(&self) -> Option<&ComposerTarget> {
        self.review.composer.as_ref()
    }

    /// Lines were chosen in the diff: the form opens under the last one. Text typed for an
    /// earlier selection is kept.
    pub fn open_composer(
        &mut self,
        path: String,
        side: Side,
        start_line: u32,
        end_line: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // As `DiffView`: comments go on head-side lines only (`line.type !== "del"`), and
        // the selection cannot move while a comment is being posted.
        if self.core.is_none() || side != Side::New || self.review.composer_submitting {
            return;
        }
        let was_open = self.review.composer.is_some();
        // Opened from the diff; `toggle_tour_comment` marks it as the tour's afterwards.
        self.ai.tour_composer = None;
        self.review.composer = Some(ComposerTarget {
            path,
            side,
            start_line,
            end_line,
        });
        self.review.composer_error = None;
        self.review.composer_input.update(cx, |input, cx| {
            if !was_open {
                input.set_value("", window, cx);
            }
            input.focus(window, cx);
        });
        self.sync_blocks(cx);
        cx.notify();
    }

    pub fn close_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai.tour_composer = None;
        if self.review.composer.take().is_none() {
            return;
        }
        if self.review.template_menu == Some(TemplateTarget::Composer) {
            self.review.template_menu = None;
        }
        self.review.composer_submitting = false;
        self.review
            .composer_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.pane.update(cx, |pane, cx| pane.clear_selection(cx));
        self.pane.read(cx).focus_handle(cx).focus(window);
        self.sync_blocks(cx);
        cx.notify();
    }

    /// Cmd+Enter or "Add single comment": a one-comment review, posted now.
    pub fn submit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.review.composer.clone() else {
            return;
        };
        let body = self
            .review
            .composer_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if body.is_empty() || self.review.composer_submitting {
            return;
        }
        self.review.composer_submitting = true;
        self.review.composer_error = None;
        let thread = target.draft_thread(&body);
        let node = self.node_id.clone();
        self.spawn_action_in(
            move |core| {
                core.pull_requests()
                    .submit_batch_review(&node, "", "COMMENT", &[thread])
                    .map_err(|e| e.to_string())
            },
            move |this, result, window, cx| {
                this.review.composer_submitting = false;
                match result {
                    Ok(()) => {
                        if this.review.composer.as_ref() == Some(&target) {
                            this.close_composer(window, cx);
                        }
                        this.load_comments(cx);
                    }
                    Err(error) => {
                        this.review.composer_error = Some(error.clone());
                        this.toast(error, ToastKind::Error, cx);
                    }
                }
            },
            window,
            cx,
        );
        cx.notify();
    }

    /// Shift+Enter or "Start a review" / "Add to review": the comment joins the pending
    /// review.
    pub fn stage_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.review.composer.clone() else {
            return;
        };
        let body = self
            .review
            .composer_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if body.is_empty() || self.review.composer_submitting {
            return;
        }
        let node = self.node_id.clone();
        self.state.update(cx, |state, _| {
            state.drafts.add(
                &node,
                target.path.clone(),
                target.side,
                target.start_line,
                target.end_line,
                body,
            )
        });
        self.close_composer(window, cx);
    }

    pub(super) fn toggle_template_menu(&mut self, target: TemplateTarget, cx: &mut Context<Self>) {
        self.review.template_menu = if self.review.template_menu == Some(target) {
            None
        } else {
            Some(target)
        };
        cx.notify();
    }

    /// A template chosen from the menu, appended to the box it belongs to.
    pub fn insert_template(
        &mut self,
        target: TemplateTarget,
        template: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = match target {
            TemplateTarget::Reply => self.review.reply_input.clone(),
            TemplateTarget::Composer => self.review.composer_input.clone(),
            TemplateTarget::General => self.review.comment_input.clone(),
        };
        input.update(cx, |input, cx| {
            let text = append_template(&input.value(), template);
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        self.review.template_menu = None;
        cx.notify();
    }
}

/// `TemplateDropdown`: nothing without templates; otherwise a button whose menu opens above
/// it.
pub(super) fn template_dropdown(
    weak: &WeakEntity<PrDetail>,
    target: TemplateTarget,
    prefix: &str,
    view: &PrDetail,
    cx: &App,
) -> Option<AnyElement> {
    let templates = view.settings.review_templates.clone();
    if templates.is_empty() {
        return None;
    }
    let p = Palette::current(cx);
    let open = view.review.template_menu == Some(target);
    let toggle = {
        let weak = weak.clone();
        div()
            .id(SharedString::from(format!("{prefix}-templates")))
            .debug_selector({
                let prefix = prefix.to_owned();
                move || format!("{prefix}-templates")
            })
            .flex()
            .items_center()
            .justify_center()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .px_2()
            .py_1()
            .text_color(p.muted)
            .cursor_pointer()
            .hover(move |s| s.bg(p.raised).text_color(p.text))
            .on_click(move |_: &ClickEvent, _, cx| {
                weak.update(cx, |this, cx| this.toggle_template_menu(target, cx))
                    .ok();
            })
            .child(icon(AppIcon::FileText.path(), 12.))
            .child(icon(IconName::ChevronDown.path(), 10.))
    };
    let menu = open.then(|| {
        let items = templates.into_iter().enumerate().map(|(index, template)| {
            let weak = weak.clone();
            let body = template.body.clone();
            div()
                .id(SharedString::from(format!("{prefix}-template-{index}")))
                .debug_selector({
                    let prefix = prefix.to_owned();
                    move || format!("{prefix}-template-{index}")
                })
                .w_full()
                .px_3()
                .py(px(6.))
                .text_size(px(TEXT_XS))
                .cursor_pointer()
                .hover(move |s| s.bg(p.raised))
                .on_click(move |_: &ClickEvent, window, cx| {
                    weak.update(cx, |this, cx| {
                        this.insert_template(target, &body, window, cx)
                    })
                    .ok();
                })
                .child(template.name)
        });
        let close = weak.clone();
        deferred(
            anchored()
                .anchor(Corner::BottomRight)
                .snap_to_window_with_margin(px(8.))
                .child(
                    div()
                        .occlude()
                        .min_w(px(160.))
                        .rounded_md()
                        .border_1()
                        .border_color(p.border)
                        .bg(p.panel)
                        .shadow_md()
                        .py_1()
                        .on_mouse_down_out(move |_, _, cx| {
                            close
                                .update(cx, |this, cx| {
                                    if this.review.template_menu == Some(target) {
                                        this.review.template_menu = None;
                                        cx.notify();
                                    }
                                })
                                .ok();
                        })
                        .children(items),
                ),
        )
        .with_priority(2)
    });
    Some(
        div()
            .relative()
            .child(toggle)
            .when_some(menu, |el, menu| {
                // Anchored at the button's top-right corner, so the menu opens above it.
                el.child(div().absolute().top_0().right_0().child(menu))
            })
            .into_any_element(),
    )
}

/// The composer block in the diff.
pub(super) fn render_composer(
    weak: &WeakEntity<PrDetail>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(this) = weak.upgrade() else {
        return div().into_any_element();
    };
    this.update(cx, |view, cx| composer(view, weak, window, cx))
}

/// [`render_composer`] for a caller that already has the page, as its own render.
pub(super) fn composer(
    view: &PrDetail,
    weak: &WeakEntity<PrDetail>,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(target) = view.review.composer.clone() else {
        return div().into_any_element();
    };
    let input = view.review.composer_input.clone();
    let submitting = view.review.composer_submitting;
    let error = view.review.composer_error.clone();
    let staged = !view.drafts(cx).is_empty();
    let templates = template_dropdown(weak, TemplateTarget::Composer, "composer", view, cx);
    let p = Palette::current(cx);
    let empty = input.read(cx).value().trim().is_empty();

    let post = {
        let weak = weak.clone();
        box_button(
            "composer-post",
            if submitting {
                IconName::LoaderCircle.path()
            } else {
                AppIcon::Send.path()
            },
            Some("Add single comment"),
            true,
            empty || submitting,
            p,
        )
        .tooltip(|window, cx| Tooltip::new("Post now (\u{2318}+Enter)").build(window, cx))
        .when(!empty && !submitting, |el| {
            el.on_click(move |_: &ClickEvent, window, cx| {
                weak.update(cx, |this, cx| this.submit_composer(window, cx))
                    .ok();
            })
        })
    };
    let stage = {
        let weak = weak.clone();
        box_button(
            "composer-stage",
            AppIcon::MessageSquare.path(),
            Some(if staged {
                "Add to review"
            } else {
                "Start a review"
            }),
            false,
            empty,
            p,
        )
        .tooltip(|window, cx| {
            Tooltip::new("Stage for batch review (\u{21e7}+Enter)").build(window, cx)
        })
        .text_color(p.accent)
        .border_color(p.accent.opacity(0.5))
        .bg(p.accent.opacity(0.1))
        .when(!empty, |el| {
            el.on_click(move |_: &ClickEvent, window, cx| {
                weak.update(cx, |this, cx| this.stage_composer(window, cx))
                    .ok();
            })
        })
    };
    let cancel = {
        let weak = weak.clone();
        box_button(
            "composer-cancel",
            IconName::CircleX.path(),
            Some("Cancel"),
            false,
            false,
            p,
        )
        .on_click(move |_: &ClickEvent, window, cx| {
            weak.update(cx, |this, cx| this.close_composer(window, cx))
                .ok();
        })
    };
    div()
        .debug_selector(|| "comment-composer".into())
        .key_context(COMPOSER_CONTEXT)
        .mx_2()
        .my_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(p.accent.opacity(0.5))
        .bg(p.panel)
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(TEXT_XS))
                .text_color(p.muted)
                .child(icon(AppIcon::MessageSquare.path(), 12.))
                .child(div().font_weight(FontWeight::MEDIUM).child(
                    if target.start_line < target.end_line {
                        format!(
                            "Comment on lines {}\u{2013}{}",
                            target.start_line, target.end_line
                        )
                    } else {
                        format!("Comment on line {}", target.end_line)
                    },
                ))
                .when(target.side == Side::Old, |el| el.child("(base)")),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&input)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(post)
                        .child(stage)
                        .children(templates)
                        .child(cancel),
                ),
        )
        .when_some(error, |el, error| {
            el.child(
                div()
                    .debug_selector(|| "composer-error".into())
                    .text_size(px(TEXT_XS))
                    .text_color(p.deleted)
                    .child(error),
            )
        })
        .into_any_element()
}
