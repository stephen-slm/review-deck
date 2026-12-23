//! AI review findings as CodeRabbit-style cards in the diff: a severity chip, the title, the
//! markdown body, the suggestion as a mini diff, and Add to review / Copy prompt / Dismiss.
//!
//! A card sits below the last line of its range on the head side; when that line is not in
//! the diff it sits under the file header (the [`DiffPane`] fallback). Dismissals are kept
//! in the `settings` table under `dismissed_findings:<node ID>` as
//! `{"review": "<created_at>", "keys": [...], "savedAt": <unix seconds>}`: they apply to the
//! cached review they were made on (a regenerated review starts clean), and entries older
//! than 30 days are pruned, as the viewed marks are.
//!
//! [`DiffPane`]: super::diff_pane::DiffPane

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Div, FontWeight, Hsla, SharedString,
    Stateful, WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{IconName, IconNamed};
use review_deck_core::ai::{Finding, Severity, StructuredReview};
use review_deck_core::services::Core;
use serde_json::{Value, json};

use super::ai_panels::ai_button;
use super::diff_model::{Side, parse_patch};
use super::diff_pane::BlockAnchor;
use super::header::icon;
use super::threads::BlockKey;
use super::view::PrDetail;
use crate::assets::AppIcon;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::ui::markdown;
use crate::ui::toast::ToastKind;
use crate::views::{TEXT_SM, TEXT_XS};

pub const DISMISS_PREFIX: &str = "dismissed_findings:";

pub fn dismiss_key(node_id: &str) -> String {
    format!("{DISMISS_PREFIX}{node_id}")
}

/// A finding's identity within its review.
pub fn finding_key(f: &Finding) -> String {
    format!("{}:{}-{}:{}", f.path, f.start_line, f.end_line, f.title)
}

pub fn severity_label(s: Severity) -> &'static str {
    match s {
        Severity::Issue => "Potential issue",
        Severity::Refactor => "Refactor suggestion",
        Severity::Nitpick => "Nitpick",
    }
}

pub fn severity_color(s: Severity, p: Palette) -> Hsla {
    match s {
        Severity::Issue => p.deleted,
        Severity::Refactor => p.warning_mark,
        Severity::Nitpick => p.info,
    }
}

fn severity_glyph(s: Severity) -> SharedString {
    match s {
        Severity::Issue => IconName::TriangleAlert.path(),
        Severity::Refactor => AppIcon::Sparkles.path(),
        Severity::Nitpick => IconName::Info.path(),
    }
}

pub fn severity_chip(s: Severity, p: Palette) -> Div {
    let color = severity_color(s, p);
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .rounded_full()
        .px(px(7.))
        .py(px(1.))
        .bg(color.opacity(0.15))
        .text_color(color)
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .child(icon(severity_glyph(s), 11.))
        .child(severity_label(s))
}

/// `L10`, `L10-12`.
pub fn line_label(f: &Finding) -> String {
    if f.start_line == f.end_line {
        format!("L{}", f.start_line)
    } else {
        format!("L{}-{}", f.start_line, f.end_line)
    }
}

/// The text "Copy prompt for AI agent" puts on the clipboard (CodeRabbit's "Prompt for AI
/// Agents"): where, what, why, and the replacement.
pub fn finding_prompt(f: &Finding) -> String {
    let lines = if f.start_line == f.end_line {
        format!("line {}", f.start_line)
    } else {
        format!("lines {} - {}", f.start_line, f.end_line)
    };
    let mut out = format!(
        "Verify each finding against the current code and only fix it if needed.\n\n\
         In `{}` around {lines}: {}\nSeverity: {}\n\n{}\n",
        f.path,
        f.title,
        severity_label(f.severity),
        f.body.trim()
    );
    if let Some(s) = f.suggestion.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!(
            "\nSuggested replacement for {lines}:\n```\n{}\n```\n",
            s.trim_end_matches('\n')
        ));
    }
    out
}

