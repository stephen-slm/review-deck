//! The Conversation tab: `CommentsTab.tsx` (top-level comments and review threads, here
//! grouped by file, with replies, resolving and "Go to thread"), a box for a new general
//! comment, and `ActivityTimeline.tsx` behind an Activity toggle.

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, Hsla, SharedString, Window, div, prelude::*,
    px,
};
use gpui_component::input::Input;
use gpui_component::{IconName, IconNamed};
use review_deck_core::github::models::{IssueComment, PrComments, PrCommit, Review, ReviewThread};
use review_deck_core::services::format::time_ago;
use review_deck_core::time::is_go_zero;

use super::header::{icon, user_avatar};
use super::threads::{
    ConversationView, GENERAL_CONTEXT, ReplyOrigin, TemplateTarget, box_button, chip,
    diff_hunk_snippet, is_outdated, outdated_chip, render_reply_box,
};
use super::view::PrDetail;
use crate::assets::AppIcon;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::ui::badges;
use crate::ui::markdown;
use crate::ui::toast::ToastKind;
use crate::views::{TEXT_SM, TEXT_XS, card_bg};

/// A selectable row of the comments list, in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConversationItem {
    Comment(String),
    Thread(String),
}

/// A child of the comments list, so the selection can be scrolled into view.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Entry {
    CommentsHeader(usize),
    Comment(String),
    ThreadsHeader(usize),
    File(String, usize),
    Thread(String),
    General,
}

/// The kinds of activity (`TimelineEvent.type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Commit,
    Comment,
    Review,
    Thread,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineEvent {
    pub id: String,
    pub kind: EventKind,
    pub timestamp: DateTime<Utc>,
    pub author: String,
    pub author_avatar: String,
    pub title: String,
    pub body: Option<String>,
    pub meta: Option<String>,
}

/// `buildTimeline`: commits, comments, threads (their first comment) and submitted reviews,
/// newest first.
pub fn build_timeline(
    commits: &[PrCommit],
    issue_comments: &[&IssueComment],
    threads: &[&ReviewThread],
    reviews: &[&Review],
) -> Vec<TimelineEvent> {
    let mut events = Vec::new();
    for c in commits {
        events.push(TimelineEvent {
            id: format!("commit-{}", c.oid),
            kind: EventKind::Commit,
            timestamp: *c.committed_date,
            author: if c.author_login.is_empty() {
                c.author_name.clone()
            } else {
                c.author_login.clone()
            },
            author_avatar: c.author_avatar.clone(),
            title: c.message_headline.clone(),
            body: None,
            meta: Some(format!("+{} -{}", c.additions, c.deletions)),
        });
    }
    for c in issue_comments {
        events.push(TimelineEvent {
            id: format!("comment-{}", c.id),
            kind: EventKind::Comment,
            timestamp: *c.created_at,
            author: c.author.clone(),
            author_avatar: c.author_avatar.clone(),
            title: "commented".into(),
            body: Some(c.body.clone()),
            meta: None,
        });
    }
    for t in threads {
        let Some(first) = t.comments.first() else {
            continue;
        };
        events.push(TimelineEvent {
            id: format!("thread-{}", t.id),
            kind: EventKind::Thread,
            timestamp: *first.created_at,
            author: first.author.clone(),
            author_avatar: first.author_avatar.clone(),
            title: format!("commented on {}", t.path),
            body: Some(first.body.clone()),
            meta: t.is_resolved.then(|| "resolved".into()),
        });
    }
    for r in reviews {
        if r.state == "PENDING" {
            continue;
        }
        let verb = match r.state.as_str() {
            "APPROVED" => "approved",
            "CHANGES_REQUESTED" => "requested changes",
            "DISMISSED" => "dismissed review",
            _ => "reviewed",
        };
        events.push(TimelineEvent {
            id: format!("review-{}", r.id),
            kind: EventKind::Review,
            timestamp: *r.submitted_at,
            author: r.author.clone(),
            author_avatar: r.author_avatar.clone(),
            title: verb.into(),
            body: (!r.body.is_empty()).then(|| r.body.clone()),
            meta: Some(r.state.clone()),
        });
    }
    // Stable, so equal times keep the order above, as `Array.sort`.
    events.sort_by_key(|e| std::cmp::Reverse(e.timestamp));
    events
}

