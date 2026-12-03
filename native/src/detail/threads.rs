//! Review threads: shown inline in the diff (`InlineThreadDisplay` in `InlineComment.tsx`)
//! and listed in the conversation (`CommentsTab.tsx`), with replies and resolving.
//!
//! The diff shows each thread as a [`DiffPane`] block below its line, or below the file
//! header when GitHub reports no line (outdated). Blocks render from this page's state on
//! every frame, so a refresh or a click only re-renders; the block list itself is rebuilt
//! (once) only when threads, drafts or the composer move.
//!
//! [`DiffPane`]: super::diff_pane::DiffPane

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use chrono::Local;
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, Focusable, FontWeight, Hsla,
    KeyBinding, MouseButton, MouseDownEvent, SharedString, Stateful, WeakEntity, Window, actions,
    div, prelude::*, px,
};
use gpui_component::IconName;
use gpui_component::IconNamed;
use gpui_component::input::{Input, InputState};
use review_deck_core::github::models::{IssueComment, ReviewThread};

use super::diff_model::Side;
use super::diff_pane::{BlockAnchor, BlockId, BlockRenderer};
use super::header::{icon, user_avatar};
use super::view::{CentreTab, PrDetail, Section};
use crate::assets::AppIcon;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::ui::badges;
use crate::ui::markdown::{self, Markdown};
use crate::ui::toast::ToastKind;
use crate::views::TEXT_XS;

pub(super) const REPLY_CONTEXT: &str = "ThreadReply";
pub(super) const COMPOSER_CONTEXT: &str = "ReviewComposer";
pub(super) const GENERAL_CONTEXT: &str = "GeneralComment";

actions!(
    pr_review,
    [
        ResolveSelectedThread,
        UnresolveSelectedThread,
        ToggleSelectedComment,
        SubmitReply,
        CancelReply,
        SubmitComposer,
        StageComposer,
        CancelComposer,
        SubmitGeneralComment
    ]
);

pub fn bind_keys(cx: &mut App) {
    let detail = Some("PrDetail && !Input");
    let reply = Some("ThreadReply > Input");
    let composer = Some("ReviewComposer > Input");
    cx.bind_keys([
        // The vim `r`/`u` keys on the selected thread, and Space to fold the selected item.
        KeyBinding::new("r", ResolveSelectedThread, detail),
        KeyBinding::new("u", UnresolveSelectedThread, detail),
        KeyBinding::new("space", ToggleSelectedComment, detail),
        // The reply textarea: Escape closes it, Cmd+Enter posts.
        KeyBinding::new("escape", CancelReply, reply),
        KeyBinding::new("secondary-enter", SubmitReply, reply),
        // `CommentForm`: Escape closes, Cmd+Enter posts, Shift+Enter stages.
        KeyBinding::new("escape", CancelComposer, composer),
        KeyBinding::new("secondary-enter", SubmitComposer, composer),
        KeyBinding::new("shift-enter", StageComposer, composer),
        KeyBinding::new(
            "secondary-enter",
            SubmitGeneralComment,
            Some("GeneralComment > Input"),
        ),
    ]);
}

/// Where a reply box is open: the two lists keep their own Escape behaviour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyOrigin {
    /// In the diff: Escape hides the box and keeps the text.
    Inline,
    /// In the conversation: Escape closes the box and clears it.
    List,
    /// Under a code tour step's snippet; as `Inline`, Escape keeps the text.
    Tour,
}

/// Which text box a template goes into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateTarget {
    Reply,
    Composer,
    General,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ConversationView {
    /// `CommentsTab`, with the general comment box.
    #[default]
    Comments,
    /// `ActivityTimeline`.
    Activity,
}

/// Lines a new comment is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComposerTarget {
    pub path: String,
    pub side: Side,
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BlockKey {
    Thread(String),
    Draft(u64),
    Composer,
    /// An AI review finding, by its index in the review.
    Finding(usize),
}