/// The draft comment "Add to review" stages: the title, the body, and a GitHub suggestion
/// block when the comment covers exactly the finding's lines.
pub fn finding_comment(f: &Finding, with_suggestion: bool) -> String {
    let mut body = format!("**{}**\n\n{}", f.title, f.body.trim());
    if with_suggestion && let Some(s) = f.suggestion.as_deref() {
        body.push_str(&format!(
            "\n\n```suggestion\n{}\n```",
            s.trim_end_matches('\n')
        ));
    }
    body
}

/// Where a review comment for `f` can go: its whole range when both ends are head lines of
/// one hunk, else its last line alone when that is in the diff, else nowhere.
pub fn commentable_range(patch: &str, f: &Finding) -> Option<(u32, u32, bool)> {
    let hunks = parse_patch(patch);
    let in_hunk = |line: u32| {
        hunks
            .iter()
            .position(|h| h.lines.iter().any(|l| l.new_line == Some(line)))
    };
    match (in_hunk(f.start_line), in_hunk(f.end_line)) {
        (Some(a), Some(b)) if a == b => Some((f.start_line, f.end_line, true)),
        (_, Some(_)) => Some((f.end_line, f.end_line, false)),
        _ => None,
    }
}

/// The head lines `start..=end` from the patch, when every one is in it.
pub fn patch_lines(patch: &str, start: u32, end: u32) -> Option<Vec<String>> {
    let hunks = parse_patch(patch);
    (start..=end)
        .map(|n| {
            hunks
                .iter()
                .flat_map(|h| &h.lines)
                .find(|l| l.new_line == Some(n))
                .map(|l| l.content.clone())
        })
        .collect()
}