/// The first `limit` characters and `...` (`body.slice(0, n) + "..."`).
pub fn truncate(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((at, _)) => format!("{}...", &text[..at]),
        None => text.to_owned(),
    }
}

/// Threads grouped by file, files in order of their first thread.
pub fn threads_by_file<'a>(threads: &[&'a ReviewThread]) -> Vec<(String, Vec<&'a ReviewThread>)> {
    let mut groups: Vec<(String, Vec<&ReviewThread>)> = Vec::new();
    for thread in threads {
        match groups.iter_mut().find(|(path, _)| *path == thread.path) {
            Some((_, list)) => list.push(thread),
            None => groups.push((thread.path.clone(), vec![thread])),
        }
    }
    groups
}

impl PrDetail {
    fn conversation_entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        let comments = self.visible_issue_comments();
        if !comments.is_empty() {
            entries.push(Entry::CommentsHeader(comments.len()));
            entries.extend(comments.iter().map(|c| Entry::Comment(c.id.clone())));
        }
        let threads = self.visible_threads();
        if !threads.is_empty() {
            entries.push(Entry::ThreadsHeader(threads.len()));
            for (path, list) in threads_by_file(&threads) {
                entries.push(Entry::File(path, list.len()));
                entries.extend(list.iter().map(|t| Entry::Thread(t.id.clone())));
            }
        }
        entries.push(Entry::General);
        entries
    }

    /// The comments and threads `j`/`k` move between.
    pub fn conversation_items(&self) -> Vec<ConversationItem> {
        self.conversation_entries()
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Comment(id) => Some(ConversationItem::Comment(id)),
                Entry::Thread(id) => Some(ConversationItem::Thread(id)),
                _ => None,
            })
            .collect()
    }

    /// The items' GitHub URLs, for Enter; `None` on the activity view, where `j`/`k` scroll.
    pub(super) fn conversation_urls(&self) -> Option<Vec<String>> {
        if self.review.conversation_view != ConversationView::Comments {
            return None;
        }
        let comments = self.comments.value.as_ref();
        Some(
            self.conversation_items()
                .into_iter()
                .map(|item| match item {
                    ConversationItem::Comment(id) => comments
                        .and_then(|c| c.issue_comments.iter().find(|c| c.id == id))
                        .map(|c| c.url.clone()),
                    ConversationItem::Thread(id) => self.thread(&id).map(|t| t.url.clone()),
                })
                .map(Option::unwrap_or_default)
                .collect(),
        )
    }

    pub(super) fn scroll_conversation_to_selection(&self) {
        let Some(row) = self.selected_row else {
            return;
        };
        let mut items = 0;
        for (index, entry) in self.conversation_entries().iter().enumerate() {
            if matches!(entry, Entry::Comment(_) | Entry::Thread(_)) {
                if items == row {
                    self.conversation_scroll.scroll_to_item(index);
                    return;
                }
                items += 1;
            }
        }
    }

    /// Space: folds or unfolds the selected comment or thread.
    pub(super) fn toggle_selected_comment(&mut self, cx: &mut Context<Self>) {
        if self.section != super::view::Section::Conversation {
            return;
        }
        let Some(item) = self
            .selected_row
            .and_then(|row| self.conversation_items().into_iter().nth(row))
        else {
            return;
        };
        let (ConversationItem::Comment(id) | ConversationItem::Thread(id)) = item;
        self.toggle_list_collapsed(&id, cx);
    }

    pub fn conversation_view(&self) -> ConversationView {
        self.review.conversation_view
    }

    pub fn set_conversation_view(&mut self, view: ConversationView, cx: &mut Context<Self>) {
        if self.review.conversation_view != view {
            self.review.conversation_view = view;
            self.selected_row = None;
            cx.notify();
        }
    }

    /// The conversation tab's count: the comments and threads it lists.
    pub fn conversation_count(&self) -> Option<usize> {
        self.comments
            .value
            .as_ref()
            .map(|_| self.visible_issue_comments().len() + self.visible_threads().len())
    }

    /// `AddPRComment(pr, body.trim())`, then the comments refresh.
    pub fn submit_general_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.review.comment_input.read(cx).value().trim().to_owned();
        if body.is_empty() || self.review.commenting {
            return;
        }
        self.review.commenting = true;
        let node = self.node_id.clone();
        self.spawn_action_in(
            move |core| {
                core.pull_requests()
                    .add_pr_comment(&node, &body)
                    .map_err(|e| e.to_string())
            },
            |this, result, window, cx| {
                this.review.commenting = false;
                match result {
                    Ok(_) => {
                        this.review
                            .comment_input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        this.load_comments(cx);
                    }
                    Err(error) => this.toast(error, ToastKind::Error, cx),
                }
            },
            window,
            cx,
        );
        cx.notify();
    }

    /// The activity events from the raw comments and reviews, as `ActivityTimeline` got them
    /// (it applied no user filters).
    pub fn timeline(&self) -> Vec<TimelineEvent> {
        let empty = PrComments::default();
        let comments = self.comments.value.as_ref().unwrap_or(&empty);
        let issue: Vec<&IssueComment> = comments.issue_comments.iter().collect();
        let threads: Vec<&ReviewThread> = comments.review_threads.iter().collect();
        let reviews: Vec<&Review> = self
            .pr
            .as_ref()
            .map_or_else(Vec::new, |pr| pr.reviews.iter().collect());
        build_timeline(
            self.commits.value.as_deref().unwrap_or_default(),
            &issue,
            &threads,
            &reviews,
        )
    }

    // ---- Rendering ------------------------------------------------------------------------

    pub(super) fn render_conversation(
        &self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.review.conversation_view;
        let toggle = |id: &'static str, label: String, target: ConversationView| {
            let active = view == target;
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .rounded_md()
                .px_3()
                .py_1()
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active { p.text } else { p.muted })
                .when(active, |el| el.bg(p.raised))
                .cursor_pointer()
                .hover(move |s| s.text_color(p.text))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_conversation_view(target, cx)
                }))
                .child(label)
        };
        let unresolved = self
            .visible_threads()
            .iter()
            .filter(|t| !t.is_resolved)
            .count();
        let bar = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(p.border_subtle)
            .child(toggle(
                "conversation-comments",
                "Comments".into(),
                ConversationView::Comments,
            ))
            .child(toggle(
                "conversation-activity",
                "Activity".into(),
                ConversationView::Activity,
            ))
            .when(unresolved > 0, |el| {
                el.child(
                    div()
                        .ml_auto()
                        .text_size(px(TEXT_XS))
                        .text_color(p.muted)
                        .child(format!("{unresolved} unresolved")),
                )
            });
        let body: Vec<AnyElement> = match view {
            ConversationView::Comments => self.render_comments(p, window, cx),
            ConversationView::Activity => vec![self.render_timeline(p, window, cx)],
        };
        div()
            .debug_selector(|| "detail-conversation".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(bar)
            .child(
                div()
                    .id("detail-conversation-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.conversation_scroll)
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(body),
            )
            .into_any_element()
    }

    fn render_comments(
        &self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let general = self.render_general_comment(p, cx);
        let Some(comments) = &self.comments.value else {
            let status = match &self.comments.error {
                Some(error) => div()
                    .debug_selector(|| "comments-error".into())
                    .rounded_lg()
                    .border_1()
                    .border_color(p.deleted.opacity(0.4))
                    .bg(p.deleted_bg)
                    .px_4()
                    .py_3()
                    .text_size(px(TEXT_SM))
                    .text_color(p.deleted)
                    .child(format!("Failed to load comments: {error}"))
                    .into_any_element(),
                None => div()
                    .py_12()
                    .flex()
                    .justify_center()
                    .gap_2()
                    .text_size(px(TEXT_SM))
                    .text_color(p.muted)
                    .child(icon(IconName::LoaderCircle.path(), 20.))
                    .child("Loading comments...")
                    .into_any_element(),
            };
            return vec![status, general];
        };
        let entries = self.conversation_entries();
        if entries.len() == 1 {
            return vec![
                div()
                    .debug_selector(|| "comments-empty".into())
                    .rounded_lg()
                    .border_1()
                    .border_dashed()
                    .border_color(p.border)
                    .px_4()
                    .py_8()
                    .flex()
                    .justify_center()
                    .text_size(px(TEXT_SM))
                    .italic()
                    .text_color(p.muted)
                    .child("No comments found for this pull request.")
                    .into_any_element(),
                general,
            ];
        }
        let threads = self.visible_threads();
        let any_unresolved = threads.iter().any(|t| !t.is_resolved);
        let any_resolved = threads.iter().any(|t| t.is_resolved);
        let mut item = 0usize;
        let mut out = Vec::new();
        let mut general = Some(general);
        for entry in entries {
            let element = match entry {
                Entry::CommentsHeader(count) => section_title(format!("Conversation ({count})"))
                    .debug_selector(|| "conversation-comments-header".into())
                    .into_any_element(),
                Entry::Comment(id) => {
                    let selected = self.selected_row == Some(item);
                    item += 1;
                    match comments.issue_comments.iter().find(|c| c.id == id) {
                        Some(comment) => {
                            self.render_issue_comment(comment, selected, p, window, cx)
                        }
                        None => div().into_any_element(),
                    }
                }
                Entry::ThreadsHeader(count) => div()
                    .mt_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        section_title(format!("Review threads ({count})"))
                            .debug_selector(|| "conversation-threads-header".into()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(any_unresolved, |el| {
                                el.child(
                                    outline_button("threads-resolve-all", "Resolve all", p)
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.set_all_resolved(true, cx)
                                        })),
                                )
                            })
                            .when(any_resolved, |el| {
                                el.child(
                                    outline_button("threads-unresolve-all", "Unresolve all", p)
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.set_all_resolved(false, cx)
                                        })),
                                )
                            }),
                    )
                    .into_any_element(),
                Entry::File(path, count) => div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(TEXT_XS))
                    .text_color(p.muted)
                    .child(icon(AppIcon::FileCode.path(), 14.))
                    .child(div().font_family(CODE_FONT_FAMILY).truncate().child(path))
                    .child(format!("({count})"))
                    .into_any_element(),
                Entry::Thread(id) => {
                    let selected = self.selected_row == Some(item);
                    item += 1;
                    match self.thread(&id) {
                        Some(thread) => {
                            self.render_thread_card(&thread.clone(), selected, p, window, cx)
                        }
                        None => div().into_any_element(),
                    }
                }
                Entry::General => general.take().unwrap_or_else(|| div().into_any_element()),
            };
            out.push(element);
        }
        out
    }

    fn render_issue_comment(
        &self,
        comment: &IssueComment,
        selected: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let collapsed = self.is_list_collapsed(&comment.id);
        let id = comment.id.clone();
        let url = comment.url.clone();
        let header = div()
            .id(SharedString::from(format!("comment-header-{id}")))
            .debug_selector({
                let id = id.clone();
                move || format!("comment-header-{id}")
            })
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(p.raised.opacity(0.3)))
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _: &ClickEvent, _, cx| this.toggle_list_collapsed(&id, cx)
            }))
            .child(chevron(collapsed, p))
            .when(!comment.author_avatar.is_empty(), |el| {
                el.child(user_avatar(&comment.author_avatar, &comment.author, 16., p))
            })
            .child(
                div()
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::MEDIUM)
                    .child(comment.author.clone()),
            )
            .child(
                div()
                    .text_size(px(TEXT_XS))
                    .text_color(p.muted)
                    .child(time_ago(*comment.created_at, Utc::now())),
            )
            .when(collapsed, |el| {
                el.child(
                    div()
                        .ml_auto()
                        .min_w_0()
                        .truncate()
                        .text_size(px(TEXT_XS))
                        .text_color(p.muted.opacity(0.7))
                        .child(truncate(&comment.body, 80)),
                )
            })
            .child(external_link(
                format!("comment-open-{id}"),
                url,
                !collapsed,
                p,
            ));
        div()
            .debug_selector({
                let id = id.clone();
                move || format!("conversation-comment-{id}")
            })
            .rounded_lg()
            .border_1()
            .border_color(if selected {
                p.accent
            } else {
                gpui::transparent_black()
            })
            .child(header)
            .when(!collapsed, |el| {
                el.child(self.comment_card(
                    &comment.id,
                    &comment.author,
                    &comment.author_avatar,
                    &comment.body,
                    &comment.created_at,
                    false,
                    p,
                    window,
                    cx,
                ))
            })
            .into_any_element()
    }

    /// `CommentCard`.
    #[allow(clippy::too_many_arguments)]
    fn comment_card(
        &self,
        id: &str,
        author: &str,
        avatar: &str,
        body: &str,
        created_at: &review_deck_core::time::GoTime,
        compact: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let parsed = self.markdown(id, body);
        div()
            .when(!compact, |el| {
                el.rounded_lg()
                    .border_1()
                    .border_color(p.border)
                    .bg(card_bg(p))
                    .overflow_hidden()
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py(px(6.))
                    .when(!compact, |el| el.bg(p.raised.opacity(0.5)))
                    .child(user_avatar(avatar, author, 20., p))
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(author.to_owned()),
                    )
                    .when(!is_go_zero(created_at), |el| {
                        el.child(
                            div()
                                .text_size(px(TEXT_XS))
                                .text_color(p.muted)
                                .child(time_ago(**created_at, Utc::now())),
                        )
                    }),
            )
            .when(!body.is_empty(), |el| {
                el.child(div().px_4().py_2().child(markdown::render_markdown(
                    &parsed,
                    SharedString::from(format!("list-comment-{id}")),
                    window,
                    cx,
                )))
            })
    }

    fn render_thread_card(
        &self,
        thread: &ReviewThread,
        selected: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let collapsed = self.is_list_collapsed(&thread.id);
        let id = thread.id.clone();
        let dark = badges::is_dark(cx);
        let resolving = self.review.resolving.contains(&id);
        let resolved = thread.is_resolved;
        let (status_bg, status_fg): (Hsla, Hsla) = if resolved {
            if dark {
                (gpui::rgba(0x14532d99).into(), gpui::rgb(0xbbf7d0).into())
            } else {
                (gpui::rgb(0xdcfce7).into(), gpui::rgb(0x166534).into())
            }
        } else if dark {
            (gpui::rgba(0x78350f99).into(), gpui::rgb(0xfde68a).into())
        } else {
            (gpui::rgb(0xfef3c7).into(), gpui::rgb(0x92400e).into())
        };
        let location = if thread.line > 0 {
            format!("{}:{}", thread.path, thread.line)
        } else {
            thread.path.clone()
        };
        let toggle_resolve = outline_button(
            SharedString::from(format!("thread-resolve-{id}")),
            if resolved { "Unresolve" } else { "Resolve" },
            p,
        )
        .when(resolving, |el| el.opacity(0.5))
        .when(!resolving, |el| {
            el.on_click(cx.listener({
                let id = id.clone();
                move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_thread_resolved(&id, !resolved, cx)
                }
            }))
        });
        let go_to = outline_button(
            SharedString::from(format!("thread-goto-{id}")),
            "Go to thread",
            p,
        )
        .on_click(cx.listener({
            let id = id.clone();
            move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.go_to_thread(&id, window, cx)
            }
        }));
        let header = div()
            .id(SharedString::from(format!("thread-header-{id}")))
            .debug_selector({
                let id = id.clone();
                move || format!("thread-header-{id}")
            })
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .cursor_pointer()
            .hover(move |s| s.bg(p.raised.opacity(0.3)))
            .when(!collapsed, |el| el.border_b_1().border_color(p.border))
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _: &ClickEvent, _, cx| this.toggle_list_collapsed(&id, cx)
            }))
            .child(chevron(collapsed, p))
            .child(icon(AppIcon::FileCode.path(), 14.).text_color(p.muted))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(CODE_FONT_FAMILY)
                    .text_size(px(TEXT_XS))
                    .text_color(p.muted)
                    .child(location),
            )
            .when(is_outdated(thread), |el| el.child(outdated_chip(p)))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        chip(
                            if resolved { "Resolved" } else { "Unresolved" },
                            status_bg,
                            status_fg,
                        )
                        .debug_selector({
                            let id = id.clone();
                            move || format!("thread-status-{id}")
                        }),
                    )
                    .child(toggle_resolve)
                    .child(go_to),
            )
            .child(external_link(
                format!("thread-open-{id}"),
                thread.url.clone(),
                false,
                p,
            ));
        let mut card = div()
            .debug_selector({
                let id = id.clone();
                move || format!("conversation-thread-{id}")
            })
            .rounded_lg()
            .border_1()
            .border_color(if selected { p.accent } else { p.border })
            .bg(card_bg(p))
            .overflow_hidden()
            .child(header);
        if collapsed {
            return card.into_any_element();
        }
        if let Some(first) = thread.comments.first() {
            if !first.diff_hunk.is_empty() {
                card = card.child(diff_hunk_snippet(&first.diff_hunk, p, cx));
            }
            card = card.child(self.comment_card(
                &first.id,
                &first.author,
                &first.author_avatar,
                &first.body,
                &first.created_at,
                true,
                p,
                window,
                cx,
            ));
        }
        if thread.comments.len() > 1 {
            let mut replies = div().ml_6().border_l_2().border_color(p.border);
            for comment in &thread.comments[1..] {
                replies = replies.child(div().border_t_1().border_color(p.border).child(
                    self.comment_card(
                        &comment.id,
                        &comment.author,
                        &comment.author_avatar,
                        &comment.body,
                        &comment.created_at,
                        true,
                        p,
                        window,
                        cx,
                    ),
                ));
            }
            card = card.child(replies);
        }
        let reply_open = self.review.reply.as_ref() == Some(&(id.clone(), ReplyOrigin::List));
        let weak = cx.entity().downgrade();
        let reply = if reply_open {
            let templates =
                super::composer::template_dropdown(&weak, TemplateTarget::Reply, "list", self, cx);
            div().px_4().py_2().child(render_reply_box(
                &weak,
                &format!("list-{id}"),
                &self.review.reply_input,
                self.review.replying,
                templates,
                p,
                cx,
            ))
        } else {
            div().child(
                div()
                    .id(SharedString::from(format!("thread-reply-{id}")))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("thread-reply-{id}")
                    })
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px_4()
                    .py_2()
                    .text_size(px(TEXT_XS))
                    .text_color(p.muted)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(p.text))
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _: &ClickEvent, window, cx| {
                            this.toggle_reply(&id, ReplyOrigin::List, window, cx)
                        }
                    }))
                    .child(icon(AppIcon::Reply.path(), 14.))
                    .child("Reply"),
            )
        };
        card.child(div().border_t_1().border_color(p.border).child(reply))
            .into_any_element()
    }

    /// A box for a top-level comment, at the end of the list.
    fn render_general_comment(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let input = &self.review.comment_input;
        let empty = input.read(cx).value().trim().is_empty();
        let busy = self.review.commenting;
        let weak = cx.entity().downgrade();
        let templates =
            super::composer::template_dropdown(&weak, TemplateTarget::General, "general", self, cx);
        let post = box_button(
            "general-comment-post",
            if busy {
                IconName::LoaderCircle.path()
            } else {
                AppIcon::Send.path()
            },
            Some("Comment"),
            true,
            empty || busy,
            p,
        )
        .when(!empty && !busy, |el| {
            el.on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.submit_general_comment(window, cx)
            }))
        });
        div()
            .debug_selector(|| "general-comment".into())
            .key_context(GENERAL_CONTEXT)
            .mt_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("Add a comment".into()))
            .child(Input::new(input))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .children(templates)
                    .child(post),
            )
            .into_any_element()
    }

    fn render_timeline(
        &self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.comments.value.is_none() && (self.comments.loading || self.commits.loading) {
            return div()
                .py_12()
                .flex()
                .justify_center()
                .text_size(px(TEXT_SM))
                .text_color(p.muted)
                .child("Loading activity...")
                .into_any_element();
        }
        let events = self.timeline();
        if events.is_empty() {
            return div()
                .debug_selector(|| "activity-empty".into())
                .py_12()
                .flex()
                .justify_center()
                .text_size(px(TEXT_SM))
                .text_color(p.muted)
                .child("No activity yet.")
                .into_any_element();
        }
        let dark = badges::is_dark(cx);
        let now = Utc::now();
        let mut rows = Vec::new();
        for (index, event) in events.iter().enumerate() {
            let (glyph, color) = match (event.kind, event.meta.as_deref()) {
                (EventKind::Commit, _) => (AppIcon::GitCommit.path(), p.info),
                (EventKind::Comment, _) => (AppIcon::MessageSquare.path(), p.muted),
                (EventKind::Thread, _) => (AppIcon::FileCode.path(), p.muted),
                (EventKind::Review, Some("APPROVED")) => {
                    (AppIcon::CircleCheck.path(), badges::success_text(dark))
                }
                (EventKind::Review, Some("CHANGES_REQUESTED")) => {
                    (IconName::CircleX.path(), badges::danger_text(dark))
                }
                (EventKind::Review, Some("DISMISSED")) => {
                    (AppIcon::CircleAlert.path(), p.warning_mark)
                }
                (EventKind::Review, _) => (IconName::Eye.path(), p.muted),
            };
            let body = event.body.as_ref().map(|body| {
                let text = truncate(body, 300);
                let parsed = self.markdown(&format!("activity-{}", event.id), &text);
                div()
                    .mt_1()
                    .rounded_md()
                    .border_1()
                    .border_color(p.border)
                    .bg(card_bg(p))
                    .px_3()
                    .py_2()
                    .text_size(px(TEXT_XS))
                    .child(markdown::render_markdown(
                        &parsed,
                        SharedString::from(format!("activity-{index}")),
                        window,
                        cx,
                    ))
            });
            let selector = event.id.clone();
            rows.push(
                div()
                    .debug_selector(move || format!("activity-{selector}"))
                    .relative()
                    .flex()
                    .gap_3()
                    .py_2()
                    .child(
                        div()
                            .size(px(40.))
                            .flex_shrink_0()
                            .rounded_full()
                            .border_1()
                            .border_color(p.border)
                            .bg(p.panel)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(glyph, 16.).text_color(color)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pt(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(user_avatar(&event.author_avatar, &event.author, 16., p))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_XS))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(event.author.clone()),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(TEXT_XS))
                                            .child(event.title.clone()),
                                    )
                                    .when(event.kind == EventKind::Commit, |el| {
                                        el.when_some(event.meta.clone(), |el, meta| {
                                            el.child(
                                                div()
                                                    .font_family(CODE_FONT_FAMILY)
                                                    .text_size(px(TEXT_XS))
                                                    .text_color(p.muted)
                                                    .child(meta),
                                            )
                                        })
                                    })
                                    .child(
                                        div()
                                            .ml_auto()
                                            .flex_shrink_0()
                                            .text_size(px(10.))
                                            .text_color(p.muted)
                                            .child(time_ago(event.timestamp, now)),
                                    ),
                            )
                            .children(body),
                    ),
            );
        }
        div()
            .debug_selector(|| "activity-timeline".into())
            .relative()
            // The vertical line behind the icons.
            .child(
                div()
                    .absolute()
                    .left(px(19.))
                    .top_2()
                    .bottom_2()
                    .w(px(1.))
                    .bg(p.border),
            )
            .children(rows)
            .into_any_element()
    }
}

fn section_title(text: String) -> Div {
    div()
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

fn chevron(collapsed: bool, p: Palette) -> gpui_component::Icon {
    icon(
        if collapsed {
            IconName::ChevronRight.path()
        } else {
            IconName::ChevronDown.path()
        },
        14.,
    )
    .text_color(p.muted)
}

fn outline_button(
    id: impl Into<SharedString>,
    label: &'static str,
    p: Palette,
) -> gpui::Stateful<Div> {
    let id: SharedString = id.into();
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .px(px(6.))
        .py(px(1.))
        .text_size(px(11.))
        .text_color(p.muted)
        .cursor_pointer()
        .hover(move |s| s.bg(p.raised).text_color(p.text))
        .child(label)
}

fn external_link(id: String, url: String, push_right: bool, p: Palette) -> gpui::Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex_shrink_0()
        .when(push_right, |el| el.ml_auto())
        .text_color(p.muted)
        .cursor_pointer()
        .hover(move |s| s.text_color(p.text))
        .on_click(move |_: &ClickEvent, _, cx| {
            cx.stop_propagation();
            if !url.is_empty() {
                cx.open_url(&url);
            }
        })
        .child(icon(IconName::ExternalLink.path(), 12.))
}