pub struct ReviewUi {
    /// Inline threads' folded state; a thread starts folded when it is resolved.
    pub(super) inline_collapsed: HashMap<String, bool>,
    /// Folded issue comments and threads in the conversation list.
    pub(super) list_collapsed: HashSet<String>,
    /// Resolved threads were folded on the first load.
    pub(super) list_initialized: bool,
    pub(super) resolving: HashSet<String>,
    /// A resolve succeeded since the comments last reloaded; they reload once the last
    /// resolve in flight finishes (so "Resolve all" reloads once).
    resolve_reload: bool,
    pub(super) reply: Option<(String, ReplyOrigin)>,
    pub(super) replying: bool,
    /// The thread whose unsent reply the input holds.
    reply_owner: Option<String>,
    pub reply_input: Entity<InputState>,
    /// The thread `r`/`u` act on in the diff: the last one clicked.
    pub(super) selected_thread: Option<String>,
    pub(super) composer: Option<ComposerTarget>,
    pub composer_input: Entity<InputState>,
    pub(super) composer_submitting: bool,
    pub(super) composer_error: Option<String>,
    pub(super) pending_expanded: bool,
    pub review_body_input: Entity<InputState>,
    pub(super) pending_submitting: bool,
    pub(super) pending_error: Option<String>,
    pub comment_input: Entity<InputState>,
    pub(super) commenting: bool,
    pub(super) template_menu: Option<TemplateTarget>,
    pub(super) conversation_view: ConversationView,
    /// The blocks handed to the diff, in order, and their IDs.
    layout: Vec<(BlockKey, BlockAnchor)>,
    /// The threads as the blocks last showed them, to re-measure only changed ones.
    shown_threads: HashMap<String, ReviewThread>,
    block_ids: HashMap<BlockKey, BlockId>,
    /// Parsed bodies by key, re-parsed only when the text changes.
    markdown: RefCell<HashMap<String, (String, Markdown)>>,
}

impl ReviewUi {
    pub fn new(window: &mut Window, cx: &mut Context<PrDetail>) -> Self {
        let mut text_box = |rows: usize, placeholder: &'static str, cx: &mut Context<PrDetail>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .multi_line(true)
                    .rows(rows)
                    .placeholder(placeholder)
            })
        };
        Self {
            inline_collapsed: HashMap::new(),
            list_collapsed: HashSet::new(),
            list_initialized: false,
            resolving: HashSet::new(),
            resolve_reload: false,
            reply: None,
            replying: false,
            reply_owner: None,
            reply_input: text_box(2, "Reply... (\u{2318}+Enter to submit)", cx),
            selected_thread: None,
            composer: None,
            composer_input: text_box(
                2,
                "Leave a comment... (\u{2318}+Enter to post, \u{21e7}+Enter to stage)",
                cx,
            ),
            composer_submitting: false,
            composer_error: None,
            pending_expanded: false,
            review_body_input: text_box(2, "Leave a review summary (optional)...", cx),
            pending_submitting: false,
            pending_error: None,
            comment_input: text_box(3, "Leave a comment... (\u{2318}+Enter to post)", cx),
            commenting: false,
            template_menu: None,
            conversation_view: ConversationView::Comments,
            layout: Vec::new(),
            shown_threads: HashMap::new(),
            block_ids: HashMap::new(),
            markdown: RefCell::new(HashMap::new()),
        }
    }
}

/// Lowercased logins whose comments are hidden.
fn blocked(users: &[String]) -> HashSet<String> {
    users.iter().map(|u| u.to_lowercase()).collect()
}

/// Threads without those whose first comment is by a filtered user (`CommentsTab`).
pub fn visible_threads<'a>(threads: &'a [ReviewThread], users: &[String]) -> Vec<&'a ReviewThread> {
    let blocked = blocked(users);
    threads
        .iter()
        .filter(|t| {
            t.comments
                .first()
                .is_none_or(|c| !blocked.contains(&c.author.to_lowercase()))
        })
        .collect()
}

pub fn visible_issue_comments<'a>(
    comments: &'a [IssueComment],
    users: &[String],
) -> Vec<&'a IssueComment> {
    let blocked = blocked(users);
    comments
        .iter()
        .filter(|c| !blocked.contains(&c.author.to_lowercase()))
        .collect()
}

/// GitHub reports no line for a thread whose line left the diff.
pub fn is_outdated(thread: &ReviewThread) -> bool {
    thread.line <= 0
}

/// Below the thread's line on the head side (as `DiffView` keyed threads by new line), or
/// below the file header when outdated.
pub fn thread_anchor(thread: &ReviewThread) -> BlockAnchor {
    if is_outdated(thread) {
        BlockAnchor::File {
            path: thread.path.clone(),
        }
    } else {
        BlockAnchor::Line {
            path: thread.path.clone(),
            side: Side::New,
            line: thread.line as u32,
        }
    }
}

impl PrDetail {
    // ---- Data ---------------------------------------------------------------------------