/// A stable digest of a review's text (64-bit FNV-1a), naming the review its dismissals
/// belong to. Unlike the review's time, it reads the same from the event and the cache.
pub fn review_digest(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[derive(Default)]
pub struct FindingsUi {
    /// The digest of the review the dismissals belong to.
    pub(super) review: String,
    pub dismissed: HashSet<String>,
    /// The AI filter: cards show in the diff.
    pub hidden: bool,
    /// Orders background saves: only the latest one writes.
    saves: Arc<Mutex<u64>>,
    pub(super) save_seq: u64,
    /// `save_seq` at the last "Restore": stored dismissals read before it are stale.
    restored_seq: u64,
}

/// The dismissals stored for `node_id`'s review `digest`, after pruning old entries of every
/// PR. Runs off the main thread.
pub fn read_dismissed(core: &Core, node_id: &str, digest: &str) -> HashSet<String> {
    prune(
        core,
        chrono::Utc::now().timestamp(),
        super::viewed::MAX_AGE_SECS,
    );
    let stored = core
        .settings()
        .get_setting(&dismiss_key(node_id))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
    match stored {
        Some(v) if v["review"].as_str() == Some(digest) => v["keys"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|k| k.as_str().map(str::to_owned))
            .collect(),
        _ => HashSet::new(),
    }
}

fn write_dismissed(core: &Core, node_id: &str, digest: &str, keys: &[String]) {
    let key = dismiss_key(node_id);
    let result = if keys.is_empty() {
        core.db().delete_setting(&key)
    } else {
        let value = json!({
            "review": digest,
            "keys": keys,
            "savedAt": chrono::Utc::now().timestamp(),
        });
        core.settings().set_setting(&key, &value.to_string())
    };
    if let Err(error) = result {
        eprintln!("review-deck: could not save dismissed findings: {error}");
    }
}

impl FindingsUi {
    /// A review arrived with its stored dismissals (read in the background).
    pub(super) fn set_review(&mut self, digest: String, dismissed: HashSet<String>) {
        self.review = digest;
        self.dismissed = dismissed;
    }
}

/// Deletes dismissals saved more than `max_age_secs` before `now` (or without a time).
pub fn prune(core: &Core, now: i64, max_age_secs: i64) {
    super::viewed::prune_prefix(core, DISMISS_PREFIX, now, max_age_secs);
}

impl PrDetail {
    pub fn structured_review(&self) -> Option<&StructuredReview> {
        self.ai.review.result.as_ref()?.structured()
    }

    /// Findings not dismissed, with their index in the review.
    pub fn visible_findings(&self) -> Vec<(usize, &Finding)> {
        let Some(review) = self.structured_review() else {
            return Vec::new();
        };
        review
            .findings
            .iter()
            .enumerate()
            .filter(|(_, f)| !self.ai.findings.dismissed.contains(&finding_key(f)))
            .collect()
    }

    /// The diff blocks for the cards (`sync_blocks` adds them after the threads).
    pub(super) fn finding_layout(&self) -> Vec<(BlockKey, BlockAnchor)> {
        if self.ai.findings.hidden || self.ai.review.running {
            return Vec::new();
        }
        self.visible_findings()
            .into_iter()
            .map(|(i, f)| {
                (
                    BlockKey::Finding(i),
                    BlockAnchor::Line {
                        path: f.path.clone(),
                        side: Side::New,
                        line: f.end_line,
                    },
                )
            })
            .collect()
    }

    fn finding(&self, index: usize) -> Option<Finding> {
        self.structured_review()?.findings.get(index).cloned()
    }

    fn patch_of(&self, path: &str) -> Option<&str> {
        self.files
            .value
            .as_deref()?
            .iter()
            .find(|f| f.filename == path)
            .map(|f| f.patch.as_str())
    }

    /// Where Add to review can comment, if anywhere.
    pub fn finding_comment_range(&self, index: usize) -> Option<(u32, u32, bool)> {
        let f = self.finding(index)?;
        commentable_range(self.patch_of(&f.path)?, &f)
    }

    /// The draft Add to review makes for a finding: path, lines and body.
    fn finding_draft(&self, index: usize) -> Option<(String, u32, u32, String)> {
        let f = self.finding(index)?;
        let (start, end, exact) = self.finding_comment_range(index)?;
        Some((f.path.clone(), start, end, finding_comment(&f, exact)))
    }

    /// The finding is staged: a pending draft with its path, lines and body exists. Derived
    /// from the drafts, so removing or discarding the draft re-enables the button.
    pub fn finding_added(&self, index: usize, cx: &App) -> bool {
        let Some((path, start, end, body)) = self.finding_draft(index) else {
            return false;
        };
        self.drafts(cx).iter().any(|d| {
            d.path == path
                && d.side == Side::New
                && d.start_line == start
                && d.line == end
                && d.body == body
        })
    }

    /// "Add to review": a pending draft on the finding's lines.
    pub fn add_finding_to_review(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.finding_added(index, cx) {
            return;
        }
        let Some((path, start, end, body)) = self.finding_draft(index) else {
            return;
        };
        let node = self.node_id.clone();
        self.state.update(cx, |state, _| {
            state.drafts.add(&node, path, Side::New, start, end, body)
        });
        self.sync_blocks(cx);
        self.invalidate(&BlockKey::Finding(index), cx);
        self.toast("Added to pending review", ToastKind::Success, cx);
        cx.notify();
    }

    pub fn copy_finding_prompt(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(f) = self.finding(index) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(finding_prompt(&f)));
        self.toast("Copied prompt for AI agent", ToastKind::Success, cx);
    }

    pub fn dismiss_finding(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(f) = self.finding(index) else {
            return;
        };
        self.ai.findings.dismissed.insert(finding_key(&f));
        self.save_dismissed(cx);
        self.sync_blocks(cx);
        cx.notify();
    }

    pub fn restore_dismissed_findings(&mut self, cx: &mut Context<Self>) {
        self.ai.findings.dismissed.clear();
        self.save_dismissed(cx);
        self.ai.findings.restored_seq = self.ai.findings.save_seq;
        self.sync_blocks(cx);
        cx.notify();
    }

    /// Adds the stored dismissals of the shown review, read when `save_seq` was `started`,
    /// to any made since. If a save since then overwrote the store without them, they are
    /// saved again. A "Restore" since then wins.
    pub(super) fn merge_stored_dismissed(
        &mut self,
        started: u64,
        stored: HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        let findings = &mut self.ai.findings;
        if findings.restored_seq > started {
            return;
        }
        let before = findings.dismissed.len();
        findings.dismissed.extend(stored);
        if findings.dismissed.len() == before {
            return;
        }
        if findings.save_seq > started {
            self.save_dismissed(cx);
        }
        self.sync_blocks(cx);
        cx.notify();
    }

    /// Writes the dismissals in the background; of several in flight only the latest writes.
    fn save_dismissed(&mut self, cx: &mut Context<Self>) {
        let findings = &mut self.ai.findings;
        findings.save_seq += 1;
        let seq = findings.save_seq;
        let latest = findings.saves.clone();
        let (node, digest) = (self.node_id.clone(), findings.review.clone());
        let mut keys: Vec<String> = findings.dismissed.iter().cloned().collect();
        keys.sort();
        self.spawn_action(
            move |core| {
                let mut written = latest.lock().unwrap_or_else(|e| e.into_inner());
                if seq > *written {
                    *written = seq;
                    write_dismissed(core, &node, &digest, &keys);
                }
            },
            |_, _, _| {},
            cx,
        );
    }

    /// The AI filter: show or hide the cards in the diff.
    pub fn toggle_findings_in_diff(&mut self, cx: &mut Context<Self>) {
        self.ai.findings.hidden = !self.ai.findings.hidden;
        self.sync_blocks(cx);
        cx.notify();
    }

    /// The old lines a suggestion replaces, from the patch, cached per finding.
    fn suggestion_old_lines(&self, index: usize, f: &Finding) -> Option<Vec<String>> {
        let patch = self.patch_of(&f.path)?;
        let mut cache = self.ai.old_lines.borrow_mut();
        if let Some((len, lines)) = cache.get(&index)
            && *len == patch.len()
        {
            return lines.clone();
        }
        let lines = patch_lines(patch, f.start_line, f.end_line);
        cache.insert(index, (patch.len(), lines.clone()));
        lines
    }

    /// Counts per severity, and the AI filter and restore controls, on the AI review tab.
    pub(super) fn render_findings_summary(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let review = self.structured_review()?;
        let visible = self.visible_findings();
        let count = |s: Severity| visible.iter().filter(|(_, f)| f.severity == s).count();
        let dismissed = review.findings.len() - visible.len();
        let mut row = div()
            .debug_selector(|| "findings-summary".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_size(px(TEXT_XS))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{} findings", visible.len())),
            );
        for s in [Severity::Issue, Severity::Refactor, Severity::Nitpick] {
            let n = count(s);
            if n > 0 {
                let color = severity_color(s, p);
                row = row.child(
                    div()
                        .rounded_full()
                        .px(px(7.))
                        .bg(color.opacity(0.15))
                        .text_color(color)
                        .child(format!("{n} {}", severity_label(s))),
                );
            }
        }
        let hidden = self.ai.findings.hidden;
        row = row.child(
            ai_button(
                "findings-toggle",
                if hidden {
                    IconName::EyeOff.path()
                } else {
                    IconName::Eye.path()
                },
                if hidden {
                    "AI: hidden in diff"
                } else {
                    "AI: shown in diff"
                },
                p,
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_findings_in_diff(cx))),
        );
        if dismissed > 0 {
            row = row.child(
                ai_button(
                    "findings-restore",
                    AppIcon::RefreshCw.path(),
                    format!("Restore {dismissed} dismissed"),
                    p,
                )
                .on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.restore_dismissed_findings(cx)),
                ),
            );
        }
        Some(row)
    }

    /// The AI tab's list of findings; each row jumps to its card in the diff.
    pub(super) fn render_findings_list(
        &self,
        review: &StructuredReview,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let visible = self.visible_findings();
        let mut list = div()
            .debug_selector(|| "findings-list".into())
            .flex()
            .flex_col()
            .gap_1();
        if review.findings.is_empty() {
            return list.child(
                div()
                    .text_size(px(TEXT_SM))
                    .text_color(p.muted)
                    .child("No findings."),
            );
        }
        for (index, f) in visible {
            let (path, line) = (f.path.clone(), f.end_line);
            list = list.child(
                div()
                    .id(SharedString::from(format!("findings-list-{index}")))
                    .debug_selector(move || format!("findings-list-{index}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.raised))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.reveal_in_diff(&path, Some(line), window, cx)
                    }))
                    .child(severity_chip(f.severity, p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT_SM))
                            .child(f.title.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(CODE_FONT_FAMILY)
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(format!("{}:{}", f.path, line_label(f))),
                    ),
            );
        }
        list
    }
}