    pub fn visible_threads(&self) -> Vec<&ReviewThread> {
        self.comments.value.as_ref().map_or_else(Vec::new, |c| {
            visible_threads(&c.review_threads, &self.settings.filtered_comment_users)
        })
    }

    pub fn visible_issue_comments(&self) -> Vec<&IssueComment> {
        self.comments.value.as_ref().map_or_else(Vec::new, |c| {
            visible_issue_comments(&c.issue_comments, &self.settings.filtered_comment_users)
        })
    }

    pub(super) fn thread(&self, id: &str) -> Option<&ReviewThread> {
        self.comments
            .value
            .as_ref()?
            .review_threads
            .iter()
            .find(|t| t.id == id)
    }

    /// `source` parsed once per key and text.
    pub(super) fn markdown(&self, key: &str, source: &str) -> Markdown {
        let mut cache = self.review.markdown.borrow_mut();
        if let Some((text, parsed)) = cache.get(key)
            && text == source
        {
            return parsed.clone();
        }
        let parsed = Markdown::parse(source);
        cache.insert(key.to_owned(), (source.to_owned(), parsed.clone()));
        parsed
    }

    pub fn block_layout(&self) -> Vec<(BlockKey, BlockAnchor)> {
        self.review.layout.clone()
    }

    pub fn selected_thread(&self) -> Option<&str> {
        self.review.selected_thread.as_deref()
    }

    pub fn reply_target(&self) -> Option<(String, ReplyOrigin)> {
        self.review.reply.clone()
    }

    pub fn is_inline_collapsed(&self, thread_id: &str) -> bool {
        self.review
            .inline_collapsed
            .get(thread_id)
            .copied()
            .unwrap_or_else(|| self.thread(thread_id).is_some_and(|t| t.is_resolved))
    }

    pub fn is_list_collapsed(&self, id: &str) -> bool {
        self.review.list_collapsed.contains(id)
    }

    pub(super) fn on_comments_loaded(&mut self, cx: &mut Context<Self>) {
        // Parse the new bodies off the render path's first frame.
        if let Some(comments) = &self.comments.value {
            for thread in &comments.review_threads {
                for comment in &thread.comments {
                    self.markdown(&comment.id, &comment.body);
                }
            }
            for comment in &comments.issue_comments {
                self.markdown(&comment.id, &comment.body);
            }
        }
        self.resolve_attachments(cx);
        if !self.review.list_initialized {
            let resolved: HashSet<String> = self
                .visible_threads()
                .iter()
                .filter(|t| t.is_resolved)
                .map(|t| t.id.clone())
                .collect();
            if !self.visible_threads().is_empty() {
                self.review.list_initialized = true;
                self.review.list_collapsed.extend(resolved);
            }
        }
        self.sync_blocks(cx);
    }

    /// Hands the diff its blocks: threads, then pending drafts, then the composer. The block
    /// list is replaced (one rebuild) only when what sits where changed.
    pub(super) fn sync_blocks(&mut self, cx: &mut Context<Self>) {
        let mut layout: Vec<(BlockKey, BlockAnchor)> = Vec::new();
        // Every thread, as `DiffView` got the raw list; only the comments list filters.
        let all: Vec<ReviewThread> = self
            .comments
            .value
            .as_ref()
            .map(|c| c.review_threads.clone())
            .unwrap_or_default();
        let threads: Vec<(String, bool, BlockAnchor)> = all
            .iter()
            .map(|t| (t.id.clone(), t.is_resolved, thread_anchor(t)))
            .collect();
        for (id, resolved, anchor) in threads {
            self.review
                .inline_collapsed
                .entry(id.clone())
                .or_insert(resolved);
            layout.push((BlockKey::Thread(id), anchor));
        }
        layout.extend(self.finding_layout());
        for draft in self.drafts(cx) {
            layout.push((BlockKey::Draft(draft.id), draft.anchor()));
        }
        // A form opened from a tour step shows there, not in the diff.
        if let Some(target) = &self.review.composer
            && !self.composer_in_tour()
        {
            layout.push((
                BlockKey::Composer,
                BlockAnchor::Line {
                    path: target.path.clone(),
                    side: target.side,
                    line: target.end_line,
                },
            ));
        }
        let shown: HashMap<String, ReviewThread> =
            all.into_iter().map(|t| (t.id.clone(), t)).collect();
        if layout == self.review.layout {
            let changed: Vec<BlockId> = self
                .review
                .block_ids
                .iter()
                .filter(|(key, _)| match key {
                    BlockKey::Thread(id) => self.review.shown_threads.get(id) != shown.get(id),
                    BlockKey::Draft(_) => false,
                    BlockKey::Composer | BlockKey::Finding(_) => true,
                })
                .map(|(_, id)| *id)
                .collect();
            self.review.shown_threads = shown;
            self.pane.update(cx, |pane, cx| {
                for id in changed {
                    pane.invalidate_block(id, cx);
                }
            });
            return;
        }
        self.review.shown_threads = shown;
        let weak = cx.entity().downgrade();
        let blocks = layout
            .iter()
            .map(|(key, anchor)| (anchor.clone(), block_renderer(&weak, key.clone())))
            .collect();
        let ids = self.pane.update(cx, |pane, cx| pane.set_blocks(blocks, cx));
        self.review.block_ids = layout.iter().map(|(k, _)| k.clone()).zip(ids).collect();
        self.review.layout = layout;
    }