fn card_button(
    id: String,
    glyph: SharedString,
    label: &'static str,
    disabled: bool,
    p: Palette,
) -> Stateful<Div> {
    ai_button(id, glyph, label, p).when(disabled, |el| el.opacity(0.5).cursor_default())
}

/// One finding card in the diff.
pub(super) fn render_finding(
    weak: &WeakEntity<PrDetail>,
    index: usize,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(this) = weak.upgrade() else {
        return div().into_any_element();
    };
    let (finding, body, old_lines, range, added) = {
        let view = this.read(cx);
        let Some(f) = view.finding(index) else {
            return div().into_any_element();
        };
        let body = view
            .ai
            .review
            .result
            .as_ref()
            .and_then(|r| r.finding_bodies.get(index).cloned())
            .unwrap_or_default();
        let old = view.suggestion_old_lines(index, &f);
        let range = view.finding_comment_range(index);
        let added = view.finding_added(index, cx);
        (f, body, old, range, added)
    };
    let p = Palette::current(cx);
    let color = severity_color(finding.severity, p);
    let mut card = div()
        .debug_selector(move || format!("finding-{index}"))
        .mx_2()
        .my_1()
        .rounded_md()
        .border_1()
        .border_l_4()
        .border_color(color.opacity(0.5))
        .bg(crate::views::card_bg(p))
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .font_family(crate::theme::UI_FONT_FAMILY)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(severity_chip(finding.severity, p))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(finding.title.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(CODE_FONT_FAMILY)
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(line_label(&finding)),
                ),
        )
        .child(
            div()
                .text_size(px(TEXT_SM))
                .child(markdown::render_markdown(
                    &body,
                    SharedString::from(format!("finding-body-{index}")),
                    window,
                    cx,
                )),
        );
    if let Some(suggestion) = finding.suggestion.as_deref().filter(|s| !s.is_empty()) {
        card = card.child(suggestion_diff(index, old_lines, suggestion, p));
    }
    let weak = weak.clone();
    let add_disabled = range.is_none() || added;
    let add = {
        let weak = weak.clone();
        card_button(
            format!("finding-add-{index}"),
            if added {
                IconName::Check.path()
            } else {
                AppIcon::MessageSquare.path()
            },
            if added {
                "Added to review"
            } else {
                "Add to review"
            },
            add_disabled,
            p,
        )
        .when(range.is_none(), |el| {
            el.tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("These lines are not in the diff")
                    .build(window, cx)
            })
        })
        .when(!add_disabled, |el| {
            el.on_click(move |_: &ClickEvent, _, cx| {
                weak.update(cx, |this, cx| this.add_finding_to_review(index, cx))
                    .ok();
            })
        })
    };
    let copy = {
        let weak = weak.clone();
        card_button(
            format!("finding-copy-{index}"),
            IconName::Copy.path(),
            "Copy prompt for AI agent",
            false,
            p,
        )
        .on_click(move |_: &ClickEvent, _, cx| {
            weak.update(cx, |this, cx| this.copy_finding_prompt(index, cx))
                .ok();
        })
    };
    let dismiss = card_button(
        format!("finding-dismiss-{index}"),
        AppIcon::X.path(),
        "Dismiss",
        false,
        p,
    )
    .on_click(move |_: &ClickEvent, _, cx| {
        weak.update(cx, |this, cx| this.dismiss_finding(index, cx))
            .ok();
    });
    card.child(
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .child(add)
            .child(copy)
            .child(dismiss),
    )
    .into_any_element()
}