    /// Re-measures one block after its content changed height.
    pub(super) fn invalidate(&self, key: &BlockKey, cx: &mut Context<Self>) {
        if let Some(&id) = self.review.block_ids.get(key) {
            self.pane
                .update(cx, |pane, cx| pane.invalidate_block(id, cx));
        }
    }

    // ---- Resolving ----------------------------------------------------------------------

    fn set_resolved_locally(&mut self, thread_id: &str, resolved: bool) {
        if let Some(comments) = &mut self.comments.value
            && let Some(thread) = comments
                .review_threads
                .iter_mut()
                .find(|t| t.id == thread_id)
        {
            thread.is_resolved = resolved;
        }
    }

    /// `handleToggleResolved`: shows the change at once, then resolves or unresolves on
    /// GitHub; a failure puts it back.
    pub fn set_thread_resolved(&mut self, thread_id: &str, resolved: bool, cx: &mut Context<Self>) {
        let Some(current) = self.thread(thread_id).map(|t| t.is_resolved) else {
            return;
        };
        if current == resolved || self.review.resolving.contains(thread_id) {
            return;
        }
        self.supersede_comments();
        self.set_resolved_locally(thread_id, resolved);
        let collapsed_before = self.review.inline_collapsed.get(thread_id).copied();
        if !resolved {
            // An unresolved thread has no fold toggle, so it must be open.
            self.review
                .inline_collapsed
                .insert(thread_id.to_owned(), false);
        }
        self.review.resolving.insert(thread_id.to_owned());
        let id = thread_id.to_owned();
        self.spawn_action(
            {
                let id = id.clone();
                move |core| {
                    let prs = core.pull_requests();
                    if resolved {
                        prs.resolve_thread(&id)
                    } else {
                        prs.unresolve_thread(&id)
                    }
                    .map_err(|e| e.to_string())
                }
            },
            move |this, result, cx| {
                this.review.resolving.remove(&id);
                match result {
                    Ok(()) => this.review.resolve_reload = true,
                    Err(error) => {
                        this.set_resolved_locally(&id, !resolved);
                        match collapsed_before {
                            Some(collapsed) => {
                                this.review.inline_collapsed.insert(id.clone(), collapsed);
                            }
                            None => {
                                this.review.inline_collapsed.remove(&id);
                            }
                        }
                        this.toast(error, ToastKind::Error, cx);
                    }
                }
                if this.review.resolving.is_empty()
                    && std::mem::take(&mut this.review.resolve_reload)
                {
                    this.load_comments(cx);
                }
                this.invalidate(&BlockKey::Thread(id.clone()), cx);
            },
            cx,
        );
        self.invalidate(&BlockKey::Thread(thread_id.to_owned()), cx);
        cx.notify();
    }

    /// "Resolve all" / "Unresolve all".
    pub fn set_all_resolved(&mut self, resolved: bool, cx: &mut Context<Self>) {
        let ids: Vec<String> = self
            .visible_threads()
            .into_iter()
            .filter(|t| t.is_resolved != resolved)
            .map(|t| t.id.clone())
            .collect();
        for id in ids {
            self.set_thread_resolved(&id, resolved, cx);
        }
    }

    /// The thread `r`/`u` act on: the selected conversation item, or in the diff the thread
    /// last clicked.
    pub fn selected_thread_id(&self) -> Option<String> {
        if self.centre == CentreTab::Conversation {
            if self.section != Section::Conversation
                || self.review.conversation_view != ConversationView::Comments
            {
                return None;
            }
            return match self
                .conversation_items()
                .into_iter()
                .nth(self.selected_row?)?
            {
                super::conversation::ConversationItem::Thread(id) => Some(id),
                super::conversation::ConversationItem::Comment(_) => None,
            };
        }
        self.review.selected_thread.clone()
    }

    pub(super) fn select_thread(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        if self.review.selected_thread.as_deref() != Some(thread_id) {
            let previous = self.review.selected_thread.replace(thread_id.to_owned());
            if let Some(previous) = previous {
                self.invalidate(&BlockKey::Thread(previous), cx);
            }
            cx.notify();
        }
    }

    // ---- Folding ------------------------------------------------------------------------

    pub(super) fn toggle_inline_collapsed(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        let collapsed = self.is_inline_collapsed(thread_id);
        self.review
            .inline_collapsed
            .insert(thread_id.to_owned(), !collapsed);
        self.invalidate(&BlockKey::Thread(thread_id.to_owned()), cx);
        cx.notify();
    }

    pub(super) fn toggle_list_collapsed(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.review.list_collapsed.remove(id) {
            self.review.list_collapsed.insert(id.to_owned());
        }
        cx.notify();
    }

    // ---- Replies ------------------------------------------------------------------------

    /// The Reply button: opens the box (closing any other), or closes it when open here.
    pub fn toggle_reply(
        &mut self,
        thread_id: &str,
        origin: ReplyOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let here = self.review.reply.as_ref() == Some(&(thread_id.to_owned(), origin));
        let previous = self.review.reply.take();
        if !here {
            let same_thread = self.review.reply_owner.as_deref() == Some(thread_id);
            self.review.reply = Some((thread_id.to_owned(), origin));
            self.review.reply_owner = Some(thread_id.to_owned());
            self.review.reply_input.update(cx, |input, cx| {
                if !same_thread {
                    input.set_value("", window, cx);
                }
                input.focus(window, cx);
            });
        }
        if let Some((id, _)) = previous {
            self.invalidate(&BlockKey::Thread(id), cx);
        }
        self.invalidate(&BlockKey::Thread(thread_id.to_owned()), cx);
        cx.notify();
    }