/// The suggestion as `-` old / `+` new lines, or a plain block when the old lines are not
/// all in the patch.
fn suggestion_diff(index: usize, old: Option<Vec<String>>, suggestion: &str, p: Palette) -> Div {
    let line = |sign: &'static str, text: String, bg: Hsla| {
        div()
            .flex()
            .bg(bg)
            .child(
                div()
                    .w(px(16.))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .text_color(p.muted)
                    .child(sign),
            )
            .child(div().flex_1().min_w_0().whitespace_nowrap().child(text))
    };
    let mut body = div()
        .flex()
        .flex_col()
        .font_family(CODE_FONT_FAMILY)
        .text_size(px(11.))
        .py_1();
    let has_old = old.is_some();
    for text in old.into_iter().flatten() {
        body = body.child(line("-", text, p.deleted_bg));
    }
    for text in suggestion.trim_end_matches('\n').split('\n') {
        body = body.child(line(
            if has_old { "+" } else { " " },
            text.to_owned(),
            if has_old {
                p.added_bg
            } else {
                gpui::transparent_black()
            },
        ));
    }
    div()
        .debug_selector(move || format!("finding-suggestion-{index}"))
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .overflow_hidden()
        .child(
            div()
                .px_2()
                .py(px(2.))
                .bg(p.raised.opacity(0.5))
                .text_size(px(TEXT_XS))
                .text_color(p.muted)
                .child(if has_old {
                    "Suggested change"
                } else {
                    "Suggested code"
                }),
        )
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(start: u32, end: u32, suggestion: Option<&str>) -> Finding {
        Finding {
            severity: Severity::Issue,
            path: "src/a.rs".into(),
            start_line: start,
            end_line: end,
            title: "Unbounded retries".into(),
            body: "Loops forever.".into(),
            suggestion: suggestion.map(str::to_owned),
        }
    }

    const PATCH: &str = "@@ -11,2 +11,3 @@\n a\n+b\n c\n@@ -40,1 +41,1 @@\n-x\n+y";

    #[test]
    fn prompt_names_file_lines_and_suggestion() {
        assert_eq!(
            finding_prompt(&finding(10, 12, Some("for _ in 0..3 {}\n"))),
            "Verify each finding against the current code and only fix it if needed.\n\n\
             In `src/a.rs` around lines 10 - 12: Unbounded retries\nSeverity: Potential issue\n\n\
             Loops forever.\n\nSuggested replacement for lines 10 - 12:\n```\nfor _ in 0..3 {}\n```\n"
        );
        let single = finding_prompt(&finding(4, 4, None));
        assert!(single.contains("around line 4: "));
        assert!(!single.contains("Suggested"));
    }

    #[test]
    fn comment_carries_a_suggestion_block_only_for_the_exact_range() {
        let f = finding(11, 12, Some("b2\nc2"));
        assert_eq!(
            finding_comment(&f, true),
            "**Unbounded retries**\n\nLoops forever.\n\n```suggestion\nb2\nc2\n```"
        );
        assert_eq!(
            finding_comment(&f, false),
            "**Unbounded retries**\n\nLoops forever."
        );
    }

    #[test]
    fn commentable_ranges() {
        assert_eq!(
            commentable_range(PATCH, &finding(11, 13, None)),
            Some((11, 13, true))
        );
        assert_eq!(
            commentable_range(PATCH, &finding(12, 41, None)),
            Some((41, 41, false))
        );
        assert_eq!(
            commentable_range(PATCH, &finding(1, 12, None)),
            Some((12, 12, false))
        );
        assert_eq!(commentable_range(PATCH, &finding(20, 30, None)), None);
        assert_eq!(
            patch_lines(PATCH, 11, 12),
            Some(vec!["a".to_owned(), "b".to_owned()])
        );
        assert_eq!(patch_lines(PATCH, 13, 14), None);
    }
}