    /// Escape or the cancel button. The inline box keeps its text; the list's and the
    /// cancel button clear it.
    pub(super) fn close_reply(&mut self, clear: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, origin)) = self.review.reply.take() else {
            return;
        };
        if clear || origin == ReplyOrigin::List {
            self.review.reply_owner = None;
            self.review
                .reply_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        if self.review.template_menu == Some(TemplateTarget::Reply) {
            self.review.template_menu = None;
        }
        self.focus_handle(cx).focus(window);
        self.invalidate(&BlockKey::Thread(id), cx);
        cx.notify();
    }

    /// `ReplyToThread(thread, body.trim())`, then the comments refresh.
    pub fn submit_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((thread_id, _)) = self.review.reply.clone() else {
            return;
        };
        let body = self.review.reply_input.read(cx).value().trim().to_owned();
        if body.is_empty() || self.review.replying {
            return;
        }
        self.review.replying = true;
        let id = thread_id.clone();
        self.spawn_action_in(
            move |core| {
                core.pull_requests()
                    .reply_to_thread(&id, &body)
                    .map_err(|e| e.to_string())
            },
            move |this, result, window, cx| {
                this.review.replying = false;
                match result {
                    Ok(_) => {
                        // Another thread's reply may have taken the box meanwhile.
                        if this.review.reply_owner.as_deref() == Some(thread_id.as_str()) {
                            this.review.reply_owner = None;
                            this.review
                                .reply_input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            if this
                                .review
                                .reply
                                .as_ref()
                                .is_some_and(|(id, _)| *id == thread_id)
                            {
                                this.review.reply = None;
                                this.focus_handle(cx).focus(window);
                            }
                        }
                        this.load_comments(cx);
                    }
                    // The box stays open so the reply can be retried.
                    Err(error) => this.toast(error, ToastKind::Error, cx),
                }
                this.invalidate(&BlockKey::Thread(thread_id.clone()), cx);
            },
            window,
            cx,
        );
        cx.notify();
    }

    // ---- Actions ------------------------------------------------------------------------

    pub(super) fn render_review_actions(&self, el: Div, cx: &mut Context<Self>) -> Div {
        el.on_action(cx.listener(|this, _: &ResolveSelectedThread, _, cx| {
            if let Some(id) = this.selected_thread_id() {
                this.set_thread_resolved(&id, true, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &UnresolveSelectedThread, _, cx| {
            if let Some(id) = this.selected_thread_id() {
                this.set_thread_resolved(&id, false, cx);
            }
        }))
        .on_action(
            cx.listener(|this, _: &ToggleSelectedComment, _, cx| this.toggle_selected_comment(cx)),
        )
        .on_action(cx.listener(|this, _: &SubmitReply, window, cx| this.submit_reply(window, cx)))
        .on_action(
            cx.listener(|this, _: &CancelReply, window, cx| this.close_reply(false, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &SubmitComposer, window, cx| this.submit_composer(window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &StageComposer, window, cx| this.stage_composer(window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &CancelComposer, window, cx| this.close_composer(window, cx)),
        )
        .on_action(cx.listener(|this, _: &SubmitGeneralComment, window, cx| {
            this.submit_general_comment(window, cx)
        }))
    }
}

/// A block that renders `key` from the page's current state.
fn block_renderer(weak: &WeakEntity<PrDetail>, key: BlockKey) -> BlockRenderer {
    let weak = weak.clone();
    Rc::new(move |window, cx| match &key {
        BlockKey::Thread(id) => render_inline_thread(&weak, id, ReplyOrigin::Inline, window, cx),
        BlockKey::Draft(id) => super::pending_review::render_inline_draft(&weak, *id, cx),
        BlockKey::Composer => super::composer::render_composer(&weak, window, cx),
        BlockKey::Finding(index) => super::findings::render_finding(&weak, *index, window, cx),
    })
}

// ---- Rendering ----------------------------------------------------------------------------

/// A muted text button (`rounded px-1.5 py-0.5 text-[10px]`).
pub(super) fn text_button(
    id: impl Into<SharedString>,
    glyph: SharedString,
    label: impl Into<SharedString>,
    disabled: bool,
    p: Palette,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .rounded_sm()
        .px(px(6.))
        .py(px(2.))
        .text_size(px(11.))
        .text_color(p.muted)
        .map(|el| {
            if disabled {
                el.opacity(0.5)
            } else {
                el.cursor_pointer()
                    .hover(move |s| s.bg(p.raised).text_color(p.text))
            }
        })
        .child(icon(glyph, 12.))
        .child(label.into())
}

/// A bordered icon button for a text box's side column.
pub(super) fn box_button(
    id: impl Into<SharedString>,
    glyph: SharedString,
    label: Option<&'static str>,
    primary: bool,
    disabled: bool,
    p: Palette,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap_1()
        .rounded_md()
        .px_2()
        .py_1()
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight::MEDIUM)
        .map(|el| {
            if primary {
                el.bg(p.accent).text_color(gpui::white())
            } else {
                el.border_1().border_color(p.border).text_color(p.muted)
            }
        })
        .map(|el| {
            if disabled {
                el.opacity(0.5)
            } else {
                el.cursor_pointer().hover(move |s| {
                    if primary {
                        s.opacity(0.9)
                    } else {
                        s.bg(p.raised).text_color(p.text)
                    }
                })
            }
        })
        .child(icon(glyph, 12.))
        .when_some(label, |el, label| el.child(label))
}

/// A small rounded status chip.
pub(super) fn chip(label: &'static str, bg: Hsla, fg: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .rounded_full()
        .px(px(6.))
        .py(px(1.))
        .bg(bg)
        .text_size(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(label)
}

pub(super) fn outdated_chip(p: Palette) -> Div {
    chip("Outdated", p.warning_mark.opacity(0.2), p.warning_mark)
        .debug_selector(|| "thread-outdated".into())
}

fn local_date(time: &review_deck_core::time::GoTime) -> Option<String> {
    (!review_deck_core::time::is_go_zero(time))
        .then(|| time.with_timezone(&Local).format("%-m/%-d/%Y").to_string())
}

/// A reply box: the text area beside send, template and cancel buttons.
pub(super) fn render_reply_box(
    weak: &WeakEntity<PrDetail>,
    prefix: &str,
    input: &Entity<InputState>,
    busy: bool,
    templates: Option<AnyElement>,
    p: Palette,
    cx: &App,
) -> Div {
    let empty = input.read(cx).value().trim().is_empty();
    let send = {
        let weak = weak.clone();
        box_button(
            format!("{prefix}-reply-send"),
            if busy {
                IconName::LoaderCircle.path()
            } else {
                AppIcon::Send.path()
            },
            None,
            true,
            empty || busy,
            p,
        )
        .when(!empty && !busy, |el| {
            el.on_click(move |_: &ClickEvent, window, cx| {
                weak.update(cx, |this, cx| this.submit_reply(window, cx))
                    .ok();
            })
        })
    };
    let cancel = {
        let weak = weak.clone();
        box_button(
            format!("{prefix}-reply-cancel"),
            IconName::CircleX.path(),
            None,
            false,
            false,
            p,
        )
        .on_click(move |_: &ClickEvent, window, cx| {
            weak.update(cx, |this, cx| this.close_reply(true, window, cx))
                .ok();
        })
    };
    div()
        .key_context(REPLY_CONTEXT)
        .flex()
        .gap_2()
        .child(div().flex_1().min_w_0().child(Input::new(input)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(send)
                .children(templates)
                .child(cancel),
        )
}

/// `InlineThreadDisplay`.
/// A thread card in the diff or, with `ReplyOrigin::Tour`, under a tour snippet. The reply
/// box shows only in the place it was opened from, as there is one reply input.
pub(super) fn render_inline_thread(
    weak: &WeakEntity<PrDetail>,
    thread_id: &str,
    origin: ReplyOrigin,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(this) = weak.upgrade() else {
        return div().into_any_element();
    };
    this.update(cx, |view, cx| {
        inline_thread(view, weak, thread_id, origin, window, cx)
    })
}

/// [`render_inline_thread`] for a caller that already has the page, as its own render.
pub(super) fn inline_thread(
    view: &PrDetail,
    weak: &WeakEntity<PrDetail>,
    thread_id: &str,
    origin: ReplyOrigin,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(thread) = view.thread(thread_id).cloned() else {
        return div().into_any_element();
    };
    let collapsed = view.is_inline_collapsed(thread_id);
    let resolving = view.review.resolving.contains(thread_id);
    let reply_open = view.review.reply.as_ref() == Some(&(thread_id.to_owned(), origin));
    let selected = view.review.selected_thread.as_deref() == Some(thread_id);
    let bodies: Vec<Markdown> = thread
        .comments
        .iter()
        .map(|c| view.markdown(&c.id, &c.body))
        .collect();
    let reply_input = view.review.reply_input.clone();
    let replying = view.review.replying;
    let templates = reply_open
        .then(|| {
            super::composer::template_dropdown(weak, TemplateTarget::Reply, "inline", view, cx)
        })
        .flatten();
    let p = Palette::current(cx);
    let count = thread.comments.len();
    let id = thread.id.clone();
    let header_bg = p.raised.opacity(0.5);

    let mut card = div()
        .id(SharedString::from(format!("inline-thread-{id}")))
        .debug_selector({
            let id = id.clone();
            move || format!("inline-thread-{id}")
        })
        .mx_2()
        .my_1()
        .rounded_md()
        .border_1()
        .border_color(if selected { p.accent } else { p.border })
        .bg(p.panel)
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, {
            let weak = weak.clone();
            let id = id.clone();
            move |_: &MouseDownEvent, _, cx| {
                weak.update(cx, |this, cx| this.select_thread(&id, cx)).ok();
            }
        });

    // The fold toggle for resolved threads.
    if thread.is_resolved {
        let weak = weak.clone();
        let tid = id.clone();
        card = card.child(
            div()
                .id(SharedString::from(format!("inline-thread-fold-{id}")))
                .debug_selector({
                    let id = id.clone();
                    move || format!("inline-thread-fold-{id}")
                })
                .flex()
                .w_full()
                .items_center()
                .gap(px(6.))
                .px_3()
                .py(px(6.))
                .text_size(px(TEXT_XS))
                .text_color(p.muted)
                .cursor_pointer()
                .hover(move |s| s.bg(p.raised.opacity(0.5)))
                .on_click(move |_: &ClickEvent, _, cx| {
                    weak.update(cx, |this, cx| this.toggle_inline_collapsed(&tid, cx))
                        .ok();
                })
                .child(icon(
                    if collapsed {
                        IconName::ChevronRight.path()
                    } else {
                        IconName::ChevronDown.path()
                    },
                    12.,
                ))
                .child(icon(AppIcon::CircleCheckBig.path(), 12.))
                .child(format!(
                    "Resolved thread ({count} comment{})",
                    if count == 1 { "" } else { "s" }
                ))
                .when(is_outdated(&thread), |el| el.child(outdated_chip(p))),
        );
    }
    if collapsed {
        return card.into_any_element();
    }

    for (index, (comment, body)) in thread.comments.iter().zip(bodies).enumerate() {
        let md_id = SharedString::from(format!("inline-comment-{}", comment.id));
        card = card.child(
            div()
                .when(index > 0 || thread.is_resolved, |el| {
                    el.border_t_1().border_color(p.border)
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py(px(6.))
                        .bg(header_bg)
                        .child(user_avatar(&comment.author_avatar, &comment.author, 16., p))
                        .child(
                            div()
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(comment.author.clone()),
                        )
                        .when_some(local_date(&comment.created_at), |el, date| {
                            el.child(div().text_size(px(10.)).text_color(p.muted).child(date))
                        })
                        .when(
                            index == 0 && !thread.is_resolved && is_outdated(&thread),
                            |el| el.child(outdated_chip(p)),
                        ),
                )
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .text_size(px(TEXT_XS))
                        .child(markdown::render_markdown(&body, md_id, window, cx)),
                ),
        );
    }

    if reply_open {
        card = card.child(
            div()
                .border_t_1()
                .border_color(p.border)
                .px_3()
                .py_2()
                .child(render_reply_box(
                    weak,
                    &format!("inline-{id}"),
                    &reply_input,
                    replying,
                    templates,
                    p,
                    cx,
                )),
        );
    }

    // Reply, Open and Resolve.
    let reply = {
        let weak = weak.clone();
        let tid = id.clone();
        text_button(
            format!("inline-thread-reply-{id}"),
            AppIcon::Reply.path(),
            "Reply",
            false,
            p,
        )
        .on_click(move |_: &ClickEvent, window, cx| {
            weak.update(cx, |this, cx| this.toggle_reply(&tid, origin, window, cx))
                .ok();
        })
    };
    let open = (!thread.url.is_empty()).then(|| {
        let url = thread.url.clone();
        text_button(
            format!("inline-thread-open-{id}"),
            IconName::ExternalLink.path(),
            "Open",
            false,
            p,
        )
        .on_click(move |_: &ClickEvent, _, cx| cx.open_url(&url))
    });
    let resolve = {
        let weak = weak.clone();
        let tid = id.clone();
        let resolved = thread.is_resolved;
        text_button(
            format!("inline-thread-resolve-{id}"),
            if resolving {
                IconName::LoaderCircle.path()
            } else if resolved {
                AppIcon::Circle.path()
            } else {
                AppIcon::CircleCheckBig.path()
            },
            if resolved { "Unresolve" } else { "Resolve" },
            resolving,
            p,
        )
        .when(!resolving, |el| {
            el.on_click(move |_: &ClickEvent, _, cx| {
                weak.update(cx, |this, cx| this.set_thread_resolved(&tid, !resolved, cx))
                    .ok();
            })
        })
    };
    card.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(p.border)
            .px_2()
            .py_1()
            .bg(header_bg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(reply)
                    .children(open),
            )
            .child(resolve),
    )
    .into_any_element()
}

/// The diff hunk of a thread's first comment (`DiffHunkSnippet`).
pub(super) fn diff_hunk_snippet(hunk: &str, p: Palette, cx: &App) -> Div {
    let dark = badges::is_dark(cx);
    let added = badges::success_text(dark);
    let removed = badges::danger_text(dark);
    div()
        .border_b_1()
        .border_color(p.border)
        .bg(p.raised.opacity(0.3))
        .font_family(CODE_FONT_FAMILY)
        .text_size(px(TEXT_XS))
        .overflow_hidden()
        .children(hunk.split('\n').map(|line| {
            let (bg, fg) = if line.starts_with('+') {
                (p.added_bg, added)
            } else if line.starts_with('-') {
                (p.deleted_bg, removed)
            } else if line.starts_with("@@") {
                (p.info.opacity(0.1), p.info)
            } else {
                (gpui::transparent_black(), p.muted)
            };
            div()
                .px_4()
                .py(px(1.))
                .bg(bg)
                .text_color(fg)
                .whitespace_nowrap()
                .child(if line.is_empty() {
                    "\u{a0}".to_owned()
                } else {
                    line.to_owned()
                })
        }))
}

impl PrDetail {
    /// "Go to thread": the Files tab, scrolled to the thread's line (or its file).
    pub fn go_to_thread(&mut self, thread_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(anchor) = self.thread(thread_id).map(thread_anchor) else {
            return;
        };
        self.review
            .inline_collapsed
            .insert(thread_id.to_owned(), false);
        self.review.selected_thread = Some(thread_id.to_owned());
        self.focus_section(Section::Files, window, cx);
        self.pane
            .update(cx, |pane, cx| pane.scroll_to_anchor(&anchor, cx));
        self.invalidate(&BlockKey::Thread(thread_id.to_owned()), cx);
    }
}
